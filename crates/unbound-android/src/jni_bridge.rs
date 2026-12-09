//! Real `JavaVM*` / `JNIEnv*` bridge backing `UnityEngine.AndroidJNI`, `AndroidJavaObject`,
//! `AndroidJavaClass`, `AndroidJavaProxy`, and `com.unity3d.player.UnityPlayer`.
//!
//! Captures the process `JavaVM*` via `JNI_OnLoad` and `android_main`, caches global references to
//! the active `Activity` and its `ClassLoader`, queues `UnityPlayer.UnitySendMessage` calls, and
//! exports C-ABI `unbound_jni_*` hooks for managed P/Invoke.
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};

/// Global `JavaVM*` pointer captured at `JNI_OnLoad` or `android_main`.
static JAVA_VM: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Global JNI ref to the current Android `Activity` (`UnityPlayer.currentActivity`).
static CURRENT_ACTIVITY: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Global JNI ref to the Activity's `ClassLoader` for resolving app/plugin classes from any thread.
static CLASS_LOADER: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Pending `UnityPlayer.UnitySendMessage(gameObject, method, message)` deliveries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnityMessage {
    pub game_object: String,
    pub method: String,
    pub message: String,
}

static MESSAGE_QUEUE: OnceLock<Mutex<VecDeque<UnityMessage>>> = OnceLock::new();

fn message_queue() -> &'static Mutex<VecDeque<UnityMessage>> {
    MESSAGE_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Queues a message from Java (`UnityPlayer.UnitySendMessage`) for delivery on the main loop.
pub fn enqueue_unity_message(game_object: String, method: String, message: String) {
    if let Ok(mut queue) = message_queue().lock() {
        queue.push_back(UnityMessage {
            game_object,
            method,
            message,
        });
    }
}

/// Drains queued `UnitySendMessage` calls.
pub fn drain_unity_messages() -> Vec<UnityMessage> {
    let Ok(mut queue) = message_queue().lock() else {
        return Vec::new();
    };
    queue.drain(..).collect()
}

/// Records the `JavaVM*` pointer (safe to call from both `JNI_OnLoad` and `android_main`).
pub fn set_java_vm(vm: *mut c_void) {
    if !vm.is_null() {
        JAVA_VM.store(vm, Ordering::Release);
    }
}

/// Returns the captured `JavaVM*`, or null if no JVM is attached (host tests).
pub fn java_vm_ptr() -> *mut c_void {
    JAVA_VM.load(Ordering::Acquire)
}

/// Returns the global JNI reference to the active `Activity`, or null.
pub fn current_activity_ptr() -> *mut c_void {
    CURRENT_ACTIVITY.load(Ordering::Acquire)
}

/// Returns the global JNI reference to the Activity's `ClassLoader`, or null.
pub fn class_loader_ptr() -> *mut c_void {
    CLASS_LOADER.load(Ordering::Acquire)
}

#[cfg(target_os = "android")]
mod android_impl {
    use super::*;
    use jni_sys::{
        JNI_EDETACHED, JNI_OK, JNI_VERSION_1_6, JNIEnv, JavaVM, jboolean, jclass, jfieldID, jint,
        jmethodID, jobject, jsize, jstring, jvalue,
    };
    use std::ffi::{CStr, CString, c_char};

    macro_rules! env_fn {
        ($env:expr, $field:ident) => {
            (**$env)
                .$field
                .expect(concat!("JNIEnv missing ", stringify!($field)))
        };
    }

    macro_rules! vm_fn {
        ($vm:expr, $field:ident) => {
            (**$vm)
                .$field
                .expect(concat!("JavaVM missing ", stringify!($field)))
        };
    }

