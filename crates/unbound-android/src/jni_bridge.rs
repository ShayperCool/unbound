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
/// Managed callback for `AndroidJavaProxy` invocations from Java (`ReflectionHelper.nativeProxyInvoke`).
static PROXY_INVOKE_CB: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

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

/// Registers the managed callback that dispatches `AndroidJavaProxy` invocations from Java.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_jni_set_proxy_invoke_callback(cb: *mut c_void) {
    PROXY_INVOKE_CB.store(cb, Ordering::Release);
}

#[cfg(target_os = "android")]
mod android_impl {
    use super::*;
    use jni_sys::{
        JNI_EDETACHED, JNI_OK, JNI_VERSION_1_6, JNIEnv, JNINativeMethod, JavaVM, jarray, jboolean,
        jbooleanArray, jbyte, jbyteArray, jchar, jcharArray, jclass, jdouble, jdoubleArray,
        jfieldID, jfloat, jfloatArray, jint, jintArray, jlong, jlongArray, jmethodID, jobject,
        jobjectArray, jshort, jshortArray, jsize, jstring, jthrowable, jvalue, jweak,
    };
    use std::ffi::{CStr, CString, c_char};

    type ProxyInvokeFn = unsafe extern "C" fn(
        proxy_handle: jlong,
        method_name: *const c_char,
        args: jobjectArray,
    ) -> jobject;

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

