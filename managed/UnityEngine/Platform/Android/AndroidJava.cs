// The Java wrappers (AndroidJavaObject, AndroidJavaClass, AndroidJavaProxy) and AndroidJNIHelper,
// layered on AndroidJNI the way Unity layers them. In the Editor on a desktop the JNI answers
// nothing (see AndroidJNI.cs), so the wrappers behave as the Editor's do: objects construct around
// null handles, calls return their type's default, field lookups fail with Unity's message.
using System;
using System.Reflection;
using System.Text;

namespace UnityEngine
{
    internal partial class GlobalJavaObjectRef
    {
        bool m_Disposed;
        protected IntPtr m_jobject;

        public GlobalJavaObjectRef(IntPtr jobject)
        {
            m_jobject = jobject == IntPtr.Zero ? IntPtr.Zero : AndroidJNI.NewGlobalRef(jobject);
        }

        ~GlobalJavaObjectRef() => Dispose();

        public static implicit operator IntPtr(GlobalJavaObjectRef obj) => obj.m_jobject;

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            if (m_jobject != IntPtr.Zero) AndroidJNI.DeleteGlobalRef(m_jobject);
        }
    }

    public partial class AndroidJavaObject : IDisposable
    {
        static readonly object[] s_NoArgs = new object[0];
        bool m_Disposed;
        internal GlobalJavaObjectRef m_jobject;
        internal GlobalJavaObjectRef m_jclass;

        public AndroidJavaObject(string className, string[] args) : this() => _AndroidJavaObject(className, (object[])args);
        public AndroidJavaObject(string className, AndroidJavaObject[] args) : this() => _AndroidJavaObject(className, (object[])args);
        public AndroidJavaObject(string className, AndroidJavaClass[] args) : this() => _AndroidJavaObject(className, (object[])args);
        public AndroidJavaObject(string className, AndroidJavaProxy[] args) : this() => _AndroidJavaObject(className, (object[])args);
        public AndroidJavaObject(string className, AndroidJavaRunnable[] args) : this() => _AndroidJavaObject(className, (object[])args);
        public AndroidJavaObject(string className, params object[] args) : this() => _AndroidJavaObject(className, args);

        public AndroidJavaObject(IntPtr jobject) : this()
        {
            if (jobject == IntPtr.Zero) throw new Exception("JNI: Init'd AndroidJavaObject with null ptr!");
            IntPtr jclass = AndroidJNISafe.GetObjectClass(jobject);
            m_jobject = new GlobalJavaObjectRef(jobject);
            m_jclass = new GlobalJavaObjectRef(jclass);
            AndroidJNISafe.DeleteLocalRef(jclass);
        }

        public AndroidJavaObject(IntPtr clazz, IntPtr constructorID, params object[] args) : this()
        {
            if (clazz == IntPtr.Zero) throw new Exception("JNI: Init'd AndroidJavaObject with null ptr!");
            m_jclass = new GlobalJavaObjectRef(clazz);
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args ?? s_NoArgs);
            try
            {
                IntPtr jobject = AndroidJNISafe.NewObject(clazz, constructorID, jniArgs);
                m_jobject = new GlobalJavaObjectRef(jobject);
                AndroidJNISafe.DeleteLocalRef(jobject);
            }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args ?? s_NoArgs, jniArgs); }
        }

        internal AndroidJavaObject() { }

        ~AndroidJavaObject() => Dispose(true);

        void _AndroidJavaObject(string className, params object[] args)
        {
            DebugPrint("Creating AndroidJavaObject from " + className);
            args ??= s_NoArgs;
            IntPtr jclass = AndroidJNISafe.FindClass(className.Replace('.', '/'));
            m_jclass = new GlobalJavaObjectRef(jclass);
            AndroidJNISafe.DeleteLocalRef(jclass);
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args);
            try
            {
                IntPtr constructorID = AndroidJNIHelper.GetConstructorID(m_jclass, args);
                IntPtr jobject = AndroidJNISafe.NewObject(m_jclass, constructorID, jniArgs);
                m_jobject = new GlobalJavaObjectRef(jobject);
                AndroidJNISafe.DeleteLocalRef(jobject);
            }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args, jniArgs); }
        }

        public void Dispose()
        {
            Dispose(true);
            GC.SuppressFinalize(this);
        }

        protected virtual void Dispose(bool disposing)
        {
            if (m_Disposed) return;
            m_Disposed = true;
            m_jobject?.Dispose();
            m_jobject = null;
            m_jclass?.Dispose();
            m_jclass = null;
        }

        public void Call<T>(string methodName, T[] args) => _Call(methodName, new object[] { args });
        public void Call<T>(IntPtr methodID, T[] args) => _Call(methodID, new object[] { args });
        public void Call(string methodName, params object[] args) => _Call(methodName, args);
        public void Call(IntPtr methodID, params object[] args) => _Call(methodID, args);
        public void CallStatic<T>(string methodName, T[] args) => _CallStatic(methodName, new object[] { args });
        public void CallStatic<T>(IntPtr methodID, T[] args) => _CallStatic(methodID, new object[] { args });
        public void CallStatic(string methodName, params object[] args) => _CallStatic(methodName, args);
        public void CallStatic(IntPtr methodID, params object[] args) => _CallStatic(methodID, args);
        public FieldType Get<FieldType>(string fieldName) => _Get<FieldType>(fieldName);
        public FieldType Get<FieldType>(IntPtr fieldID) => _Get<FieldType>(fieldID);
        public void Set<FieldType>(string fieldName, FieldType val) => _Set(fieldName, val);
        public void Set<FieldType>(IntPtr fieldID, FieldType val) => _Set(fieldID, val);
        public FieldType GetStatic<FieldType>(string fieldName) => _GetStatic<FieldType>(fieldName);
        public FieldType GetStatic<FieldType>(IntPtr fieldID) => _GetStatic<FieldType>(fieldID);
        public void SetStatic<FieldType>(string fieldName, FieldType val) => _SetStatic(fieldName, val);
        public void SetStatic<FieldType>(IntPtr fieldID, FieldType val) => _SetStatic(fieldID, val);
        public IntPtr GetRawObject() => _GetRawObject();
        public IntPtr GetRawClass() => _GetRawClass();

        public AndroidJavaObject CloneReference()
        {
            if (m_jclass == null) throw new Exception("Cannot clone a disposed reference");
            var clone = new AndroidJavaObject { m_jclass = new GlobalJavaObjectRef(m_jclass) };
            if (m_jobject != null) clone.m_jobject = new GlobalJavaObjectRef(m_jobject);
            return clone;
        }

        public ReturnType Call<ReturnType, T>(string methodName, T[] args) => _Call<ReturnType>(methodName, new object[] { args });
        public ReturnType Call<ReturnType, T>(IntPtr methodID, T[] args) => _Call<ReturnType>(methodID, new object[] { args });
        public ReturnType Call<ReturnType>(string methodName, params object[] args) => _Call<ReturnType>(methodName, args);
        public ReturnType Call<ReturnType>(IntPtr methodID, params object[] args) => _Call<ReturnType>(methodID, args);
        public ReturnType CallStatic<ReturnType, T>(string methodName, T[] args) => _CallStatic<ReturnType>(methodName, new object[] { args });
        public ReturnType CallStatic<ReturnType, T>(IntPtr methodID, T[] args) => _CallStatic<ReturnType>(methodID, new object[] { args });
        public ReturnType CallStatic<ReturnType>(string methodName, params object[] args) => _CallStatic<ReturnType>(methodName, args);
        public ReturnType CallStatic<ReturnType>(IntPtr methodID, params object[] args) => _CallStatic<ReturnType>(methodID, args);

        /// <summary>Unity's trace of JNI calls when <see cref="AndroidJNIHelper.debug"/> is on; the
        /// Editor prints nothing.</summary>
        [Unbound.EditorFaithful("the Editor prints no JNI trace")]
        protected void DebugPrint(string msg) { }

        [Unbound.EditorFaithful("the Editor prints no JNI trace")]
        protected void DebugPrint(string call, string methodName, string signature, object[] args) { }

        protected void _Call(string methodName, params object[] args)
        {
            args ??= s_NoArgs;
            IntPtr methodID = AndroidJNIHelper.GetMethodID(m_jclass, methodName, args, false);
            _Call(methodID, args);
        }

        protected void _Call(IntPtr methodID, params object[] args)
        {
            args ??= s_NoArgs;
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args);
            try { AndroidJNISafe.CallVoidMethod(m_jobject, methodID, jniArgs); }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args, jniArgs); }
        }

        protected ReturnType _Call<ReturnType>(string methodName, params object[] args)
        {
            args ??= s_NoArgs;
            IntPtr methodID = AndroidJNIHelper.GetMethodID<ReturnType>(m_jclass, methodName, args, false);
            return _Call<ReturnType>(methodID, args);
        }

        protected ReturnType _Call<ReturnType>(IntPtr methodID, params object[] args)
        {
            args ??= s_NoArgs;
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args);
            try { return JavaCall.Invoke<ReturnType>(m_jobject, methodID, jniArgs, false); }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args, jniArgs); }
        }

        protected FieldType _Get<FieldType>(string fieldName) =>
            _Get<FieldType>(AndroidJNIHelper.GetFieldID<FieldType>(m_jclass, fieldName, false));

        protected FieldType _Get<FieldType>(IntPtr fieldID) => JavaCall.GetField<FieldType>(m_jobject, fieldID, false);

        protected void _Set<FieldType>(string fieldName, FieldType val) =>
            _Set(AndroidJNIHelper.GetFieldID<FieldType>(m_jclass, fieldName, false), val);

        protected void _Set<FieldType>(IntPtr fieldID, FieldType val) => JavaCall.SetField(m_jobject, fieldID, val, false);

        protected void _CallStatic(string methodName, params object[] args)
        {
            args ??= s_NoArgs;
            IntPtr methodID = AndroidJNIHelper.GetMethodID(m_jclass, methodName, args, true);
            _CallStatic(methodID, args);
        }

        protected void _CallStatic(IntPtr methodID, params object[] args)
        {
            args ??= s_NoArgs;
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args);
            try { AndroidJNISafe.CallStaticVoidMethod(m_jclass, methodID, jniArgs); }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args, jniArgs); }
        }

        protected ReturnType _CallStatic<ReturnType>(string methodName, params object[] args)
        {
            args ??= s_NoArgs;
            IntPtr methodID = AndroidJNIHelper.GetMethodID<ReturnType>(m_jclass, methodName, args, true);
            return _CallStatic<ReturnType>(methodID, args);
        }

        protected ReturnType _CallStatic<ReturnType>(IntPtr methodID, params object[] args)
        {
            args ??= s_NoArgs;
            jvalue[] jniArgs = AndroidJNIHelper.CreateJNIArgArray(args);
            try { return JavaCall.Invoke<ReturnType>(m_jclass, methodID, jniArgs, true); }
            finally { AndroidJNIHelper.DeleteJNIArgArray(args, jniArgs); }
        }

        protected FieldType _GetStatic<FieldType>(string fieldName) =>
            _GetStatic<FieldType>(AndroidJNIHelper.GetFieldID<FieldType>(m_jclass, fieldName, true));

        protected FieldType _GetStatic<FieldType>(IntPtr fieldID) => JavaCall.GetField<FieldType>(m_jclass, fieldID, true);

        protected void _SetStatic<FieldType>(string fieldName, FieldType val) =>
            _SetStatic(AndroidJNIHelper.GetFieldID<FieldType>(m_jclass, fieldName, true), val);

        protected void _SetStatic<FieldType>(IntPtr fieldID, FieldType val) => JavaCall.SetField(m_jclass, fieldID, val, true);

        internal static AndroidJavaObject AndroidJavaObjectDeleteLocalRef(IntPtr jobject)
        {
            try { return new AndroidJavaObject(jobject); }
            finally { AndroidJNISafe.DeleteLocalRef(jobject); }
        }

        internal static AndroidJavaClass AndroidJavaClassDeleteLocalRef(IntPtr jclass)
        {
            try { return new AndroidJavaClass(jclass); }
            finally { AndroidJNISafe.DeleteLocalRef(jclass); }
        }

        internal static ReturnType FromJavaArrayDeleteLocalRef<ReturnType>(IntPtr jobject)
        {
            try { return FromJavaArray<ReturnType>(jobject); }
            finally { AndroidJNISafe.DeleteLocalRef(jobject); }
        }

        internal static ReturnType FromJavaArray<ReturnType>(IntPtr jobject) =>
            jobject == IntPtr.Zero ? default : AndroidJNIHelper.ConvertFromJNIArray<ReturnType>(jobject);

        protected IntPtr _GetRawObject() => m_jobject;
        protected IntPtr _GetRawClass() => m_jclass;
    }

    public partial class AndroidJavaClass : AndroidJavaObject
    {
        public AndroidJavaClass(string className)
        {
            DebugPrint("Creating AndroidJavaClass from " + className);
            IntPtr jclass = AndroidJNISafe.FindClass(className.Replace('.', '/'));
            m_jclass = new GlobalJavaObjectRef(jclass);
            m_jobject = new GlobalJavaObjectRef(IntPtr.Zero);
            AndroidJNISafe.DeleteLocalRef(jclass);
        }

        internal AndroidJavaClass(IntPtr jclass)
        {
            if (jclass == IntPtr.Zero) throw new Exception("JNI: Init'd AndroidJavaClass with null ptr!");
            m_jclass = new GlobalJavaObjectRef(jclass);
            m_jobject = new GlobalJavaObjectRef(IntPtr.Zero);
        }
    }

    public sealed partial class AndroidJavaException : Exception
    {
        readonly string m_JavaStackTrace;

        internal AndroidJavaException(string message, string javaStackTrace) : base(message) => m_JavaStackTrace = javaStackTrace;

        public override string StackTrace => m_JavaStackTrace + base.StackTrace;
    }

    public partial class AndroidJavaProxy
    {
        public readonly AndroidJavaClass javaInterface;
        internal IntPtr proxyObject;

        public AndroidJavaProxy(string javaInterface) : this(new AndroidJavaClass(javaInterface)) { }

        public AndroidJavaProxy(AndroidJavaClass javaInterface) => this.javaInterface = javaInterface;

        ~AndroidJavaProxy()
        {
            if (proxyObject != IntPtr.Zero) AndroidJNI.DeleteWeakGlobalRef(proxyObject);
        }

        /// <summary>Runs the C# method of this name whose parameters fit the arguments; a missing
        /// method answers null (Unity reports it to the Java caller as an exception).</summary>
        public virtual AndroidJavaObject Invoke(string methodName, object[] args)
        {
            args ??= Array.Empty<object>();
            Exception error = null;
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;
            var argTypes = new Type[args.Length];
            for (int i = 0; i < args.Length; i++) argTypes[i] = args[i] == null ? typeof(AndroidJavaObject) : args[i].GetType();
            try
            {
                MethodInfo method = GetType().GetMethod(methodName, flags, null, argTypes, null);
                object[] invokeArgs = args;
                if (method == null)
                    method = FindCompatibleProxyMethod(GetType(), methodName, flags, args, out invokeArgs);
                if (method != null) return JavaCall.Box(method.Invoke(this, invokeArgs));
            }
            catch (TargetInvocationException invocationError) { error = invocationError.InnerException; }
            catch (Exception invocationError) { error = invocationError; }
            var names = new string[args.Length];
            for (int i = 0; i < argTypes.Length; i++) names[i] = argTypes[i].ToString();
            if (error != null)
                throw new TargetInvocationException(GetType() + "." + methodName + "(" + string.Join(",", names) + ")", error);
            return null;
        }

        static MethodInfo FindCompatibleProxyMethod(Type proxyType, string methodName, BindingFlags flags, object[] args, out object[] convertedArgs)
        {
            convertedArgs = args;
            foreach (MethodInfo candidate in proxyType.GetMethods(flags))
            {
                if (candidate.Name != methodName) continue;
                ParameterInfo[] parameters = candidate.GetParameters();
                if (parameters.Length != args.Length) continue;
                bool match = true;
                object[] adapted = null;
                for (int i = 0; i < parameters.Length; i++)
                {
                    Type paramType = parameters[i].ParameterType;
                    object arg = args[i];
                    if (arg == null)
                    {
                        if (paramType.IsValueType && Nullable.GetUnderlyingType(paramType) == null) { match = false; break; }
                        continue;
                    }
                    if (paramType.IsInstanceOfType(arg)) continue;
                    if (paramType == typeof(byte) && arg is sbyte sb)
                    {
                        adapted ??= (object[])args.Clone();
                        adapted[i] = unchecked((byte)sb);
                        continue;
                    }
                    if (paramType == typeof(sbyte) && arg is byte b)
                    {
                        adapted ??= (object[])args.Clone();
                        adapted[i] = unchecked((sbyte)b);
                        continue;
                    }
                    match = false;
                    break;
                }
                if (match)
                {
                    convertedArgs = adapted ?? args;
                    return candidate;
                }
            }
            return null;
        }

        public virtual AndroidJavaObject Invoke(string methodName, AndroidJavaObject[] javaArgs)
        {
            javaArgs ??= Array.Empty<AndroidJavaObject>();
            var args = new object[javaArgs.Length];
            for (int i = 0; i < javaArgs.Length; i++) args[i] = JavaCall.Unbox(javaArgs[i]);
            return Invoke(methodName, args);
        }

        public virtual IntPtr Invoke(string methodName, IntPtr javaArgs)
        {
            int length = javaArgs == IntPtr.Zero ? 0 : AndroidJNI.GetArrayLength(javaArgs);
            var args = new AndroidJavaObject[length];
            for (int i = 0; i < length; i++)
            {
                IntPtr element = AndroidJNI.GetObjectArrayElement(javaArgs, i);
                args[i] = element == IntPtr.Zero ? null : AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(element);
            }
            using (AndroidJavaObject result = Invoke(methodName, args))
                return result == null ? IntPtr.Zero : AndroidJNI.NewLocalRef(result.GetRawObject());
        }

        public virtual bool equals(AndroidJavaObject obj) =>
            AndroidJNI.IsSameObject(proxyObject, obj == null ? IntPtr.Zero : obj.GetRawObject());

        public virtual int hashCode()
        {
            if (!AndroidBridge.IsActive)
                return AndroidJNI.CallStaticIntMethod(IntPtr.Zero, IntPtr.Zero, new jvalue[1]);
            IntPtr sysCls = AndroidJNI.FindClass("java/lang/System");
            if (sysCls == IntPtr.Zero) return 0;
            try
            {
                IntPtr mid = AndroidJNI.GetStaticMethodID(sysCls, "identityHashCode", "(Ljava/lang/Object;)I");
                if (mid == IntPtr.Zero) return 0;
                var args = new jvalue[1];
                args[0].l = GetRawProxy();
                return AndroidJNI.CallStaticIntMethod(sysCls, mid, args);
            }
            finally { AndroidJNISafe.DeleteLocalRef(sysCls); }
        }

        public virtual string toString() => ToString() + " <c# proxy java object>";

        internal AndroidJavaObject GetProxyObject() => new AndroidJavaObject(GetRawProxy());

        internal IntPtr GetRawProxy()
        {
            if (proxyObject == IntPtr.Zero) proxyObject = AndroidJNIHelper.CreateJavaProxy(this);
            return proxyObject;
        }
    }

    internal partial class AndroidJavaRunnableProxy : AndroidJavaProxy
    {
        readonly AndroidJavaRunnable m_Runnable;

        public AndroidJavaRunnableProxy(AndroidJavaRunnable runnable) : base("java/lang/Runnable") => m_Runnable = runnable;

        public void run() => m_Runnable();

        public override IntPtr Invoke(string methodName, IntPtr javaArgs)
        {
            if (methodName == "run") { run(); return IntPtr.Zero; }
            return base.Invoke(methodName, javaArgs);
        }
    }

    /// <summary>AndroidJNI calls that turn a pending Java exception into a C# one.</summary>
    internal partial class AndroidJNISafe
    {
        public static void CheckException()
        {
            IntPtr jthrowable = AndroidJNI.ExceptionOccurred();
            if (jthrowable == IntPtr.Zero) return;
            AndroidJNI.ExceptionClear();
            string message = "java.lang.Throwable";
            string stackTrace = "";
            try
            {
                IntPtr cls = AndroidJNI.GetObjectClass(jthrowable);
                if (cls != IntPtr.Zero)
                {
                    try
                    {
                        IntPtr toStringMid = AndroidJNI.GetMethodID(cls, "toString", "()Ljava/lang/String;");
                        if (toStringMid != IntPtr.Zero)
                        {
                            string s = AndroidJNI.CallStringMethod(jthrowable, toStringMid, Array.Empty<jvalue>());
                            if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
                            else if (!string.IsNullOrEmpty(s)) message = s;
                        }
                        IntPtr getStackMid = AndroidJNI.GetMethodID(cls, "getStackTrace", "()[Ljava/lang/StackTraceElement;");
                        if (getStackMid != IntPtr.Zero)
                        {
                            IntPtr frames = AndroidJNI.CallObjectMethod(jthrowable, getStackMid, Array.Empty<jvalue>());
                            if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero)
                            {
                                AndroidJNI.ExceptionClear();
                            }
                            else if (frames != IntPtr.Zero)
                            {
                                try
                                {
                                    int count = AndroidJNI.GetArrayLength(frames);
                                    if (count > 0)
                                    {
                                        var sb = new StringBuilder();
                                        IntPtr elemCls = AndroidJNI.FindClass("java/lang/StackTraceElement");
                                        IntPtr elemToStr = elemCls != IntPtr.Zero
                                            ? AndroidJNI.GetMethodID(elemCls, "toString", "()Ljava/lang/String;")
                                            : IntPtr.Zero;
                                        try
                                        {
                                            for (int i = 0; i < count; i++)
                                            {
                                                IntPtr frame = AndroidJNI.GetObjectArrayElement(frames, i);
                                                if (frame == IntPtr.Zero) continue;
                                                try
                                                {
                                                    if (elemToStr != IntPtr.Zero)
                                                    {
                                                        string line = AndroidJNI.CallStringMethod(frame, elemToStr, Array.Empty<jvalue>());
                                                        if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
                                                        else if (!string.IsNullOrEmpty(line)) sb.Append("\tat ").AppendLine(line);
                                                    }
                                                }
                                                finally { AndroidJNI.DeleteLocalRef(frame); }
                                            }
                                        }
                                        finally { if (elemCls != IntPtr.Zero) AndroidJNI.DeleteLocalRef(elemCls); }
                                        stackTrace = sb.ToString();
                                    }
                                }
                                finally { AndroidJNI.DeleteLocalRef(frames); }
                            }
                        }
                    }
                    finally { AndroidJNI.DeleteLocalRef(cls); }
                }
            }
            catch
            {
                if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
            }
            finally
            {
                AndroidJNI.DeleteLocalRef(jthrowable);
            }
            throw new AndroidJavaException(message, stackTrace);
        }

        public static void DeleteLocalRef(IntPtr localref)
        {
            if (localref != IntPtr.Zero) AndroidJNI.DeleteLocalRef(localref);
        }

        public static IntPtr FindClass(string name)
        {
            try { return AndroidJNI.FindClass(name); }
            finally { CheckException(); }
        }

        public static IntPtr GetObjectClass(IntPtr ptr)
        {
            try { return AndroidJNI.GetObjectClass(ptr); }
            finally { CheckException(); }
        }

        public static IntPtr NewObject(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            try { return AndroidJNI.NewObject(clazz, methodID, args); }
            finally { CheckException(); }
        }

        public static void CallVoidMethod(IntPtr obj, IntPtr methodID, jvalue[] args)
        {
            try { AndroidJNI.CallVoidMethod(obj, methodID, args); }
            finally { CheckException(); }
        }

        public static void CallStaticVoidMethod(IntPtr clazz, IntPtr methodID, jvalue[] args)
        {
            try { AndroidJNI.CallStaticVoidMethod(clazz, methodID, args); }
            finally { CheckException(); }
        }
    }

    /// <summary>The typed JNI calls behind <c>Call&lt;T&gt;</c>, <c>Get&lt;T&gt;</c> and
    /// <c>Set&lt;T&gt;</c>: primitives, strings, Java objects and classes, and arrays.</summary>
    static class JavaCall
    {
        static Exception Unsupported(Type t) => new Exception("JNI: Unknown generic argument type '" + t + "'");

        static ReturnType Checked<ReturnType>(ReturnType value)
        {
            AndroidJNISafe.CheckException();
            return value;
        }

        public static ReturnType Invoke<ReturnType>(IntPtr target, IntPtr methodID, jvalue[] args, bool isStatic)
        {
            Type t = typeof(ReturnType);
            object result;
            if (t == typeof(int)) result = isStatic ? AndroidJNI.CallStaticIntMethod(target, methodID, args) : AndroidJNI.CallIntMethod(target, methodID, args);
            else if (t == typeof(bool)) result = isStatic ? AndroidJNI.CallStaticBooleanMethod(target, methodID, args) : AndroidJNI.CallBooleanMethod(target, methodID, args);
            else if (t == typeof(sbyte)) result = isStatic ? AndroidJNI.CallStaticSByteMethod(target, methodID, args) : AndroidJNI.CallSByteMethod(target, methodID, args);
            else if (t == typeof(byte)) result = unchecked((byte)(isStatic ? AndroidJNI.CallStaticSByteMethod(target, methodID, args) : AndroidJNI.CallSByteMethod(target, methodID, args)));
            else if (t == typeof(short)) result = isStatic ? AndroidJNI.CallStaticShortMethod(target, methodID, args) : AndroidJNI.CallShortMethod(target, methodID, args);
            else if (t == typeof(long)) result = isStatic ? AndroidJNI.CallStaticLongMethod(target, methodID, args) : AndroidJNI.CallLongMethod(target, methodID, args);
            else if (t == typeof(float)) result = isStatic ? AndroidJNI.CallStaticFloatMethod(target, methodID, args) : AndroidJNI.CallFloatMethod(target, methodID, args);
            else if (t == typeof(double)) result = isStatic ? AndroidJNI.CallStaticDoubleMethod(target, methodID, args) : AndroidJNI.CallDoubleMethod(target, methodID, args);
            else if (t == typeof(char)) result = isStatic ? AndroidJNI.CallStaticCharMethod(target, methodID, args) : AndroidJNI.CallCharMethod(target, methodID, args);
            else if (t == typeof(string)) result = isStatic ? AndroidJNI.CallStaticStringMethod(target, methodID, args) : AndroidJNI.CallStringMethod(target, methodID, args);
            else
            {
                IntPtr jobject = isStatic ? AndroidJNI.CallStaticObjectMethod(target, methodID, args) : AndroidJNI.CallObjectMethod(target, methodID, args);
                AndroidJNISafe.CheckException();
                return FromObject<ReturnType>(jobject);
            }
            return Checked((ReturnType)result);
        }

        public static FieldType GetField<FieldType>(IntPtr target, IntPtr fieldID, bool isStatic)
        {
            Type t = typeof(FieldType);
            object result;
            if (t == typeof(int)) result = isStatic ? AndroidJNI.GetStaticIntField(target, fieldID) : AndroidJNI.GetIntField(target, fieldID);
            else if (t == typeof(bool)) result = isStatic ? AndroidJNI.GetStaticBooleanField(target, fieldID) : AndroidJNI.GetBooleanField(target, fieldID);
            else if (t == typeof(sbyte)) result = isStatic ? AndroidJNI.GetStaticSByteField(target, fieldID) : AndroidJNI.GetSByteField(target, fieldID);
            else if (t == typeof(byte)) result = unchecked((byte)(isStatic ? AndroidJNI.GetStaticSByteField(target, fieldID) : AndroidJNI.GetSByteField(target, fieldID)));
            else if (t == typeof(short)) result = isStatic ? AndroidJNI.GetStaticShortField(target, fieldID) : AndroidJNI.GetShortField(target, fieldID);
            else if (t == typeof(long)) result = isStatic ? AndroidJNI.GetStaticLongField(target, fieldID) : AndroidJNI.GetLongField(target, fieldID);
            else if (t == typeof(float)) result = isStatic ? AndroidJNI.GetStaticFloatField(target, fieldID) : AndroidJNI.GetFloatField(target, fieldID);
            else if (t == typeof(double)) result = isStatic ? AndroidJNI.GetStaticDoubleField(target, fieldID) : AndroidJNI.GetDoubleField(target, fieldID);
            else if (t == typeof(char)) result = isStatic ? AndroidJNI.GetStaticCharField(target, fieldID) : AndroidJNI.GetCharField(target, fieldID);
            else if (t == typeof(string)) result = isStatic ? AndroidJNI.GetStaticStringField(target, fieldID) : AndroidJNI.GetStringField(target, fieldID);
            else
            {
                IntPtr jobject = isStatic ? AndroidJNI.GetStaticObjectField(target, fieldID) : AndroidJNI.GetObjectField(target, fieldID);
                AndroidJNISafe.CheckException();
                return FromObject<FieldType>(jobject);
            }
            return Checked((FieldType)result);
        }

        public static void SetField<FieldType>(IntPtr target, IntPtr fieldID, FieldType val, bool isStatic)
        {
            object v = val;
            switch (v)
            {
                case int i: if (isStatic) AndroidJNI.SetStaticIntField(target, fieldID, i); else AndroidJNI.SetIntField(target, fieldID, i); break;
                case bool z: if (isStatic) AndroidJNI.SetStaticBooleanField(target, fieldID, z); else AndroidJNI.SetBooleanField(target, fieldID, z); break;
                case sbyte b: if (isStatic) AndroidJNI.SetStaticSByteField(target, fieldID, b); else AndroidJNI.SetSByteField(target, fieldID, b); break;
                case byte ub: if (isStatic) AndroidJNI.SetStaticSByteField(target, fieldID, unchecked((sbyte)ub)); else AndroidJNI.SetSByteField(target, fieldID, unchecked((sbyte)ub)); break;
                case short s: if (isStatic) AndroidJNI.SetStaticShortField(target, fieldID, s); else AndroidJNI.SetShortField(target, fieldID, s); break;
                case long j: if (isStatic) AndroidJNI.SetStaticLongField(target, fieldID, j); else AndroidJNI.SetLongField(target, fieldID, j); break;
                case float f: if (isStatic) AndroidJNI.SetStaticFloatField(target, fieldID, f); else AndroidJNI.SetFloatField(target, fieldID, f); break;
                case double d: if (isStatic) AndroidJNI.SetStaticDoubleField(target, fieldID, d); else AndroidJNI.SetDoubleField(target, fieldID, d); break;
                case char c: if (isStatic) AndroidJNI.SetStaticCharField(target, fieldID, c); else AndroidJNI.SetCharField(target, fieldID, c); break;
                case string str: if (isStatic) AndroidJNI.SetStaticStringField(target, fieldID, str); else AndroidJNI.SetStringField(target, fieldID, str); break;
                default:
                {
                    bool deleteLocal = false;
                    IntPtr jobject;
                    switch (v)
                    {
                        case null: jobject = IntPtr.Zero; break;
                        case AndroidJavaClass c: jobject = c.GetRawClass(); break;
                        case AndroidJavaObject o: jobject = o.GetRawObject(); break;
                        case AndroidJavaProxy p: jobject = p.GetRawProxy(); break;
                        case AndroidJavaRunnable r: jobject = AndroidJNIHelper.CreateJavaRunnable(r); deleteLocal = true; break;
                        case Array a: jobject = AndroidJNIHelper.ConvertToJNIArray(a); deleteLocal = true; break;
                        default: throw Unsupported(typeof(FieldType));
                    }
                    try
                    {
                        if (isStatic) AndroidJNI.SetStaticObjectField(target, fieldID, jobject);
                        else AndroidJNI.SetObjectField(target, fieldID, jobject);
                    }
                    finally
                    {
                        if (deleteLocal) AndroidJNISafe.DeleteLocalRef(jobject);
                    }
                    break;
                }
            }
            AndroidJNISafe.CheckException();
        }

        static T FromObject<T>(IntPtr jobject)
        {
            Type t = typeof(T);
            if (t == typeof(AndroidJavaObject))
                return jobject == IntPtr.Zero ? default : (T)(object)AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(jobject);
            if (t == typeof(AndroidJavaClass))
                return jobject == IntPtr.Zero ? default : (T)(object)AndroidJavaObject.AndroidJavaClassDeleteLocalRef(jobject);
            if (t.IsArray) return AndroidJavaObject.FromJavaArrayDeleteLocalRef<T>(jobject);
            throw Unsupported(t);
        }

        /// <summary>A C# value as the Java object a proxy method returns.</summary>
        public static AndroidJavaObject Box(object obj)
        {
            switch (obj)
            {
                case null: return null;
                case AndroidJavaObject o: return o;
                case AndroidJavaProxy p: return p.GetProxyObject();
                case int i: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(i));
                case bool z: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(z));
                case sbyte b: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(b));
                case byte ub: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(unchecked((sbyte)ub)));
                case short s: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(s));
                case long j: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(j));
                case float f: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(f));
                case double d: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(d));
                case char c: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.Box(c));
                case string str: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNI.NewString(str));
                case Array a: return AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(AndroidJNIHelper.ConvertToJNIArray(a));
                default: throw new Exception("JNI: Unknown type '" + obj.GetType() + "' to box");
            }
        }

        static bool IsJavaInstance(IntPtr raw, string className)
        {
            IntPtr cls = AndroidJNI.FindClass(className);
            if (cls == IntPtr.Zero)
            {
                if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
                return false;
            }
            try { return AndroidJNI.IsInstanceOf(raw, cls); }
            finally { AndroidJNI.DeleteLocalRef(cls); }
        }

        /// <summary>A Java argument of a proxy call as the C# value it carries: boxed primitives and
        /// strings unwrap, other objects stay wrapped.</summary>
        public static object Unbox(AndroidJavaObject obj)
        {
            if (obj == null || !AndroidBridge.IsActive) return obj;
            IntPtr raw = obj.GetRawObject();
            if (raw == IntPtr.Zero) return obj;

            if (IsJavaInstance(raw, "java/lang/String")) return AndroidJNI.GetStringChars(raw);
            if (IsJavaInstance(raw, "java/lang/Boolean")) { AndroidJNIHelper.Unbox(raw, out bool v); return v; }
            if (IsJavaInstance(raw, "java/lang/Byte")) { AndroidJNIHelper.Unbox(raw, out sbyte v); return v; }
            if (IsJavaInstance(raw, "java/lang/Short")) { AndroidJNIHelper.Unbox(raw, out short v); return v; }
            if (IsJavaInstance(raw, "java/lang/Integer")) { AndroidJNIHelper.Unbox(raw, out int v); return v; }
            if (IsJavaInstance(raw, "java/lang/Long")) { AndroidJNIHelper.Unbox(raw, out long v); return v; }
            if (IsJavaInstance(raw, "java/lang/Float")) { AndroidJNIHelper.Unbox(raw, out float v); return v; }
            if (IsJavaInstance(raw, "java/lang/Double")) { AndroidJNIHelper.Unbox(raw, out double v); return v; }
            if (IsJavaInstance(raw, "java/lang/Character")) { AndroidJNIHelper.Unbox(raw, out char v); return v; }
            return obj;
        }
    }

    public static partial class AndroidJNIHelper
    {
        /// <summary>The JNI call trace switch; the Editor keeps it off whatever is set.</summary>
        [Unbound.EditorFaithful("measured: tests/projects/platform")]
        public static bool debug
        {
            get => false;
            set { }
        }

        public static IntPtr GetConstructorID(IntPtr javaClass) => GetConstructorID(javaClass, "");

        public static IntPtr GetConstructorID(IntPtr javaClass, string signature)
        {
            IntPtr member = AndroidReflection.GetConstructorMember(javaClass, signature);
            try { return AndroidJNI.FromReflectedMethod(member); }
            finally { AndroidJNISafe.DeleteLocalRef(member); }
        }

        public static IntPtr GetMethodID(IntPtr javaClass, string methodName) => GetMethodID(javaClass, methodName, "", false);
        public static IntPtr GetMethodID(IntPtr javaClass, string methodName, string signature) => GetMethodID(javaClass, methodName, signature, false);

        public static IntPtr GetMethodID(IntPtr javaClass, string methodName, string signature, bool isStatic)
        {
            IntPtr member = AndroidReflection.GetMethodMember(javaClass, methodName, signature, isStatic);
            try { return AndroidJNI.FromReflectedMethod(member); }
            finally { AndroidJNISafe.DeleteLocalRef(member); }
        }

        public static IntPtr GetFieldID(IntPtr javaClass, string fieldName) => GetFieldID(javaClass, fieldName, "", false);
        public static IntPtr GetFieldID(IntPtr javaClass, string fieldName, string signature) => GetFieldID(javaClass, fieldName, signature, false);

        /// <summary>Looks the field up by reflection, then by the signature reflection reports;
        /// fails with Unity's message (naming that reported signature) when there is none.</summary>
        public static IntPtr GetFieldID(IntPtr javaClass, string fieldName, string signature, bool isStatic)
        {
            IntPtr member = AndroidReflection.GetFieldMember(javaClass, fieldName, signature, isStatic);
            try
            {
                IntPtr fieldClass = AndroidReflection.GetFieldClass(member);
                signature = AndroidReflection.GetFieldSignature(member);
                IntPtr field = isStatic
                    ? AndroidJNI.GetStaticFieldID(fieldClass, fieldName, signature)
                    : AndroidJNI.GetFieldID(fieldClass, fieldName, signature);
                if (field == IntPtr.Zero && member != IntPtr.Zero && AndroidBridge.IsActive)
                {
                    if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
                    field = AndroidJNI.FromReflectedField(member);
                }
                AndroidJNISafe.DeleteLocalRef(fieldClass);
                if (field == IntPtr.Zero) throw new Exception(string.Format("Field {0} or type signature {1} not found", fieldName, signature));
                return field;
            }
            finally { AndroidJNISafe.DeleteLocalRef(member); }
        }

        public static IntPtr CreateJavaRunnable(AndroidJavaRunnable jrunnable)
        {
            IntPtr weak = CreateJavaProxy(new AndroidJavaRunnableProxy(jrunnable));
            if (weak == IntPtr.Zero || !AndroidBridge.IsActive) return weak;
            return AndroidJNI.NewLocalRef(weak);
        }

        public static IntPtr CreateJavaProxy(AndroidJavaProxy proxy)
        {
            if (proxy == null) return IntPtr.Zero;
            if (!AndroidBridge.IsActive)
                return AndroidReflection.NewProxyInstance(IntPtr.Zero, IntPtr.Zero, proxy.javaInterface.GetRawClass());
            long handle = AndroidProxyRegistry.Register(proxy);
            IntPtr localProxy = AndroidReflection.NewProxyInstance(IntPtr.Zero, (IntPtr)handle, proxy.javaInterface.GetRawClass());
            if (localProxy == IntPtr.Zero)
            {
                AndroidProxyRegistry.Release(handle);
                return IntPtr.Zero;
            }
            IntPtr weakProxy = AndroidJNI.NewWeakGlobalRef(localProxy);
            AndroidJNI.DeleteLocalRef(localProxy);
            return weakProxy;
        }

        public static IntPtr ConvertToJNIArray(Array array)
        {
            if (!AndroidBridge.IsActive || array == null) return IntPtr.Zero;
            if (array.Rank != 1) throw new Exception("JNI; Multi-dimensional arrays not supported");

            Type elemType = array.GetType().GetElementType();
            if (elemType == typeof(bool)) return AndroidJNI.ToBooleanArray((bool[])array);
            if (elemType == typeof(sbyte)) return AndroidJNI.ToSByteArray((sbyte[])array);
#pragma warning disable CS0618
            if (elemType == typeof(byte)) return AndroidJNI.ToByteArray((byte[])array);
#pragma warning restore CS0618
            if (elemType == typeof(char)) return AndroidJNI.ToCharArray((char[])array);
            if (elemType == typeof(short)) return AndroidJNI.ToShortArray((short[])array);
            if (elemType == typeof(int)) return AndroidJNI.ToIntArray((int[])array);
            if (elemType == typeof(long)) return AndroidJNI.ToLongArray((long[])array);
            if (elemType == typeof(float)) return AndroidJNI.ToFloatArray((float[])array);
            if (elemType == typeof(double)) return AndroidJNI.ToDoubleArray((double[])array);

            if (elemType == typeof(string))
            {
                var strings = (string[])array;
                IntPtr cls = AndroidJNI.FindClass("java/lang/String");
                try
                {
                    IntPtr result = AndroidJNI.NewObjectArray(strings.Length, cls, IntPtr.Zero);
                    for (int i = 0; i < strings.Length; i++)
                    {
                        if (strings[i] == null) continue;
                        IntPtr jstr = AndroidJNI.NewString(strings[i]);
                        try { AndroidJNI.SetObjectArrayElement(result, i, jstr); }
                        finally { AndroidJNISafe.DeleteLocalRef(jstr); }
                    }
                    return result;
                }
                finally { AndroidJNISafe.DeleteLocalRef(cls); }
            }

            if (elemType == typeof(AndroidJavaClass))
            {
                var classes = (AndroidJavaClass[])array;
                IntPtr cls = AndroidJNI.FindClass("java/lang/Class");
                try
                {
                    IntPtr result = AndroidJNI.NewObjectArray(classes.Length, cls, IntPtr.Zero);
                    for (int i = 0; i < classes.Length; i++)
                        if (classes[i] != null) AndroidJNI.SetObjectArrayElement(result, i, classes[i].GetRawClass());
                    return result;
                }
                finally { AndroidJNISafe.DeleteLocalRef(cls); }
            }

            if (typeof(AndroidJavaObject).IsAssignableFrom(elemType))
            {
                int len = array.Length;
                IntPtr cls = AndroidJNI.FindClass("java/lang/Object");
                try
                {
                    IntPtr result = AndroidJNI.NewObjectArray(len, cls, IntPtr.Zero);
                    for (int i = 0; i < len; i++)
                        if (array.GetValue(i) is AndroidJavaObject obj)
                            AndroidJNI.SetObjectArrayElement(result, i, obj.GetRawObject());
                    return result;
                }
                finally { AndroidJNISafe.DeleteLocalRef(cls); }
            }

            if (typeof(AndroidJavaProxy).IsAssignableFrom(elemType))
            {
                int len = array.Length;
                IntPtr cls = AndroidJNI.FindClass("java/lang/Object");
                try
                {
                    IntPtr result = AndroidJNI.NewObjectArray(len, cls, IntPtr.Zero);
                    for (int i = 0; i < len; i++)
                        if (array.GetValue(i) is AndroidJavaProxy proxy)
                            AndroidJNI.SetObjectArrayElement(result, i, proxy.GetRawProxy());
                    return result;
                }
                finally { AndroidJNISafe.DeleteLocalRef(cls); }
            }

            if (elemType == typeof(AndroidJavaRunnable))
            {
                var runnables = (AndroidJavaRunnable[])array;
                IntPtr cls = AndroidJNI.FindClass("java/lang/Runnable");
                try
                {
                    IntPtr result = AndroidJNI.NewObjectArray(runnables.Length, cls, IntPtr.Zero);
                    for (int i = 0; i < runnables.Length; i++)
                    {
                        if (runnables[i] == null) continue;
                        IntPtr local = CreateJavaRunnable(runnables[i]);
                        try { AndroidJNI.SetObjectArrayElement(result, i, local); }
                        finally { AndroidJNISafe.DeleteLocalRef(local); }
                    }
                    return result;
                }
                finally { AndroidJNISafe.DeleteLocalRef(cls); }
            }

            throw new Exception("JNI; Unknown array type '" + elemType + "'");
        }

        public static jvalue[] CreateJNIArgArray(object[] args)
        {
            var jniArgs = new jvalue[args.Length];
            CreateJNIArgArray(args, jniArgs);
            return jniArgs;
        }

        public static void CreateJNIArgArray(object[] args, Span<jvalue> jniArgs)
        {
            for (int i = 0; i < args.Length; i++)
            {
                switch (args[i])
                {
                    case null: jniArgs[i].l = IntPtr.Zero; break;
                    case bool z: jniArgs[i].z = z; break;
                    case byte b: jniArgs[i].b = unchecked((sbyte)b); break;
                    case sbyte b: jniArgs[i].b = b; break;
                    case char c: jniArgs[i].c = c; break;
                    case short s: jniArgs[i].s = s; break;
                    case int n: jniArgs[i].i = n; break;
                    case long j: jniArgs[i].j = j; break;
                    case float f: jniArgs[i].f = f; break;
                    case double d: jniArgs[i].d = d; break;
                    case string str: jniArgs[i].l = AndroidJNI.NewString(str); break;
                    case AndroidJavaClass c: jniArgs[i].l = c.GetRawClass(); break;
                    case AndroidJavaObject o: jniArgs[i].l = o.GetRawObject(); break;
                    case Array a: jniArgs[i].l = ConvertToJNIArray(a); break;
                    case AndroidJavaProxy p: jniArgs[i].l = p.GetRawProxy(); break;
                    case AndroidJavaRunnable r: jniArgs[i].l = CreateJavaRunnable(r); break;
                    default: throw new Exception("JNI; Unknown argument type '" + args[i].GetType() + "'");
                }
            }
        }

        public static void DeleteJNIArgArray(object[] args, jvalue[] jniArgs) => DeleteJNIArgArray(args, jniArgs.AsSpan());

        public static void DeleteJNIArgArray(object[] args, Span<jvalue> jniArgs)
        {
            for (int i = 0; i < args.Length; i++)
                if (args[i] is string || args[i] is AndroidJavaRunnable || args[i] is Array)
                    AndroidJNISafe.DeleteLocalRef(jniArgs[i].l);
        }

        public static IntPtr GetConstructorID(IntPtr jclass, object[] args) => GetConstructorID(jclass, GetSignature(args));

        public static IntPtr GetMethodID(IntPtr jclass, string methodName, object[] args, bool isStatic) =>
            GetMethodID(jclass, methodName, GetSignature(args), isStatic);

        /// <summary>The JNI type signature of a value, or of a type given as a <see cref="Type"/>.</summary>
        public static string GetSignature(object obj)
        {
            if (obj == null) return "Ljava/lang/Object;";
            Type type = obj is Type t ? t : obj.GetType();
            if (type.IsPrimitive)
            {
                if (type == typeof(int)) return "I";
                if (type == typeof(bool)) return "Z";
                if (type == typeof(byte))
                {
                    Debug.LogWarning("AndroidJNIHelper.GetSignature: using Byte parameters is obsolete, use SByte parameters instead");
                    return "B";
                }
                if (type == typeof(sbyte)) return "B";
                if (type == typeof(short)) return "S";
                if (type == typeof(long)) return "J";
                if (type == typeof(float)) return "F";
                if (type == typeof(double)) return "D";
                if (type == typeof(char)) return "C";
            }
            else if (type == typeof(string)) return "Ljava/lang/String;";
            else if (obj is AndroidJavaProxy proxy)
            {
                using (var javaObject = new AndroidJavaObject(proxy.javaInterface.GetRawClass()))
                    return "L" + javaObject.Call<string>("getName") + ";";
            }
            else if (obj == (object)typeof(AndroidJavaRunnable) || obj is AndroidJavaRunnable) return "Ljava/lang/Runnable;";
            else if (typeof(AndroidJavaClass).IsAssignableFrom(type)) return "Ljava/lang/Class;";
            else if (typeof(AndroidJavaObject).IsAssignableFrom(type))
            {
                if (obj == (object)type) return "Ljava/lang/Object;";
                using (AndroidJavaObject javaClass = ((AndroidJavaObject)obj).Call<AndroidJavaObject>("getClass"))
                    return "L" + javaClass.Call<string>("getName") + ";";
            }
            else if (type.IsArray && type.GetArrayRank() == 1)
                return "[" + GetSignature(type.GetElementType());
            throw new Exception("JNI: Unknown signature for type '" + type + "' (obj = " + obj + ") " + ((object)type == obj ? "equal" : "instance"));
        }

        public static string GetSignature(object[] args)
        {
            var sb = new StringBuilder("(");
            foreach (object arg in args) sb.Append(GetSignature(arg));
            return sb.Append(")V").ToString();
        }

        [Unbound.EditorFaithful("measured: tests/projects/platform")]
        public static ArrayType ConvertFromJNIArray<ArrayType>(IntPtr array)
        {
            if (!AndroidBridge.IsActive || array == IntPtr.Zero) return default;
            Type targetType = typeof(ArrayType);
            if (!targetType.IsArray) throw new Exception("JNI: Target type '" + targetType + "' is not an array");
            Type elemType = targetType.GetElementType();
            if (elemType == typeof(bool)) return (ArrayType)(object)AndroidJNI.FromBooleanArray(array);
            if (elemType == typeof(sbyte)) return (ArrayType)(object)AndroidJNI.FromSByteArray(array);
#pragma warning disable CS0618
            if (elemType == typeof(byte)) return (ArrayType)(object)AndroidJNI.FromByteArray(array);
#pragma warning restore CS0618
            if (elemType == typeof(char)) return (ArrayType)(object)AndroidJNI.FromCharArray(array);
            if (elemType == typeof(short)) return (ArrayType)(object)AndroidJNI.FromShortArray(array);
            if (elemType == typeof(int)) return (ArrayType)(object)AndroidJNI.FromIntArray(array);
            if (elemType == typeof(long)) return (ArrayType)(object)AndroidJNI.FromLongArray(array);
            if (elemType == typeof(float)) return (ArrayType)(object)AndroidJNI.FromFloatArray(array);
            if (elemType == typeof(double)) return (ArrayType)(object)AndroidJNI.FromDoubleArray(array);
            if (elemType == typeof(IntPtr)) return (ArrayType)(object)AndroidJNI.FromObjectArray(array);

            if (elemType == typeof(string))
            {
                int len = AndroidJNI.GetArrayLength(array);
                var result = new string[len];
                for (int i = 0; i < len; i++)
                {
                    IntPtr elem = AndroidJNI.GetObjectArrayElement(array, i);
                    if (elem == IntPtr.Zero) continue;
                    try { result[i] = AndroidJNI.GetStringChars(elem); }
                    finally { AndroidJNISafe.DeleteLocalRef(elem); }
                }
                return (ArrayType)(object)result;
            }

            if (elemType == typeof(AndroidJavaClass))
            {
                int len = AndroidJNI.GetArrayLength(array);
                var result = new AndroidJavaClass[len];
                for (int i = 0; i < len; i++)
                {
                    IntPtr elem = AndroidJNI.GetObjectArrayElement(array, i);
                    if (elem != IntPtr.Zero) result[i] = AndroidJavaObject.AndroidJavaClassDeleteLocalRef(elem);
                }
                return (ArrayType)(object)result;
            }

            if (elemType == typeof(AndroidJavaObject))
            {
                int len = AndroidJNI.GetArrayLength(array);
                var result = new AndroidJavaObject[len];
                for (int i = 0; i < len; i++)
                {
                    IntPtr elem = AndroidJNI.GetObjectArrayElement(array, i);
                    if (elem != IntPtr.Zero) result[i] = AndroidJavaObject.AndroidJavaObjectDeleteLocalRef(elem);
                }
                return (ArrayType)(object)result;
            }

            throw new Exception("JNI: Unknown generic array type '" + targetType + "'");
        }

        public static IntPtr GetMethodID<ReturnType>(IntPtr jclass, string methodName, object[] args, bool isStatic) =>
            GetMethodID(jclass, methodName, GetSignature<ReturnType>(args), isStatic);

        public static IntPtr GetFieldID<FieldType>(IntPtr jclass, string fieldName, bool isStatic) =>
            GetFieldID(jclass, fieldName, GetSignature(typeof(FieldType)), isStatic);

        public static string GetSignature<ReturnType>(object[] args)
        {
            var sb = new StringBuilder("(");
            foreach (object arg in args) sb.Append(GetSignature(arg));
            return sb.Append(')').Append(GetSignature(typeof(ReturnType))).ToString();
        }

        static IntPtr BoxPrimitive(string className, string signature, jvalue arg)
        {
            if (!AndroidBridge.IsActive) return IntPtr.Zero;
            IntPtr cls = AndroidJNI.FindClass(className);
            if (cls == IntPtr.Zero) return IntPtr.Zero;
            try
            {
                IntPtr mid = AndroidJNI.GetStaticMethodID(cls, "valueOf", signature);
                if (mid == IntPtr.Zero) return IntPtr.Zero;
                var args = new jvalue[1];
                args[0] = arg;
                return AndroidJNI.CallStaticObjectMethod(cls, mid, args);
            }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }

        public static IntPtr Box(sbyte value) => BoxPrimitive("java/lang/Byte", "(B)Ljava/lang/Byte;", new jvalue { b = value });
        public static IntPtr Box(short value) => BoxPrimitive("java/lang/Short", "(S)Ljava/lang/Short;", new jvalue { s = value });
        public static IntPtr Box(int value) => BoxPrimitive("java/lang/Integer", "(I)Ljava/lang/Integer;", new jvalue { i = value });
        public static IntPtr Box(long value) => BoxPrimitive("java/lang/Long", "(J)Ljava/lang/Long;", new jvalue { j = value });
        public static IntPtr Box(float value) => BoxPrimitive("java/lang/Float", "(F)Ljava/lang/Float;", new jvalue { f = value });
        public static IntPtr Box(double value) => BoxPrimitive("java/lang/Double", "(D)Ljava/lang/Double;", new jvalue { d = value });
        public static IntPtr Box(char value) => BoxPrimitive("java/lang/Character", "(C)Ljava/lang/Character;", new jvalue { c = value });
        public static IntPtr Box(bool value) => BoxPrimitive("java/lang/Boolean", "(Z)Ljava/lang/Boolean;", new jvalue { z = value });

        static IntPtr FindUnboxMethod(string className, string methodName, string signature, out IntPtr cls)
        {
            cls = AndroidJNI.FindClass(className);
            if (cls == IntPtr.Zero) return IntPtr.Zero;
            return AndroidJNI.GetMethodID(cls, methodName, signature);
        }

        public static void Unbox(IntPtr obj, out sbyte value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Byte", "byteValue", "()B", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallSByteMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out short value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Short", "shortValue", "()S", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallShortMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out int value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Integer", "intValue", "()I", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallIntMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out long value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Long", "longValue", "()J", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallLongMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out float value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Float", "floatValue", "()F", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallFloatMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out double value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Double", "doubleValue", "()D", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallDoubleMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out char value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Character", "charValue", "()C", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallCharMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
        public static void Unbox(IntPtr obj, out bool value)
        {
            value = default;
            if (!AndroidBridge.IsActive || obj == IntPtr.Zero) return;
            IntPtr mid = FindUnboxMethod("java/lang/Boolean", "booleanValue", "()Z", out IntPtr cls);
            try { if (mid != IntPtr.Zero) value = AndroidJNI.CallBooleanMethod(obj, mid, Array.Empty<jvalue>()); }
            finally { AndroidJNISafe.DeleteLocalRef(cls); }
        }
    }

    /// <summary>Java reflection through the JNI; on desktop Editor there is no VM, so nothing is
    /// found. On Android (or with an active JNI backend), resolves constructors, methods, and
    /// fields via exact JNI lookup and <c>java.lang.Class</c> / <c>java.lang.reflect.*</c>.</summary>
    [Unbound.EditorFaithful("the Editor on a desktop has no Java VM: nothing is found")]
    internal partial class AndroidReflection
    {
        const int ModifierStatic = 0x0008;

        static void ClearPendingException()
        {
            if (AndroidJNI.ExceptionOccurred() != IntPtr.Zero) AndroidJNI.ExceptionClear();
        }

        /// <summary>Converts dotted class descriptors (<c>Ljava.util.HashMap;</c>) and wrapped
        /// array names (<c>L[I;</c>) into canonical slash-separated JNI signatures.</summary>
        internal static string NormalizeSignature(string signature)
        {
            if (string.IsNullOrEmpty(signature)) return string.Empty;
            var sb = new StringBuilder(signature.Length);
            int i = 0;
            while (i < signature.Length)
            {
                char ch = signature[i];
                if (ch == 'L')
                {
                    int semi = signature.IndexOf(';', i + 1);
                    if (semi > i + 1)
                    {
                        string inner = signature.Substring(i + 1, semi - i - 1);
                        if (inner.StartsWith("[", StringComparison.Ordinal))
                        {
                            // `Class.getName()` for array types starts with `[` (e.g. `[I` or `[Ljava.lang.String;`).
                            sb.Append(inner.Replace('.', '/'));
                        }
                        else
                        {
                            sb.Append('L').Append(inner.Replace('.', '/')).Append(';');
                        }
                        i = semi + 1;
                        continue;
                    }
                }
                sb.Append(ch);
                i++;
            }
            return sb.ToString();
        }

        internal static bool ParseMethodSignature(string signature, out string[] paramTypes, out string returnType)
        {
            paramTypes = Array.Empty<string>();
            returnType = string.Empty;
            if (string.IsNullOrEmpty(signature)) return false;
            string norm = NormalizeSignature(signature);
            int open = norm.IndexOf('(');
            int close = norm.IndexOf(')');
            if (open != 0 || close < 1) return false;

            var list = new System.Collections.Generic.List<string>();
            int idx = 1;
            while (idx < close)
            {
                int start = idx;
                while (idx < close && norm[idx] == '[') idx++;
                if (idx >= close) return false;
                if (norm[idx] == 'L')
                {
                    int semi = norm.IndexOf(';', idx + 1);
                    if (semi < 0 || semi >= close) return false;
                    idx = semi + 1;
                }
                else
                {
                    idx++;
                }
                list.Add(norm.Substring(start, idx - start));
            }
            paramTypes = list.ToArray();
            returnType = close + 1 < norm.Length ? norm.Substring(close + 1) : string.Empty;
            return true;
        }

        static string GetClassName(IntPtr jclass)
        {
            if (jclass == IntPtr.Zero) return null;
            IntPtr clsCls = AndroidJNI.FindClass("java/lang/Class");
            if (clsCls == IntPtr.Zero) { ClearPendingException(); return null; }
            try
            {
                IntPtr getName = AndroidJNI.GetMethodID(clsCls, "getName", "()Ljava/lang/String;");
                if (getName == IntPtr.Zero) { ClearPendingException(); return null; }
                string name = AndroidJNI.CallStringMethod(jclass, getName, Array.Empty<jvalue>());
                ClearPendingException();
                return name;
            }
            finally { AndroidJNISafe.DeleteLocalRef(clsCls); }
        }

        internal static string ClassNameToJniDescriptor(string javaClassName)
        {
            if (string.IsNullOrEmpty(javaClassName)) return null;
            switch (javaClassName)
            {
                case "void": return "V";
                case "boolean": return "Z";
                case "byte": return "B";
                case "char": return "C";
                case "short": return "S";
                case "int": return "I";
                case "long": return "J";
                case "float": return "F";
                case "double": return "D";
            }
            if (javaClassName[0] == '[') return javaClassName.Replace('.', '/');
            return "L" + javaClassName.Replace('.', '/') + ";";
        }

        static string DescriptorToClassName(string descriptor)
        {
            if (string.IsNullOrEmpty(descriptor)) return null;
            if (descriptor[0] == 'L' && descriptor[descriptor.Length - 1] == ';')
                return descriptor.Substring(1, descriptor.Length - 2);
            if (descriptor[0] == '[')
                return descriptor;
            return null;
        }

        static float MatchTypeScore(string requestedDesc, IntPtr candidateClass, bool allowObjectWildcard)
        {
            string candidateName = GetClassName(candidateClass);
            string candidateDesc = ClassNameToJniDescriptor(candidateName);
            if (string.IsNullOrEmpty(candidateDesc)) return 0f;
            if (string.IsNullOrEmpty(requestedDesc)) return 0.5f;
            if (candidateDesc == requestedDesc) return 1.0f;

            // Reference assignability check (e.g. HashMap -> Map, null/Object -> any reference type).
            bool reqRef = requestedDesc[0] == 'L' || requestedDesc[0] == '[';
            bool candRef = candidateDesc[0] == 'L' || candidateDesc[0] == '[';
            if (!reqRef || !candRef) return 0f;

            if (allowObjectWildcard && (requestedDesc == "Ljava/lang/Object;" || candidateDesc == "Ljava/lang/Object;"))
                return 0.5f;

            string reqClassName = DescriptorToClassName(requestedDesc);
            if (reqClassName == null) return 0f;
            IntPtr reqClass = AndroidJNI.FindClass(reqClassName);
            if (reqClass == IntPtr.Zero) { ClearPendingException(); return 0f; }
            try
            {
                // For parameters: requested arg type must be assignable to candidate param type.
                if (AndroidJNI.IsAssignableFrom(reqClass, candidateClass)) return 0.75f;
                // For return types (caller asks for base/Object): candidate return type assignable to requested.
                if (allowObjectWildcard && AndroidJNI.IsAssignableFrom(candidateClass, reqClass)) return 0.75f;
                return 0f;
            }
            finally { AndroidJNISafe.DeleteLocalRef(reqClass); }
        }

        static float MatchParameterListScore(string[] requestedParams, IntPtr paramClassArray)
        {
            int count = paramClassArray == IntPtr.Zero ? 0 : AndroidJNI.GetArrayLength(paramClassArray);
            if (count != requestedParams.Length) return 0f;
            if (count == 0) return 1.0f;
            float total = 0f;
            for (int i = 0; i < count; i++)
            {
                IntPtr pCls = AndroidJNI.GetObjectArrayElement(paramClassArray, i);
                if (pCls == IntPtr.Zero) return 0f;
                try
                {
                    float s = MatchTypeScore(requestedParams[i], pCls, allowObjectWildcard: true);
                    if (s <= 0f) return 0f;
                    total += s;
                }
                finally { AndroidJNISafe.DeleteLocalRef(pCls); }
            }
            return total / count;
        }

        public static IntPtr GetConstructorMember(IntPtr jclass, string signature)
        {
            if (!AndroidBridge.IsActive || jclass == IntPtr.Zero) return IntPtr.Zero;
            string normSig = NormalizeSignature(signature);
            if (!string.IsNullOrEmpty(normSig))
            {
                IntPtr directMid = AndroidJNI.GetMethodID(jclass, "<init>", normSig);
                if (directMid != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                {
                    IntPtr reflected = AndroidJNI.ToReflectedMethod(jclass, directMid, false);
                    if (reflected != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                        return reflected;
                }
                ClearPendingException();
            }

            bool hasSig = ParseMethodSignature(normSig, out string[] reqParams, out _);
            IntPtr clsCls = AndroidJNI.FindClass("java/lang/Class");
            IntPtr ctorCls = AndroidJNI.FindClass("java/lang/reflect/Constructor");
            if (clsCls == IntPtr.Zero || ctorCls == IntPtr.Zero)
            {
                ClearPendingException();
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(ctorCls);
                return IntPtr.Zero;
            }

            try
            {
                IntPtr getParamTypes = AndroidJNI.GetMethodID(ctorCls, "getParameterTypes", "()[Ljava/lang/Class;");
                IntPtr best = IntPtr.Zero;
                float bestScore = 0f;

                foreach (string getterName in new[] { "getConstructors", "getDeclaredConstructors" })
                {
                    IntPtr getter = AndroidJNI.GetMethodID(clsCls, getterName, "()[Ljava/lang/reflect/Constructor;");
                    if (getter == IntPtr.Zero) { ClearPendingException(); continue; }
                    IntPtr ctors = AndroidJNI.CallObjectMethod(jclass, getter, Array.Empty<jvalue>());
                    if (ctors == IntPtr.Zero || AndroidJNI.ExceptionOccurred() != IntPtr.Zero) { ClearPendingException(); continue; }
                    try
                    {
                        int len = AndroidJNI.GetArrayLength(ctors);
                        for (int i = 0; i < len; i++)
                        {
                            IntPtr candidate = AndroidJNI.GetObjectArrayElement(ctors, i);
                            if (candidate == IntPtr.Zero) continue;
                            float score = 1.0f;
                            if (hasSig && getParamTypes != IntPtr.Zero)
                            {
                                IntPtr pTypes = AndroidJNI.CallObjectMethod(candidate, getParamTypes, Array.Empty<jvalue>());
                                ClearPendingException();
                                try { score = MatchParameterListScore(reqParams, pTypes); }
                                finally { AndroidJNISafe.DeleteLocalRef(pTypes); }
                            }
                            if (score > bestScore)
                            {
                                AndroidJNISafe.DeleteLocalRef(best);
                                best = candidate;
                                bestScore = score;
                                if (bestScore >= 1.0f) return best;
                            }
                            else
                            {
                                AndroidJNISafe.DeleteLocalRef(candidate);
                            }
                        }
                    }
                    finally { AndroidJNISafe.DeleteLocalRef(ctors); }
                    if (best != IntPtr.Zero) return best;
                }
                return best;
            }
            finally
            {
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(ctorCls);
            }
        }

        public static IntPtr GetMethodMember(IntPtr jclass, string methodName, string signature, bool isStatic)
        {
            if (!AndroidBridge.IsActive || jclass == IntPtr.Zero || string.IsNullOrEmpty(methodName)) return IntPtr.Zero;
            string normSig = NormalizeSignature(signature);
            if (!string.IsNullOrEmpty(normSig))
            {
                IntPtr directMid = isStatic
                    ? AndroidJNI.GetStaticMethodID(jclass, methodName, normSig)
                    : AndroidJNI.GetMethodID(jclass, methodName, normSig);
                if (directMid != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                {
                    IntPtr reflected = AndroidJNI.ToReflectedMethod(jclass, directMid, isStatic);
                    if (reflected != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                        return reflected;
                }
                ClearPendingException();
            }

            bool hasSig = ParseMethodSignature(normSig, out string[] reqParams, out string reqRet);
            IntPtr clsCls = AndroidJNI.FindClass("java/lang/Class");
            IntPtr methodCls = AndroidJNI.FindClass("java/lang/reflect/Method");
            if (clsCls == IntPtr.Zero || methodCls == IntPtr.Zero)
            {
                ClearPendingException();
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(methodCls);
                return IntPtr.Zero;
            }

            try
            {
                IntPtr getName = AndroidJNI.GetMethodID(methodCls, "getName", "()Ljava/lang/String;");
                IntPtr getModifiers = AndroidJNI.GetMethodID(methodCls, "getModifiers", "()I");
                IntPtr getParamTypes = AndroidJNI.GetMethodID(methodCls, "getParameterTypes", "()[Ljava/lang/Class;");
                IntPtr getReturnType = AndroidJNI.GetMethodID(methodCls, "getReturnType", "()Ljava/lang/Class;");

                IntPtr best = IntPtr.Zero;
                float bestScore = 0f;

                IntPtr searchClass = AndroidJNI.NewLocalRef(jclass);
                bool firstPass = true;
                while (searchClass != IntPtr.Zero)
                {
                    string[] getters = firstPass ? new[] { "getMethods", "getDeclaredMethods" } : new[] { "getDeclaredMethods" };
                    foreach (string getterName in getters)
                    {
                        IntPtr getter = AndroidJNI.GetMethodID(clsCls, getterName, "()[Ljava/lang/reflect/Method;");
                        if (getter == IntPtr.Zero) { ClearPendingException(); continue; }
                        IntPtr methods = AndroidJNI.CallObjectMethod(searchClass, getter, Array.Empty<jvalue>());
                        if (methods == IntPtr.Zero || AndroidJNI.ExceptionOccurred() != IntPtr.Zero) { ClearPendingException(); continue; }
                        try
                        {
                            int len = AndroidJNI.GetArrayLength(methods);
                            for (int i = 0; i < len; i++)
                            {
                                IntPtr candidate = AndroidJNI.GetObjectArrayElement(methods, i);
                                if (candidate == IntPtr.Zero) continue;
                                bool keep = false;
                                try
                                {
                                    string name = AndroidJNI.CallStringMethod(candidate, getName, Array.Empty<jvalue>());
                                    ClearPendingException();
                                    if (name != methodName) continue;

                                    if (getModifiers != IntPtr.Zero)
                                    {
                                        int mods = AndroidJNI.CallIntMethod(candidate, getModifiers, Array.Empty<jvalue>());
                                        ClearPendingException();
                                        bool candStatic = (mods & ModifierStatic) != 0;
                                        if (candStatic != isStatic) continue;
                                    }

                                    float score = 1.0f;
                                    if (hasSig)
                                    {
                                        IntPtr pTypes = AndroidJNI.CallObjectMethod(candidate, getParamTypes, Array.Empty<jvalue>());
                                        ClearPendingException();
                                        float paramScore;
                                        try { paramScore = MatchParameterListScore(reqParams, pTypes); }
                                        finally { AndroidJNISafe.DeleteLocalRef(pTypes); }
                                        if (paramScore <= 0f) continue;

                                        float retScore = 1.0f;
                                        if (!string.IsNullOrEmpty(reqRet) && getReturnType != IntPtr.Zero)
                                        {
                                            IntPtr retCls = AndroidJNI.CallObjectMethod(candidate, getReturnType, Array.Empty<jvalue>());
                                            ClearPendingException();
                                            try
                                            {
                                                if (retCls != IntPtr.Zero)
                                                {
                                                    retScore = MatchTypeScore(reqRet, retCls, allowObjectWildcard: true);
                                                    // Void request matches any return type as fallback (e.g. Call("foo") ignoring return).
                                                    if (retScore <= 0f && reqRet == "V") retScore = 0.25f;
                                                }
                                            }
                                            finally { AndroidJNISafe.DeleteLocalRef(retCls); }
                                        }
                                        if (retScore <= 0f) continue;
                                        score = (paramScore + retScore) * 0.5f;
                                    }

                                    if (score > bestScore)
                                    {
                                        AndroidJNISafe.DeleteLocalRef(best);
                                        best = candidate;
                                        bestScore = score;
                                        keep = true;
                                        if (bestScore >= 1.0f) return best;
                                    }
                                }
                                finally
                                {
                                    if (!keep) AndroidJNISafe.DeleteLocalRef(candidate);
                                }
                            }
                        }
                        finally { AndroidJNISafe.DeleteLocalRef(methods); }
                        if (best != IntPtr.Zero) return best;
                    }
                    firstPass = false;
                    IntPtr super = AndroidJNI.GetSuperclass(searchClass);
                    AndroidJNISafe.DeleteLocalRef(searchClass);
                    searchClass = super;
                }
                return best;
            }
            finally
            {
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(methodCls);
            }
        }

        public static IntPtr GetFieldMember(IntPtr jclass, string fieldName, string signature, bool isStatic)
        {
            if (!AndroidBridge.IsActive || jclass == IntPtr.Zero || string.IsNullOrEmpty(fieldName)) return IntPtr.Zero;
            string normSig = NormalizeSignature(signature);
            if (!string.IsNullOrEmpty(normSig))
            {
                IntPtr directFid = isStatic
                    ? AndroidJNI.GetStaticFieldID(jclass, fieldName, normSig)
                    : AndroidJNI.GetFieldID(jclass, fieldName, normSig);
                if (directFid != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                {
                    IntPtr reflected = AndroidJNI.ToReflectedField(jclass, directFid, isStatic);
                    if (reflected != IntPtr.Zero && AndroidJNI.ExceptionOccurred() == IntPtr.Zero)
                        return reflected;
                }
                ClearPendingException();
            }

            IntPtr clsCls = AndroidJNI.FindClass("java/lang/Class");
            IntPtr fieldCls = AndroidJNI.FindClass("java/lang/reflect/Field");
            if (clsCls == IntPtr.Zero || fieldCls == IntPtr.Zero)
            {
                ClearPendingException();
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(fieldCls);
                return IntPtr.Zero;
            }

            try
            {
                IntPtr getName = AndroidJNI.GetMethodID(fieldCls, "getName", "()Ljava/lang/String;");
                IntPtr getModifiers = AndroidJNI.GetMethodID(fieldCls, "getModifiers", "()I");
                IntPtr getType = AndroidJNI.GetMethodID(fieldCls, "getType", "()Ljava/lang/Class;");

                IntPtr best = IntPtr.Zero;
                float bestScore = 0f;

                IntPtr searchClass = AndroidJNI.NewLocalRef(jclass);
                bool firstPass = true;
                while (searchClass != IntPtr.Zero)
                {
                    string[] getters = firstPass ? new[] { "getFields", "getDeclaredFields" } : new[] { "getDeclaredFields" };
                    foreach (string getterName in getters)
                    {
                        IntPtr getter = AndroidJNI.GetMethodID(clsCls, getterName, "()[Ljava/lang/reflect/Field;");
                        if (getter == IntPtr.Zero) { ClearPendingException(); continue; }
                        IntPtr fields = AndroidJNI.CallObjectMethod(searchClass, getter, Array.Empty<jvalue>());
                        if (fields == IntPtr.Zero || AndroidJNI.ExceptionOccurred() != IntPtr.Zero) { ClearPendingException(); continue; }
                        try
                        {
                            int len = AndroidJNI.GetArrayLength(fields);
                            for (int i = 0; i < len; i++)
                            {
                                IntPtr candidate = AndroidJNI.GetObjectArrayElement(fields, i);
                                if (candidate == IntPtr.Zero) continue;
                                bool keep = false;
                                try
                                {
                                    string name = AndroidJNI.CallStringMethod(candidate, getName, Array.Empty<jvalue>());
                                    ClearPendingException();
                                    if (name != fieldName) continue;

                                    if (getModifiers != IntPtr.Zero)
                                    {
                                        int mods = AndroidJNI.CallIntMethod(candidate, getModifiers, Array.Empty<jvalue>());
                                        ClearPendingException();
                                        bool candStatic = (mods & ModifierStatic) != 0;
                                        if (candStatic != isStatic) continue;
                                    }

                                    float score = 1.0f;
                                    if (!string.IsNullOrEmpty(normSig) && getType != IntPtr.Zero)
                                    {
                                        IntPtr typeCls = AndroidJNI.CallObjectMethod(candidate, getType, Array.Empty<jvalue>());
                                        ClearPendingException();
                                        try
                                        {
                                            if (typeCls != IntPtr.Zero)
                                                score = MatchTypeScore(normSig, typeCls, allowObjectWildcard: true);
                                        }
                                        finally { AndroidJNISafe.DeleteLocalRef(typeCls); }
                                    }

                                    if (score > bestScore)
                                    {
                                        AndroidJNISafe.DeleteLocalRef(best);
                                        best = candidate;
                                        bestScore = score;
                                        keep = true;
                                        if (bestScore >= 1.0f) return best;
                                    }
                                }
                                finally
                                {
                                    if (!keep) AndroidJNISafe.DeleteLocalRef(candidate);
                                }
                            }
                        }
                        finally { AndroidJNISafe.DeleteLocalRef(fields); }
                        if (best != IntPtr.Zero) return best;
                    }
                    firstPass = false;
                    IntPtr super = AndroidJNI.GetSuperclass(searchClass);
                    AndroidJNISafe.DeleteLocalRef(searchClass);
                    searchClass = super;
                }
                return best;
            }
            finally
            {
                AndroidJNISafe.DeleteLocalRef(clsCls);
                AndroidJNISafe.DeleteLocalRef(fieldCls);
            }
        }

        public static IntPtr GetFieldClass(IntPtr field)
        {
            if (!AndroidBridge.IsActive || field == IntPtr.Zero) return IntPtr.Zero;
            IntPtr fieldCls = AndroidJNI.FindClass("java/lang/reflect/Field");
            if (fieldCls == IntPtr.Zero) { ClearPendingException(); return IntPtr.Zero; }
            try
            {
                IntPtr mid = AndroidJNI.GetMethodID(fieldCls, "getDeclaringClass", "()Ljava/lang/Class;");
                if (mid == IntPtr.Zero) { ClearPendingException(); return IntPtr.Zero; }
                IntPtr declaring = AndroidJNI.CallObjectMethod(field, mid, Array.Empty<jvalue>());
                ClearPendingException();
                return declaring;
            }
            finally { AndroidJNISafe.DeleteLocalRef(fieldCls); }
        }

        public static string GetFieldSignature(IntPtr field)
        {
            if (!AndroidBridge.IsActive || field == IntPtr.Zero) return null;
            IntPtr fieldCls = AndroidJNI.FindClass("java/lang/reflect/Field");
            if (fieldCls == IntPtr.Zero) { ClearPendingException(); return null; }
            try
            {
                IntPtr mid = AndroidJNI.GetMethodID(fieldCls, "getType", "()Ljava/lang/Class;");
                if (mid == IntPtr.Zero) { ClearPendingException(); return null; }
                IntPtr typeCls = AndroidJNI.CallObjectMethod(field, mid, Array.Empty<jvalue>());
                ClearPendingException();
                if (typeCls == IntPtr.Zero) return null;
                try { return ClassNameToJniDescriptor(GetClassName(typeCls)); }
                finally { AndroidJNISafe.DeleteLocalRef(typeCls); }
            }
            finally { AndroidJNISafe.DeleteLocalRef(fieldCls); }
        }

        public static IntPtr NewProxyInstance(IntPtr player, IntPtr delegateHandle, IntPtr interfaze) =>
            AndroidBridge.IsActive ? AndroidBridge.NewProxyInstance(delegateHandle.ToInt64(), interfaze) : IntPtr.Zero;
    }
}
