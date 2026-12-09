using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine
{
    /// <summary>The JNI as the Editor on a desktop answers it: there is no Java VM, so every call
    /// returns the type's default (a null reference, a zero handle, a null array) and does nothing;
    /// only <see cref="GetStringUTFChars"/> answers an empty string. On Android (or when a test
    /// backend is installed), every call forwards through <see cref="AndroidBridge"/> to the real
    /// <c>JNIEnv*</c>. The members mirror the reference assembly's signatures one for one.</summary>
    [Unbound.EditorFaithful("measured: tests/projects/platform (the Editor on a desktop has no Java VM)")]
    public static unsafe partial class AndroidJNI
    {
        static string ExtractAndReleaseLocalString(IAndroidJniBackend jni, IntPtr jstr)
        {
            if (jstr == IntPtr.Zero) return null;
            try { return jni.GetStringChars(jstr); }
            finally { jni.DeleteLocalRef(jstr); }
        }

        public static IntPtr GetJavaVM() => AndroidBridge.Backend is { } jni ? jni.GetJavaVM() : default;
        public static int AttachCurrentThread() => AndroidBridge.Backend is { } jni ? jni.AttachCurrentThread() : default;
        public static int DetachCurrentThread() => AndroidBridge.Backend is { } jni ? jni.DetachCurrentThread() : default;
        public static void InvokeAttached(Action action)
        {
            if (action == null || AndroidBridge.Backend is not { } jni) return;
            jni.AttachCurrentThread();
            action();
        }
        public static int GetVersion() => AndroidBridge.Backend is { } jni ? jni.GetVersion() : default;
        public static IntPtr FindClass(string name) => AndroidBridge.Backend is { } jni && name != null ? jni.FindClass(name) : default;
        public static IntPtr FromReflectedMethod(IntPtr refMethod) => AndroidBridge.Backend is { } jni ? jni.FromReflectedMethod(refMethod) : default;
        public static IntPtr FromReflectedField(IntPtr refField) => AndroidBridge.Backend is { } jni ? jni.FromReflectedField(refField) : default;
        public static IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, bool isStatic) => AndroidBridge.Backend is { } jni ? jni.ToReflectedMethod(clazz, methodID, isStatic) : default;
        public static IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, bool isStatic) => AndroidBridge.Backend is { } jni ? jni.ToReflectedField(clazz, fieldID, isStatic) : default;
        public static IntPtr GetSuperclass(IntPtr clazz) => AndroidBridge.Backend is { } jni ? jni.GetSuperclass(clazz) : default;
        public static bool IsAssignableFrom(IntPtr clazz1, IntPtr clazz2) => AndroidBridge.Backend is { } jni && jni.IsAssignableFrom(clazz1, clazz2);
        public static int Throw(IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.Throw(obj) : default;
        public static int ThrowNew(IntPtr clazz, string message) => AndroidBridge.Backend is { } jni ? jni.ThrowNew(clazz, message) : default;
        public static IntPtr ExceptionOccurred() => AndroidBridge.Backend is { } jni ? jni.ExceptionOccurred() : default;
        public static void ExceptionDescribe() { if (AndroidBridge.Backend is { } jni) jni.ExceptionDescribe(); }
        public static void ExceptionClear() { if (AndroidBridge.Backend is { } jni) jni.ExceptionClear(); }
        public static void FatalError(string message) { if (AndroidBridge.Backend is { } jni) jni.FatalError(message); }
        public static int PushLocalFrame(int capacity) => AndroidBridge.Backend is { } jni ? jni.PushLocalFrame(capacity) : default;
        public static IntPtr PopLocalFrame(IntPtr ptr) => AndroidBridge.Backend is { } jni ? jni.PopLocalFrame(ptr) : default;
        public static IntPtr NewGlobalRef(IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.NewGlobalRef(obj) : default;
        public static void DeleteGlobalRef(IntPtr obj) { if (AndroidBridge.Backend is { } jni) jni.DeleteGlobalRef(obj); }
        internal static void QueueDeleteGlobalRef(IntPtr obj) => AndroidBridge.QueueDeleteGlobalRef(obj);
        internal static uint GetQueueGlobalRefsCount() => AndroidBridge.GetQueueGlobalRefsCount();
        internal static void CleanQueueGlobalRefs() => AndroidBridge.CleanQueueGlobalRefs();
        public static IntPtr NewWeakGlobalRef(IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.NewWeakGlobalRef(obj) : default;
        public static void DeleteWeakGlobalRef(IntPtr obj) { if (AndroidBridge.Backend is { } jni) jni.DeleteWeakGlobalRef(obj); }
        public static IntPtr NewLocalRef(IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.NewLocalRef(obj) : default;
        public static void DeleteLocalRef(IntPtr obj) { if (AndroidBridge.Backend is { } jni) jni.DeleteLocalRef(obj); }
        public static bool IsSameObject(IntPtr obj1, IntPtr obj2) => AndroidBridge.Backend is { } jni && jni.IsSameObject(obj1, obj2);
        public static int EnsureLocalCapacity(int capacity) => AndroidBridge.Backend is { } jni ? jni.EnsureLocalCapacity(capacity) : default;
        public static IntPtr AllocObject(IntPtr clazz) => AndroidBridge.Backend is { } jni ? jni.AllocObject(clazz) : default;
        public static IntPtr NewObject(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.NewObjectA(clazz, methodID, p);
        }
        public static IntPtr NewObject(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.NewObjectA(clazz, methodID, p);
        }
        public static IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.NewObjectA(clazz, methodID, args) : default;
        public static IntPtr GetObjectClass(IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.GetObjectClass(obj) : default;
        public static bool IsInstanceOf(IntPtr obj, IntPtr clazz) => AndroidBridge.Backend is { } jni && jni.IsInstanceOf(obj, clazz);
        public static IntPtr GetMethodID(IntPtr clazz, string name, string sig) => AndroidBridge.Backend is { } jni && name != null && sig != null ? jni.GetMethodID(clazz, name, sig) : default;
        public static IntPtr GetFieldID(IntPtr clazz, string name, string sig) => AndroidBridge.Backend is { } jni && name != null && sig != null ? jni.GetFieldID(clazz, name, sig) : default;
        public static IntPtr GetStaticMethodID(IntPtr clazz, string name, string sig) => AndroidBridge.Backend is { } jni && name != null && sig != null ? jni.GetStaticMethodID(clazz, name, sig) : default;
        public static IntPtr GetStaticFieldID(IntPtr clazz, string name, string sig) => AndroidBridge.Backend is { } jni && name != null && sig != null ? jni.GetStaticFieldID(clazz, name, sig) : default;
        public static IntPtr NewString(string chars)
        {
            if (AndroidBridge.Backend is not { } jni || chars == null) return default;
            fixed (char* p = chars) return jni.NewString(p, chars.Length);
        }
        public static IntPtr NewString(char[] chars)
        {
            if (AndroidBridge.Backend is not { } jni || chars == null) return default;
            fixed (char* p = chars) return jni.NewString(p, chars.Length);
        }
        public static IntPtr NewStringUTF(string bytes) => AndroidBridge.Backend is { } jni && bytes != null ? jni.NewStringUTF(bytes) : default;
        public static string GetStringChars(IntPtr str) => AndroidBridge.Backend is { } jni ? jni.GetStringChars(str) : default;
        public static int GetStringLength(IntPtr str) => AndroidBridge.Backend is { } jni ? jni.GetStringLength(str) : default;
        public static int GetStringUTFLength(IntPtr str) => AndroidBridge.Backend is { } jni ? jni.GetStringUTFLength(str) : default;
        public static string GetStringUTFChars(IntPtr str) => AndroidBridge.Backend is { } jni ? jni.GetStringUTFChars(str) ?? "" : "";

        // Instance method calls
        public static string CallStringMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return ExtractAndReleaseLocalString(jni, jni.CallObjectMethodA(obj, methodID, p));
        }
        public static string CallStringMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return ExtractAndReleaseLocalString(jni, jni.CallObjectMethodA(obj, methodID, p));
        }
        public static string CallStringMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            return ExtractAndReleaseLocalString(jni, jni.CallObjectMethodA(obj, methodID, args));
        }
        public static IntPtr CallObjectMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallObjectMethodA(obj, methodID, p);
        }
        public static IntPtr CallObjectMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallObjectMethodA(obj, methodID, p);
        }
        public static IntPtr CallObjectMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallObjectMethodA(obj, methodID, args) : default;
        public static int CallIntMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallIntMethodA(obj, methodID, p);
        }
        public static int CallIntMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallIntMethodA(obj, methodID, p);
        }
        public static int CallIntMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallIntMethodA(obj, methodID, args) : default;
        public static bool CallBooleanMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallBooleanMethodA(obj, methodID, p);
        }
        public static bool CallBooleanMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallBooleanMethodA(obj, methodID, p);
        }
        public static bool CallBooleanMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni && jni.CallBooleanMethodA(obj, methodID, args);
        public static short CallShortMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallShortMethodA(obj, methodID, p);
        }
        public static short CallShortMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallShortMethodA(obj, methodID, p);
        }
        public static short CallShortMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallShortMethodA(obj, methodID, args) : default;
        [Obsolete("AndroidJNI.CallByteMethod is obsolete. Use AndroidJNI.CallSByteMethod method instead")]
        public static byte CallByteMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => unchecked((byte)CallSByteMethod(obj, methodID, args));
        public static sbyte CallSByteMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallSByteMethodA(obj, methodID, p);
        }
        public static sbyte CallSByteMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallSByteMethodA(obj, methodID, p);
        }
        public static sbyte CallSByteMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallSByteMethodA(obj, methodID, args) : default;
        public static char CallCharMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallCharMethodA(obj, methodID, p);
        }
        public static char CallCharMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallCharMethodA(obj, methodID, p);
        }
        public static char CallCharMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallCharMethodA(obj, methodID, args) : default;
        public static float CallFloatMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallFloatMethodA(obj, methodID, p);
        }
        public static float CallFloatMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallFloatMethodA(obj, methodID, p);
        }
        public static float CallFloatMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallFloatMethodA(obj, methodID, args) : default;
        public static double CallDoubleMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallDoubleMethodA(obj, methodID, p);
        }
        public static double CallDoubleMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallDoubleMethodA(obj, methodID, p);
        }
        public static double CallDoubleMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallDoubleMethodA(obj, methodID, args) : default;
        public static long CallLongMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallLongMethodA(obj, methodID, p);
        }
        public static long CallLongMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallLongMethodA(obj, methodID, p);
        }
        public static long CallLongMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallLongMethodA(obj, methodID, args) : default;
        public static void CallVoidMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            fixed (jvalue* p = args) jni.CallVoidMethodA(obj, methodID, p);
        }
        public static void CallVoidMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            fixed (jvalue* p = args) jni.CallVoidMethodA(obj, methodID, p);
        }
        public static void CallVoidMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) { if (AndroidBridge.Backend is { } jni) jni.CallVoidMethodA(obj, methodID, args); }

        // Instance fields
        public static string GetStringField(IntPtr obj, IntPtr fieldID)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            return ExtractAndReleaseLocalString(jni, jni.GetObjectField(obj, fieldID));
        }
        public static IntPtr GetObjectField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetObjectField(obj, fieldID) : default;
        public static bool GetBooleanField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni && jni.GetBooleanField(obj, fieldID);
        [Obsolete("AndroidJNI.GetByteField is obsolete. Use AndroidJNI.GetSByteField method instead")]
        public static byte GetByteField(IntPtr obj, IntPtr fieldID) => unchecked((byte)GetSByteField(obj, fieldID));
        public static sbyte GetSByteField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetSByteField(obj, fieldID) : default;
        public static char GetCharField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetCharField(obj, fieldID) : default;
        public static short GetShortField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetShortField(obj, fieldID) : default;
        public static int GetIntField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetIntField(obj, fieldID) : default;
        public static long GetLongField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetLongField(obj, fieldID) : default;
        public static float GetFloatField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetFloatField(obj, fieldID) : default;
        public static double GetDoubleField(IntPtr obj, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetDoubleField(obj, fieldID) : default;
        public static void SetStringField(IntPtr obj, IntPtr fieldID, string val)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            IntPtr jstr = val == null ? IntPtr.Zero : NewString(val);
            try { jni.SetObjectField(obj, fieldID, jstr); }
            finally { if (jstr != IntPtr.Zero) jni.DeleteLocalRef(jstr); }
        }
        public static void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val) { if (AndroidBridge.Backend is { } jni) jni.SetObjectField(obj, fieldID, val); }
        public static void SetBooleanField(IntPtr obj, IntPtr fieldID, bool val) { if (AndroidBridge.Backend is { } jni) jni.SetBooleanField(obj, fieldID, val); }
        [Obsolete("AndroidJNI.SetByteField is obsolete. Use AndroidJNI.SetSByteField method instead")]
        public static void SetByteField(IntPtr obj, IntPtr fieldID, byte val) => SetSByteField(obj, fieldID, unchecked((sbyte)val));
        public static void SetSByteField(IntPtr obj, IntPtr fieldID, sbyte val) { if (AndroidBridge.Backend is { } jni) jni.SetSByteField(obj, fieldID, val); }
        public static void SetCharField(IntPtr obj, IntPtr fieldID, char val) { if (AndroidBridge.Backend is { } jni) jni.SetCharField(obj, fieldID, val); }
        public static void SetShortField(IntPtr obj, IntPtr fieldID, short val) { if (AndroidBridge.Backend is { } jni) jni.SetShortField(obj, fieldID, val); }
        public static void SetIntField(IntPtr obj, IntPtr fieldID, int val) { if (AndroidBridge.Backend is { } jni) jni.SetIntField(obj, fieldID, val); }
        public static void SetLongField(IntPtr obj, IntPtr fieldID, long val) { if (AndroidBridge.Backend is { } jni) jni.SetLongField(obj, fieldID, val); }
        public static void SetFloatField(IntPtr obj, IntPtr fieldID, float val) { if (AndroidBridge.Backend is { } jni) jni.SetFloatField(obj, fieldID, val); }
        public static void SetDoubleField(IntPtr obj, IntPtr fieldID, double val) { if (AndroidBridge.Backend is { } jni) jni.SetDoubleField(obj, fieldID, val); }

        // Static method calls
        public static string CallStaticStringMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return ExtractAndReleaseLocalString(jni, jni.CallStaticObjectMethodA(clazz, methodID, p));
        }
        public static string CallStaticStringMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return ExtractAndReleaseLocalString(jni, jni.CallStaticObjectMethodA(clazz, methodID, p));
        }
        public static string CallStaticStringMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            return ExtractAndReleaseLocalString(jni, jni.CallStaticObjectMethodA(clazz, methodID, args));
        }
        public static IntPtr CallStaticObjectMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticObjectMethodA(clazz, methodID, p);
        }
        public static IntPtr CallStaticObjectMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticObjectMethodA(clazz, methodID, p);
        }
        public static IntPtr CallStaticObjectMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticObjectMethodA(clazz, methodID, args) : default;
        public static int CallStaticIntMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticIntMethodA(clazz, methodID, p);
        }
        public static int CallStaticIntMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticIntMethodA(clazz, methodID, p);
        }
        public static int CallStaticIntMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticIntMethodA(clazz, methodID, args) : default;
        public static bool CallStaticBooleanMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticBooleanMethodA(clazz, methodID, p);
        }
        public static bool CallStaticBooleanMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticBooleanMethodA(clazz, methodID, p);
        }
        public static bool CallStaticBooleanMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni && jni.CallStaticBooleanMethodA(clazz, methodID, args);
        public static short CallStaticShortMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticShortMethodA(clazz, methodID, p);
        }
        public static short CallStaticShortMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticShortMethodA(clazz, methodID, p);
        }
        public static short CallStaticShortMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticShortMethodA(clazz, methodID, args) : default;
        [Obsolete("AndroidJNI.CallStaticByteMethod is obsolete. Use AndroidJNI.CallStaticSByteMethod method instead")]
        public static byte CallStaticByteMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => unchecked((byte)CallStaticSByteMethod(clazz, methodID, args));
        public static sbyte CallStaticSByteMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticSByteMethodA(clazz, methodID, p);
        }
        public static sbyte CallStaticSByteMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticSByteMethodA(clazz, methodID, p);
        }
        public static sbyte CallStaticSByteMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticSByteMethodA(clazz, methodID, args) : default;
        public static char CallStaticCharMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticCharMethodA(clazz, methodID, p);
        }
        public static char CallStaticCharMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticCharMethodA(clazz, methodID, p);
        }
        public static char CallStaticCharMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticCharMethodA(clazz, methodID, args) : default;
        public static float CallStaticFloatMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticFloatMethodA(clazz, methodID, p);
        }
        public static float CallStaticFloatMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticFloatMethodA(clazz, methodID, p);
        }
        public static float CallStaticFloatMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticFloatMethodA(clazz, methodID, args) : default;
        public static double CallStaticDoubleMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticDoubleMethodA(clazz, methodID, p);
        }
        public static double CallStaticDoubleMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticDoubleMethodA(clazz, methodID, p);
        }
        public static double CallStaticDoubleMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticDoubleMethodA(clazz, methodID, args) : default;
        public static long CallStaticLongMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticLongMethodA(clazz, methodID, p);
        }
        public static long CallStaticLongMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            fixed (jvalue* p = args) return jni.CallStaticLongMethodA(clazz, methodID, p);
        }
        public static long CallStaticLongMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidBridge.Backend is { } jni ? jni.CallStaticLongMethodA(clazz, methodID, args) : default;
        public static void CallStaticVoidMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            fixed (jvalue* p = args) jni.CallStaticVoidMethodA(clazz, methodID, p);
        }
        public static void CallStaticVoidMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            fixed (jvalue* p = args) jni.CallStaticVoidMethodA(clazz, methodID, p);
        }
        public static void CallStaticVoidMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) { if (AndroidBridge.Backend is { } jni) jni.CallStaticVoidMethodA(clazz, methodID, args); }

        // Static fields
        public static string GetStaticStringField(IntPtr clazz, IntPtr fieldID)
        {
            if (AndroidBridge.Backend is not { } jni) return default;
            return ExtractAndReleaseLocalString(jni, jni.GetStaticObjectField(clazz, fieldID));
        }
        public static IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticObjectField(clazz, fieldID) : default;
        public static bool GetStaticBooleanField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni && jni.GetStaticBooleanField(clazz, fieldID);
        [Obsolete("AndroidJNI.GetStaticByteField is obsolete. Use AndroidJNI.GetStaticSByteField method instead")]
        public static byte GetStaticByteField(IntPtr clazz, IntPtr fieldID) => unchecked((byte)GetStaticSByteField(clazz, fieldID));
        public static sbyte GetStaticSByteField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticSByteField(clazz, fieldID) : default;
        public static char GetStaticCharField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticCharField(clazz, fieldID) : default;
        public static short GetStaticShortField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticShortField(clazz, fieldID) : default;
        public static int GetStaticIntField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticIntField(clazz, fieldID) : default;
        public static long GetStaticLongField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticLongField(clazz, fieldID) : default;
        public static float GetStaticFloatField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticFloatField(clazz, fieldID) : default;
        public static double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID) => AndroidBridge.Backend is { } jni ? jni.GetStaticDoubleField(clazz, fieldID) : default;
        public static void SetStaticStringField(IntPtr clazz, IntPtr fieldID, string val)
        {
            if (AndroidBridge.Backend is not { } jni) return;
            IntPtr jstr = val == null ? IntPtr.Zero : NewString(val);
            try { jni.SetStaticObjectField(clazz, fieldID, jstr); }
            finally { if (jstr != IntPtr.Zero) jni.DeleteLocalRef(jstr); }
        }
        public static void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticObjectField(clazz, fieldID, val); }
        public static void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, bool val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticBooleanField(clazz, fieldID, val); }
        [Obsolete("AndroidJNI.SetStaticByteField is obsolete. Use AndroidJNI.SetStaticSByteField method instead")]
        public static void SetStaticByteField(IntPtr clazz, IntPtr fieldID, byte val) => SetStaticSByteField(clazz, fieldID, unchecked((sbyte)val));
        public static void SetStaticSByteField(IntPtr clazz, IntPtr fieldID, sbyte val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticSByteField(clazz, fieldID, val); }
        public static void SetStaticCharField(IntPtr clazz, IntPtr fieldID, char val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticCharField(clazz, fieldID, val); }
        public static void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticShortField(clazz, fieldID, val); }
        public static void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticIntField(clazz, fieldID, val); }
        public static void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticLongField(clazz, fieldID, val); }
        public static void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticFloatField(clazz, fieldID, val); }
        public static void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val) { if (AndroidBridge.Backend is { } jni) jni.SetStaticDoubleField(clazz, fieldID, val); }

        // Managed array -> JNI array conversion
        public static IntPtr ToBooleanArray(bool[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            IntPtr arr = jni.NewBooleanArray(array.Length);
            if (arr == IntPtr.Zero || array.Length == 0) return arr;
            if (array.Length <= 256)
            {
                byte* buf = stackalloc byte[array.Length];
                for (int i = 0; i < array.Length; i++) buf[i] = array[i] ? (byte)1 : (byte)0;
                jni.SetBooleanArrayRegion(arr, 0, array.Length, buf);
            }
            else
            {
                var tmp = new byte[array.Length];
                for (int i = 0; i < array.Length; i++) tmp[i] = array[i] ? (byte)1 : (byte)0;
                fixed (byte* p = tmp) jni.SetBooleanArrayRegion(arr, 0, array.Length, p);
            }
            return arr;
        }
        [Obsolete("AndroidJNI.ToByteArray is obsolete. Use AndroidJNI.ToSByteArray method instead")]
        public static IntPtr ToByteArray(byte[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (byte* p = array) return ToSByteArray((sbyte*)p, array.Length);
        }
        public static IntPtr ToSByteArray(sbyte[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (sbyte* p = array) return ToSByteArray(p, array.Length);
        }
        public static IntPtr ToSByteArray(sbyte* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewSByteArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetSByteArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToCharArray(char[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (char* p = array) return ToCharArray(p, array.Length);
        }
        public static IntPtr ToCharArray(char* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewCharArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetCharArrayRegion(arr, 0, length, (ushort*)array);
            return arr;
        }
        public static IntPtr ToShortArray(short[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (short* p = array) return ToShortArray(p, array.Length);
        }
        public static IntPtr ToShortArray(short* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewShortArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetShortArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToIntArray(int[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (int* p = array) return ToIntArray(p, array.Length);
        }
        public static IntPtr ToIntArray(int* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewIntArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetIntArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToLongArray(long[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (long* p = array) return ToLongArray(p, array.Length);
        }
        public static IntPtr ToLongArray(long* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewLongArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetLongArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToFloatArray(float[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (float* p = array) return ToFloatArray(p, array.Length);
        }
        public static IntPtr ToFloatArray(float* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewFloatArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetFloatArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToDoubleArray(double[] array)
        {
            if (AndroidBridge.Backend is not { } jni || array == null) return default;
            fixed (double* p = array) return ToDoubleArray(p, array.Length);
        }
        public static IntPtr ToDoubleArray(double* array, int length)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr arr = jni.NewDoubleArray(length);
            if (arr != IntPtr.Zero && length > 0 && array != null)
                jni.SetDoubleArrayRegion(arr, 0, length, array);
            return arr;
        }
        public static IntPtr ToObjectArray(IntPtr* array, int length, IntPtr arrayClass)
        {
            if (AndroidBridge.Backend is not { } jni || length < 0) return default;
            IntPtr ownedClass = IntPtr.Zero;
            IntPtr elemClass = arrayClass;
            if (elemClass == IntPtr.Zero)
            {
                ownedClass = jni.FindClass("java/lang/Object");
                elemClass = ownedClass;
            }
            try
            {
                if (elemClass == IntPtr.Zero) return default;
                IntPtr arr = jni.NewObjectArray(length, elemClass, IntPtr.Zero);
                if (arr != IntPtr.Zero && array != null)
                {
                    for (int i = 0; i < length; i++)
                        jni.SetObjectArrayElement(arr, i, array[i]);
                }
                return arr;
            }
            finally
            {
                if (ownedClass != IntPtr.Zero) jni.DeleteLocalRef(ownedClass);
            }
        }
        public static IntPtr ToObjectArray(IntPtr[] array, IntPtr arrayClass)
        {
            if (AndroidBridge.Backend is null || array == null) return default;
            fixed (IntPtr* p = array) return ToObjectArray(p, array.Length, arrayClass);
        }
        public static IntPtr ToObjectArray(IntPtr[] array) => ToObjectArray(array, IntPtr.Zero);

        // JNI array -> managed array conversion
        public static bool[] FromBooleanArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new bool[len];
            if (len == 0) return result;
            if (len <= 256)
            {
                byte* buf = stackalloc byte[len];
                jni.GetBooleanArrayRegion(array, 0, len, buf);
                for (int i = 0; i < len; i++) result[i] = buf[i] != 0;
            }
            else
            {
                var tmp = new byte[len];
                fixed (byte* p = tmp) jni.GetBooleanArrayRegion(array, 0, len, p);
                for (int i = 0; i < len; i++) result[i] = tmp[i] != 0;
            }
            return result;
        }
        [Obsolete("AndroidJNI.FromByteArray is obsolete. Use AndroidJNI.FromSByteArray method instead")]
        public static byte[] FromByteArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new byte[len];
            if (len > 0)
                fixed (byte* p = result) jni.GetSByteArrayRegion(array, 0, len, (sbyte*)p);
            return result;
        }
        public static sbyte[] FromSByteArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new sbyte[len];
            if (len > 0)
                fixed (sbyte* p = result) jni.GetSByteArrayRegion(array, 0, len, p);
            return result;
        }
        public static char[] FromCharArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new char[len];
            if (len > 0)
                fixed (char* p = result) jni.GetCharArrayRegion(array, 0, len, (ushort*)p);
            return result;
        }
        public static short[] FromShortArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new short[len];
            if (len > 0)
                fixed (short* p = result) jni.GetShortArrayRegion(array, 0, len, p);
            return result;
        }
        public static int[] FromIntArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new int[len];
            if (len > 0)
                fixed (int* p = result) jni.GetIntArrayRegion(array, 0, len, p);
            return result;
        }
        public static long[] FromLongArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new long[len];
            if (len > 0)
                fixed (long* p = result) jni.GetLongArrayRegion(array, 0, len, p);
            return result;
        }
        public static float[] FromFloatArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new float[len];
            if (len > 0)
                fixed (float* p = result) jni.GetFloatArrayRegion(array, 0, len, p);
            return result;
        }
        public static double[] FromDoubleArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new double[len];
            if (len > 0)
                fixed (double* p = result) jni.GetDoubleArrayRegion(array, 0, len, p);
            return result;
        }
        public static IntPtr[] FromObjectArray(IntPtr array)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return null;
            int len = jni.GetArrayLength(array);
            if (len < 0) return null;
            var result = new IntPtr[len];
            for (int i = 0; i < len; i++)
                result[i] = jni.GetObjectArrayElement(array, i);
            return result;
        }

        // Array allocation & element access
        public static int GetArrayLength(IntPtr array) => AndroidBridge.Backend is { } jni ? jni.GetArrayLength(array) : default;
        public static IntPtr NewBooleanArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewBooleanArray(size) : default;
        [Obsolete("AndroidJNI.NewByteArray is obsolete. Use AndroidJNI.NewSByteArray method instead")]
        public static IntPtr NewByteArray(int size) => NewSByteArray(size);
        public static IntPtr NewSByteArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewSByteArray(size) : default;
        public static IntPtr NewCharArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewCharArray(size) : default;
        public static IntPtr NewShortArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewShortArray(size) : default;
        public static IntPtr NewIntArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewIntArray(size) : default;
        public static IntPtr NewLongArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewLongArray(size) : default;
        public static IntPtr NewFloatArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewFloatArray(size) : default;
        public static IntPtr NewDoubleArray(int size) => AndroidBridge.Backend is { } jni ? jni.NewDoubleArray(size) : default;
        public static IntPtr NewObjectArray(int size, IntPtr clazz, IntPtr obj) => AndroidBridge.Backend is { } jni ? jni.NewObjectArray(size, clazz, obj) : default;

        public static bool GetBooleanArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            byte val = 0;
            jni.GetBooleanArrayRegion(array, index, 1, &val);
            return val != 0;
        }
        [Obsolete("AndroidJNI.GetByteArrayElement is obsolete. Use AndroidJNI.GetSByteArrayElement method instead")]
        public static byte GetByteArrayElement(IntPtr array, int index) => unchecked((byte)GetSByteArrayElement(array, index));
        public static sbyte GetSByteArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            sbyte val = 0;
            jni.GetSByteArrayRegion(array, index, 1, &val);
            return val;
        }
        public static char GetCharArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            ushort val = 0;
            jni.GetCharArrayRegion(array, index, 1, &val);
            return (char)val;
        }
        public static short GetShortArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            short val = 0;
            jni.GetShortArrayRegion(array, index, 1, &val);
            return val;
        }
        public static int GetIntArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            int val = 0;
            jni.GetIntArrayRegion(array, index, 1, &val);
            return val;
        }
        public static long GetLongArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            long val = 0;
            jni.GetLongArrayRegion(array, index, 1, &val);
            return val;
        }
        public static float GetFloatArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            float val = 0;
            jni.GetFloatArrayRegion(array, index, 1, &val);
            return val;
        }
        public static double GetDoubleArrayElement(IntPtr array, int index)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return default;
            double val = 0;
            jni.GetDoubleArrayRegion(array, index, 1, &val);
            return val;
        }
        public static IntPtr GetObjectArrayElement(IntPtr array, int index) => AndroidBridge.Backend is { } jni ? jni.GetObjectArrayElement(array, index) : default;

        [Obsolete("AndroidJNI.SetBooleanArrayElement(IntPtr, int, byte) is obsolete. Use AndroidJNI.SetBooleanArrayElement(IntPtr, int, bool) method instead")]
        public static void SetBooleanArrayElement(IntPtr array, int index, byte val) => SetBooleanArrayElement(array, index, val != 0);
        public static void SetBooleanArrayElement(IntPtr array, int index, bool val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            byte b = val ? (byte)1 : (byte)0;
            jni.SetBooleanArrayRegion(array, index, 1, &b);
        }
        [Obsolete("AndroidJNI.SetByteArrayElement is obsolete. Use AndroidJNI.SetSByteArrayElement method instead")]
        public static void SetByteArrayElement(IntPtr array, int index, sbyte val) => SetSByteArrayElement(array, index, val);
        public static void SetSByteArrayElement(IntPtr array, int index, sbyte val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetSByteArrayRegion(array, index, 1, &val);
        }
        public static void SetCharArrayElement(IntPtr array, int index, char val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            ushort c = val;
            jni.SetCharArrayRegion(array, index, 1, &c);
        }
        public static void SetShortArrayElement(IntPtr array, int index, short val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetShortArrayRegion(array, index, 1, &val);
        }
        public static void SetIntArrayElement(IntPtr array, int index, int val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetIntArrayRegion(array, index, 1, &val);
        }
        public static void SetLongArrayElement(IntPtr array, int index, long val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetLongArrayRegion(array, index, 1, &val);
        }
        public static void SetFloatArrayElement(IntPtr array, int index, float val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetFloatArrayRegion(array, index, 1, &val);
        }
        public static void SetDoubleArrayElement(IntPtr array, int index, double val)
        {
            if (AndroidBridge.Backend is not { } jni || array == IntPtr.Zero) return;
            jni.SetDoubleArrayRegion(array, index, 1, &val);
        }
        public static void SetObjectArrayElement(IntPtr array, int index, IntPtr obj) { if (AndroidBridge.Backend is { } jni) jni.SetObjectArrayElement(array, index, obj); }

        // Direct ByteBuffer & RegisterNatives
        public static IntPtr NewDirectByteBuffer(byte* buffer, long capacity) => AndroidBridge.Backend is { } jni ? jni.NewDirectByteBuffer(buffer, capacity) : default;
        public static IntPtr NewDirectByteBuffer(NativeArray<byte> buffer)
        {
            if (AndroidBridge.Backend is not { } jni || !buffer.IsCreated) return default;
            return jni.NewDirectByteBuffer((byte*)NativeArrayUnsafeUtility.GetUnsafePtr(buffer), buffer.Length);
        }
        public static IntPtr NewDirectByteBuffer(NativeArray<sbyte> buffer)
        {
            if (AndroidBridge.Backend is not { } jni || !buffer.IsCreated) return default;
            return jni.NewDirectByteBuffer((byte*)NativeArrayUnsafeUtility.GetUnsafePtr(buffer), buffer.Length);
        }
        public static sbyte* GetDirectBufferAddress(IntPtr buffer) => AndroidBridge.Backend is { } jni ? jni.GetDirectBufferAddress(buffer) : default;
        public static long GetDirectBufferCapacity(IntPtr buffer) => AndroidBridge.Backend is { } jni ? jni.GetDirectBufferCapacity(buffer) : default;
        public static NativeArray<byte> GetDirectByteBuffer(IntPtr buffer)
        {
            if (AndroidBridge.Backend is not { } jni || buffer == IntPtr.Zero) return default;
            sbyte* addr = jni.GetDirectBufferAddress(buffer);
            long cap = jni.GetDirectBufferCapacity(buffer);
            if (addr == null || cap <= 0 || cap > int.MaxValue) return default;
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<byte>(addr, (int)cap, Allocator.None);
        }
        public static NativeArray<sbyte> GetDirectSByteBuffer(IntPtr buffer)
        {
            if (AndroidBridge.Backend is not { } jni || buffer == IntPtr.Zero) return default;
            sbyte* addr = jni.GetDirectBufferAddress(buffer);
            long cap = jni.GetDirectBufferCapacity(buffer);
            if (addr == null || cap <= 0 || cap > int.MaxValue) return default;
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<sbyte>(addr, (int)cap, Allocator.None);
        }
        public static int RegisterNatives(IntPtr clazz, JNINativeMethod[] methods) => AndroidBridge.Backend is { } jni ? jni.RegisterNatives(clazz, methods) : default;
        public static int UnregisterNatives(IntPtr clazz) => AndroidBridge.Backend is { } jni ? jni.UnregisterNatives(clazz) : default;
    }
}

namespace UnityEngine
{
    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Explicit)]
    public partial struct jvalue
    {
        [System.Runtime.InteropServices.FieldOffset(0)] public bool z;
        [System.Runtime.InteropServices.FieldOffset(0)] public sbyte b;
        [System.Runtime.InteropServices.FieldOffset(0)] public char c;
        [System.Runtime.InteropServices.FieldOffset(0)] public short s;
        [System.Runtime.InteropServices.FieldOffset(0)] public int i;
        [System.Runtime.InteropServices.FieldOffset(0)] public long j;
        [System.Runtime.InteropServices.FieldOffset(0)] public float f;
        [System.Runtime.InteropServices.FieldOffset(0)] public double d;
        [System.Runtime.InteropServices.FieldOffset(0)] public IntPtr l;
    }

    public partial struct JNINativeMethod
    {
        public string name;
        public string signature;
        public IntPtr fnPtr;
    }

    public delegate void AndroidJavaRunnable();
}