    /// Invoked by `com.unity3d.player.ReflectionHelper.nativeProxyInvoke`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_com_unity3d_player_ReflectionHelper_nativeProxyInvoke(
        env: *mut JNIEnv,
        _class: jclass,
        proxy_handle: jlong,
        method_name: jstring,
        args: jobjectArray,
    ) -> jobject {
        let cb_ptr = PROXY_INVOKE_CB.load(Ordering::Acquire);
        if env.is_null() || cb_ptr.is_null() {
            return std::ptr::null_mut();
        }
        let name = unsafe { jstring_to_rust(env, method_name) };
        let Ok(c_name) = CString::new(name) else {
            return std::ptr::null_mut();
        };
        let cb: ProxyInvokeFn = unsafe { std::mem::transmute(cb_ptr) };
        unsafe { cb(proxy_handle, c_name.as_ptr(), args) }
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
    pub unsafe extern "C" fn unbound_jni_from_reflected_method(method: jobject) -> jmethodID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if method.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, FromReflectedMethod)(env, method) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_from_reflected_field(field: jobject) -> jfieldID {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if field.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, FromReflectedField)(env, field) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_to_reflected_method(
        clazz: jclass,
        method_id: jmethodID,
        is_static: jboolean,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || method_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, ToReflectedMethod)(env, clazz, method_id, is_static) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_to_reflected_field(
        clazz: jclass,
        field_id: jfieldID,
        is_static: jboolean,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() || field_id.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, ToReflectedField)(env, clazz, field_id, is_static) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_superclass(clazz: jclass) -> jclass {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetSuperclass)(env, clazz) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_is_assignable_from(
        clazz1: jclass,
        clazz2: jclass,
    ) -> jboolean {
        let Some(env) = current_env() else { return 0 };
        if clazz1.is_null() || clazz2.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, IsAssignableFrom)(env, clazz1, clazz2) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_throw(obj: jthrowable) -> jint {
        let Some(env) = current_env() else { return -1 };
        if obj.is_null() {
            return -1;
        }
        unsafe { env_fn!(env, Throw)(env, obj) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_throw_new(clazz: jclass, msg: *const c_char) -> jint {
        let Some(env) = current_env() else { return -1 };
        if clazz.is_null() {
            return -1;
        }
        unsafe { env_fn!(env, ThrowNew)(env, clazz, msg) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_exception_occurred() -> jthrowable {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        unsafe { env_fn!(env, ExceptionOccurred)(env) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_exception_describe() {
        if let Some(env) = current_env() {
            unsafe { env_fn!(env, ExceptionDescribe)(env) };
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_exception_clear() {
        if let Some(env) = current_env() {
            unsafe { env_fn!(env, ExceptionClear)(env) };
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_fatal_error(msg: *const c_char) {
        if let Some(env) = current_env() {
            unsafe { env_fn!(env, FatalError)(env, msg) };
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_push_local_frame(capacity: jint) -> jint {
        let Some(env) = current_env() else { return -1 };
        unsafe { env_fn!(env, PushLocalFrame)(env, capacity) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_pop_local_frame(result: jobject) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        unsafe { env_fn!(env, PopLocalFrame)(env, result) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unbound_jni_ensure_local_capacity(capacity: jint) -> jint {
        let Some(env) = current_env() else { return -1 };
        unsafe { env_fn!(env, EnsureLocalCapacity)(env, capacity) }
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
    pub unsafe extern "C" fn unbound_jni_new_weak_global_ref(obj: jobject) -> jweak {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if obj.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewWeakGlobalRef)(env, obj) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_delete_weak_global_ref(obj: jweak) {
        let Some(env) = current_env() else { return };
        if !obj.is_null() {
            unsafe { env_fn!(env, DeleteWeakGlobalRef)(env, obj) };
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
    pub unsafe extern "C" fn unbound_jni_is_same_object(obj1: jobject, obj2: jobject) -> jboolean {
        let Some(env) = current_env() else { return 0 };
        unsafe { env_fn!(env, IsSameObject)(env, obj1, obj2) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_alloc_object(clazz: jclass) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, AllocObject)(env, clazz) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_object_a(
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
        unsafe { env_fn!(env, NewObjectA)(env, clazz, method_id, args) }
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
    pub unsafe extern "C" fn unbound_jni_is_instance_of(obj: jobject, clazz: jclass) -> jboolean {
        let Some(env) = current_env() else { return 0 };
        if clazz.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, IsInstanceOf)(env, obj, clazz) }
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

    // ---- Strings ----

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_string(chars: *const jchar, len: jsize) -> jstring {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if chars.is_null() && len > 0 {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewString)(env, chars, len) }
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
    pub unsafe extern "C" fn unbound_jni_get_string_length(str_ref: jstring) -> jsize {
        let Some(env) = current_env() else { return 0 };
        if str_ref.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, GetStringLength)(env, str_ref) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_string_chars(str_ref: jstring) -> *const jchar {
        let Some(env) = current_env() else {
            return std::ptr::null();
        };
        if str_ref.is_null() {
            return std::ptr::null();
        }
        unsafe { env_fn!(env, GetStringChars)(env, str_ref, std::ptr::null_mut()) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_release_string_chars(
        str_ref: jstring,
        chars: *const jchar,
    ) {
        let Some(env) = current_env() else { return };
        if !str_ref.is_null() && !chars.is_null() {
            unsafe { env_fn!(env, ReleaseStringChars)(env, str_ref, chars) };
        }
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
    pub unsafe extern "C" fn unbound_jni_get_string_utf_chars(str_ref: jstring) -> *const c_char {
        let Some(env) = current_env() else {
            return std::ptr::null();
        };
        if str_ref.is_null() {
            return std::ptr::null();
        }
        unsafe { env_fn!(env, GetStringUTFChars)(env, str_ref, std::ptr::null_mut()) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_release_string_utf_chars(
        str_ref: jstring,
        chars: *const c_char,
    ) {
        let Some(env) = current_env() else { return };
        if !str_ref.is_null() && !chars.is_null() {
            unsafe { env_fn!(env, ReleaseStringUTFChars)(env, str_ref, chars) };
        }
    }

    // ---- Instance method calls ----

    macro_rules! def_call_method {
        ($fn_name:ident, $jni_field:ident, $ret:ty, $default:expr) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(
                obj: jobject,
                method_id: jmethodID,
                args: *const jvalue,
            ) -> $ret {
                let Some(env) = current_env() else {
                    return $default;
                };
                if obj.is_null() || method_id.is_null() {
                    return $default;
                }
                unsafe { env_fn!(env, $jni_field)(env, obj, method_id, args) }
            }
        };
    }

    def_call_method!(
        unbound_jni_call_object_method_a,
        CallObjectMethodA,
        jobject,
        std::ptr::null_mut()
    );
    def_call_method!(
        unbound_jni_call_boolean_method_a,
        CallBooleanMethodA,
        jboolean,
        0
    );
    def_call_method!(unbound_jni_call_byte_method_a, CallByteMethodA, jbyte, 0);
    def_call_method!(unbound_jni_call_char_method_a, CallCharMethodA, jchar, 0);
    def_call_method!(unbound_jni_call_short_method_a, CallShortMethodA, jshort, 0);
    def_call_method!(unbound_jni_call_int_method_a, CallIntMethodA, jint, 0);
    def_call_method!(unbound_jni_call_long_method_a, CallLongMethodA, jlong, 0);
    def_call_method!(
        unbound_jni_call_float_method_a,
        CallFloatMethodA,
        jfloat,
        0.0
    );
    def_call_method!(
        unbound_jni_call_double_method_a,
        CallDoubleMethodA,
        jdouble,
        0.0
    );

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

    // ---- Static method calls ----

    macro_rules! def_call_static_method {
        ($fn_name:ident, $jni_field:ident, $ret:ty, $default:expr) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(
                clazz: jclass,
                method_id: jmethodID,
                args: *const jvalue,
            ) -> $ret {
                let Some(env) = current_env() else {
                    return $default;
                };
                if clazz.is_null() || method_id.is_null() {
                    return $default;
                }
                unsafe { env_fn!(env, $jni_field)(env, clazz, method_id, args) }
            }
        };
    }

    def_call_static_method!(
        unbound_jni_call_static_object_method_a,
        CallStaticObjectMethodA,
        jobject,
        std::ptr::null_mut()
    );
    def_call_static_method!(
        unbound_jni_call_static_boolean_method_a,
        CallStaticBooleanMethodA,
        jboolean,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_byte_method_a,
        CallStaticByteMethodA,
        jbyte,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_char_method_a,
        CallStaticCharMethodA,
        jchar,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_short_method_a,
        CallStaticShortMethodA,
        jshort,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_int_method_a,
        CallStaticIntMethodA,
        jint,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_long_method_a,
        CallStaticLongMethodA,
        jlong,
        0
    );
    def_call_static_method!(
        unbound_jni_call_static_float_method_a,
        CallStaticFloatMethodA,
        jfloat,
        0.0
    );
    def_call_static_method!(
        unbound_jni_call_static_double_method_a,
        CallStaticDoubleMethodA,
        jdouble,
        0.0
    );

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

    // ---- Instance fields ----

    macro_rules! def_get_field {
        ($fn_name:ident, $jni_field:ident, $ret:ty, $default:expr) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(obj: jobject, field_id: jfieldID) -> $ret {
                let Some(env) = current_env() else {
                    return $default;
                };
                if obj.is_null() || field_id.is_null() {
                    return $default;
                }
                unsafe { env_fn!(env, $jni_field)(env, obj, field_id) }
            }
        };
    }

    macro_rules! def_set_field {
        ($fn_name:ident, $jni_field:ident, $val:ty) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(obj: jobject, field_id: jfieldID, val: $val) {
                let Some(env) = current_env() else { return };
                if !obj.is_null() && !field_id.is_null() {
                    unsafe { env_fn!(env, $jni_field)(env, obj, field_id, val) };
                }
            }
        };
    }

    def_get_field!(
        unbound_jni_get_object_field,
        GetObjectField,
        jobject,
        std::ptr::null_mut()
    );
    def_get_field!(unbound_jni_get_boolean_field, GetBooleanField, jboolean, 0);
    def_get_field!(unbound_jni_get_byte_field, GetByteField, jbyte, 0);
    def_get_field!(unbound_jni_get_char_field, GetCharField, jchar, 0);
    def_get_field!(unbound_jni_get_short_field, GetShortField, jshort, 0);
    def_get_field!(unbound_jni_get_int_field, GetIntField, jint, 0);
    def_get_field!(unbound_jni_get_long_field, GetLongField, jlong, 0);
    def_get_field!(unbound_jni_get_float_field, GetFloatField, jfloat, 0.0);
    def_get_field!(unbound_jni_get_double_field, GetDoubleField, jdouble, 0.0);

    def_set_field!(unbound_jni_set_object_field, SetObjectField, jobject);
    def_set_field!(unbound_jni_set_boolean_field, SetBooleanField, jboolean);
    def_set_field!(unbound_jni_set_byte_field, SetByteField, jbyte);
    def_set_field!(unbound_jni_set_char_field, SetCharField, jchar);
    def_set_field!(unbound_jni_set_short_field, SetShortField, jshort);
    def_set_field!(unbound_jni_set_int_field, SetIntField, jint);
    def_set_field!(unbound_jni_set_long_field, SetLongField, jlong);
    def_set_field!(unbound_jni_set_float_field, SetFloatField, jfloat);
    def_set_field!(unbound_jni_set_double_field, SetDoubleField, jdouble);

    // ---- Static fields ----

    macro_rules! def_get_static_field {
        ($fn_name:ident, $jni_field:ident, $ret:ty, $default:expr) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(clazz: jclass, field_id: jfieldID) -> $ret {
                let Some(env) = current_env() else {
                    return $default;
                };
                if clazz.is_null() || field_id.is_null() {
                    return $default;
                }
                unsafe { env_fn!(env, $jni_field)(env, clazz, field_id) }
            }
        };
    }

    macro_rules! def_set_static_field {
        ($fn_name:ident, $jni_field:ident, $val:ty) => {
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $fn_name(clazz: jclass, field_id: jfieldID, val: $val) {
                let Some(env) = current_env() else { return };
                if !clazz.is_null() && !field_id.is_null() {
                    unsafe { env_fn!(env, $jni_field)(env, clazz, field_id, val) };
                }
            }
        };
    }

    def_get_static_field!(
        unbound_jni_get_static_object_field,
        GetStaticObjectField,
        jobject,
        std::ptr::null_mut()
    );
    def_get_static_field!(
        unbound_jni_get_static_boolean_field,
        GetStaticBooleanField,
        jboolean,
        0
    );
    def_get_static_field!(
        unbound_jni_get_static_byte_field,
        GetStaticByteField,
        jbyte,
        0
    );
    def_get_static_field!(
        unbound_jni_get_static_char_field,
        GetStaticCharField,
        jchar,
        0
    );
    def_get_static_field!(
        unbound_jni_get_static_short_field,
        GetStaticShortField,
        jshort,
        0
    );
    def_get_static_field!(unbound_jni_get_static_int_field, GetStaticIntField, jint, 0);
    def_get_static_field!(
        unbound_jni_get_static_long_field,
        GetStaticLongField,
        jlong,
        0
    );
    def_get_static_field!(
        unbound_jni_get_static_float_field,
        GetStaticFloatField,
        jfloat,
        0.0
    );
    def_get_static_field!(
        unbound_jni_get_static_double_field,
        GetStaticDoubleField,
        jdouble,
        0.0
    );

    def_set_static_field!(
        unbound_jni_set_static_object_field,
        SetStaticObjectField,
        jobject
    );
    def_set_static_field!(
        unbound_jni_set_static_boolean_field,
        SetStaticBooleanField,
        jboolean
    );
    def_set_static_field!(unbound_jni_set_static_byte_field, SetStaticByteField, jbyte);
    def_set_static_field!(unbound_jni_set_static_char_field, SetStaticCharField, jchar);
    def_set_static_field!(
        unbound_jni_set_static_short_field,
        SetStaticShortField,
        jshort
    );
    def_set_static_field!(unbound_jni_set_static_int_field, SetStaticIntField, jint);
    def_set_static_field!(unbound_jni_set_static_long_field, SetStaticLongField, jlong);
    def_set_static_field!(
        unbound_jni_set_static_float_field,
        SetStaticFloatField,
        jfloat
    );
    def_set_static_field!(
        unbound_jni_set_static_double_field,
        SetStaticDoubleField,
        jdouble
    );

    // ---- Arrays ----

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_array_length(array: jarray) -> jsize {
        let Some(env) = current_env() else { return 0 };
        if array.is_null() {
            return 0;
        }
        unsafe { env_fn!(env, GetArrayLength)(env, array) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_object_array(
        len: jsize,
        clazz: jclass,
        init: jobject,
    ) -> jobjectArray {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if clazz.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewObjectArray)(env, len, clazz, init) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_object_array_element(
        array: jobjectArray,
        index: jsize,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if array.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetObjectArrayElement)(env, array, index) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_set_object_array_element(
        array: jobjectArray,
        index: jsize,
        val: jobject,
    ) {
        let Some(env) = current_env() else { return };
        if !array.is_null() {
            unsafe { env_fn!(env, SetObjectArrayElement)(env, array, index, val) };
        }
    }

    macro_rules! def_prim_array {
        ($new_fn:ident, $get_reg:ident, $set_reg:ident, $jni_new:ident, $jni_get:ident, $jni_set:ident, $arr_ty:ty, $elem_ty:ty) => {
            #[unsafe(no_mangle)]
            pub extern "C" fn $new_fn(len: jsize) -> $arr_ty {
                let Some(env) = current_env() else {
                    return std::ptr::null_mut();
                };
                unsafe { env_fn!(env, $jni_new)(env, len) }
            }
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $get_reg(
                array: $arr_ty,
                start: jsize,
                len: jsize,
                buf: *mut $elem_ty,
            ) {
                let Some(env) = current_env() else { return };
                if !array.is_null() && !buf.is_null() && len > 0 {
                    unsafe { env_fn!(env, $jni_get)(env, array, start, len, buf) };
                }
            }
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $set_reg(
                array: $arr_ty,
                start: jsize,
                len: jsize,
                buf: *const $elem_ty,
            ) {
                let Some(env) = current_env() else { return };
                if !array.is_null() && !buf.is_null() && len > 0 {
                    unsafe { env_fn!(env, $jni_set)(env, array, start, len, buf) };
                }
            }
        };
    }

    def_prim_array!(
        unbound_jni_new_boolean_array,
        unbound_jni_get_boolean_array_region,
        unbound_jni_set_boolean_array_region,
        NewBooleanArray,
        GetBooleanArrayRegion,
        SetBooleanArrayRegion,
        jbooleanArray,
        jboolean
    );
    def_prim_array!(
        unbound_jni_new_byte_array,
        unbound_jni_get_byte_array_region,
        unbound_jni_set_byte_array_region,
        NewByteArray,
        GetByteArrayRegion,
        SetByteArrayRegion,
        jbyteArray,
        jbyte
    );
    def_prim_array!(
        unbound_jni_new_char_array,
        unbound_jni_get_char_array_region,
        unbound_jni_set_char_array_region,
        NewCharArray,
        GetCharArrayRegion,
        SetCharArrayRegion,
        jcharArray,
        jchar
    );
    def_prim_array!(
        unbound_jni_new_short_array,
        unbound_jni_get_short_array_region,
        unbound_jni_set_short_array_region,
        NewShortArray,
        GetShortArrayRegion,
        SetShortArrayRegion,
        jshortArray,
        jshort
    );
    def_prim_array!(
        unbound_jni_new_int_array,
        unbound_jni_get_int_array_region,
        unbound_jni_set_int_array_region,
        NewIntArray,
        GetIntArrayRegion,
        SetIntArrayRegion,
        jintArray,
        jint
    );
    def_prim_array!(
        unbound_jni_new_long_array,
        unbound_jni_get_long_array_region,
        unbound_jni_set_long_array_region,
        NewLongArray,
        GetLongArrayRegion,
        SetLongArrayRegion,
        jlongArray,
        jlong
    );
    def_prim_array!(
        unbound_jni_new_float_array,
        unbound_jni_get_float_array_region,
        unbound_jni_set_float_array_region,
        NewFloatArray,
        GetFloatArrayRegion,
        SetFloatArrayRegion,
        jfloatArray,
        jfloat
    );
    def_prim_array!(
        unbound_jni_new_double_array,
        unbound_jni_get_double_array_region,
        unbound_jni_set_double_array_region,
        NewDoubleArray,
        GetDoubleArrayRegion,
        SetDoubleArrayRegion,
        jdoubleArray,
        jdouble
    );

    // ---- Direct ByteBuffers & RegisterNatives ----

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_new_direct_byte_buffer(
        address: *mut c_void,
        capacity: jlong,
    ) -> jobject {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if address.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, NewDirectByteBuffer)(env, address, capacity) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_direct_buffer_address(buf: jobject) -> *mut c_void {
        let Some(env) = current_env() else {
            return std::ptr::null_mut();
        };
        if buf.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { env_fn!(env, GetDirectBufferAddress)(env, buf) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_get_direct_buffer_capacity(buf: jobject) -> jlong {
        let Some(env) = current_env() else { return -1 };
        if buf.is_null() {
            return -1;
        }
        unsafe { env_fn!(env, GetDirectBufferCapacity)(env, buf) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_register_natives(
        clazz: jclass,
        methods: *const JNINativeMethod,
        n_methods: jint,
    ) -> jint {
        let Some(env) = current_env() else { return -1 };
        if clazz.is_null() || methods.is_null() || n_methods <= 0 {
            return -1;
        }
        unsafe { env_fn!(env, RegisterNatives)(env, clazz, methods, n_methods) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_jni_unregister_natives(clazz: jclass) -> jint {
        let Some(env) = current_env() else { return -1 };
        if clazz.is_null() {
            return -1;
        }
        unsafe { env_fn!(env, UnregisterNatives)(env, clazz) }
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
