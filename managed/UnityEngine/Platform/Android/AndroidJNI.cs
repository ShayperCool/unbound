using System;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine
{
    /// <summary>The JNI as the Editor on a desktop answers it: there is no Java VM, so every call
    /// returns the type's default (a null reference, a zero handle, a null array) and does nothing;
    /// only <see cref="GetStringUTFChars"/> answers an empty string. When running in the standalone
    /// Android player (<see cref="AndroidJniNative.Enabled"/>), every call forwards directly to
    /// <c>libunbound.so</c>'s <c>unbound_jni_*</c> bridge backed by the live Android <c>JavaVM*</c>.
    /// The members mirror the reference assembly's signatures one for one.</summary>
    [Unbound.EditorFaithful("measured: tests/projects/platform (the Editor on a desktop has no Java VM)")]
    public static unsafe partial class AndroidJNI
    {
        public static IntPtr GetJavaVM() => AndroidJniNative.Enabled ? AndroidJniNative.GetJavaVM() : default;
        public static int AttachCurrentThread() => AndroidJniNative.Enabled ? AndroidJniNative.AttachCurrentThread() : default;
        public static int DetachCurrentThread() => AndroidJniNative.Enabled ? AndroidJniNative.DetachCurrentThread() : default;
        public static void InvokeAttached(Action action)
        {
            if (!AndroidJniNative.Enabled || action == null) return;
            AttachCurrentThread();
            action();
        }
        public static int GetVersion() => AndroidJniNative.Enabled ? AndroidJniNative.GetVersion() : default;
        public static IntPtr FindClass(string name) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call(name, AndroidJniNative.FindClass) : default;
        public static IntPtr FromReflectedMethod(IntPtr refMethod) => AndroidJniNative.Enabled ? AndroidJniNative.FromReflectedMethod(refMethod) : default;
        public static IntPtr FromReflectedField(IntPtr refField) => AndroidJniNative.Enabled ? AndroidJniNative.FromReflectedField(refField) : default;
        public static IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, bool isStatic) => AndroidJniNative.Enabled ? AndroidJniNative.ToReflectedMethod(clazz, methodID, isStatic ? (byte)1 : (byte)0) : default;
        public static IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, bool isStatic) => AndroidJniNative.Enabled ? AndroidJniNative.ToReflectedField(clazz, fieldID, isStatic ? (byte)1 : (byte)0) : default;
        public static IntPtr GetSuperclass(IntPtr clazz) => AndroidJniNative.Enabled ? AndroidJniNative.GetSuperclass(clazz) : default;
        public static bool IsAssignableFrom(IntPtr clazz1, IntPtr clazz2) => AndroidJniNative.Enabled && AndroidJniNative.IsAssignableFrom(clazz1, clazz2) != 0;
        public static int Throw(IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.Throw(obj) : default;
        public static int ThrowNew(IntPtr clazz, string message) => AndroidJniNative.Enabled ? (int)AndroidJniNative.ToUtf8Call(message, p => (IntPtr)AndroidJniNative.ThrowNew(clazz, p)) : default;
        public static IntPtr ExceptionOccurred() => AndroidJniNative.Enabled ? AndroidJniNative.ExceptionOccurred() : default;
        public static void ExceptionDescribe() { if (AndroidJniNative.Enabled) AndroidJniNative.ExceptionDescribe(); }
        public static void ExceptionClear() { if (AndroidJniNative.Enabled) AndroidJniNative.ExceptionClear(); }
        public static void FatalError(string message) { if (AndroidJniNative.Enabled) AndroidJniNative.ToUtf8Call(message, p => { AndroidJniNative.FatalError(p); return IntPtr.Zero; }); }
        public static int PushLocalFrame(int capacity) => AndroidJniNative.Enabled ? AndroidJniNative.PushLocalFrame(capacity) : default;
        public static IntPtr PopLocalFrame(IntPtr ptr) => AndroidJniNative.Enabled ? AndroidJniNative.PopLocalFrame(ptr) : default;
        public static IntPtr NewGlobalRef(IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.NewGlobalRef(obj) : default;
        public static void DeleteGlobalRef(IntPtr obj) { if (AndroidJniNative.Enabled) AndroidJniNative.DeleteGlobalRef(obj); }
        internal static void QueueDeleteGlobalRef(IntPtr obj) { if (AndroidJniNative.Enabled) AndroidJniNative.QueueDeleteGlobalRef(obj); }
        internal static uint GetQueueGlobalRefsCount() => AndroidJniNative.Enabled ? AndroidJniNative.GetQueueGlobalRefsCount() : default;
        internal static void CleanQueueGlobalRefs() { if (AndroidJniNative.Enabled) AndroidJniNative.CleanQueueGlobalRefs(); }
        public static IntPtr NewWeakGlobalRef(IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.NewWeakGlobalRef(obj) : default;
        public static void DeleteWeakGlobalRef(IntPtr obj) { if (AndroidJniNative.Enabled) AndroidJniNative.DeleteWeakGlobalRef(obj); }
        public static IntPtr NewLocalRef(IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.NewLocalRef(obj) : default;
        public static void DeleteLocalRef(IntPtr obj) { if (AndroidJniNative.Enabled) AndroidJniNative.DeleteLocalRef(obj); }
        public static bool IsSameObject(IntPtr obj1, IntPtr obj2) => AndroidJniNative.Enabled && AndroidJniNative.IsSameObject(obj1, obj2) != 0;
        public static int EnsureLocalCapacity(int capacity) => AndroidJniNative.Enabled ? AndroidJniNative.EnsureLocalCapacity(capacity) : default;
        public static IntPtr AllocObject(IntPtr clazz) => AndroidJniNative.Enabled ? AndroidJniNative.AllocObject(clazz) : default;
        public static IntPtr NewObject(IntPtr clazz, IntPtr methodID, jvalue[] args) => NewObject(clazz, methodID, args.AsSpan());
        public static IntPtr NewObject(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.NewObjectA(clazz, methodID, p);
        }
        public static IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.NewObjectA(clazz, methodID, args) : default;
        public static IntPtr GetObjectClass(IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.GetObjectClass(obj) : default;
        public static bool IsInstanceOf(IntPtr obj, IntPtr clazz) => AndroidJniNative.Enabled && AndroidJniNative.IsInstanceOf(obj, clazz) != 0;
        public static IntPtr GetMethodID(IntPtr clazz, string name, string sig) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call2(name, sig, (n, s) => AndroidJniNative.GetMethodID(clazz, n, s)) : default;
        public static IntPtr GetFieldID(IntPtr clazz, string name, string sig) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call2(name, sig, (n, s) => AndroidJniNative.GetFieldID(clazz, n, s)) : default;
        public static IntPtr GetStaticMethodID(IntPtr clazz, string name, string sig) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call2(name, sig, (n, s) => AndroidJniNative.GetStaticMethodID(clazz, n, s)) : default;
        public static IntPtr GetStaticFieldID(IntPtr clazz, string name, string sig) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call2(name, sig, (n, s) => AndroidJniNative.GetStaticFieldID(clazz, n, s)) : default;
        public static IntPtr NewString(string chars)
        {
            if (!AndroidJniNative.Enabled || chars == null) return default;
            fixed (char* p = chars) return AndroidJniNative.NewString((ushort*)p, chars.Length);
        }
        public static IntPtr NewString(char[] chars)
        {
            if (!AndroidJniNative.Enabled || chars == null) return default;
            fixed (char* p = chars) return AndroidJniNative.NewString((ushort*)p, chars.Length);
        }
        public static IntPtr NewStringUTF(string bytes) => AndroidJniNative.Enabled ? AndroidJniNative.ToUtf8Call(bytes, AndroidJniNative.NewStringUTF) : default;
        public static string GetStringChars(IntPtr str) => AndroidJniNative.Enabled ? AndroidJniNative.ReadJStringChars(str) : default;
        public static int GetStringLength(IntPtr str) => AndroidJniNative.Enabled ? AndroidJniNative.GetStringLength(str) : default;
        public static int GetStringUTFLength(IntPtr str) => AndroidJniNative.Enabled ? AndroidJniNative.GetStringUTFLength(str) : default;
        public static string GetStringUTFChars(IntPtr str) => AndroidJniNative.Enabled ? AndroidJniNative.ReadJStringUtf(str) : "";

        // ---- Instance method calls ----
        public static string CallStringMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallStringMethod(obj, methodID, args.AsSpan());
        public static string CallStringMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return CallStringMethodUnsafe(obj, methodID, p);
        }
        public static string CallStringMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jstr = AndroidJniNative.CallObjectMethodA(obj, methodID, args);
            return AndroidJniNative.ReadJStringAndDeleteLocalRef(jstr);
        }
        public static IntPtr CallObjectMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallObjectMethod(obj, methodID, args.AsSpan());
        public static IntPtr CallObjectMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallObjectMethodA(obj, methodID, p);
        }
        public static IntPtr CallObjectMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallObjectMethodA(obj, methodID, args) : default;
        public static int CallIntMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallIntMethod(obj, methodID, args.AsSpan());
        public static int CallIntMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallIntMethodA(obj, methodID, p);
        }
        public static int CallIntMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallIntMethodA(obj, methodID, args) : default;
        public static bool CallBooleanMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallBooleanMethod(obj, methodID, args.AsSpan());
        public static bool CallBooleanMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallBooleanMethodA(obj, methodID, p) != 0;
        }
        public static bool CallBooleanMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled && AndroidJniNative.CallBooleanMethodA(obj, methodID, args) != 0;
        public static short CallShortMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallShortMethod(obj, methodID, args.AsSpan());
        public static short CallShortMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallShortMethodA(obj, methodID, p);
        }
        public static short CallShortMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallShortMethodA(obj, methodID, args) : default;
        [Obsolete("AndroidJNI.CallByteMethod is obsolete. Use AndroidJNI.CallSByteMethod method instead")] public static byte CallByteMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => (byte)CallSByteMethod(obj, methodID, args);
        public static sbyte CallSByteMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallSByteMethod(obj, methodID, args.AsSpan());
        public static sbyte CallSByteMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallByteMethodA(obj, methodID, p);
        }
        public static sbyte CallSByteMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallByteMethodA(obj, methodID, args) : default;
        public static char CallCharMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallCharMethod(obj, methodID, args.AsSpan());
        public static char CallCharMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return (char)AndroidJniNative.CallCharMethodA(obj, methodID, p);
        }
        public static char CallCharMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? (char)AndroidJniNative.CallCharMethodA(obj, methodID, args) : default;
        public static float CallFloatMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallFloatMethod(obj, methodID, args.AsSpan());
        public static float CallFloatMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallFloatMethodA(obj, methodID, p);
        }
        public static float CallFloatMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallFloatMethodA(obj, methodID, args) : default;
        public static double CallDoubleMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallDoubleMethod(obj, methodID, args.AsSpan());
        public static double CallDoubleMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallDoubleMethodA(obj, methodID, p);
        }
        public static double CallDoubleMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallDoubleMethodA(obj, methodID, args) : default;
        public static long CallLongMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallLongMethod(obj, methodID, args.AsSpan());
        public static long CallLongMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallLongMethodA(obj, methodID, p);
        }
        public static long CallLongMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallLongMethodA(obj, methodID, args) : default;
        public static void CallVoidMethod(IntPtr obj, IntPtr methodID, jvalue[] args) => CallVoidMethod(obj, methodID, args.AsSpan());
        public static void CallVoidMethod(IntPtr obj, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return;
            fixed (jvalue* p = args) AndroidJniNative.CallVoidMethodA(obj, methodID, p);
        }
        public static void CallVoidMethodUnsafe(IntPtr obj, IntPtr methodID, jvalue* args) { if (AndroidJniNative.Enabled) AndroidJniNative.CallVoidMethodA(obj, methodID, args); }

        // ---- Instance fields ----
        public static string GetStringField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.ReadJStringAndDeleteLocalRef(AndroidJniNative.GetObjectField(obj, fieldID)) : default;
        public static IntPtr GetObjectField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetObjectField(obj, fieldID) : default;
        public static bool GetBooleanField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled && AndroidJniNative.GetBooleanField(obj, fieldID) != 0;
        [Obsolete("AndroidJNI.GetByteField is obsolete. Use AndroidJNI.GetSByteField method instead")] public static byte GetByteField(IntPtr obj, IntPtr fieldID) => (byte)GetSByteField(obj, fieldID);
        public static sbyte GetSByteField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetByteField(obj, fieldID) : default;
        public static char GetCharField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? (char)AndroidJniNative.GetCharField(obj, fieldID) : default;
        public static short GetShortField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetShortField(obj, fieldID) : default;
        public static int GetIntField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetIntField(obj, fieldID) : default;
        public static long GetLongField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetLongField(obj, fieldID) : default;
        public static float GetFloatField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetFloatField(obj, fieldID) : default;
        public static double GetDoubleField(IntPtr obj, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetDoubleField(obj, fieldID) : default;
        public static void SetStringField(IntPtr obj, IntPtr fieldID, string val)
        {
            if (!AndroidJniNative.Enabled) return;
            IntPtr jstr = NewString(val);
            try { AndroidJniNative.SetObjectField(obj, fieldID, jstr); }
            finally { if (jstr != IntPtr.Zero) DeleteLocalRef(jstr); }
        }
        public static void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetObjectField(obj, fieldID, val); }
        public static void SetBooleanField(IntPtr obj, IntPtr fieldID, bool val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetBooleanField(obj, fieldID, val ? (byte)1 : (byte)0); }
        [Obsolete("AndroidJNI.SetByteField is obsolete. Use AndroidJNI.SetSByteField method instead")] public static void SetByteField(IntPtr obj, IntPtr fieldID, byte val) => SetSByteField(obj, fieldID, (sbyte)val);
        public static void SetSByteField(IntPtr obj, IntPtr fieldID, sbyte val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetByteField(obj, fieldID, val); }
        public static void SetCharField(IntPtr obj, IntPtr fieldID, char val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetCharField(obj, fieldID, val); }
        public static void SetShortField(IntPtr obj, IntPtr fieldID, short val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetShortField(obj, fieldID, val); }
        public static void SetIntField(IntPtr obj, IntPtr fieldID, int val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetIntField(obj, fieldID, val); }
        public static void SetLongField(IntPtr obj, IntPtr fieldID, long val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetLongField(obj, fieldID, val); }
        public static void SetFloatField(IntPtr obj, IntPtr fieldID, float val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetFloatField(obj, fieldID, val); }
        public static void SetDoubleField(IntPtr obj, IntPtr fieldID, double val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetDoubleField(obj, fieldID, val); }

        // ---- Static method calls ----
        public static string CallStaticStringMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticStringMethod(clazz, methodID, args.AsSpan());
        public static string CallStaticStringMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return CallStaticStringMethodUnsafe(clazz, methodID, p);
        }
        public static string CallStaticStringMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jstr = AndroidJniNative.CallStaticObjectMethodA(clazz, methodID, args);
            return AndroidJniNative.ReadJStringAndDeleteLocalRef(jstr);
        }
        public static IntPtr CallStaticObjectMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticObjectMethod(clazz, methodID, args.AsSpan());
        public static IntPtr CallStaticObjectMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticObjectMethodA(clazz, methodID, p);
        }
        public static IntPtr CallStaticObjectMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticObjectMethodA(clazz, methodID, args) : default;
        public static int CallStaticIntMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticIntMethod(clazz, methodID, args.AsSpan());
        public static int CallStaticIntMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticIntMethodA(clazz, methodID, p);
        }
        public static int CallStaticIntMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticIntMethodA(clazz, methodID, args) : default;
        public static bool CallStaticBooleanMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticBooleanMethod(clazz, methodID, args.AsSpan());
        public static bool CallStaticBooleanMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticBooleanMethodA(clazz, methodID, p) != 0;
        }
        public static bool CallStaticBooleanMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled && AndroidJniNative.CallStaticBooleanMethodA(clazz, methodID, args) != 0;
        public static short CallStaticShortMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticShortMethod(clazz, methodID, args.AsSpan());
        public static short CallStaticShortMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticShortMethodA(clazz, methodID, p);
        }
        public static short CallStaticShortMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticShortMethodA(clazz, methodID, args) : default;
        [Obsolete("AndroidJNI.CallStaticByteMethod is obsolete. Use AndroidJNI.CallStaticSByteMethod method instead")] public static byte CallStaticByteMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => (byte)CallStaticSByteMethod(clazz, methodID, args);
        public static sbyte CallStaticSByteMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticSByteMethod(clazz, methodID, args.AsSpan());
        public static sbyte CallStaticSByteMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticByteMethodA(clazz, methodID, p);
        }
        public static sbyte CallStaticSByteMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticByteMethodA(clazz, methodID, args) : default;
        public static char CallStaticCharMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticCharMethod(clazz, methodID, args.AsSpan());
        public static char CallStaticCharMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return (char)AndroidJniNative.CallStaticCharMethodA(clazz, methodID, p);
        }
        public static char CallStaticCharMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? (char)AndroidJniNative.CallStaticCharMethodA(clazz, methodID, args) : default;
        public static float CallStaticFloatMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticFloatMethod(clazz, methodID, args.AsSpan());
        public static float CallStaticFloatMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticFloatMethodA(clazz, methodID, p);
        }
        public static float CallStaticFloatMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticFloatMethodA(clazz, methodID, args) : default;
        public static double CallStaticDoubleMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticDoubleMethod(clazz, methodID, args.AsSpan());
        public static double CallStaticDoubleMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticDoubleMethodA(clazz, methodID, p);
        }
        public static double CallStaticDoubleMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticDoubleMethodA(clazz, methodID, args) : default;
        public static long CallStaticLongMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticLongMethod(clazz, methodID, args.AsSpan());
        public static long CallStaticLongMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return default;
            fixed (jvalue* p = args) return AndroidJniNative.CallStaticLongMethodA(clazz, methodID, p);
        }
        public static long CallStaticLongMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) => AndroidJniNative.Enabled ? AndroidJniNative.CallStaticLongMethodA(clazz, methodID, args) : default;
        public static void CallStaticVoidMethod(IntPtr clazz, IntPtr methodID, jvalue[] args) => CallStaticVoidMethod(clazz, methodID, args.AsSpan());
        public static void CallStaticVoidMethod(IntPtr clazz, IntPtr methodID, Span<jvalue> args)
        {
            if (!AndroidJniNative.Enabled) return;
            fixed (jvalue* p = args) AndroidJniNative.CallStaticVoidMethodA(clazz, methodID, p);
        }
        public static void CallStaticVoidMethodUnsafe(IntPtr clazz, IntPtr methodID, jvalue* args) { if (AndroidJniNative.Enabled) AndroidJniNative.CallStaticVoidMethodA(clazz, methodID, args); }

        // ---- Static fields ----
        public static string GetStaticStringField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.ReadJStringAndDeleteLocalRef(AndroidJniNative.GetStaticObjectField(clazz, fieldID)) : default;
        public static IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticObjectField(clazz, fieldID) : default;
        public static bool GetStaticBooleanField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled && AndroidJniNative.GetStaticBooleanField(clazz, fieldID) != 0;
        [Obsolete("AndroidJNI.GetStaticByteField is obsolete. Use AndroidJNI.GetStaticSByteField method instead")] public static byte GetStaticByteField(IntPtr clazz, IntPtr fieldID) => (byte)GetStaticSByteField(clazz, fieldID);
        public static sbyte GetStaticSByteField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticByteField(clazz, fieldID) : default;
        public static char GetStaticCharField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? (char)AndroidJniNative.GetStaticCharField(clazz, fieldID) : default;
        public static short GetStaticShortField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticShortField(clazz, fieldID) : default;
        public static int GetStaticIntField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticIntField(clazz, fieldID) : default;
        public static long GetStaticLongField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticLongField(clazz, fieldID) : default;
        public static float GetStaticFloatField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticFloatField(clazz, fieldID) : default;
        public static double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID) => AndroidJniNative.Enabled ? AndroidJniNative.GetStaticDoubleField(clazz, fieldID) : default;
        public static void SetStaticStringField(IntPtr clazz, IntPtr fieldID, string val)
        {
            if (!AndroidJniNative.Enabled) return;
            IntPtr jstr = NewString(val);
            try { AndroidJniNative.SetStaticObjectField(clazz, fieldID, jstr); }
            finally { if (jstr != IntPtr.Zero) DeleteLocalRef(jstr); }
        }
        public static void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticObjectField(clazz, fieldID, val); }
        public static void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, bool val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticBooleanField(clazz, fieldID, val ? (byte)1 : (byte)0); }
        [Obsolete("AndroidJNI.SetStaticByteField is obsolete. Use AndroidJNI.SetStaticSByteField method instead")] public static void SetStaticByteField(IntPtr clazz, IntPtr fieldID, byte val) => SetStaticSByteField(clazz, fieldID, (sbyte)val);
        public static void SetStaticSByteField(IntPtr clazz, IntPtr fieldID, sbyte val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticByteField(clazz, fieldID, val); }
        public static void SetStaticCharField(IntPtr clazz, IntPtr fieldID, char val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticCharField(clazz, fieldID, val); }
        public static void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticShortField(clazz, fieldID, val); }
        public static void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticIntField(clazz, fieldID, val); }
        public static void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticLongField(clazz, fieldID, val); }
        public static void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticFloatField(clazz, fieldID, val); }
        public static void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val) { if (AndroidJniNative.Enabled) AndroidJniNative.SetStaticDoubleField(clazz, fieldID, val); }

        // ---- Arrays ----
        public static IntPtr ToBooleanArray(bool[] array)
        {
            if (!AndroidJniNative.Enabled || array == null) return default;
            IntPtr jarr = AndroidJniNative.NewBooleanArray(array.Length);
            if (jarr != IntPtr.Zero && array.Length > 0)
            {
                byte[] tmp = new byte[array.Length];
                for (int i = 0; i < array.Length; i++) tmp[i] = array[i] ? (byte)1 : (byte)0;
                fixed (byte* p = tmp) AndroidJniNative.SetBooleanArrayRegion(jarr, 0, array.Length, p);
            }
            return jarr;
        }
        [Obsolete("AndroidJNI.ToByteArray is obsolete. Use AndroidJNI.ToSByteArray method instead")] public static IntPtr ToByteArray(byte[] array)
        {
            if (!AndroidJniNative.Enabled || array == null) return default;
            fixed (byte* p = array) return ToSByteArray((sbyte*)p, array.Length);
        }
        public static IntPtr ToSByteArray(sbyte[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (sbyte* p = array) return ToSByteArray(p, array.Length); }
        public static IntPtr ToSByteArray(sbyte* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewByteArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetByteArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToCharArray(char[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (char* p = array) return ToCharArray(p, array.Length); }
        public static IntPtr ToCharArray(char* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewCharArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetCharArrayRegion(jarr, 0, length, (ushort*)array);
            return jarr;
        }
        public static IntPtr ToShortArray(short[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (short* p = array) return ToShortArray(p, array.Length); }
        public static IntPtr ToShortArray(short* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewShortArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetShortArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToIntArray(int[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (int* p = array) return ToIntArray(p, array.Length); }
        public static IntPtr ToIntArray(int* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewIntArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetIntArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToLongArray(long[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (long* p = array) return ToLongArray(p, array.Length); }
        public static IntPtr ToLongArray(long* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewLongArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetLongArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToFloatArray(float[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (float* p = array) return ToFloatArray(p, array.Length); }
        public static IntPtr ToFloatArray(float* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewFloatArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetFloatArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToDoubleArray(double[] array) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (double* p = array) return ToDoubleArray(p, array.Length); }
        public static IntPtr ToDoubleArray(double* array, int length)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr jarr = AndroidJniNative.NewDoubleArray(length);
            if (jarr != IntPtr.Zero && array != null && length > 0) AndroidJniNative.SetDoubleArrayRegion(jarr, 0, length, array);
            return jarr;
        }
        public static IntPtr ToObjectArray(IntPtr* array, int length, IntPtr arrayClass)
        {
            if (!AndroidJniNative.Enabled) return default;
            IntPtr cls = arrayClass != IntPtr.Zero ? arrayClass : FindClass("java/lang/Object");
            try
            {
                IntPtr jarr = AndroidJniNative.NewObjectArray(length, cls, IntPtr.Zero);
                if (jarr != IntPtr.Zero && array != null)
                {
                    for (int i = 0; i < length; i++) AndroidJniNative.SetObjectArrayElement(jarr, i, array[i]);
                }
                return jarr;
            }
            finally { if (arrayClass == IntPtr.Zero && cls != IntPtr.Zero) DeleteLocalRef(cls); }
        }
        public static IntPtr ToObjectArray(IntPtr[] array, IntPtr arrayClass) { if (!AndroidJniNative.Enabled || array == null) return default; fixed (IntPtr* p = array) return ToObjectArray(p, array.Length, arrayClass); }
        public static IntPtr ToObjectArray(IntPtr[] array) => ToObjectArray(array, IntPtr.Zero);

        public static bool[] FromBooleanArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new bool[len];
            if (len > 0)
            {
                var tmp = new byte[len];
                fixed (byte* p = tmp) AndroidJniNative.GetBooleanArrayRegion(array, 0, len, p);
                for (int i = 0; i < len; i++) res[i] = tmp[i] != 0;
            }
            return res;
        }
        [Obsolete("AndroidJNI.FromByteArray is obsolete. Use AndroidJNI.FromSByteArray method instead")] public static byte[] FromByteArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new byte[len];
            if (len > 0) fixed (byte* p = res) AndroidJniNative.GetByteArrayRegion(array, 0, len, (sbyte*)p);
            return res;
        }
        public static sbyte[] FromSByteArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new sbyte[len];
            if (len > 0) fixed (sbyte* p = res) AndroidJniNative.GetByteArrayRegion(array, 0, len, p);
            return res;
        }
        public static char[] FromCharArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new char[len];
            if (len > 0) fixed (char* p = res) AndroidJniNative.GetCharArrayRegion(array, 0, len, (ushort*)p);
            return res;
        }
        public static short[] FromShortArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new short[len];
            if (len > 0) fixed (short* p = res) AndroidJniNative.GetShortArrayRegion(array, 0, len, p);
            return res;
        }
        public static int[] FromIntArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new int[len];
            if (len > 0) fixed (int* p = res) AndroidJniNative.GetIntArrayRegion(array, 0, len, p);
            return res;
        }
        public static long[] FromLongArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new long[len];
            if (len > 0) fixed (long* p = res) AndroidJniNative.GetLongArrayRegion(array, 0, len, p);
            return res;
        }
        public static float[] FromFloatArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new float[len];
            if (len > 0) fixed (float* p = res) AndroidJniNative.GetFloatArrayRegion(array, 0, len, p);
            return res;
        }
        public static double[] FromDoubleArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new double[len];
            if (len > 0) fixed (double* p = res) AndroidJniNative.GetDoubleArrayRegion(array, 0, len, p);
            return res;
        }
        public static IntPtr[] FromObjectArray(IntPtr array)
        {
            if (!AndroidJniNative.Enabled || array == IntPtr.Zero) return null;
            int len = AndroidJniNative.GetArrayLength(array);
            var res = new IntPtr[len];
            for (int i = 0; i < len; i++) res[i] = AndroidJniNative.GetObjectArrayElement(array, i);
            return res;
        }

        public static int GetArrayLength(IntPtr array) => AndroidJniNative.Enabled ? AndroidJniNative.GetArrayLength(array) : default;
        public static IntPtr NewBooleanArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewBooleanArray(size) : default;
        [Obsolete("AndroidJNI.NewByteArray is obsolete. Use AndroidJNI.NewSByteArray method instead")] public static IntPtr NewByteArray(int size) => NewSByteArray(size);
        public static IntPtr NewSByteArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewByteArray(size) : default;
        public static IntPtr NewCharArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewCharArray(size) : default;
        public static IntPtr NewShortArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewShortArray(size) : default;
        public static IntPtr NewIntArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewIntArray(size) : default;
        public static IntPtr NewLongArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewLongArray(size) : default;
        public static IntPtr NewFloatArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewFloatArray(size) : default;
        public static IntPtr NewDoubleArray(int size) => AndroidJniNative.Enabled ? AndroidJniNative.NewDoubleArray(size) : default;
        public static IntPtr NewObjectArray(int size, IntPtr clazz, IntPtr obj) => AndroidJniNative.Enabled ? AndroidJniNative.NewObjectArray(size, clazz, obj) : default;

        public static bool GetBooleanArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; byte v = 0; AndroidJniNative.GetBooleanArrayRegion(array, index, 1, &v); return v != 0; }
        [Obsolete("AndroidJNI.GetByteArrayElement is obsolete. Use AndroidJNI.GetSByteArrayElement method instead")] public static byte GetByteArrayElement(IntPtr array, int index) => (byte)GetSByteArrayElement(array, index);
        public static sbyte GetSByteArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; sbyte v = 0; AndroidJniNative.GetByteArrayRegion(array, index, 1, &v); return v; }
        public static char GetCharArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; ushort v = 0; AndroidJniNative.GetCharArrayRegion(array, index, 1, &v); return (char)v; }
        public static short GetShortArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; short v = 0; AndroidJniNative.GetShortArrayRegion(array, index, 1, &v); return v; }
        public static int GetIntArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; int v = 0; AndroidJniNative.GetIntArrayRegion(array, index, 1, &v); return v; }
        public static long GetLongArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; long v = 0; AndroidJniNative.GetLongArrayRegion(array, index, 1, &v); return v; }
        public static float GetFloatArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; float v = 0; AndroidJniNative.GetFloatArrayRegion(array, index, 1, &v); return v; }
        public static double GetDoubleArrayElement(IntPtr array, int index) { if (!AndroidJniNative.Enabled) return default; double v = 0; AndroidJniNative.GetDoubleArrayRegion(array, index, 1, &v); return v; }
        public static IntPtr GetObjectArrayElement(IntPtr array, int index) => AndroidJniNative.Enabled ? AndroidJniNative.GetObjectArrayElement(array, index) : default;

        [Obsolete("AndroidJNI.SetBooleanArrayElement(IntPtr, int, byte) is obsolete. Use AndroidJNI.SetBooleanArrayElement(IntPtr, int, bool) method instead")] public static void SetBooleanArrayElement(IntPtr array, int index, byte val) => SetBooleanArrayElement(array, index, val != 0);
        public static void SetBooleanArrayElement(IntPtr array, int index, bool val) { if (!AndroidJniNative.Enabled) return; byte v = val ? (byte)1 : (byte)0; AndroidJniNative.SetBooleanArrayRegion(array, index, 1, &v); }
        [Obsolete("AndroidJNI.SetByteArrayElement is obsolete. Use AndroidJNI.SetSByteArrayElement method instead")] public static void SetByteArrayElement(IntPtr array, int index, sbyte val) => SetSByteArrayElement(array, index, val);
        public static void SetSByteArrayElement(IntPtr array, int index, sbyte val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetByteArrayRegion(array, index, 1, &val); }
        public static void SetCharArrayElement(IntPtr array, int index, char val) { if (!AndroidJniNative.Enabled) return; ushort v = val; AndroidJniNative.SetCharArrayRegion(array, index, 1, &v); }
        public static void SetShortArrayElement(IntPtr array, int index, short val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetShortArrayRegion(array, index, 1, &val); }
        public static void SetIntArrayElement(IntPtr array, int index, int val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetIntArrayRegion(array, index, 1, &val); }
        public static void SetLongArrayElement(IntPtr array, int index, long val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetLongArrayRegion(array, index, 1, &val); }
        public static void SetFloatArrayElement(IntPtr array, int index, float val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetFloatArrayRegion(array, index, 1, &val); }
        public static void SetDoubleArrayElement(IntPtr array, int index, double val) { if (!AndroidJniNative.Enabled) return; AndroidJniNative.SetDoubleArrayRegion(array, index, 1, &val); }
        public static void SetObjectArrayElement(IntPtr array, int index, IntPtr obj) { if (AndroidJniNative.Enabled) AndroidJniNative.SetObjectArrayElement(array, index, obj); }

        public static IntPtr NewDirectByteBuffer(byte* buffer, long capacity) => AndroidJniNative.Enabled ? AndroidJniNative.NewDirectByteBuffer(buffer, capacity) : default;
        public static IntPtr NewDirectByteBuffer(NativeArray<byte> buffer) => AndroidJniNative.Enabled ? AndroidJniNative.NewDirectByteBuffer(NativeArrayUnsafeUtility.GetUnsafePtr(buffer), buffer.Length) : default;
        public static IntPtr NewDirectByteBuffer(NativeArray<sbyte> buffer) => AndroidJniNative.Enabled ? AndroidJniNative.NewDirectByteBuffer(NativeArrayUnsafeUtility.GetUnsafePtr(buffer), buffer.Length) : default;
        public static sbyte* GetDirectBufferAddress(IntPtr buffer) => AndroidJniNative.Enabled ? AndroidJniNative.GetDirectBufferAddress(buffer) : default;
        public static long GetDirectBufferCapacity(IntPtr buffer) => AndroidJniNative.Enabled ? AndroidJniNative.GetDirectBufferCapacity(buffer) : default;
        public static NativeArray<byte> GetDirectByteBuffer(IntPtr buffer)
        {
            if (!AndroidJniNative.Enabled || buffer == IntPtr.Zero) return default;
            var addr = AndroidJniNative.GetDirectBufferAddress(buffer);
            var cap = AndroidJniNative.GetDirectBufferCapacity(buffer);
            if (addr == null || cap <= 0) return default;
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<byte>(addr, (int)cap, Allocator.None);
        }
        public static NativeArray<sbyte> GetDirectSByteBuffer(IntPtr buffer)
        {
            if (!AndroidJniNative.Enabled || buffer == IntPtr.Zero) return default;
            var addr = AndroidJniNative.GetDirectBufferAddress(buffer);
            var cap = AndroidJniNative.GetDirectBufferCapacity(buffer);
            if (addr == null || cap <= 0) return default;
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<sbyte>(addr, (int)cap, Allocator.None);
        }
        public static int RegisterNatives(IntPtr clazz, JNINativeMethod[] methods) => default;
        public static int UnregisterNatives(IntPtr clazz) => AndroidJniNative.Enabled ? AndroidJniNative.UnregisterNatives(clazz) : default;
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
