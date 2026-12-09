// Managed Android runtime bridge connecting UnityEngine.AndroidJNI, AndroidJavaProxy, and
// com.unity3d.player.UnityPlayer.UnitySendMessage to libunbound.so on Android.
// On desktop platforms (Editor/Player) IsActive is false unless a test backend is installed,
// so desktop Editor parity behavior is preserved.
using System;
using System.Buffers;
using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace UnityEngine
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeJniMethodEntry
    {
        public IntPtr name;
        public IntPtr signature;
        public IntPtr fnPtr;
    }

    /// <summary>Low-level JNI transport implemented by <see cref="NativeAndroidJniBackend"/> on
    /// Android and replaceable by a mock JVM backend in host unit tests.</summary>
    internal unsafe interface IAndroidJniBackend
    {
        IntPtr GetJavaVM();
        int AttachCurrentThread();
        int DetachCurrentThread();
        int GetVersion();
        IntPtr FindClass(string name);
        IntPtr FromReflectedMethod(IntPtr refMethod);
        IntPtr FromReflectedField(IntPtr refField);
        IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, bool isStatic);
        IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, bool isStatic);
        IntPtr GetSuperclass(IntPtr clazz);
        bool IsAssignableFrom(IntPtr clazz1, IntPtr clazz2);
        int Throw(IntPtr obj);
        int ThrowNew(IntPtr clazz, string message);
        IntPtr ExceptionOccurred();
        void ExceptionDescribe();
        void ExceptionClear();
        void FatalError(string message);
        int PushLocalFrame(int capacity);
        IntPtr PopLocalFrame(IntPtr ptr);
        IntPtr NewGlobalRef(IntPtr obj);
        void DeleteGlobalRef(IntPtr obj);
        IntPtr NewWeakGlobalRef(IntPtr obj);
        void DeleteWeakGlobalRef(IntPtr obj);
        IntPtr NewLocalRef(IntPtr obj);
        void DeleteLocalRef(IntPtr obj);
        bool IsSameObject(IntPtr obj1, IntPtr obj2);
        int EnsureLocalCapacity(int capacity);
        IntPtr AllocObject(IntPtr clazz);
        IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args);
        IntPtr GetObjectClass(IntPtr obj);
        bool IsInstanceOf(IntPtr obj, IntPtr clazz);
        IntPtr GetMethodID(IntPtr clazz, string name, string sig);
        IntPtr GetFieldID(IntPtr clazz, string name, string sig);
        IntPtr GetStaticMethodID(IntPtr clazz, string name, string sig);
        IntPtr GetStaticFieldID(IntPtr clazz, string name, string sig);

        IntPtr NewString(char* chars, int length);
        IntPtr NewStringUTF(string bytes);
        int GetStringLength(IntPtr str);
        int GetStringUTFLength(IntPtr str);
        string GetStringChars(IntPtr str);
        string GetStringUTFChars(IntPtr str);

        IntPtr CallObjectMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        bool CallBooleanMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        sbyte CallSByteMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        char CallCharMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        short CallShortMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        int CallIntMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        long CallLongMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        float CallFloatMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        double CallDoubleMethodA(IntPtr obj, IntPtr methodID, jvalue* args);
        void CallVoidMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        IntPtr CallStaticObjectMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        bool CallStaticBooleanMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        sbyte CallStaticSByteMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        char CallStaticCharMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        short CallStaticShortMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        int CallStaticIntMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        long CallStaticLongMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        float CallStaticFloatMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        double CallStaticDoubleMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);
        void CallStaticVoidMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        IntPtr GetObjectField(IntPtr obj, IntPtr fieldID);
        bool GetBooleanField(IntPtr obj, IntPtr fieldID);
        sbyte GetSByteField(IntPtr obj, IntPtr fieldID);
        char GetCharField(IntPtr obj, IntPtr fieldID);
        short GetShortField(IntPtr obj, IntPtr fieldID);
        int GetIntField(IntPtr obj, IntPtr fieldID);
        long GetLongField(IntPtr obj, IntPtr fieldID);
        float GetFloatField(IntPtr obj, IntPtr fieldID);
        double GetDoubleField(IntPtr obj, IntPtr fieldID);

        void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val);
        void SetBooleanField(IntPtr obj, IntPtr fieldID, bool val);
        void SetSByteField(IntPtr obj, IntPtr fieldID, sbyte val);
        void SetCharField(IntPtr obj, IntPtr fieldID, char val);
        void SetShortField(IntPtr obj, IntPtr fieldID, short val);
        void SetIntField(IntPtr obj, IntPtr fieldID, int val);
        void SetLongField(IntPtr obj, IntPtr fieldID, long val);
        void SetFloatField(IntPtr obj, IntPtr fieldID, float val);
        void SetDoubleField(IntPtr obj, IntPtr fieldID, double val);

        IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID);
        bool GetStaticBooleanField(IntPtr clazz, IntPtr fieldID);
        sbyte GetStaticSByteField(IntPtr clazz, IntPtr fieldID);
        char GetStaticCharField(IntPtr clazz, IntPtr fieldID);
        short GetStaticShortField(IntPtr clazz, IntPtr fieldID);
        int GetStaticIntField(IntPtr clazz, IntPtr fieldID);
        long GetStaticLongField(IntPtr clazz, IntPtr fieldID);
        float GetStaticFloatField(IntPtr clazz, IntPtr fieldID);
        double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID);

        void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val);
        void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, bool val);
        void SetStaticSByteField(IntPtr clazz, IntPtr fieldID, sbyte val);
        void SetStaticCharField(IntPtr clazz, IntPtr fieldID, char val);
        void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val);
        void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val);
        void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val);
        void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val);
        void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val);

        int GetArrayLength(IntPtr array);
        IntPtr NewBooleanArray(int size);
        IntPtr NewSByteArray(int size);
        IntPtr NewCharArray(int size);
        IntPtr NewShortArray(int size);
        IntPtr NewIntArray(int size);
        IntPtr NewLongArray(int size);
        IntPtr NewFloatArray(int size);
        IntPtr NewDoubleArray(int size);
        IntPtr NewObjectArray(int size, IntPtr clazz, IntPtr init);

        IntPtr GetObjectArrayElement(IntPtr array, int index);
        void SetObjectArrayElement(IntPtr array, int index, IntPtr obj);

        void GetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf);
        void SetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf);
        void GetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf);
        void SetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf);
        void GetCharArrayRegion(IntPtr array, int start, int len, ushort* buf);
        void SetCharArrayRegion(IntPtr array, int start, int len, ushort* buf);
        void GetShortArrayRegion(IntPtr array, int start, int len, short* buf);
        void SetShortArrayRegion(IntPtr array, int start, int len, short* buf);
        void GetIntArrayRegion(IntPtr array, int start, int len, int* buf);
        void SetIntArrayRegion(IntPtr array, int start, int len, int* buf);
        void GetLongArrayRegion(IntPtr array, int start, int len, long* buf);
        void SetLongArrayRegion(IntPtr array, int start, int len, long* buf);
        void GetFloatArrayRegion(IntPtr array, int start, int len, float* buf);
        void SetFloatArrayRegion(IntPtr array, int start, int len, float* buf);
        void GetDoubleArrayRegion(IntPtr array, int start, int len, double* buf);
        void SetDoubleArrayRegion(IntPtr array, int start, int len, double* buf);

        IntPtr NewDirectByteBuffer(byte* buffer, long capacity);
        sbyte* GetDirectBufferAddress(IntPtr buffer);
        long GetDirectBufferCapacity(IntPtr buffer);
        int RegisterNatives(IntPtr clazz, JNINativeMethod[] methods);
        int UnregisterNatives(IntPtr clazz);

        IntPtr NewProxyInstance(long delegateHandle, IntPtr interfaceClass);
    }

    internal static unsafe class AndroidBridge
    {
        const string NativeLib = "unbound";

        static readonly bool s_IsAndroid = OperatingSystem.IsAndroid();
        static volatile bool s_NativeActive;
        static IAndroidJniBackend s_TestBackend;
        static int s_Initialized;
        static readonly ConcurrentQueue<IntPtr> s_QueuedGlobalRefDeletes = new();
        static readonly ConcurrentQueue<Action> s_MainThreadActions = new();

        internal static bool IsActive => s_TestBackend != null || s_NativeActive || s_IsAndroid;

        internal static IAndroidJniBackend Backend =>
            s_TestBackend ?? ((s_NativeActive || s_IsAndroid) ? NativeAndroidJniBackend.Instance : null);

        /// <summary>Installs a mock JNI backend for host unit tests and restores the previous
        /// backend when disposed.</summary>
        internal static IDisposable UseTestBackend(IAndroidJniBackend backend)
        {
            var previous = s_TestBackend;
            s_TestBackend = backend;
            return new TestBackendScope(previous);
        }

        sealed class TestBackendScope : IDisposable
        {
            readonly IAndroidJniBackend m_Previous;
            bool m_Disposed;

            public TestBackendScope(IAndroidJniBackend previous) => m_Previous = previous;

            public void Dispose()
            {
                if (m_Disposed) return;
                m_Disposed = true;
                s_TestBackend = m_Previous;
            }
        }

        /// <summary>Registers managed JNI proxy and UnitySendMessage callbacks with libunbound.so
        /// on Android.</summary>
        internal static void EnsureInitialized()
        {
            if (s_TestBackend != null) return;
            if (!s_IsAndroid && !ProjectInfo.IsAndroidPlayer) return;
            if (Interlocked.Exchange(ref s_Initialized, 1) != 0) return;

            if (unbound_jni_get_java_vm() == IntPtr.Zero)
            {
                Interlocked.Exchange(ref s_Initialized, 0);
                return;
            }
            s_NativeActive = true;

            delegate* unmanaged[Cdecl]<long, byte*, IntPtr, IntPtr> invokePtr = &OnProxyInvokeNative;
            delegate* unmanaged[Cdecl]<long, void> releasePtr = &OnProxyReleaseNative;
            unbound_jni_register_proxy_callbacks((IntPtr)invokePtr, (IntPtr)releasePtr);

            delegate* unmanaged[Cdecl]<byte*, byte*, byte*, void> msgPtr = &OnUnitySendMessageNative;
            unbound_register_unity_send_message_callback((IntPtr)msgPtr);
        }

        internal static void EnqueueMainThread(Action action)
        {
            if (action != null) s_MainThreadActions.Enqueue(action);
        }

        internal static void DrainMainThreadActions()
        {
            while (s_MainThreadActions.TryDequeue(out var action))
            {
                try { action(); }
                catch (Exception ex) { Debug.LogException(ex); }
            }
            CleanQueueGlobalRefs();
        }

        internal static void QueueDeleteGlobalRef(IntPtr obj)
        {
            if (obj == IntPtr.Zero) return;
            if (s_TestBackend != null)
            {
                s_TestBackend.DeleteGlobalRef(obj);
                return;
            }
            if (IsActive) s_QueuedGlobalRefDeletes.Enqueue(obj);
        }

        internal static uint GetQueueGlobalRefsCount() => (uint)s_QueuedGlobalRefDeletes.Count;

        internal static void CleanQueueGlobalRefs()
        {
            var backend = Backend;
            while (s_QueuedGlobalRefDeletes.TryDequeue(out var obj))
            {
                if (backend != null && obj != IntPtr.Zero)
                    backend.DeleteGlobalRef(obj);
            }
        }

        internal static IntPtr GetCurrentActivity() =>
            s_NativeActive || s_IsAndroid ? unbound_jni_get_current_activity() : IntPtr.Zero;

        internal static void IssuePluginEvent(IntPtr callback, int eventId)
        {
            if (callback != IntPtr.Zero && (s_NativeActive || s_IsAndroid))
                unbound_android_issue_plugin_event(callback, eventId);
        }

        internal static void IssuePluginEventAndData(IntPtr callback, int eventId, IntPtr data)
        {
            if (callback != IntPtr.Zero && (s_NativeActive || s_IsAndroid))
                unbound_android_issue_plugin_event_and_data(callback, eventId, data);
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
            var backend = Backend;
            if (backend == null || interfaceClass == IntPtr.Zero) return IntPtr.Zero;
            EnsureInitialized();
            return backend.NewProxyInstance(delegateHandle, interfaceClass);
        }

        internal static string GetStringUTFChars(IntPtr str)
        {
            var backend = Backend;
            if (backend == null) return string.Empty;
            return backend.GetStringUTFChars(str) ?? string.Empty;
        }

        internal static IntPtr CallUtf8(string value, delegate*<byte*, IntPtr> fn)
        {
            if (value == null) return IntPtr.Zero;
            int max = Encoding.UTF8.GetMaxByteCount(value.Length) + 1;
            byte[] rented = null;
            Span<byte> buf = max <= 512 ? stackalloc byte[512] : (rented = ArrayPool<byte>.Shared.Rent(max));
            try
            {
                int written = Encoding.UTF8.GetBytes(value, buf);
                buf[written] = 0;
                fixed (byte* p = buf) return fn(p);
            }
            finally
            {
                if (rented != null) ArrayPool<byte>.Shared.Return(rented);
            }
        }

        internal static IntPtr CallUtf8Two(IntPtr handle, string a, string b, delegate*<IntPtr, byte*, byte*, IntPtr> fn)
        {
            if (a == null || b == null) return IntPtr.Zero;
            int maxA = Encoding.UTF8.GetMaxByteCount(a.Length) + 1;
            int maxB = Encoding.UTF8.GetMaxByteCount(b.Length) + 1;
            byte[] rentedA = null;
            byte[] rentedB = null;
            Span<byte> bufA = maxA <= 256 ? stackalloc byte[256] : (rentedA = ArrayPool<byte>.Shared.Rent(maxA));
            Span<byte> bufB = maxB <= 256 ? stackalloc byte[256] : (rentedB = ArrayPool<byte>.Shared.Rent(maxB));
            try
            {
                int wA = Encoding.UTF8.GetBytes(a, bufA);
                bufA[wA] = 0;
                int wB = Encoding.UTF8.GetBytes(b, bufB);
                bufB[wB] = 0;
                fixed (byte* pA = bufA)
                fixed (byte* pB = bufB)
                    return fn(handle, pA, pB);
            }
            finally
            {
                if (rentedA != null) ArrayPool<byte>.Shared.Return(rentedA);
                if (rentedB != null) ArrayPool<byte>.Shared.Return(rentedB);
            }
        }

        internal static int CallThrowNewUtf8(IntPtr clazz, string message)
        {
            string text = message ?? string.Empty;
            int max = Encoding.UTF8.GetMaxByteCount(text.Length) + 1;
            byte[] rented = null;
            Span<byte> buf = max <= 512 ? stackalloc byte[512] : (rented = ArrayPool<byte>.Shared.Rent(max));
            try
            {
                int w = Encoding.UTF8.GetBytes(text, buf);
                buf[w] = 0;
                fixed (byte* p = buf) return unbound_jni_throw_new(clazz, p);
            }
            finally
            {
                if (rented != null) ArrayPool<byte>.Shared.Return(rented);
            }
        }

        internal static void CallFatalErrorUtf8(string message)
        {
            string text = message ?? string.Empty;
            int max = Encoding.UTF8.GetMaxByteCount(text.Length) + 1;
            byte[] rented = null;
            Span<byte> buf = max <= 512 ? stackalloc byte[512] : (rented = ArrayPool<byte>.Shared.Rent(max));
            try
            {
                int w = Encoding.UTF8.GetBytes(text, buf);
                buf[w] = 0;
                fixed (byte* p = buf) unbound_jni_fatal_error(p);
            }
            finally
            {
                if (rented != null) ArrayPool<byte>.Shared.Return(rented);
            }
        }

        // Native P/Invoke declarations exported by libunbound.so on Android.
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_register_proxy_callbacks(IntPtr invokeCb, IntPtr releaseCb);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_register_unity_send_message_callback(IntPtr callback);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_proxy_instance(long delegateHandle, IntPtr interfaceClass);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_java_vm();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_current_activity();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_android_issue_plugin_event(IntPtr callback, int eventId);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_android_issue_plugin_event_and_data(IntPtr callback, int eventId, IntPtr data);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_attach_current_thread();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_detach_current_thread();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_version();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_find_class(byte* name);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_from_reflected_method(IntPtr refMethod);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_from_reflected_field(IntPtr refField);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_to_reflected_method(IntPtr clazz, IntPtr methodID, byte isStatic);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_to_reflected_field(IntPtr clazz, IntPtr fieldID, byte isStatic);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_superclass(IntPtr clazz);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_is_assignable_from(IntPtr clazz1, IntPtr clazz2);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_throw(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_throw_new(IntPtr clazz, byte* message);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_exception_occurred();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_exception_describe();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_exception_clear();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_fatal_error(byte* message);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_push_local_frame(int capacity);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_pop_local_frame(IntPtr ptr);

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
        internal static extern int unbound_jni_ensure_local_capacity(int capacity);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_alloc_object(IntPtr clazz);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_object_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_class(IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_is_instance_of(IntPtr obj, IntPtr clazz);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_method_id(IntPtr clazz, byte* name, byte* sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_method_id(IntPtr clazz, byte* name, byte* sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_field_id(IntPtr clazz, byte* name, byte* sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_field_id(IntPtr clazz, byte* name, byte* sig);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_string(ushort* chars, int length);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_string_length(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort* unbound_jni_get_string_chars(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_release_string_chars(IntPtr str, ushort* chars);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_string_utf(byte* bytes);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_string_utf_length(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_string_utf_chars(IntPtr str);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_release_string_utf_chars(IntPtr str, IntPtr chars);

        // Method calls (instance & static)
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_call_object_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_call_static_object_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_call_void_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_call_static_void_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_call_boolean_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_call_static_boolean_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte unbound_jni_call_byte_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte unbound_jni_call_static_byte_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort unbound_jni_call_char_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort unbound_jni_call_static_char_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern short unbound_jni_call_short_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern short unbound_jni_call_static_short_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_call_int_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_call_static_int_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern long unbound_jni_call_long_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern long unbound_jni_call_static_long_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern float unbound_jni_call_float_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern float unbound_jni_call_static_float_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern double unbound_jni_call_double_method_a(IntPtr obj, IntPtr methodID, jvalue* args);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern double unbound_jni_call_static_double_method_a(IntPtr clazz, IntPtr methodID, jvalue* args);

        // Field getters & setters (instance & static)
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_object_field(IntPtr obj, IntPtr fieldID, IntPtr val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_static_object_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_object_field(IntPtr clazz, IntPtr fieldID, IntPtr val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_get_boolean_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_boolean_field(IntPtr obj, IntPtr fieldID, byte val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte unbound_jni_get_static_boolean_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_boolean_field(IntPtr clazz, IntPtr fieldID, byte val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte unbound_jni_get_byte_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_byte_field(IntPtr obj, IntPtr fieldID, sbyte val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte unbound_jni_get_static_byte_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_byte_field(IntPtr clazz, IntPtr fieldID, sbyte val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort unbound_jni_get_char_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_char_field(IntPtr obj, IntPtr fieldID, ushort val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort unbound_jni_get_static_char_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_char_field(IntPtr clazz, IntPtr fieldID, ushort val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern short unbound_jni_get_short_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_short_field(IntPtr obj, IntPtr fieldID, short val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern short unbound_jni_get_static_short_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_short_field(IntPtr clazz, IntPtr fieldID, short val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_int_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_int_field(IntPtr obj, IntPtr fieldID, int val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_static_int_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_int_field(IntPtr clazz, IntPtr fieldID, int val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern long unbound_jni_get_long_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_long_field(IntPtr obj, IntPtr fieldID, long val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern long unbound_jni_get_static_long_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_long_field(IntPtr clazz, IntPtr fieldID, long val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern float unbound_jni_get_float_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_float_field(IntPtr obj, IntPtr fieldID, float val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern float unbound_jni_get_static_float_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_float_field(IntPtr clazz, IntPtr fieldID, float val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern double unbound_jni_get_double_field(IntPtr obj, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_double_field(IntPtr obj, IntPtr fieldID, double val);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern double unbound_jni_get_static_double_field(IntPtr clazz, IntPtr fieldID);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_static_double_field(IntPtr clazz, IntPtr fieldID, double val);

        // Arrays
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_get_array_length(IntPtr array);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_object_array(int size, IntPtr clazz, IntPtr init);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_get_object_array_element(IntPtr array, int index);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_object_array_element(IntPtr array, int index, IntPtr obj);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_boolean_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_boolean_array_region(IntPtr array, int start, int len, byte* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_boolean_array_region(IntPtr array, int start, int len, byte* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_byte_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_byte_array_region(IntPtr array, int start, int len, sbyte* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_byte_array_region(IntPtr array, int start, int len, sbyte* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_char_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_char_array_region(IntPtr array, int start, int len, ushort* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_char_array_region(IntPtr array, int start, int len, ushort* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_short_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_short_array_region(IntPtr array, int start, int len, short* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_short_array_region(IntPtr array, int start, int len, short* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_int_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_int_array_region(IntPtr array, int start, int len, int* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_int_array_region(IntPtr array, int start, int len, int* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_long_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_long_array_region(IntPtr array, int start, int len, long* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_long_array_region(IntPtr array, int start, int len, long* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_float_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_float_array_region(IntPtr array, int start, int len, float* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_float_array_region(IntPtr array, int start, int len, float* buf);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_double_array(int size);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_get_double_array_region(IntPtr array, int start, int len, double* buf);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void unbound_jni_set_double_array_region(IntPtr array, int start, int len, double* buf);

        // Direct ByteBuffer & RegisterNatives
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr unbound_jni_new_direct_byte_buffer(byte* buffer, long capacity);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte* unbound_jni_get_direct_buffer_address(IntPtr buffer);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern long unbound_jni_get_direct_buffer_capacity(IntPtr buffer);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_register_natives(IntPtr clazz, NativeJniMethodEntry* methods, int count);
        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int unbound_jni_unregister_natives(IntPtr clazz);
    }

    internal sealed unsafe class NativeAndroidJniBackend : IAndroidJniBackend
    {
        internal static readonly NativeAndroidJniBackend Instance = new NativeAndroidJniBackend();

        NativeAndroidJniBackend() { }

        public IntPtr GetJavaVM() => AndroidBridge.unbound_jni_get_java_vm();
        public int AttachCurrentThread() => AndroidBridge.unbound_jni_attach_current_thread();
        public int DetachCurrentThread() => AndroidBridge.unbound_jni_detach_current_thread();
        public int GetVersion() => AndroidBridge.unbound_jni_get_version();
        public IntPtr FindClass(string name) => AndroidBridge.CallUtf8(name, &AndroidBridge.unbound_jni_find_class);
        public IntPtr FromReflectedMethod(IntPtr refMethod) => AndroidBridge.unbound_jni_from_reflected_method(refMethod);
        public IntPtr FromReflectedField(IntPtr refField) => AndroidBridge.unbound_jni_from_reflected_field(refField);
        public IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, bool isStatic) => AndroidBridge.unbound_jni_to_reflected_method(clazz, methodID, isStatic ? (byte)1 : (byte)0);
        public IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, bool isStatic) => AndroidBridge.unbound_jni_to_reflected_field(clazz, fieldID, isStatic ? (byte)1 : (byte)0);
        public IntPtr GetSuperclass(IntPtr clazz) => AndroidBridge.unbound_jni_get_superclass(clazz);
        public bool IsAssignableFrom(IntPtr clazz1, IntPtr clazz2) => AndroidBridge.unbound_jni_is_assignable_from(clazz1, clazz2) != 0;
        public int Throw(IntPtr obj) => AndroidBridge.unbound_jni_throw(obj);
        public int ThrowNew(IntPtr clazz, string message) => AndroidBridge.CallThrowNewUtf8(clazz, message);
        public IntPtr ExceptionOccurred() => AndroidBridge.unbound_jni_exception_occurred();
        public void ExceptionDescribe() => AndroidBridge.unbound_jni_exception_describe();
        public void ExceptionClear() => AndroidBridge.unbound_jni_exception_clear();
        public void FatalError(string message) => AndroidBridge.CallFatalErrorUtf8(message);
        public int PushLocalFrame(int capacity) => AndroidBridge.unbound_jni_push_local_frame(capacity);
        public IntPtr PopLocalFrame(IntPtr ptr) => AndroidBridge.unbound_jni_pop_local_frame(ptr);
        public IntPtr NewGlobalRef(IntPtr obj) => AndroidBridge.unbound_jni_new_global_ref(obj);
        public void DeleteGlobalRef(IntPtr obj) => AndroidBridge.unbound_jni_delete_global_ref(obj);
        public IntPtr NewWeakGlobalRef(IntPtr obj) => AndroidBridge.unbound_jni_new_weak_global_ref(obj);
        public void DeleteWeakGlobalRef(IntPtr obj) => AndroidBridge.unbound_jni_delete_weak_global_ref(obj);
        public IntPtr NewLocalRef(IntPtr obj) => AndroidBridge.unbound_jni_new_local_ref(obj);
        public void DeleteLocalRef(IntPtr obj) => AndroidBridge.unbound_jni_delete_local_ref(obj);
        public bool IsSameObject(IntPtr obj1, IntPtr obj2) => AndroidBridge.unbound_jni_is_same_object(obj1, obj2) != 0;
        public int EnsureLocalCapacity(int capacity) => AndroidBridge.unbound_jni_ensure_local_capacity(capacity);
        public IntPtr AllocObject(IntPtr clazz) => AndroidBridge.unbound_jni_alloc_object(clazz);
        public IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_new_object_a(clazz, methodID, args);
        public IntPtr GetObjectClass(IntPtr obj) => AndroidBridge.unbound_jni_get_object_class(obj);
        public bool IsInstanceOf(IntPtr obj, IntPtr clazz) => AndroidBridge.unbound_jni_is_instance_of(obj, clazz) != 0;
        public IntPtr GetMethodID(IntPtr clazz, string name, string sig) => AndroidBridge.CallUtf8Two(clazz, name, sig, &AndroidBridge.unbound_jni_get_method_id);
        public IntPtr GetFieldID(IntPtr clazz, string name, string sig) => AndroidBridge.CallUtf8Two(clazz, name, sig, &AndroidBridge.unbound_jni_get_field_id);
        public IntPtr GetStaticMethodID(IntPtr clazz, string name, string sig) => AndroidBridge.CallUtf8Two(clazz, name, sig, &AndroidBridge.unbound_jni_get_static_method_id);
        public IntPtr GetStaticFieldID(IntPtr clazz, string name, string sig) => AndroidBridge.CallUtf8Two(clazz, name, sig, &AndroidBridge.unbound_jni_get_static_field_id);

        public IntPtr NewString(char* chars, int length) => AndroidBridge.unbound_jni_new_string((ushort*)chars, length);
        public IntPtr NewStringUTF(string bytes) => AndroidBridge.CallUtf8(bytes, &AndroidBridge.unbound_jni_new_string_utf);
        public int GetStringLength(IntPtr str) => AndroidBridge.unbound_jni_get_string_length(str);
        public int GetStringUTFLength(IntPtr str) => AndroidBridge.unbound_jni_get_string_utf_length(str);

        public string GetStringChars(IntPtr str)
        {
            if (str == IntPtr.Zero) return null;
            int len = AndroidBridge.unbound_jni_get_string_length(str);
            if (len <= 0) return string.Empty;
            ushort* chars = AndroidBridge.unbound_jni_get_string_chars(str);
            if (chars == null) return string.Empty;
            try { return new string((char*)chars, 0, len); }
            finally { AndroidBridge.unbound_jni_release_string_chars(str, chars); }
        }

        public string GetStringUTFChars(IntPtr str)
        {
            if (str == IntPtr.Zero) return string.Empty;
            IntPtr ptr = AndroidBridge.unbound_jni_get_string_utf_chars(str);
            if (ptr == IntPtr.Zero) return string.Empty;
            try { return Marshal.PtrToStringUTF8(ptr) ?? string.Empty; }
            finally { AndroidBridge.unbound_jni_release_string_utf_chars(str, ptr); }
        }

        public IntPtr CallObjectMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_object_method_a(obj, methodID, args);
        public bool CallBooleanMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_boolean_method_a(obj, methodID, args) != 0;
        public sbyte CallSByteMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_byte_method_a(obj, methodID, args);
        public char CallCharMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => (char)AndroidBridge.unbound_jni_call_char_method_a(obj, methodID, args);
        public short CallShortMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_short_method_a(obj, methodID, args);
        public int CallIntMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_int_method_a(obj, methodID, args);
        public long CallLongMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_long_method_a(obj, methodID, args);
        public float CallFloatMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_float_method_a(obj, methodID, args);
        public double CallDoubleMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_double_method_a(obj, methodID, args);
        public void CallVoidMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_void_method_a(obj, methodID, args);

        public IntPtr CallStaticObjectMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_object_method_a(clazz, methodID, args);
        public bool CallStaticBooleanMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_boolean_method_a(clazz, methodID, args) != 0;
        public sbyte CallStaticSByteMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_byte_method_a(clazz, methodID, args);
        public char CallStaticCharMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => (char)AndroidBridge.unbound_jni_call_static_char_method_a(clazz, methodID, args);
        public short CallStaticShortMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_short_method_a(clazz, methodID, args);
        public int CallStaticIntMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_int_method_a(clazz, methodID, args);
        public long CallStaticLongMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_long_method_a(clazz, methodID, args);
        public float CallStaticFloatMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_float_method_a(clazz, methodID, args);
        public double CallStaticDoubleMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_double_method_a(clazz, methodID, args);
        public void CallStaticVoidMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.unbound_jni_call_static_void_method_a(clazz, methodID, args);

        public IntPtr GetObjectField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_object_field(obj, fieldID);
        public bool GetBooleanField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_boolean_field(obj, fieldID) != 0;
        public sbyte GetSByteField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_byte_field(obj, fieldID);
        public char GetCharField(IntPtr obj, IntPtr fieldID) => (char)AndroidBridge.unbound_jni_get_char_field(obj, fieldID);
        public short GetShortField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_short_field(obj, fieldID);
        public int GetIntField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_int_field(obj, fieldID);
        public long GetLongField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_long_field(obj, fieldID);
        public float GetFloatField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_float_field(obj, fieldID);
        public double GetDoubleField(IntPtr obj, IntPtr fieldID) => AndroidBridge.unbound_jni_get_double_field(obj, fieldID);

        public void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val) => AndroidBridge.unbound_jni_set_object_field(obj, fieldID, val);
        public void SetBooleanField(IntPtr obj, IntPtr fieldID, bool val) => AndroidBridge.unbound_jni_set_boolean_field(obj, fieldID, val ? (byte)1 : (byte)0);
        public void SetSByteField(IntPtr obj, IntPtr fieldID, sbyte val) => AndroidBridge.unbound_jni_set_byte_field(obj, fieldID, val);
        public void SetCharField(IntPtr obj, IntPtr fieldID, char val) => AndroidBridge.unbound_jni_set_char_field(obj, fieldID, val);
        public void SetShortField(IntPtr obj, IntPtr fieldID, short val) => AndroidBridge.unbound_jni_set_short_field(obj, fieldID, val);
        public void SetIntField(IntPtr obj, IntPtr fieldID, int val) => AndroidBridge.unbound_jni_set_int_field(obj, fieldID, val);
        public void SetLongField(IntPtr obj, IntPtr fieldID, long val) => AndroidBridge.unbound_jni_set_long_field(obj, fieldID, val);
        public void SetFloatField(IntPtr obj, IntPtr fieldID, float val) => AndroidBridge.unbound_jni_set_float_field(obj, fieldID, val);
        public void SetDoubleField(IntPtr obj, IntPtr fieldID, double val) => AndroidBridge.unbound_jni_set_double_field(obj, fieldID, val);

        public IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_object_field(clazz, fieldID);
        public bool GetStaticBooleanField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_boolean_field(clazz, fieldID) != 0;
        public sbyte GetStaticSByteField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_byte_field(clazz, fieldID);
        public char GetStaticCharField(IntPtr clazz, IntPtr fieldID) => (char)AndroidBridge.unbound_jni_get_static_char_field(clazz, fieldID);
        public short GetStaticShortField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_short_field(clazz, fieldID);
        public int GetStaticIntField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_int_field(clazz, fieldID);
        public long GetStaticLongField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_long_field(clazz, fieldID);
        public float GetStaticFloatField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_float_field(clazz, fieldID);
        public double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.unbound_jni_get_static_double_field(clazz, fieldID);

        public void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val) => AndroidBridge.unbound_jni_set_static_object_field(clazz, fieldID, val);
        public void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, bool val) => AndroidBridge.unbound_jni_set_static_boolean_field(clazz, fieldID, val ? (byte)1 : (byte)0);
        public void SetStaticSByteField(IntPtr clazz, IntPtr fieldID, sbyte val) => AndroidBridge.unbound_jni_set_static_byte_field(clazz, fieldID, val);
        public void SetStaticCharField(IntPtr clazz, IntPtr fieldID, char val) => AndroidBridge.unbound_jni_set_static_char_field(clazz, fieldID, val);
        public void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val) => AndroidBridge.unbound_jni_set_static_short_field(clazz, fieldID, val);
        public void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val) => AndroidBridge.unbound_jni_set_static_int_field(clazz, fieldID, val);
        public void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val) => AndroidBridge.unbound_jni_set_static_long_field(clazz, fieldID, val);
        public void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val) => AndroidBridge.unbound_jni_set_static_float_field(clazz, fieldID, val);
        public void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val) => AndroidBridge.unbound_jni_set_static_double_field(clazz, fieldID, val);

        public int GetArrayLength(IntPtr array) => AndroidBridge.unbound_jni_get_array_length(array);
        public IntPtr NewBooleanArray(int size) => AndroidBridge.unbound_jni_new_boolean_array(size);
        public IntPtr NewSByteArray(int size) => AndroidBridge.unbound_jni_new_byte_array(size);
        public IntPtr NewCharArray(int size) => AndroidBridge.unbound_jni_new_char_array(size);
        public IntPtr NewShortArray(int size) => AndroidBridge.unbound_jni_new_short_array(size);
        public IntPtr NewIntArray(int size) => AndroidBridge.unbound_jni_new_int_array(size);
        public IntPtr NewLongArray(int size) => AndroidBridge.unbound_jni_new_long_array(size);
        public IntPtr NewFloatArray(int size) => AndroidBridge.unbound_jni_new_float_array(size);
        public IntPtr NewDoubleArray(int size) => AndroidBridge.unbound_jni_new_double_array(size);
        public IntPtr NewObjectArray(int size, IntPtr clazz, IntPtr init) => AndroidBridge.unbound_jni_new_object_array(size, clazz, init);

        public IntPtr GetObjectArrayElement(IntPtr array, int index) => AndroidBridge.unbound_jni_get_object_array_element(array, index);
        public void SetObjectArrayElement(IntPtr array, int index, IntPtr obj) => AndroidBridge.unbound_jni_set_object_array_element(array, index, obj);

        public void GetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf) => AndroidBridge.unbound_jni_get_boolean_array_region(array, start, len, buf);
        public void SetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf) => AndroidBridge.unbound_jni_set_boolean_array_region(array, start, len, buf);
        public void GetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf) => AndroidBridge.unbound_jni_get_byte_array_region(array, start, len, buf);
        public void SetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf) => AndroidBridge.unbound_jni_set_byte_array_region(array, start, len, buf);
        public void GetCharArrayRegion(IntPtr array, int start, int len, ushort* buf) => AndroidBridge.unbound_jni_get_char_array_region(array, start, len, buf);
        public void SetCharArrayRegion(IntPtr array, int start, int len, ushort* buf) => AndroidBridge.unbound_jni_set_char_array_region(array, start, len, buf);
        public void GetShortArrayRegion(IntPtr array, int start, int len, short* buf) => AndroidBridge.unbound_jni_get_short_array_region(array, start, len, buf);
        public void SetShortArrayRegion(IntPtr array, int start, int len, short* buf) => AndroidBridge.unbound_jni_set_short_array_region(array, start, len, buf);
        public void GetIntArrayRegion(IntPtr array, int start, int len, int* buf) => AndroidBridge.unbound_jni_get_int_array_region(array, start, len, buf);
        public void SetIntArrayRegion(IntPtr array, int start, int len, int* buf) => AndroidBridge.unbound_jni_set_int_array_region(array, start, len, buf);
        public void GetLongArrayRegion(IntPtr array, int start, int len, long* buf) => AndroidBridge.unbound_jni_get_long_array_region(array, start, len, buf);
        public void SetLongArrayRegion(IntPtr array, int start, int len, long* buf) => AndroidBridge.unbound_jni_set_long_array_region(array, start, len, buf);
        public void GetFloatArrayRegion(IntPtr array, int start, int len, float* buf) => AndroidBridge.unbound_jni_get_float_array_region(array, start, len, buf);
        public void SetFloatArrayRegion(IntPtr array, int start, int len, float* buf) => AndroidBridge.unbound_jni_set_float_array_region(array, start, len, buf);
        public void GetDoubleArrayRegion(IntPtr array, int start, int len, double* buf) => AndroidBridge.unbound_jni_get_double_array_region(array, start, len, buf);
        public void SetDoubleArrayRegion(IntPtr array, int start, int len, double* buf) => AndroidBridge.unbound_jni_set_double_array_region(array, start, len, buf);

        public IntPtr NewDirectByteBuffer(byte* buffer, long capacity) => AndroidBridge.unbound_jni_new_direct_byte_buffer(buffer, capacity);
        public sbyte* GetDirectBufferAddress(IntPtr buffer) => AndroidBridge.unbound_jni_get_direct_buffer_address(buffer);
        public long GetDirectBufferCapacity(IntPtr buffer) => AndroidBridge.unbound_jni_get_direct_buffer_capacity(buffer);

        public int RegisterNatives(IntPtr clazz, JNINativeMethod[] methods)
        {
            if (clazz == IntPtr.Zero || methods == null || methods.Length == 0) return -1;
            var native = new NativeJniMethodEntry[methods.Length];
            try
            {
                for (int i = 0; i < methods.Length; i++)
                {
                    native[i].name = Marshal.StringToCoTaskMemUTF8(methods[i].name ?? string.Empty);
                    native[i].signature = Marshal.StringToCoTaskMemUTF8(methods[i].signature ?? string.Empty);
                    native[i].fnPtr = methods[i].fnPtr;
                }
                fixed (NativeJniMethodEntry* ptr = native)
                    return AndroidBridge.unbound_jni_register_natives(clazz, ptr, native.Length);
            }
            finally
            {
                for (int i = 0; i < native.Length; i++)
                {
                    if (native[i].name != IntPtr.Zero) Marshal.FreeCoTaskMem(native[i].name);
                    if (native[i].signature != IntPtr.Zero) Marshal.FreeCoTaskMem(native[i].signature);
                }
            }
        }

        public int UnregisterNatives(IntPtr clazz) => AndroidBridge.unbound_jni_unregister_natives(clazz);

        public IntPtr NewProxyInstance(long delegateHandle, IntPtr interfaceClass) =>
            AndroidBridge.unbound_jni_new_proxy_instance(delegateHandle, interfaceClass);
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
