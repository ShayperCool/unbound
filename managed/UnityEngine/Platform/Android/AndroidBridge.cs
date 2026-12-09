// Managed Android runtime bridge connecting UnityEngine.AndroidJNI, AndroidJavaProxy, and
// com.unity3d.player.UnityPlayer.UnitySendMessage to libunbound.so on Android.
// On desktop platforms (Editor/Player) IsActive is false so Editor parity behavior is preserved.
using System;
using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;

namespace UnityEngine
{
    internal static unsafe class AndroidBridge
    {
        const string NativeLib = "unbound";

        static readonly bool s_IsAndroid = OperatingSystem.IsAndroid();
        static int s_Initialized;

        internal static bool IsActive => s_IsAndroid;

        /// <summary>Registers managed JNI proxy and UnitySendMessage callbacks with libunbound.so
        /// on Android.</summary>
        internal static void EnsureInitialized()
        {
            if (!s_IsAndroid) return;
            if (Interlocked.Exchange(ref s_Initialized, 1) != 0) return;

            delegate* unmanaged[Cdecl]<long, byte*, IntPtr, IntPtr> invokePtr = &OnProxyInvokeNative;
            delegate* unmanaged[Cdecl]<long, void> releasePtr = &OnProxyReleaseNative;
            unbound_jni_register_proxy_callbacks((IntPtr)invokePtr, (IntPtr)releasePtr);

            delegate* unmanaged[Cdecl]<byte*, byte*, byte*, void> msgPtr = &OnUnitySendMessageNative;
            unbound_register_unity_send_message_callback((IntPtr)msgPtr);
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static IntPtr OnProxyInvokeNative(long delegateHandle, byte* methodNameUtf8, IntPtr javaArgsArray)
        {
            try
            {
                string methodName = methodNameUtf8 == null
                    ? string.Empty
                    : Marshal.PtrToStringUTF8((IntPtr)methodNameUtf8) ?? string.Empty;
                return AndroidProxyRegistry.Invoke(delegateHandle, methodName, javaArgsArray);
            }
            catch (Exception ex)
            {
                Debug.LogException(ex);
                return IntPtr.Zero;
            }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void OnProxyReleaseNative(long delegateHandle)
        {
            AndroidProxyRegistry.Release(delegateHandle);
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void OnUnitySendMessageNative(byte* gameObjectUtf8, byte* methodUtf8, byte* messageUtf8)
        {
            try
            {
                string go = gameObjectUtf8 == null ? string.Empty : Marshal.PtrToStringUTF8((IntPtr)gameObjectUtf8) ?? string.Empty;
                string method = methodUtf8 == null ? string.Empty : Marshal.PtrToStringUTF8((IntPtr)methodUtf8) ?? string.Empty;
                string msg = messageUtf8 == null ? string.Empty : Marshal.PtrToStringUTF8((IntPtr)messageUtf8) ?? string.Empty;
                AndroidUnityMessageBridge.Dispatch(go, method, msg);
            }
            catch (Exception ex)
            {
                Debug.LogException(ex);
            }
        }

        internal static IntPtr NewProxyInstance(long delegateHandle, IntPtr interfaceClass)
        {
            if (!s_IsAndroid || interfaceClass == IntPtr.Zero) return IntPtr.Zero;
            EnsureInitialized();
            return unbound_jni_new_proxy_instance(delegateHandle, interfaceClass);
        }

        internal static string GetStringUTFChars(IntPtr str)
        {
            if (!s_IsAndroid || str == IntPtr.Zero) return string.Empty;
            IntPtr ptr = unbound_jni_get_string_utf_chars(str);
            if (ptr == IntPtr.Zero) return string.Empty;
            try { return Marshal.PtrToStringUTF8(ptr) ?? string.Empty; }
            finally { unbound_jni_release_string_utf_chars(str, ptr); }
        }

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_register_proxy_callbacks(IntPtr invokeCb, IntPtr releaseCb);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_register_unity_send_message_callback(IntPtr callback);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_proxy_instance(long delegateHandle, IntPtr interfaceClass);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_java_vm();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_attach_current_thread();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_detach_current_thread();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_version();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_find_class([MarshalAs(UnmanagedType.LPUTF8Str)] string name);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_class(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_method_id(IntPtr clazz, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, [MarshalAs(UnmanagedType.LPUTF8Str)] string sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_method_id(IntPtr clazz, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, [MarshalAs(UnmanagedType.LPUTF8Str)] string sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_field_id(IntPtr clazz, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, [MarshalAs(UnmanagedType.LPUTF8Str)] string sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_field_id(IntPtr clazz, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, [MarshalAs(UnmanagedType.LPUTF8Str)] string sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_global_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_delete_global_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_weak_global_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_delete_weak_global_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_local_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_delete_local_ref(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_is_same_object(IntPtr obj1, IntPtr obj2);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_array_length(IntPtr array);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_array_element(IntPtr array, int index);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_string_utf([MarshalAs(UnmanagedType.LPUTF8Str)] string bytes);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_string_utf_length(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_string_utf_chars(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_release_string_utf_chars(IntPtr str, IntPtr chars);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_exception_occurred();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_exception_clear();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_object_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_from_reflected_method(IntPtr refMethod);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_call_object_method_a(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_call_static_object_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_call_void_method_a(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_call_static_void_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_call_int_method_a(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_call_static_int_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_call_boolean_method_a(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_call_static_boolean_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_field(IntPtr obj, IntPtr fieldID);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_object_field(IntPtr clazz, IntPtr fieldID);
    }

    /// <summary>Tracks live <see cref="AndroidJavaProxy"/> instances behind integer handles passed to
    /// <c>com.unbound.android.UnboundProxyHandler</c> on Android.</summary>
    internal static class AndroidProxyRegistry
    {
        static long s_NextHandle;
        static readonly ConcurrentDictionary<long, AndroidJavaProxy> s_Proxies =
            new ConcurrentDictionary<long, AndroidJavaProxy>();

        internal static long Register(AndroidJavaProxy proxy)
        {
            long handle = Interlocked.Increment(ref s_NextHandle);
            s_Proxies[handle] = proxy;
            return handle;
        }

        internal static IntPtr Invoke(long handle, string methodName, IntPtr javaArgs)
        {
            if (!s_Proxies.TryGetValue(handle, out var proxy))
                return IntPtr.Zero;
            return proxy.Invoke(methodName, javaArgs);
        }

        internal static void Release(long handle)
        {
            s_Proxies.TryRemove(handle, out _);
        }
    }

    /// <summary>Main-thread dispatcher for <c>com.unity3d.player.UnityPlayer.UnitySendMessage</c>.</summary>
    internal static class AndroidUnityMessageBridge
    {
        internal static void Dispatch(string gameObjectName, string methodName, string message)
        {
            if (string.IsNullOrEmpty(gameObjectName) || string.IsNullOrEmpty(methodName))
                return;
            var go = GameObject.Find(gameObjectName);
            if (go == null)
                return;
            go.SendMessage(methodName, message ?? string.Empty, SendMessageOptions.DontRequireReceiver);
        }
    }
}
