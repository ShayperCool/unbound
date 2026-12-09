using System;
using System.Collections.Generic;
using System.Text;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class AndroidSdkCompatTests
    {
        sealed class MockConversionProxy : AndroidJavaProxy
        {
            public string LastMethod { get; private set; }
            public int CallCount { get; private set; }

            public MockConversionProxy() : base("com.example.IMockConversionData") { }

            public override IntPtr Invoke(string methodName, IntPtr javaArgs)
            {
                LastMethod = methodName;
                CallCount++;
                return IntPtr.Zero;
            }
        }

        sealed class TypedSdkCallbackProxy : AndroidJavaProxy
        {
            public string LastEvent;
            public int LastCode;
            public bool LastFlag;
            public double LastRevenue;
            public AndroidJavaObject LastMap;

            public TypedSdkCallbackProxy() : base("com.example.ISdkCallback") { }

            public int onEvent(string name, int code, bool flag, double revenue, AndroidJavaObject extras)
            {
                LastEvent = name;
                LastCode = code;
                LastFlag = flag;
                LastRevenue = revenue;
                LastMap = extras;
                return code + 100;
            }

            public string onOptionalMessage(string msg) => msg ?? "was-null";
        }

        sealed class MockSdkReceiver : MonoBehaviour
        {
            public string ReceivedPayload { get; private set; }

            void OnAdRevenuePaid(string payload)
            {
                ReceivedPayload = payload;
            }
        }

        /// <summary>In-memory fake JVM implementing <see cref="IAndroidJniBackend"/> so managed JNI
        /// marshaling, array regions, boxing/unboxing, reflection overload resolution, proxy
        /// callbacks, and exception propagation are exercised end-to-end on desktop hosts.</summary>
        sealed unsafe class FakeJniBackend : IAndroidJniBackend
        {
            const int ModifierStatic = 0x0008;

            sealed class FakeClass
            {
                public string JniName; // e.g. "java/lang/String" or "int"
                public string JavaName; // e.g. "java.lang.String" or "int"
                public FakeClass Super;
                public readonly List<FakeClass> Interfaces = new();
                public readonly List<FakeMethod> Constructors = new();
                public readonly List<FakeMethod> Methods = new();
                public readonly List<FakeField> Fields = new();
            }

            sealed class FakeMethod
            {
                public FakeClass Declaring;
                public string Name;
                public string Signature;
                public bool IsStatic;
                public string[] ParamJavaNames;
                public string ReturnJavaName;
                public Func<FakeObject, jvalue[], object> Impl;
            }

            sealed class FakeField
            {
                public FakeClass Declaring;
                public string Name;
                public string Signature;
                public string TypeJavaName;
                public bool IsStatic;
                public object StaticValue;
            }

            sealed class FakeObject
            {
                public FakeClass Class;
                public object Payload;
                public readonly Dictionary<string, object> Fields = new();
            }

            sealed class FakeException
            {
                public string ClassName;
                public string Message;
                public string[] Frames;
            }

            long _nextHandle = 0x1000;
            readonly Dictionary<IntPtr, object> _handles = new();
            readonly HashSet<IntPtr> _globalRefs = new();
            readonly HashSet<IntPtr> _weakRefs = new();
            readonly Stack<HashSet<IntPtr>> _localFrames = new();
            readonly Dictionary<string, FakeClass> _classes = new();
            readonly Dictionary<FakeClass, IntPtr> _classHandles = new();
            readonly Dictionary<FakeMethod, IntPtr> _methodIds = new();
            readonly Dictionary<IntPtr, FakeMethod> _methodById = new();
            readonly Dictionary<FakeField, IntPtr> _fieldIds = new();
            readonly Dictionary<IntPtr, FakeField> _fieldById = new();

            FakeException _pendingException;
            public int ExceptionDescribeCount { get; private set; }
            public int PushFrameCount { get; private set; }
            public int PopFrameCount { get; private set; }

            public FakeJniBackend()
            {
                _localFrames.Push(new HashSet<IntPtr>());
                RegisterBuiltins();
            }

            IntPtr AllocLocal(object obj)
            {
                if (obj == null) return IntPtr.Zero;
                var h = (IntPtr)(++_nextHandle);
                _handles[h] = obj;
                _localFrames.Peek().Add(h);
                return h;
            }

            object Resolve(IntPtr h) => h != IntPtr.Zero && _handles.TryGetValue(h, out var obj) ? obj : null;

            FakeClass GetOrCreateClass(string jniName, string javaName = null, FakeClass super = null)
            {
                if (_classes.TryGetValue(jniName, out var existing)) return existing;
                var cls = new FakeClass
                {
                    JniName = jniName,
                    JavaName = javaName ?? jniName.Replace('/', '.'),
                    Super = super,
                };
                _classes[jniName] = cls;
                var h = (IntPtr)(++_nextHandle);
                _handles[h] = cls;
                _globalRefs.Add(h);
                _classHandles[cls] = h;
                return cls;
            }

            IntPtr ClassHandle(FakeClass cls) => cls == null ? IntPtr.Zero : _classHandles[cls];

            FakeMethod AddMethod(FakeClass cls, string name, string sig, bool isStatic, string[] paramJavaNames, string returnJavaName, Func<FakeObject, jvalue[], object> impl)
            {
                var m = new FakeMethod
                {
                    Declaring = cls,
                    Name = name,
                    Signature = sig,
                    IsStatic = isStatic,
                    ParamJavaNames = paramJavaNames,
                    ReturnJavaName = returnJavaName,
                    Impl = impl,
                };
                if (name == "<init>") cls.Constructors.Add(m);
                else cls.Methods.Add(m);
                var id = (IntPtr)(++_nextHandle);
                _methodIds[m] = id;
                _methodById[id] = m;
                return m;
            }

            FakeField AddField(FakeClass cls, string name, string sig, string typeJavaName, bool isStatic, object initialValue = null)
            {
                var f = new FakeField
                {
                    Declaring = cls,
                    Name = name,
                    Signature = sig,
                    TypeJavaName = typeJavaName,
                    IsStatic = isStatic,
                    StaticValue = initialValue,
                };
                cls.Fields.Add(f);
                var id = (IntPtr)(++_nextHandle);
                _fieldIds[f] = id;
                _fieldById[id] = f;
                return f;
            }

            void RegisterBuiltins()
            {
                var objCls = GetOrCreateClass("java/lang/Object");
                var classCls = GetOrCreateClass("java/lang/Class", super: objCls);
                var stringCls = GetOrCreateClass("java/lang/String", super: objCls);
                var ctorCls = GetOrCreateClass("java/lang/reflect/Constructor", super: objCls);
                var methodCls = GetOrCreateClass("java/lang/reflect/Method", super: objCls);
                var fieldCls = GetOrCreateClass("java/lang/reflect/Field", super: objCls);
                var throwableCls = GetOrCreateClass("java/lang/Throwable", super: objCls);
                var stackElemCls = GetOrCreateClass("java/lang/StackTraceElement", super: objCls);
                var sysCls = GetOrCreateClass("java/lang/System", super: objCls);
                var illegalArgCls = GetOrCreateClass("java/lang/IllegalArgumentException", super: throwableCls);

                // Primitive class pseudo-types for reflection
                foreach (var p in new[] { "void", "boolean", "byte", "char", "short", "int", "long", "float", "double" })
                    GetOrCreateClass(p, p);
                GetOrCreateClass("[I", "[I", objCls);
                GetOrCreateClass("[B", "[B", objCls);
                GetOrCreateClass("[Ljava/lang/String;", "[Ljava.lang.String;", objCls);

                // java.lang.Object
                AddMethod(objCls, "getClass", "()Ljava/lang/Class;", false, Array.Empty<string>(), "java.lang.Class",
                    (self, _) => self.Class);
                AddMethod(objCls, "toString", "()Ljava/lang/String;", false, Array.Empty<string>(), "java.lang.String",
                    (self, _) =>
                    {
                        if (self.Payload is FakeException ex) return ex.ClassName + ": " + ex.Message;
                        return self.Payload?.ToString() ?? self.Class.JavaName;
                    });

                // java.lang.Throwable / StackTraceElement
                AddMethod(throwableCls, "getStackTrace", "()[Ljava/lang/StackTraceElement;", false, Array.Empty<string>(), "[Ljava.lang.StackTraceElement;",
                    (self, _) =>
                    {
                        if (self.Payload is FakeException ex)
                        {
                            var arr = new object[ex.Frames.Length];
                            for (int i = 0; i < ex.Frames.Length; i++)
                                arr[i] = new FakeObject { Class = stackElemCls, Payload = ex.Frames[i] };
                            return arr;
                        }
                        return Array.Empty<object>();
                    });
                AddMethod(stackElemCls, "toString", "()Ljava/lang/String;", false, Array.Empty<string>(), "java.lang.String",
                    (self, _) => self.Payload?.ToString() ?? string.Empty);

                // java.lang.System
                AddMethod(sysCls, "identityHashCode", "(Ljava/lang/Object;)I", true, new[] { "java.lang.Object" }, "int",
                    (_, args) => args[0].l.GetHashCode());

                // java.lang.Class reflection methods
                AddMethod(classCls, "getName", "()Ljava/lang/String;", false, Array.Empty<string>(), "java.lang.String",
                    (self, _) => ((FakeClass)self.Payload).JavaName);
                AddMethod(classCls, "getConstructors", "()[Ljava/lang/reflect/Constructor;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Constructor;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var arr = new object[target.Constructors.Count];
                        for (int i = 0; i < arr.Length; i++) arr[i] = new FakeObject { Class = ctorCls, Payload = target.Constructors[i] };
                        return arr;
                    });
                AddMethod(classCls, "getDeclaredConstructors", "()[Ljava/lang/reflect/Constructor;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Constructor;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var arr = new object[target.Constructors.Count];
                        for (int i = 0; i < arr.Length; i++) arr[i] = new FakeObject { Class = ctorCls, Payload = target.Constructors[i] };
                        return arr;
                    });
                AddMethod(classCls, "getMethods", "()[Ljava/lang/reflect/Method;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Method;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var list = new List<object>();
                        for (var c = target; c != null; c = c.Super)
                            foreach (var m in c.Methods)
                                list.Add(new FakeObject { Class = methodCls, Payload = m });
                        return list.ToArray();
                    });
                AddMethod(classCls, "getDeclaredMethods", "()[Ljava/lang/reflect/Method;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Method;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var arr = new object[target.Methods.Count];
                        for (int i = 0; i < arr.Length; i++) arr[i] = new FakeObject { Class = methodCls, Payload = target.Methods[i] };
                        return arr;
                    });
                AddMethod(classCls, "getFields", "()[Ljava/lang/reflect/Field;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Field;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var list = new List<object>();
                        for (var c = target; c != null; c = c.Super)
                            foreach (var f in c.Fields)
                                list.Add(new FakeObject { Class = fieldCls, Payload = f });
                        return list.ToArray();
                    });
                AddMethod(classCls, "getDeclaredFields", "()[Ljava/lang/reflect/Field;", false, Array.Empty<string>(), "[Ljava.lang.reflect.Field;",
                    (self, _) =>
                    {
                        var target = (FakeClass)self.Payload;
                        var arr = new object[target.Fields.Count];
                        for (int i = 0; i < arr.Length; i++) arr[i] = new FakeObject { Class = fieldCls, Payload = target.Fields[i] };
                        return arr;
                    });

                // Constructor / Method / Field reflection accessors
                FakeClass FindByJavaName(string javaName)
                {
                    if (_classes.TryGetValue(javaName, out var c)) return c;
                    string jni = javaName.Replace('.', '/');
                    if (_classes.TryGetValue(jni, out c)) return c;
                    return GetOrCreateClass(jni, javaName, objCls);
                }

                AddMethod(ctorCls, "getParameterTypes", "()[Ljava/lang/Class;", false, Array.Empty<string>(), "[Ljava.lang.Class;",
                    (self, _) =>
                    {
                        var m = (FakeMethod)self.Payload;
                        var arr = new object[m.ParamJavaNames.Length];
                        for (int i = 0; i < arr.Length; i++) arr[i] = FindByJavaName(m.ParamJavaNames[i]);
                        return arr;
                    });
                AddMethod(methodCls, "getName", "()Ljava/lang/String;", false, Array.Empty<string>(), "java.lang.String",
                    (self, _) => ((FakeMethod)self.Payload).Name);
                AddMethod(methodCls, "getModifiers", "()I", false, Array.Empty<string>(), "int",
                    (self, _) => ((FakeMethod)self.Payload).IsStatic ? ModifierStatic : 0);
                AddMethod(methodCls, "getParameterTypes", "()[Ljava/lang/Class;", false, Array.Empty<string>(), "[Ljava.lang.Class;",
                    (self, _) =>
                    {
                        var m = (FakeMethod)self.Payload;
                        var arr = new object[m.ParamJavaNames.Length];
                        for (int i = 0; i < arr.Length; i++) arr[i] = FindByJavaName(m.ParamJavaNames[i]);
                        return arr;
                    });
                AddMethod(methodCls, "getReturnType", "()Ljava/lang/Class;", false, Array.Empty<string>(), "java.lang.Class",
                    (self, _) => FindByJavaName(((FakeMethod)self.Payload).ReturnJavaName));

                AddMethod(fieldCls, "getName", "()Ljava/lang/String;", false, Array.Empty<string>(), "java.lang.String",
                    (self, _) => ((FakeField)self.Payload).Name);
                AddMethod(fieldCls, "getModifiers", "()I", false, Array.Empty<string>(), "int",
                    (self, _) => ((FakeField)self.Payload).IsStatic ? ModifierStatic : 0);
                AddMethod(fieldCls, "getDeclaringClass", "()Ljava/lang/Class;", false, Array.Empty<string>(), "java.lang.Class",
                    (self, _) => ((FakeField)self.Payload).Declaring);
                AddMethod(fieldCls, "getType", "()Ljava/lang/Class;", false, Array.Empty<string>(), "java.lang.Class",
                    (self, _) => FindByJavaName(((FakeField)self.Payload).TypeJavaName));

                // Primitive boxing wrappers
                void RegisterWrapper<T>(string jni, string primSig, string primJava, string unboxMethod, Func<jvalue, T> readArg)
                {
                    var cls = GetOrCreateClass(jni, super: objCls);
                    AddMethod(cls, "valueOf", $"({primSig})L{jni};", true, new[] { primJava }, cls.JavaName,
                        (_, args) => new FakeObject { Class = cls, Payload = readArg(args[0]) });
                    AddMethod(cls, unboxMethod, $"(){primSig}", false, Array.Empty<string>(), primJava,
                        (self, _) => self.Payload);
                }

                RegisterWrapper("java/lang/Boolean", "Z", "boolean", "booleanValue", a => a.z);
                RegisterWrapper("java/lang/Byte", "B", "byte", "byteValue", a => a.b);
                RegisterWrapper("java/lang/Short", "S", "short", "shortValue", a => a.s);
                RegisterWrapper("java/lang/Integer", "I", "int", "intValue", a => a.i);
                RegisterWrapper("java/lang/Long", "J", "long", "longValue", a => a.j);
                RegisterWrapper("java/lang/Float", "F", "float", "floatValue", a => a.f);
                RegisterWrapper("java/lang/Double", "D", "double", "doubleValue", a => a.d);
                RegisterWrapper("java/lang/Character", "C", "char", "charValue", a => a.c);

                // java.util.Map / HashMap / List / ArrayList
                var mapIface = GetOrCreateClass("java/util/Map", super: objCls);
                var hashMapCls = GetOrCreateClass("java/util/HashMap", super: objCls);
                hashMapCls.Interfaces.Add(mapIface);
                AddMethod(hashMapCls, "<init>", "()V", false, Array.Empty<string>(), "void",
                    (self, _) => { self.Payload = new Dictionary<object, object>(); return null; });
                AddMethod(hashMapCls, "put", "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;", false, new[] { "java.lang.Object", "java.lang.Object" }, "java.lang.Object",
                    (self, args) =>
                    {
                        var dict = (Dictionary<object, object>)self.Payload;
                        var key = UnwrapPayload(args[0].l);
                        var val = UnwrapPayload(args[1].l);
                        dict.TryGetValue(key, out var prev);
                        dict[key] = val;
                        return WrapIfString(prev);
                    });
                AddMethod(hashMapCls, "get", "(Ljava/lang/Object;)Ljava/lang/Object;", false, new[] { "java.lang.Object" }, "java.lang.Object",
                    (self, args) =>
                    {
                        var dict = (Dictionary<object, object>)self.Payload;
                        var key = UnwrapPayload(args[0].l);
                        return dict.TryGetValue(key, out var val) ? WrapIfString(val) : null;
                    });
                AddMethod(hashMapCls, "size", "()I", false, Array.Empty<string>(), "int",
                    (self, _) => ((Dictionary<object, object>)self.Payload).Count);

                var listIface = GetOrCreateClass("java/util/List", super: objCls);
                var arrayListCls = GetOrCreateClass("java/util/ArrayList", super: objCls);
                arrayListCls.Interfaces.Add(listIface);
                AddMethod(arrayListCls, "<init>", "()V", false, Array.Empty<string>(), "void",
                    (self, _) => { self.Payload = new List<object>(); return null; });
                AddMethod(arrayListCls, "add", "(Ljava/lang/Object;)Z", false, new[] { "java.lang.Object" }, "boolean",
                    (self, args) => { ((List<object>)self.Payload).Add(UnwrapPayload(args[0].l)); return true; });
                AddMethod(arrayListCls, "size", "()I", false, Array.Empty<string>(), "int",
                    (self, _) => ((List<object>)self.Payload).Count);

                // Synthetic commercial SDK helper class using Map, List, arrays, fields, and throwing
                var sdkCls = GetOrCreateClass("com/example/MockSdk", super: objCls);
                var cbIface = GetOrCreateClass("com/example/ISdkCallback", super: objCls);
                AddField(sdkCls, "SDK_VERSION", "I", "int", true, 42);
                AddField(sdkCls, "tag", "Ljava/lang/String;", "java.lang.String", false, "init");
                AddField(sdkCls, "scores", "[I", "[I", false, null);

                AddMethod(sdkCls, "<init>", "()V", false, Array.Empty<string>(), "void", (self, _) => null);
                AddMethod(sdkCls, "sumInts", "([I)I", false, new[] { "[I" }, "int",
                    (_, args) =>
                    {
                        int sum = 0;
                        if (Resolve(args[0].l) is int[] ints)
                            foreach (int v in ints) sum += v;
                        return sum;
                    });
                AddMethod(sdkCls, "echoBytes", "([B)[B", false, new[] { "[B" }, "[B",
                    (_, args) => Resolve(args[0].l) is sbyte[] bytes ? (sbyte[])bytes.Clone() : Array.Empty<sbyte>());
                AddMethod(sdkCls, "joinStrings", "([Ljava/lang/String;)[Ljava/lang/String;", false, new[] { "[Ljava.lang.String;" }, "[Ljava.lang.String;",
                    (_, args) =>
                    {
                        if (Resolve(args[0].l) is object[] arr)
                        {
                            var outArr = new object[arr.Length];
                            for (int i = 0; i < arr.Length; i++)
                                outArr[i] = new FakeObject { Class = stringCls, Payload = "ok:" + ((arr[i] as FakeObject)?.Payload ?? arr[i]) };
                            return outArr;
                        }
                        return Array.Empty<object>();
                    });
                // Takes interface `java.util.Map` (caller passes `HashMap`!) and `java.util.List` (caller passes `ArrayList`!)
                AddMethod(sdkCls, "trackEvent", "(Ljava/lang/String;Ljava/util/Map;Ljava/util/List;)I", false,
                    new[] { "java.lang.String", "java.util.Map", "java.util.List" }, "int",
                    (_, args) =>
                    {
                        var map = ((FakeObject)Resolve(args[1].l)).Payload as Dictionary<object, object>;
                        var list = ((FakeObject)Resolve(args[2].l)).Payload as List<object>;
                        return (map?.Count ?? 0) * 10 + (list?.Count ?? 0);
                    });
                AddMethod(sdkCls, "failWithException", "(Ljava/lang/String;)V", false, new[] { "java.lang.String" }, "void",
                    (_, args) =>
                    {
                        string msg = UnwrapPayload(args[0].l)?.ToString() ?? "boom";
                        _pendingException = new FakeException
                        {
                            ClassName = "java.lang.IllegalArgumentException",
                            Message = msg,
                            Frames = new[] { "com.example.MockSdk.failWithException(MockSdk.java:88)", "com.unity3d.player.UnityPlayer.nativeRender(Native Method)" },
                        };
                        return null;
                    });
                AddMethod(sdkCls, "invokeCallback", "(Lcom/example/ISdkCallback;)I", false, new[] { "com.example.ISdkCallback" }, "int",
                    (_, args) =>
                    {
                        var proxyObj = (FakeObject)Resolve(args[0].l);
                        long handle = (long)proxyObj.Payload;
                        var mapObj = new FakeObject { Class = hashMapCls, Payload = new Dictionary<object, object> { ["currency"] = "USD" } };
                        var jArgs = new object[]
                        {
                            new FakeObject { Class = stringCls, Payload = "purchase" },
                            new FakeObject { Class = _classes["java/lang/Integer"], Payload = 7 },
                            new FakeObject { Class = _classes["java/lang/Boolean"], Payload = true },
                            new FakeObject { Class = _classes["java/lang/Double"], Payload = 4.99 },
                            mapObj,
                        };
                        IntPtr argsHandle = AllocLocal(jArgs);
                        IntPtr retPtr = AndroidProxyRegistry.Invoke(handle, "onEvent", argsHandle);
                        var retObj = Resolve(retPtr) as FakeObject;
                        return retObj?.Payload is int n ? n : -1;
                    });
                _ = illegalArgCls;
                _ = cbIface;
            }

            object UnwrapPayload(IntPtr h)
            {
                var obj = Resolve(h);
                return obj is FakeObject fo ? fo.Payload : obj;
            }

            object WrapIfString(object value)
            {
                if (value is string s) return new FakeObject { Class = _classes["java/lang/String"], Payload = s };
                return value;
            }

            bool IsAssignable(FakeClass sub, FakeClass sup)
            {
                if (sub == null || sup == null) return false;
                if (sub == sup) return true;
                if (sup.JniName == "java/lang/Object") return true;
                for (var c = sub; c != null; c = c.Super)
                {
                    if (c == sup) return true;
                    foreach (var iface in c.Interfaces)
                        if (IsAssignable(iface, sup)) return true;
                }
                return false;
            }

            FakeClass ClassFromHandle(IntPtr h)
            {
                var obj = Resolve(h);
                if (obj is FakeClass fc) return fc;
                if (obj is FakeObject fo && fo.Payload is FakeClass pfc) return pfc;
                return null;
            }

            FakeObject ObjectFromHandle(IntPtr h)
            {
                var obj = Resolve(h);
                if (obj is FakeObject fo) return fo;
                if (obj is FakeClass fc) return new FakeObject { Class = _classes["java/lang/Class"], Payload = fc };
                return null;
            }

            static jvalue[] CopyArgs(jvalue* args, int count)
            {
                var result = new jvalue[count];
                if (args != null)
                    for (int i = 0; i < count; i++) result[i] = args[i];
                return result;
            }

            object InvokeMethod(IntPtr targetHandle, IntPtr methodID, jvalue* argsPtr, bool isStatic)
            {
                if (!_methodById.TryGetValue(methodID, out var m)) return null;
                var args = CopyArgs(argsPtr, m.ParamJavaNames.Length);
                FakeObject self = isStatic ? null : ObjectFromHandle(targetHandle);
                return m.Impl(self, args);
            }

            public IntPtr GetJavaVM() => (IntPtr)0x7777;
            public int AttachCurrentThread() => 0;
            public int DetachCurrentThread() => 0;
            public int GetVersion() => 0x00010006;
            public IntPtr FindClass(string name)
            {
                if (name == null) return IntPtr.Zero;
                return _classes.TryGetValue(name, out var cls) ? AllocLocal(cls) : IntPtr.Zero;
            }
            public IntPtr FromReflectedMethod(IntPtr refMethod)
            {
                var obj = Resolve(refMethod) as FakeObject;
                return obj?.Payload is FakeMethod m && _methodIds.TryGetValue(m, out var id) ? id : IntPtr.Zero;
            }
            public IntPtr FromReflectedField(IntPtr refField)
            {
                var obj = Resolve(refField) as FakeObject;
                return obj?.Payload is FakeField f && _fieldIds.TryGetValue(f, out var id) ? id : IntPtr.Zero;
            }
            public IntPtr ToReflectedMethod(IntPtr clazz, IntPtr methodID, bool isStatic)
            {
                if (!_methodById.TryGetValue(methodID, out var m)) return IntPtr.Zero;
                var cls = m.Name == "<init>" ? _classes["java/lang/reflect/Constructor"] : _classes["java/lang/reflect/Method"];
                return AllocLocal(new FakeObject { Class = cls, Payload = m });
            }
            public IntPtr ToReflectedField(IntPtr clazz, IntPtr fieldID, bool isStatic)
            {
                if (!_fieldById.TryGetValue(fieldID, out var f)) return IntPtr.Zero;
                return AllocLocal(new FakeObject { Class = _classes["java/lang/reflect/Field"], Payload = f });
            }
            public IntPtr GetSuperclass(IntPtr clazz)
            {
                var fc = ClassFromHandle(clazz);
                return fc?.Super != null ? AllocLocal(fc.Super) : IntPtr.Zero;
            }
            public bool IsAssignableFrom(IntPtr clazz1, IntPtr clazz2) => IsAssignable(ClassFromHandle(clazz1), ClassFromHandle(clazz2));
            public int Throw(IntPtr obj)
            {
                if (Resolve(obj) is FakeObject fo && fo.Payload is FakeException ex)
                {
                    _pendingException = ex;
                    return 0;
                }
                return -1;
            }
            public int ThrowNew(IntPtr clazz, string message)
            {
                var fc = ClassFromHandle(clazz);
                _pendingException = new FakeException
                {
                    ClassName = fc?.JavaName ?? "java.lang.Exception",
                    Message = message ?? string.Empty,
                    Frames = new[] { "Native.throwNew(Unknown Source)" },
                };
                return 0;
            }
            public IntPtr ExceptionOccurred()
            {
                if (_pendingException == null) return IntPtr.Zero;
                var cls = _classes.TryGetValue(_pendingException.ClassName.Replace('.', '/'), out var c)
                    ? c
                    : _classes["java/lang/Throwable"];
                return AllocLocal(new FakeObject { Class = cls, Payload = _pendingException });
            }
            public void ExceptionDescribe() => ExceptionDescribeCount++;
            public void ExceptionClear() => _pendingException = null;
            public void FatalError(string message) { }
            public int PushLocalFrame(int capacity)
            {
                PushFrameCount++;
                _localFrames.Push(new HashSet<IntPtr>());
                return 0;
            }
            public IntPtr PopLocalFrame(IntPtr ptr)
            {
                PopFrameCount++;
                object promoted = ptr != IntPtr.Zero ? Resolve(ptr) : null;
                if (_localFrames.Count > 1)
                {
                    var top = _localFrames.Pop();
                    foreach (var h in top)
                        if (!_globalRefs.Contains(h) && !_weakRefs.Contains(h))
                            _handles.Remove(h);
                }
                return promoted != null ? AllocLocal(promoted) : IntPtr.Zero;
            }
            public IntPtr NewGlobalRef(IntPtr obj)
            {
                var target = Resolve(obj);
                if (target == null) return IntPtr.Zero;
                var h = (IntPtr)(++_nextHandle);
                _handles[h] = target;
                _globalRefs.Add(h);
                return h;
            }
            public void DeleteGlobalRef(IntPtr obj)
            {
                if (_globalRefs.Remove(obj)) _handles.Remove(obj);
            }
            public IntPtr NewWeakGlobalRef(IntPtr obj)
            {
                var target = Resolve(obj);
                if (target == null) return IntPtr.Zero;
                var h = (IntPtr)(++_nextHandle);
                _handles[h] = target;
                _weakRefs.Add(h);
                return h;
            }
            public void DeleteWeakGlobalRef(IntPtr obj)
            {
                if (_weakRefs.Remove(obj)) _handles.Remove(obj);
            }
            public IntPtr NewLocalRef(IntPtr obj) => AllocLocal(Resolve(obj));
            public void DeleteLocalRef(IntPtr obj)
            {
                if (obj == IntPtr.Zero || _globalRefs.Contains(obj) || _weakRefs.Contains(obj)) return;
                _localFrames.Peek().Remove(obj);
                _handles.Remove(obj);
            }
            public bool IsSameObject(IntPtr obj1, IntPtr obj2) => ReferenceEquals(Resolve(obj1), Resolve(obj2));
            public int EnsureLocalCapacity(int capacity) => 0;
            public IntPtr AllocObject(IntPtr clazz)
            {
                var fc = ClassFromHandle(clazz);
                return fc != null ? AllocLocal(new FakeObject { Class = fc }) : IntPtr.Zero;
            }
            public IntPtr NewObjectA(IntPtr clazz, IntPtr methodID, jvalue* args)
            {
                var fc = ClassFromHandle(clazz);
                if (fc == null || !_methodById.TryGetValue(methodID, out var ctor)) return IntPtr.Zero;
                var instance = new FakeObject { Class = fc };
                ctor.Impl(instance, CopyArgs(args, ctor.ParamJavaNames.Length));
                return AllocLocal(instance);
            }
            public IntPtr GetObjectClass(IntPtr obj)
            {
                var raw = Resolve(obj);
                if (raw is FakeObject fo) return AllocLocal(fo.Class);
                if (raw is FakeClass) return AllocLocal(_classes["java/lang/Class"]);
                if (raw != null) return AllocLocal(_classes["java/lang/Object"]);
                return IntPtr.Zero;
            }
            public bool IsInstanceOf(IntPtr obj, IntPtr clazz)
            {
                var targetCls = ClassFromHandle(clazz);
                if (targetCls == null) return false;
                var raw = Resolve(obj);
                if (raw == null) return true;
                if (raw is FakeObject fo) return IsAssignable(fo.Class, targetCls);
                if (raw is FakeClass) return IsAssignable(_classes["java/lang/Class"], targetCls);
                return false;
            }
            public IntPtr GetMethodID(IntPtr clazz, string name, string sig)
            {
                var fc = ClassFromHandle(clazz);
                for (var c = fc; c != null; c = c.Super)
                {
                    var list = name == "<init>" ? c.Constructors : c.Methods;
                    foreach (var m in list)
                        if (!m.IsStatic && m.Name == name && m.Signature == sig)
                            return _methodIds[m];
                }
                return IntPtr.Zero;
            }
            public IntPtr GetStaticMethodID(IntPtr clazz, string name, string sig)
            {
                var fc = ClassFromHandle(clazz);
                for (var c = fc; c != null; c = c.Super)
                    foreach (var m in c.Methods)
                        if (m.IsStatic && m.Name == name && m.Signature == sig)
                            return _methodIds[m];
                return IntPtr.Zero;
            }
            public IntPtr GetFieldID(IntPtr clazz, string name, string sig)
            {
                var fc = ClassFromHandle(clazz);
                for (var c = fc; c != null; c = c.Super)
                    foreach (var f in c.Fields)
                        if (!f.IsStatic && f.Name == name && f.Signature == sig)
                            return _fieldIds[f];
                return IntPtr.Zero;
            }
            public IntPtr GetStaticFieldID(IntPtr clazz, string name, string sig)
            {
                var fc = ClassFromHandle(clazz);
                for (var c = fc; c != null; c = c.Super)
                    foreach (var f in c.Fields)
                        if (f.IsStatic && f.Name == name && f.Signature == sig)
                            return _fieldIds[f];
                return IntPtr.Zero;
            }

            public IntPtr NewString(char* chars, int length) =>
                AllocLocal(new FakeObject { Class = _classes["java/lang/String"], Payload = chars == null ? string.Empty : new string(chars, 0, length) });
            public IntPtr NewStringUTF(string bytes) =>
                AllocLocal(new FakeObject { Class = _classes["java/lang/String"], Payload = bytes ?? string.Empty });
            public int GetStringLength(IntPtr str) => (Resolve(str) as FakeObject)?.Payload is string s ? s.Length : 0;
            public int GetStringUTFLength(IntPtr str) => (Resolve(str) as FakeObject)?.Payload is string s ? Encoding.UTF8.GetByteCount(s) : 0;
            public string GetStringChars(IntPtr str) => (Resolve(str) as FakeObject)?.Payload as string;
            public string GetStringUTFChars(IntPtr str) => (Resolve(str) as FakeObject)?.Payload as string ?? string.Empty;

            IntPtr ReturnObject(object res)
            {
                if (res == null) return IntPtr.Zero;
                if (res is string s) return AllocLocal(new FakeObject { Class = _classes["java/lang/String"], Payload = s });
                return AllocLocal(res);
            }

            public IntPtr CallObjectMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => ReturnObject(InvokeMethod(obj, methodID, args, false));
            public bool CallBooleanMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is bool b && b;
            public sbyte CallSByteMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is sbyte v ? v : default;
            public char CallCharMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is char v ? v : default;
            public short CallShortMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is short v ? v : default;
            public int CallIntMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is int v ? v : default;
            public long CallLongMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is long v ? v : default;
            public float CallFloatMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is float v ? v : default;
            public double CallDoubleMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false) is double v ? v : default;
            public void CallVoidMethodA(IntPtr obj, IntPtr methodID, jvalue* args) => InvokeMethod(obj, methodID, args, false);

            public IntPtr CallStaticObjectMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => ReturnObject(InvokeMethod(clazz, methodID, args, true));
            public bool CallStaticBooleanMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is bool b && b;
            public sbyte CallStaticSByteMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is sbyte v ? v : default;
            public char CallStaticCharMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is char v ? v : default;
            public short CallStaticShortMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is short v ? v : default;
            public int CallStaticIntMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is int v ? v : default;
            public long CallStaticLongMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is long v ? v : default;
            public float CallStaticFloatMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is float v ? v : default;
            public double CallStaticDoubleMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true) is double v ? v : default;
            public void CallStaticVoidMethodA(IntPtr clazz, IntPtr methodID, jvalue* args) => InvokeMethod(clazz, methodID, args, true);

            object ReadField(IntPtr target, IntPtr fieldID, bool isStatic)
            {
                if (!_fieldById.TryGetValue(fieldID, out var f)) return null;
                if (isStatic) return f.StaticValue;
                var obj = ObjectFromHandle(target);
                if (obj == null) return null;
                return obj.Fields.TryGetValue(f.Name, out var v) ? v : f.StaticValue;
            }

            void WriteField(IntPtr target, IntPtr fieldID, object val, bool isStatic)
            {
                if (!_fieldById.TryGetValue(fieldID, out var f)) return;
                if (isStatic) { f.StaticValue = val; return; }
                var obj = ObjectFromHandle(target);
                if (obj != null) obj.Fields[f.Name] = val;
            }

            public IntPtr GetObjectField(IntPtr obj, IntPtr fieldID) => ReturnObject(ReadField(obj, fieldID, false));
            public bool GetBooleanField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is bool v && v;
            public sbyte GetSByteField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is sbyte v ? v : default;
            public char GetCharField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is char v ? v : default;
            public short GetShortField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is short v ? v : default;
            public int GetIntField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is int v ? v : default;
            public long GetLongField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is long v ? v : default;
            public float GetFloatField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is float v ? v : default;
            public double GetDoubleField(IntPtr obj, IntPtr fieldID) => ReadField(obj, fieldID, false) is double v ? v : default;

            public void SetObjectField(IntPtr obj, IntPtr fieldID, IntPtr val) => WriteField(obj, fieldID, Resolve(val), false);
            public void SetBooleanField(IntPtr obj, IntPtr fieldID, bool val) => WriteField(obj, fieldID, val, false);
            public void SetSByteField(IntPtr obj, IntPtr fieldID, sbyte val) => WriteField(obj, fieldID, val, false);
            public void SetCharField(IntPtr obj, IntPtr fieldID, char val) => WriteField(obj, fieldID, val, false);
            public void SetShortField(IntPtr obj, IntPtr fieldID, short val) => WriteField(obj, fieldID, val, false);
            public void SetIntField(IntPtr obj, IntPtr fieldID, int val) => WriteField(obj, fieldID, val, false);
            public void SetLongField(IntPtr obj, IntPtr fieldID, long val) => WriteField(obj, fieldID, val, false);
            public void SetFloatField(IntPtr obj, IntPtr fieldID, float val) => WriteField(obj, fieldID, val, false);
            public void SetDoubleField(IntPtr obj, IntPtr fieldID, double val) => WriteField(obj, fieldID, val, false);

            public IntPtr GetStaticObjectField(IntPtr clazz, IntPtr fieldID) => ReturnObject(ReadField(clazz, fieldID, true));
            public bool GetStaticBooleanField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is bool v && v;
            public sbyte GetStaticSByteField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is sbyte v ? v : default;
            public char GetStaticCharField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is char v ? v : default;
            public short GetStaticShortField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is short v ? v : default;
            public int GetStaticIntField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is int v ? v : default;
            public long GetStaticLongField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is long v ? v : default;
            public float GetStaticFloatField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is float v ? v : default;
            public double GetStaticDoubleField(IntPtr clazz, IntPtr fieldID) => ReadField(clazz, fieldID, true) is double v ? v : default;

            public void SetStaticObjectField(IntPtr clazz, IntPtr fieldID, IntPtr val) => WriteField(clazz, fieldID, Resolve(val), true);
            public void SetStaticBooleanField(IntPtr clazz, IntPtr fieldID, bool val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticSByteField(IntPtr clazz, IntPtr fieldID, sbyte val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticCharField(IntPtr clazz, IntPtr fieldID, char val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticShortField(IntPtr clazz, IntPtr fieldID, short val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticIntField(IntPtr clazz, IntPtr fieldID, int val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticLongField(IntPtr clazz, IntPtr fieldID, long val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticFloatField(IntPtr clazz, IntPtr fieldID, float val) => WriteField(clazz, fieldID, val, true);
            public void SetStaticDoubleField(IntPtr clazz, IntPtr fieldID, double val) => WriteField(clazz, fieldID, val, true);

            public int GetArrayLength(IntPtr array) => Resolve(array) is Array a ? a.Length : 0;
            public IntPtr NewBooleanArray(int size) => AllocLocal(new byte[size]);
            public IntPtr NewSByteArray(int size) => AllocLocal(new sbyte[size]);
            public IntPtr NewCharArray(int size) => AllocLocal(new ushort[size]);
            public IntPtr NewShortArray(int size) => AllocLocal(new short[size]);
            public IntPtr NewIntArray(int size) => AllocLocal(new int[size]);
            public IntPtr NewLongArray(int size) => AllocLocal(new long[size]);
            public IntPtr NewFloatArray(int size) => AllocLocal(new float[size]);
            public IntPtr NewDoubleArray(int size) => AllocLocal(new double[size]);
            public IntPtr NewObjectArray(int size, IntPtr clazz, IntPtr init)
            {
                var arr = new object[size];
                var initObj = Resolve(init);
                if (initObj != null) Array.Fill(arr, initObj);
                return AllocLocal(arr);
            }

            public IntPtr GetObjectArrayElement(IntPtr array, int index)
            {
                if (Resolve(array) is object[] arr && index >= 0 && index < arr.Length)
                    return AllocLocal(arr[index]);
                return IntPtr.Zero;
            }
            public void SetObjectArrayElement(IntPtr array, int index, IntPtr obj)
            {
                if (Resolve(array) is object[] arr && index >= 0 && index < arr.Length)
                    arr[index] = Resolve(obj);
            }

            public void GetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf) { var a = (byte[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetBooleanArrayRegion(IntPtr array, int start, int len, byte* buf) { var a = (byte[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf) { var a = (sbyte[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetSByteArrayRegion(IntPtr array, int start, int len, sbyte* buf) { var a = (sbyte[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetCharArrayRegion(IntPtr array, int start, int len, ushort* buf) { var a = (ushort[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetCharArrayRegion(IntPtr array, int start, int len, ushort* buf) { var a = (ushort[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetShortArrayRegion(IntPtr array, int start, int len, short* buf) { var a = (short[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetShortArrayRegion(IntPtr array, int start, int len, short* buf) { var a = (short[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetIntArrayRegion(IntPtr array, int start, int len, int* buf) { var a = (int[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetIntArrayRegion(IntPtr array, int start, int len, int* buf) { var a = (int[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetLongArrayRegion(IntPtr array, int start, int len, long* buf) { var a = (long[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetLongArrayRegion(IntPtr array, int start, int len, long* buf) { var a = (long[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetFloatArrayRegion(IntPtr array, int start, int len, float* buf) { var a = (float[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetFloatArrayRegion(IntPtr array, int start, int len, float* buf) { var a = (float[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }
            public void GetDoubleArrayRegion(IntPtr array, int start, int len, double* buf) { var a = (double[])Resolve(array); for (int i = 0; i < len; i++) buf[i] = a[start + i]; }
            public void SetDoubleArrayRegion(IntPtr array, int start, int len, double* buf) { var a = (double[])Resolve(array); for (int i = 0; i < len; i++) a[start + i] = buf[i]; }

            public IntPtr NewDirectByteBuffer(byte* buffer, long capacity) => AllocLocal(Tuple.Create((IntPtr)buffer, capacity));
            public sbyte* GetDirectBufferAddress(IntPtr buffer) => Resolve(buffer) is Tuple<IntPtr, long> t ? (sbyte*)t.Item1 : null;
            public long GetDirectBufferCapacity(IntPtr buffer) => Resolve(buffer) is Tuple<IntPtr, long> t ? t.Item2 : -1;
            public int RegisterNatives(IntPtr clazz, JNINativeMethod[] methods) => 0;
            public int UnregisterNatives(IntPtr clazz) => 0;

            public IntPtr NewProxyInstance(long delegateHandle, IntPtr interfaceClass)
            {
                var iface = ClassFromHandle(interfaceClass) ?? _classes["java/lang/Object"];
                return AllocLocal(new FakeObject { Class = iface, Payload = delegateHandle });
            }
        }

        [Fact]
        public void ProxyRegistry_DispatchesAndReleasesAndroidJavaProxy()
        {
            var proxy = new MockConversionProxy();
            long handle = AndroidProxyRegistry.Register(proxy);
            Assert.True(handle > 0);

            AndroidProxyRegistry.Invoke(handle, "onConversionDataSuccess", IntPtr.Zero);
            Assert.Equal("onConversionDataSuccess", proxy.LastMethod);
            Assert.Equal(1, proxy.CallCount);

            AndroidProxyRegistry.Release(handle);
            AndroidProxyRegistry.Invoke(handle, "onConversionDataFail", IntPtr.Zero);
            Assert.Equal(1, proxy.CallCount);
        }

        [Fact]
        public void UnitySendMessageBridge_DispatchesToMatchingGameObject()
        {
            var go = new GameObject("SdkBridgeReceiver");
            var receiver = go.AddComponent<MockSdkReceiver>();
            try
            {
                AndroidUnityMessageBridge.Dispatch("SdkBridgeReceiver", "OnAdRevenuePaid", "{\"usd\":0.05}");
                Assert.Equal("{\"usd\":0.05}", receiver.ReceivedPayload);

                // Missing GameObject is safely ignored (no throw).
                AndroidUnityMessageBridge.Dispatch("NoSuchGameObject", "OnAdRevenuePaid", "ignored");
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DesktopEditor_KeepsAndroidJniInactive()
        {
            if (!OperatingSystem.IsAndroid())
            {
                Assert.False(AndroidBridge.IsActive);
                Assert.Equal(IntPtr.Zero, AndroidJNI.GetJavaVM());
                Assert.Equal(string.Empty, AndroidJNI.GetStringUTFChars(IntPtr.Zero));
            }
        }

        [Fact]
        public void JniPrimitiveAndObjectArrays_RoundTripCorrectly()
        {
            var fake = new FakeJniBackend();
            using var _ = AndroidBridge.UseTestBackend(fake);

            // Primitive arrays via AndroidJNIHelper.ConvertToJNIArray / ConvertFromJNIArray
            var bools = new[] { true, false, true, true };
            IntPtr jBools = AndroidJNIHelper.ConvertToJNIArray(bools);
            Assert.Equal(bools, AndroidJNIHelper.ConvertFromJNIArray<bool[]>(jBools));
            Assert.True(AndroidJNI.GetBooleanArrayElement(jBools, 0));
            AndroidJNI.SetBooleanArrayElement(jBools, 1, true);
            Assert.True(AndroidJNI.GetBooleanArrayElement(jBools, 1));

            var sbytes = new sbyte[] { -128, -1, 0, 42, 127 };
            IntPtr jSBytes = AndroidJNIHelper.ConvertToJNIArray(sbytes);
            Assert.Equal(sbytes, AndroidJNIHelper.ConvertFromJNIArray<sbyte[]>(jSBytes));
            Assert.Equal(new byte[] { 128, 255, 0, 42, 127 }, AndroidJNIHelper.ConvertFromJNIArray<byte[]>(jSBytes));

            var chars = new[] { 'U', 'n', 'b', 'o', 'u', 'n', 'd' };
            IntPtr jChars = AndroidJNIHelper.ConvertToJNIArray(chars);
            Assert.Equal(chars, AndroidJNIHelper.ConvertFromJNIArray<char[]>(jChars));

            var shorts = new short[] { -32000, 0, 12345 };
            IntPtr jShorts = AndroidJNIHelper.ConvertToJNIArray(shorts);
            Assert.Equal(shorts, AndroidJNIHelper.ConvertFromJNIArray<short[]>(jShorts));

            var ints = new[] { -10, 0, 42, 999999 };
            IntPtr jInts = AndroidJNIHelper.ConvertToJNIArray(ints);
            Assert.Equal(ints, AndroidJNIHelper.ConvertFromJNIArray<int[]>(jInts));
            AndroidJNI.SetIntArrayElement(jInts, 1, 777);
            Assert.Equal(777, AndroidJNI.GetIntArrayElement(jInts, 1));

            var longs = new[] { long.MinValue, 0L, long.MaxValue };
            IntPtr jLongs = AndroidJNIHelper.ConvertToJNIArray(longs);
            Assert.Equal(longs, AndroidJNIHelper.ConvertFromJNIArray<long[]>(jLongs));

            var floats = new[] { -1.5f, 0f, 3.25f };
            IntPtr jFloats = AndroidJNIHelper.ConvertToJNIArray(floats);
            Assert.Equal(floats, AndroidJNIHelper.ConvertFromJNIArray<float[]>(jFloats));

            var doubles = new[] { -2.75, 0.0, 99.125 };
            IntPtr jDoubles = AndroidJNIHelper.ConvertToJNIArray(doubles);
            Assert.Equal(doubles, AndroidJNIHelper.ConvertFromJNIArray<double[]>(jDoubles));

            // String[] object array round-trip (including null element)
            var strings = new[] { "firebase", null, "applovin" };
            IntPtr jStrings = AndroidJNIHelper.ConvertToJNIArray(strings);
            Assert.Equal(strings, AndroidJNIHelper.ConvertFromJNIArray<string[]>(jStrings));
        }

        [Fact]
        public void JniBoxingAndUnboxing_AllPrimitiveWrappersAndFrames()
        {
            var fake = new FakeJniBackend();
            using var _ = AndroidBridge.UseTestBackend(fake);

            Assert.Equal(0, AndroidJNI.PushLocalFrame(32));

            IntPtr jBool = AndroidJNIHelper.Box(true);
            AndroidJNIHelper.Unbox(jBool, out bool bVal);
            Assert.True(bVal);

            IntPtr jByte = AndroidJNIHelper.Box((sbyte)-42);
            AndroidJNIHelper.Unbox(jByte, out sbyte sbVal);
            Assert.Equal((sbyte)-42, sbVal);

            IntPtr jShort = AndroidJNIHelper.Box((short)1234);
            AndroidJNIHelper.Unbox(jShort, out short sVal);
            Assert.Equal((short)1234, sVal);

            IntPtr jInt = AndroidJNIHelper.Box(987654);
            AndroidJNIHelper.Unbox(jInt, out int iVal);
            Assert.Equal(987654, iVal);

            IntPtr jLong = AndroidJNIHelper.Box(1234567890123L);
            AndroidJNIHelper.Unbox(jLong, out long lVal);
            Assert.Equal(1234567890123L, lVal);

            IntPtr jFloat = AndroidJNIHelper.Box(2.5f);
            AndroidJNIHelper.Unbox(jFloat, out float fVal);
            Assert.Equal(2.5f, fVal);

            IntPtr jDouble = AndroidJNIHelper.Box(6.25);
            AndroidJNIHelper.Unbox(jDouble, out double dVal);
            Assert.Equal(6.25, dVal);

            IntPtr jChar = AndroidJNIHelper.Box('Z');
            AndroidJNIHelper.Unbox(jChar, out char cVal);
            Assert.Equal('Z', cVal);

            // Global/weak ref & class hierarchy checks
            IntPtr globalInt = AndroidJNI.NewGlobalRef(jInt);
            Assert.True(AndroidJNI.IsSameObject(jInt, globalInt));
            IntPtr intCls = AndroidJNI.GetObjectClass(globalInt);
            Assert.True(AndroidJNI.IsInstanceOf(globalInt, intCls));
            IntPtr objCls = AndroidJNI.GetSuperclass(intCls);
            Assert.NotEqual(IntPtr.Zero, objCls);
            Assert.True(AndroidJNI.IsAssignableFrom(intCls, objCls));

            IntPtr promoted = AndroidJNI.PopLocalFrame(jInt);
            Assert.True(AndroidJNI.IsSameObject(promoted, globalInt));
            Assert.Equal(1, fake.PushFrameCount);
            Assert.Equal(1, fake.PopFrameCount);
            AndroidJNI.DeleteGlobalRef(globalInt);
        }

        [Fact]
        public void AndroidJavaObject_ReflectionArraysMapListFieldsProxyAndExceptions()
        {
            var fake = new FakeJniBackend();
            using var _ = AndroidBridge.UseTestBackend(fake);

            using var sdk = new AndroidJavaObject("com.example.MockSdk");
            using var sdkClass = new AndroidJavaClass("com.example.MockSdk");

            // Static & instance fields (primitive, string, int[])
            Assert.Equal(42, sdkClass.GetStatic<int>("SDK_VERSION"));
            Assert.Equal("init", sdk.Get<string>("tag"));
            sdk.Set("tag", "configured");
            Assert.Equal("configured", sdk.Get<string>("tag"));
            sdk.Set("scores", new[] { 10, 20, 30 });
            Assert.Equal(new[] { 10, 20, 30 }, sdk.Get<int[]>("scores"));

            // Method calls with int[], byte[]/sbyte[], string[]
            Assert.Equal(15, sdk.Call<int, int>("sumInts", new[] { 1, 2, 3, 4, 5 }));
            Assert.Equal(new sbyte[] { 1, -2, 3 }, sdk.Call<sbyte[], sbyte>("echoBytes", new sbyte[] { 1, -2, 3 }));
            Assert.Equal(new[] { "ok:a", "ok:b" }, sdk.Call<string[], string>("joinStrings", new[] { "a", "b" }));

            // Reflection overload resolution with HashMap -> Map and ArrayList -> List
            using var map = new AndroidJavaObject("java.util.HashMap");
            map.Call<AndroidJavaObject>("put", "item", "gems");
            map.Call<AndroidJavaObject>("put", "tier", "gold");
            Assert.Equal(2, map.Call<int>("size"));

            using var list = new AndroidJavaObject("java.util.ArrayList");
            list.Call<bool>("add", "banner");
            list.Call<bool>("add", "interstitial");
            list.Call<bool>("add", "rewarded");
            Assert.Equal(3, list.Call<int>("size"));

            Assert.Equal(23, sdk.Call<int>("trackEvent", "ad_loaded", map, list));

            // AndroidJavaProxy callback with boxed primitive/string unboxing + AndroidJavaObject passthrough + boxed return
            var callback = new TypedSdkCallbackProxy();
            int cbResult = sdk.Call<int>("invokeCallback", callback);
            Assert.Equal(107, cbResult);
            Assert.Equal("purchase", callback.LastEvent);
            Assert.Equal(7, callback.LastCode);
            Assert.True(callback.LastFlag);
            Assert.Equal(4.99, callback.LastRevenue);
            Assert.NotNull(callback.LastMap);
            Assert.Equal(1, callback.LastMap.Call<int>("size"));

            // Null reference parameter matching in AndroidJavaProxy.Invoke
            using var nullRet = callback.Invoke("onOptionalMessage", new object[] { null });
            Assert.NotNull(nullRet);
            Assert.Equal("was-null", AndroidJNI.GetStringChars(nullRet.GetRawObject()));

            // Exception propagation: Java exception becomes AndroidJavaException with message + Java stack trace
            var ex = Assert.Throws<AndroidJavaException>(() => sdk.Call("failWithException", "bad sdk key"));
            Assert.Contains("IllegalArgumentException", ex.Message);
            Assert.Contains("bad sdk key", ex.Message);
            Assert.Contains("MockSdk.java:88", ex.StackTrace);
            Assert.Equal(IntPtr.Zero, AndroidJNI.ExceptionOccurred());

            // ExceptionDescribe forwarding
            AndroidJNI.ExceptionDescribe();
            Assert.Equal(1, fake.ExceptionDescribeCount);
        }
    }
}
