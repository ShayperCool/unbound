using System;
using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// Native P/Invoke bridge to <c>libunbound.so</c>'s <c>unbound_jni_*</c> exports on Android.
    /// Remains disabled (<see cref="Enabled"/> == <see langword="false"/>) on desktop Editor runs so
    /// <see cref="AndroidJNI"/> preserves its Editor-faithful no-JVM behaviour there.
    /// </summary>
    internal static unsafe class AndroidJniNative
    {
        const string Lib = "unbound";

        internal static bool Enabled;

        static readonly ConcurrentQueue<IntPtr> s_QueuedGlobalRefDeletes = new();
        static readonly ConcurrentQueue<Action> s_MainThreadActions = new();

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        delegate IntPtr ProxyInvokeDelegate(long proxyHandle, byte* methodName, IntPtr args);

        static ProxyInvokeDelegate s_ProxyInvokeDelegate;

        internal static void EnableBridge()
        {
            if (GetJavaVM() == IntPtr.Zero) return;
            Enabled = true;
            s_ProxyInvokeDelegate = DispatchProxyInvoke;
            SetProxyInvokeCallback(Marshal.GetFunctionPointerForDelegate(s_ProxyInvokeDelegate));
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
                catch (Exception e) { Debug.LogException(e); }
            }
            CleanQueueGlobalRefs();
        }

        internal static void QueueDeleteGlobalRef(IntPtr obj)
        {
            if (obj != IntPtr.Zero) s_QueuedGlobalRefDeletes.Enqueue(obj);
        }

        internal static uint GetQueueGlobalRefsCount() => (uint)s_QueuedGlobalRefDeletes.Count;

        internal static void CleanQueueGlobalRefs()
        {
            while (s_QueuedGlobalRefDeletes.TryDequeue(out var obj))
            {
                if (Enabled && obj != IntPtr.Zero) DeleteGlobalRef(obj);
            }
        }

        static IntPtr DispatchProxyInvoke(long proxyHandle, byte* methodNamePtr, IntPtr javaArgs)
        {
            try
            {
                if (proxyHandle == 0) return IntPtr.Zero;
                var handle = GCHandle.FromIntPtr((IntPtr)proxyHandle);
                if (handle.Target is not AndroidJavaProxy proxy) return IntPtr.Zero;
                string methodName = methodNamePtr == null ? "" : Marshal.PtrToStringUTF8((IntPtr)methodNamePtr) ?? "";
                return proxy.Invoke(methodName, javaArgs);
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                return IntPtr.Zero;
            }
        }

        // ---- UTF-8 / UTF-16 helpers ----

        internal delegate IntPtr Utf8Call1(byte* p);
        internal delegate IntPtr Utf8Call2(byte* a, byte* b);

        internal static IntPtr ToUtf8Call(string value, Utf8Call1 fn)
        {
            if (value == null) return IntPtr.Zero;
            int max = Encoding.UTF8.GetMaxByteCount(value.Length) + 1;
            byte[] rented = null;
            Span<byte> buf = max <= 512 ? stackalloc byte[512] : (rented = System.Buffers.ArrayPool<byte>.Shared.Rent(max));
            try
            {
                int written = Encoding.UTF8.GetBytes(value, buf);
                buf[written] = 0;
                fixed (byte* p = buf) return fn(p);
            }
            finally
            {
                if (rented != null) System.Buffers.ArrayPool<byte>.Shared.Return(rented);
            }
        }

        internal static IntPtr ToUtf8Call2(string a, string b, Utf8Call2 fn)
        {
            if (a == null || b == null) return IntPtr.Zero;
            byte[] ba = Encoding.UTF8.GetBytes(a + "\0");
            byte[] bb = Encoding.UTF8.GetBytes(b + "\0");
            fixed (byte* pa = ba)
            fixed (byte* pb = bb)
                return fn(pa, pb);
        }

        internal static string ReadJStringUtf(IntPtr jstr)
        {
            if (!Enabled || jstr == IntPtr.Zero) return "";
            byte* chars = GetStringUTFChars(jstr);
            if (chars == null) return "";
            try
            {
                return Marshal.PtrToStringUTF8((IntPtr)chars) ?? "";
            }
            finally
            {
                ReleaseStringUTFChars(jstr, chars);
            }
        }

        internal static string ReadJStringChars(IntPtr jstr)
        {
            if (!Enabled || jstr == IntPtr.Zero) return null;
            int len = GetStringLength(jstr);
            ushort* chars = GetStringChars(jstr);
            if (chars == null) return null;
            try
            {
                return new string((char*)chars, 0, len);
            }
            finally
            {
                ReleaseStringChars(jstr, chars);
            }
        }

        internal static string ReadJStringAndDeleteLocalRef(IntPtr jstr)
        {
            if (jstr == IntPtr.Zero) return null;
            try { return ReadJStringUtf(jstr); }
            finally { DeleteLocalRef(jstr); }
        }

        // ---- P/Invoke declarations into libunbound.so ----

        [DllImport(Lib, EntryPoint = "unbound_jni_set_proxy_invoke_callback", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetProxyInvokeCallback(IntPtr cb);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_java_vm", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetJavaVM();

        [DllImport(Lib, EntryPoint = "unbound_jni_get_current_activity", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetCurrentActivity();

        [DllImport(Lib, EntryPoint = "unbound_jni_attach_current_thread", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int AttachCurrentThread();

        [DllImport(Lib, EntryPoint = "unbound_jni_detach_current_thread", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int DetachCurrentThread();

        [DllImport(Lib, EntryPoint = "unbound_jni_get_version", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetVersion();

        [DllImport(Lib, EntryPoint = "unbound_jni_find_class", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr FindClass(byte* name);

        [DllImport(Lib, EntryPoint = "unbound_jni_from_reflected_method", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr FromReflectedMethod(IntPtr refMethod);

        [DllImport(Lib, EntryPoint = "unbound_jni_from_reflected_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr FromReflectedField(IntPtr refField);

        [DllImport(Lib, EntryPoint = "unbound_jni_to_reflected_method", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, byte isStatic);

        [DllImport(Lib, EntryPoint = "unbound_jni_to_reflected_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, byte isStatic);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_superclass", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetSuperclass(IntPtr clazz);

        [DllImport(Lib, EntryPoint = "unbound_jni_is_assignable_from", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte IsAssignableFrom(IntPtr clazz1, IntPtr clazz2);

        [DllImport(Lib, EntryPoint = "unbound_jni_throw", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int Throw(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_throw_new", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int ThrowNew(IntPtr clazz, byte* message);

        [DllImport(Lib, EntryPoint = "unbound_jni_exception_occurred", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr ExceptionOccurred();

        [DllImport(Lib, EntryPoint = "unbound_jni_exception_describe", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void ExceptionDescribe();

        [DllImport(Lib, EntryPoint = "unbound_jni_exception_clear", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void ExceptionClear();

        [DllImport(Lib, EntryPoint = "unbound_jni_fatal_error", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void FatalError(byte* message);

        [DllImport(Lib, EntryPoint = "unbound_jni_push_local_frame", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int PushLocalFrame(int capacity);

        [DllImport(Lib, EntryPoint = "unbound_jni_pop_local_frame", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr PopLocalFrame(IntPtr ptr);

        [DllImport(Lib, EntryPoint = "unbound_jni_ensure_local_capacity", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int EnsureLocalCapacity(int capacity);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_global_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewGlobalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_delete_global_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void DeleteGlobalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_weak_global_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewWeakGlobalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_delete_weak_global_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void DeleteWeakGlobalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_local_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewLocalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_delete_local_ref", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void DeleteLocalRef(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_is_same_object", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte IsSameObject(IntPtr obj1, IntPtr obj2);

        [DllImport(Lib, EntryPoint = "unbound_jni_alloc_object", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr AllocObject(IntPtr clazz);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_object_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_object_class", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetObjectClass(IntPtr obj);

        [DllImport(Lib, EntryPoint = "unbound_jni_is_instance_of", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte IsInstanceOf(IntPtr obj, IntPtr clazz);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_method_id", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetMethodID(IntPtr clazz, byte* name, byte* sig);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_method_id", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetStaticMethodID(IntPtr clazz, byte* name, byte* sig);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_field_id", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetFieldID(IntPtr clazz, byte* name, byte* sig);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_field_id", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetStaticFieldID(IntPtr clazz, byte* name, byte* sig);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_string", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewString(ushort* chars, int len);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_string_utf", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewStringUTF(byte* bytes);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_string_length", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetStringLength(IntPtr str);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_string_chars", CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort* GetStringChars(IntPtr str);

        [DllImport(Lib, EntryPoint = "unbound_jni_release_string_chars", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void ReleaseStringChars(IntPtr str, ushort* chars);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_string_utf_length", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetStringUTFLength(IntPtr str);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_string_utf_chars", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte* GetStringUTFChars(IntPtr str);

        [DllImport(Lib, EntryPoint = "unbound_jni_release_string_utf_chars", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void ReleaseStringUTFChars(IntPtr str, byte* chars);

        // Instance calls
        [DllImport(Lib, EntryPoint = "unbound_jni_call_object_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr CallObjectMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_boolean_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte CallBooleanMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_byte_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte CallByteMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_char_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort CallCharMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_short_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern short CallShortMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_int_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int CallIntMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_long_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern long CallLongMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_float_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern float CallFloatMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_double_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern double CallDoubleMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_void_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void CallVoidMethodA(IntPtr obj, IntPtr methodID, jvalue* args);

        // Static calls
        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_object_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr CallStaticObjectMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_boolean_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte CallStaticBooleanMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_byte_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte CallStaticByteMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_char_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort CallStaticCharMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_short_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern short CallStaticShortMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_int_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int CallStaticIntMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_long_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern long CallStaticLongMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_float_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern float CallStaticFloatMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_double_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern double CallStaticDoubleMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        [DllImport(Lib, EntryPoint = "unbound_jni_call_static_void_method_a", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void CallStaticVoidMethodA(IntPtr clazz, IntPtr methodID, jvalue* args);

        // Instance fields
        [DllImport(Lib, EntryPoint = "unbound_jni_get_object_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetObjectField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_boolean_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte GetBooleanField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_byte_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte GetByteField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_char_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort GetCharField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_short_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern short GetShortField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_int_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetIntField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_long_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern long GetLongField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_float_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern float GetFloatField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_double_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern double GetDoubleField(IntPtr obj, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_object_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_boolean_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetBooleanField(IntPtr obj, IntPtr fieldID, byte val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_byte_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetByteField(IntPtr obj, IntPtr fieldID, sbyte val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_char_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetCharField(IntPtr obj, IntPtr fieldID, ushort val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_short_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetShortField(IntPtr obj, IntPtr fieldID, short val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_int_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetIntField(IntPtr obj, IntPtr fieldID, int val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_long_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetLongField(IntPtr obj, IntPtr fieldID, long val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_float_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetFloatField(IntPtr obj, IntPtr fieldID, float val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_double_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetDoubleField(IntPtr obj, IntPtr fieldID, double val);

        // Static fields
        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_object_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_boolean_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern byte GetStaticBooleanField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_byte_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte GetStaticByteField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_char_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern ushort GetStaticCharField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_short_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern short GetStaticShortField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_int_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetStaticIntField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_long_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern long GetStaticLongField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_float_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern float GetStaticFloatField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_static_double_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_object_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_boolean_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, byte val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_byte_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticByteField(IntPtr clazz, IntPtr fieldID, sbyte val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_char_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticCharField(IntPtr clazz, IntPtr fieldID, ushort val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_short_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_int_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_long_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_float_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_static_double_field", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val);

        // Arrays
        [DllImport(Lib, EntryPoint = "unbound_jni_get_array_length", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int GetArrayLength(IntPtr array);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_object_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewObjectArray(int len, IntPtr clazz, IntPtr init);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_object_array_element", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr GetObjectArrayElement(IntPtr array, int index);

        [DllImport(Lib, EntryPoint = "unbound_jni_set_object_array_element", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetObjectArrayElement(IntPtr array, int index, IntPtr val);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_boolean_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewBooleanArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_boolean_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_boolean_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_byte_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewByteArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_byte_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetByteArrayRegion(IntPtr array, int start, int len, sbyte* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_byte_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetByteArrayRegion(IntPtr array, int start, int len, sbyte* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_char_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewCharArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_char_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetCharArrayRegion(IntPtr array, int start, int len, ushort* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_char_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetCharArrayRegion(IntPtr array, int start, int len, ushort* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_short_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewShortArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_short_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetShortArrayRegion(IntPtr array, int start, int len, short* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_short_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetShortArrayRegion(IntPtr array, int start, int len, short* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_int_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewIntArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_int_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetIntArrayRegion(IntPtr array, int start, int len, int* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_int_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetIntArrayRegion(IntPtr array, int start, int len, int* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_long_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewLongArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_long_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetLongArrayRegion(IntPtr array, int start, int len, long* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_long_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetLongArrayRegion(IntPtr array, int start, int len, long* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_float_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewFloatArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_float_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetFloatArrayRegion(IntPtr array, int start, int len, float* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_float_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetFloatArrayRegion(IntPtr array, int start, int len, float* buf);

        [DllImport(Lib, EntryPoint = "unbound_jni_new_double_array", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewDoubleArray(int len);
        [DllImport(Lib, EntryPoint = "unbound_jni_get_double_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void GetDoubleArrayRegion(IntPtr array, int start, int len, double* buf);
        [DllImport(Lib, EntryPoint = "unbound_jni_set_double_array_region", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetDoubleArrayRegion(IntPtr array, int start, int len, double* buf);

        // Direct buffers & RegisterNatives
        [DllImport(Lib, EntryPoint = "unbound_jni_new_direct_byte_buffer", CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr NewDirectByteBuffer(void* address, long capacity);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_direct_buffer_address", CallingConvention = CallingConvention.Cdecl)]
        internal static extern sbyte* GetDirectBufferAddress(IntPtr buffer);

        [DllImport(Lib, EntryPoint = "unbound_jni_get_direct_buffer_capacity", CallingConvention = CallingConvention.Cdecl)]
        internal static extern long GetDirectBufferCapacity(IntPtr buffer);

        [DllImport(Lib, EntryPoint = "unbound_jni_unregister_natives", CallingConvention = CallingConvention.Cdecl)]
        internal static extern int UnregisterNatives(IntPtr clazz);

        // Plugin events (GL.IssuePluginEvent / CommandBuffer.IssuePluginEvent)
        [DllImport(Lib, EntryPoint = "unbound_android_issue_plugin_event", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void IssuePluginEvent(IntPtr callback, int eventId);

        [DllImport(Lib, EntryPoint = "unbound_android_issue_plugin_event_and_data", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void IssuePluginEventAndData(IntPtr callback, int eventId, IntPtr data);
    }
}