    /// Standard JNI entry point invoked by the Android ART runtime on `System.loadLibrary("unbound")`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn JNI_OnLoad(vm: *mut JavaVM, _reserved: *mut c_void) -> jint {
        set_java_vm(vm.cast());
        crate::android_log_info("Unbound: JNI_OnLoad captured JavaVM");
        JNI_VERSION_1_6
    }

    /// Invoked by `com.unity3d.player.UnityPlayerActivity.onCreate` to register the live Activity
    /// and its `ClassLoader`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_com_unity3d_player_UnityPlayerActivity_nativeSetActivity(
        env: *mut JNIEnv,
        _class: jclass,
        activity: jobject,
        class_loader: jobject,
    ) {
        if env.is_null() {
            return;
        }
        unsafe {
            let mut vm: *mut JavaVM = std::ptr::null_mut();
            if env_fn!(env, GetJavaVM)(env, &mut vm) == JNI_OK {
                set_java_vm(vm.cast());
            }
            replace_global_ref(env, &CURRENT_ACTIVITY, activity);
            replace_global_ref(env, &CLASS_LOADER, class_loader);
        }
    }

    /// Invoked by `com.unity3d.player.UnityPlayer.UnitySendMessage(obj, method, msg)`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_com_unity3d_player_UnityPlayer_nativeSendMessage(
        env: *mut JNIEnv,
        _class: jclass,
        game_object: jstring,
        method: jstring,
        message: jstring,
    ) {
        if env.is_null() {
            return;
        }
        let go = unsafe { jstring_to_rust(env, game_object) };
        let m = unsafe { jstring_to_rust(env, method) };
        let msg = unsafe { jstring_to_rust(env, message) };
        enqueue_unity_message(go, m, msg);
    }

    /// Captures the `JavaVM*` and `Activity` provided by `android-activity`'s `AndroidApp`.
    pub fn register_from_android_app(vm: *mut c_void, activity: *mut c_void) {
        set_java_vm(vm);
        if activity.is_null() {
            return;
        }
        if let Some(env) = current_env() {
            unsafe {
                if CURRENT_ACTIVITY.load(Ordering::Acquire).is_null() {
                    replace_global_ref(env, &CURRENT_ACTIVITY, activity as jobject);
                }
                if CLASS_LOADER.load(Ordering::Acquire).is_null() {
                    let act_cls = env_fn!(env, GetObjectClass)(env, activity as jobject);
                    if !act_cls.is_null() {
                        let get_cl = env_fn!(env, GetMethodID)(
                            env,
                            act_cls,
                            c"getClassLoader".as_ptr(),
                            c"()Ljava/lang/ClassLoader;".as_ptr(),
                        );
                        if !get_cl.is_null() {
                            let cl =
                                env_fn!(env, CallObjectMethod)(env, activity as jobject, get_cl);
                            if !cl.is_null() && env_fn!(env, ExceptionCheck)(env) == 0 {
                                replace_global_ref(env, &CLASS_LOADER, cl);
                                env_fn!(env, DeleteLocalRef)(env, cl);
                            } else {
                                env_fn!(env, ExceptionClear)(env);
                            }
                        }
                        env_fn!(env, DeleteLocalRef)(env, act_cls);
                    }
                }
            }
        }
    }

    unsafe fn replace_global_ref(env: *mut JNIEnv, slot: &AtomicPtr<c_void>, new_obj: jobject) {
        let next = if new_obj.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { env_fn!(env, NewGlobalRef)(env, new_obj).cast() }
        };
        let prev = slot.swap(next, Ordering::AcqRel);
        if !prev.is_null() {
            unsafe { env_fn!(env, DeleteGlobalRef)(env, prev as jobject) };
        }
    }

    /// Returns a `JNIEnv*` for the current thread, attaching it if needed.
    pub fn current_env() -> Option<*mut JNIEnv> {
        let vm = java_vm_ptr() as *mut JavaVM;
        if vm.is_null() {
            return None;
        }
        let mut env: *mut c_void = std::ptr::null_mut();
        let status = unsafe { vm_fn!(vm, GetEnv)(vm, &mut env, JNI_VERSION_1_6) };
        if status == JNI_OK && !env.is_null() {
            return Some(env as *mut JNIEnv);
        }
        if status == JNI_EDETACHED {
            let attached =
                unsafe { vm_fn!(vm, AttachCurrentThread)(vm, &mut env, std::ptr::null_mut()) };
            if attached == JNI_OK && !env.is_null() {
                return Some(env as *mut JNIEnv);
            }
        }
        None
    }

    unsafe fn jstring_to_rust(env: *mut JNIEnv, value: jstring) -> String {
        if value.is_null() {
            return String::new();
        }
        let chars = unsafe { env_fn!(env, GetStringUTFChars)(env, value, std::ptr::null_mut()) };
        if chars.is_null() {
            return String::new();
        }
        let result = unsafe { CStr::from_ptr(chars) }
            .to_string_lossy()
            .into_owned();
        unsafe { env_fn!(env, ReleaseStringUTFChars)(env, value, chars) };
        result
    }

    /// Resolves a class by slash-separated JNI name (`com/unity3d/player/UnityPlayer`), falling
    /// back to the cached Activity `ClassLoader` so non-main threads find app/plugin classes.
    unsafe fn find_class_impl(env: *mut JNIEnv, name: *const c_char) -> jclass {
        if name.is_null() {
            return std::ptr::null_mut();
        }
        let direct = unsafe { env_fn!(env, FindClass)(env, name) };
        if !direct.is_null() && unsafe { env_fn!(env, ExceptionCheck)(env) } == 0 {
            return direct;
        }
        unsafe { env_fn!(env, ExceptionClear)(env) };

        let loader = class_loader_ptr() as jobject;
        if loader.is_null() {
            return std::ptr::null_mut();
        }
        let loader_cls = unsafe { env_fn!(env, GetObjectClass)(env, loader) };
        if loader_cls.is_null() {
            return std::ptr::null_mut();
        }
        let load_class = unsafe {
            env_fn!(env, GetMethodID)(
                env,
                loader_cls,
                c"loadClass".as_ptr(),
                c"(Ljava/lang/String;)Ljava/lang/Class;".as_ptr(),
            )
        };
        let dotted = unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .replace('/', ".");
        let Ok(c_dotted) = CString::new(dotted) else {
            unsafe { env_fn!(env, DeleteLocalRef)(env, loader_cls) };
            return std::ptr::null_mut();
        };
        let j_name = unsafe { env_fn!(env, NewStringUTF)(env, c_dotted.as_ptr()) };
        let result = if !load_class.is_null() && !j_name.is_null() {
            let loaded = unsafe { env_fn!(env, CallObjectMethod)(env, loader, load_class, j_name) };
            if unsafe { env_fn!(env, ExceptionCheck)(env) } != 0 {
                unsafe { env_fn!(env, ExceptionClear)(env) };
                std::ptr::null_mut()
            } else {
                loaded as jclass
            }
        } else {
            std::ptr::null_mut()
        };
        if !j_name.is_null() {
            unsafe { env_fn!(env, DeleteLocalRef)(env, j_name) };
        }
        unsafe { env_fn!(env, DeleteLocalRef)(env, loader_cls) };
        result
    }

    // -------------------------------------------------------------------------
    // C-ABI hooks exported from libunbound.so for managed UnityEngine.AndroidJNI
    // -------------------------------------------------------------------------

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_get_java_vm() -> *mut c_void {
        java_vm_ptr()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_get_current_activity() -> *mut c_void {
        current_activity_ptr()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_attach_current_thread() -> jint {
        let vm = java_vm_ptr() as *mut JavaVM;
        if vm.is_null() {
            return -1;
        }
        let mut env: *mut c_void = std::ptr::null_mut();
        unsafe { vm_fn!(vm, AttachCurrentThread)(vm, &mut env, std::ptr::null_mut()) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_detach_current_thread() -> jint {
        let vm = java_vm_ptr() as *mut JavaVM;
        if vm.is_null() {
            return -1;
        }
        unsafe { vm_fn!(vm, DetachCurrentThread)(vm) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_get_version() -> jint {
        let Some(env) = current_env() else { return 0 };
        unsafe { env_fn!(env, GetVersion)(env) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_find_class(name: *const c_char) -> jclass {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        unsafe { find_class_impl(env, name) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_object_class(obj: jobject) -> jclass {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetObjectClass)(env, obj) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_method_id(
        clazz: jclass,
        name: *const c_char,
        sig: *const c_char,
    ) -> jmethodID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || name.is_null() || sig.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetMethodID)(env, clazz, name, sig) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_static_method_id(
        clazz: jclass,
        name: *const c_char,
        sig: *const c_char,
    ) -> jmethodID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || name.is_null() || sig.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetStaticMethodID)(env, clazz, name, sig) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_field_id(
        clazz: jclass,
        name: *const c_char,
        sig: *const c_char,
    ) -> jfieldID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || name.is_null() || sig.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetFieldID)(env, clazz, name, sig) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_static_field_id(
        clazz: jclass,
        name: *const c_char,
        sig: *const c_char,
    ) -> jfieldID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || name.is_null() || sig.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetStaticFieldID)(env, clazz, name, sig) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_global_ref(obj: jobject) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewGlobalRef)(env, obj) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_delete_global_ref(obj: jobject) {
        let Some(env) = current_env() else { return };
        if !obj.is_null() {
            unsafe { env_fn!(env, DeleteGlobalRef)(env, obj) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_local_ref(obj: jobject) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewLocalRef)(env, obj) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_delete_local_ref(obj: jobject) {
        let Some(env) = current_env() else { return };
        if !obj.is_null() {
            unsafe { env_fn!(env, DeleteLocalRef)(env, obj) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_string_utf(bytes: *const c_char) -> jstring {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if bytes.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewStringUTF)(env, bytes) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_string_utf_length(str_ref: jstring) -> jsize {
        let Some(env) = current_env() else { return 0 };
        if str_ref.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, GetStringUTFLength)(env, str_ref) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_exception_occurred() -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        unsafe { env_fn!(env, ExceptionOccurred)(env) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_exception_clear() {
        if let Some(env) = current_env() {
            unsafe { env_fn!(env, ExceptionClear)(env) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_object_method_a(
        obj: jobject,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() || method_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, CallObjectMethodA)(env, obj, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_static_object_method_a(
        clazz: jclass,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || method_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, CallStaticObjectMethodA)(env, clazz, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_void_method_a(
        obj: jobject,
        method_id: jmethodID,
        args: *const jvalue,
    ) {
        let Some(env) = current_env() else { return };
        if !obj.is_null() && !method_id.is_null() {
            unsafe { env_fn!(env, CallVoidMethodA)(env, obj, method_id, args) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_static_void_method_a(
        clazz: jclass,
        method_id: jmethodID,
        args: *const jvalue,
    ) {
        let Some(env) = current_env() else { return };
        if !clazz.is_null() && !method_id.is_null() {
            unsafe { env_fn!(env, CallStaticVoidMethodA)(env, clazz, method_id, args) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_int_method_a(
        obj: jobject,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jint {
        let Some(env) = current_env() else { return 0 };
        if obj.is_null() || method_id.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, CallIntMethodA)(env, obj, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_static_int_method_a(
        clazz: jclass,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jint {
        let Some(env) = current_env() else { return 0 };
        if clazz.is_null() || method_id.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, CallStaticIntMethodA)(env, clazz, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_boolean_method_a(
        obj: jobject,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jboolean {
        let Some(env) = current_env() else { return 0 };
        if obj.is_null() || method_id.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, CallBooleanMethodA)(env, obj, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_call_static_boolean_method_a(
        clazz: jclass,
        method_id: jmethodID,
        args: *const jvalue,
    ) -> jboolean {
        let Some(env) = current_env() else { return 0 };
        if clazz.is_null() || method_id.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, CallStaticBooleanMethodA)(env, clazz, method_id, args) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_static_object_field(
        clazz: jclass,
        field_id: jfieldID,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || field_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetStaticObjectField)(env, clazz, field_id) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_object_field(
        obj: jobject,
        field_id: jfieldID,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() || field_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetObjectField)(env, obj, field_id) }
    }
}

#[cfg(target_os = "android")]
pub use android_impl::register_from_android_app;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_send_message_queue_preserves_order() {
        let _ = drain_unity_messages();
        enqueue_unity_message("GameManager".into(), "OnToken".into(), "abc123".into());
        enqueue_unity_message("Ads".into(), "OnReward".into(), "10".into());
        let drained = drain_unity_messages();
        assert_eq!(
            drained,
            vec![
                UnityMessage {
                    game_object: "GameManager".into(),
                    method: "OnToken".into(),
                    message: "abc123".into(),
                },
                UnityMessage {
                    game_object: "Ads".into(),
                    method: "OnReward".into(),
                    message: "10".into(),
                },
            ]
        );
        assert!(drain_unity_messages().is_empty());
    }
}
