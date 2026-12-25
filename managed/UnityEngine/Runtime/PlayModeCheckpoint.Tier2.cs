using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Net.Sockets;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class PlayModeCheckpoint
    {
        // Compact tagged binary value representation for Tier 2 arbitrary CLR object graphs.
        const byte ValNull = 0;
        const byte ValBool = 1;
        const byte ValByte = 2;
        const byte ValSByte = 3;
        const byte ValInt16 = 4;
        const byte ValUInt16 = 5;
        const byte ValInt32 = 6;
        const byte ValUInt32 = 7;
        const byte ValInt64 = 8;
        const byte ValUInt64 = 9;
        const byte ValSingle = 10;
        const byte ValDouble = 11;
        const byte ValChar = 12;
        const byte ValDecimal = 13;
        const byte ValString = 14;
        const byte ValEnum = 15;
        const byte ValVector2 = 16;
        const byte ValVector3 = 17;
        const byte ValVector4 = 18;
        const byte ValQuaternion = 19;
        const byte ValColor = 20;
        const byte ValColor32 = 21;
        const byte ValRect = 22;
        const byte ValBounds = 23;
        const byte ValMatrix4x4 = 24;
        const byte ValVector2Int = 25;
        const byte ValVector3Int = 26;
        const byte ValLayerMask = 27;
        const byte ValDateTime = 28;
        const byte ValTimeSpan = 29;
        const byte ValGuid = 30;
        const byte ValUnityObject = 31;
        const byte ValSystemType = 32;
        const byte ValManagedBackRef = 33;
        const byte ValPrimitiveArray = 34;
        const byte ValObjectArray = 35;
        const byte ValMultiDimArray = 36;
        const byte ValList = 37;
        const byte ValDictionary = 38;
        const byte ValHashSet = 39;
        const byte ValStruct = 40;
        const byte ValManagedObject = 41;
        const byte ValSkipped = 42;
        const byte ValLinkedList = 43;
        const byte ValNativeArray = 44;
        const byte ValNativeList = 45;
        const byte ValYieldInstruction = 46;
        const byte ValCoroutineRef = 47;
        const byte ValVisualElementRef = 48;
        const byte ValRestorableDelegate = 49;

        const int MaxGraphDepth = 64;
        const int MaxCollectionElements = 262_144;

        // ------------------------------------------------------------------ Lazy TypePlan Cache
        // Populated ONLY on explicit Checkpoint Capture/Restore calls — zero cost during normal PlayMode!

        internal readonly struct SkippedFieldSpec
        {
            internal readonly string FieldName;
            internal readonly string TypeName;
            internal readonly string SkipReason;

            internal SkippedFieldSpec(string fieldName, string typeName, string skipReason)
            {
                FieldName = fieldName ?? "";
                TypeName = typeName ?? "";
                SkipReason = skipReason ?? "unsupported";
            }
        }

        sealed class TypePlan
        {
            internal readonly FieldInfo[] InstanceFields;
            internal readonly SkippedFieldSpec[] SkippedInstanceFields;
            internal readonly FieldInfo[] StaticFields;
            internal readonly SkippedFieldSpec[] SkippedStaticFields;
            internal readonly Dictionary<string, FieldInfo> InstanceByName;
            internal readonly Dictionary<string, FieldInfo> StaticByName;
            internal readonly MethodInfo UiSetAllDirty;
            internal readonly bool OwnsNativePointer;
            internal readonly bool HasNonSerializableRuntimeField;

            internal TypePlan(Type type, bool coroutineMode = false)
            {
                var inst = new List<FieldInfo>();
                var skippedInst = new List<SkippedFieldSpec>();
                var instMap = new Dictionary<string, FieldInfo>(StringComparer.Ordinal);
                bool ownsNativePtr = false;
                bool hasRuntimeField = false;

                // Walk inheritance chain from derived to base, stopping at engine Component/Object base types
                // whose state Tier 1 already owns.
                for (var t = type; t != null && !IsTier1BaseStopType(t); )
                {
                    FieldInfo[] fields;
                    try
                    {
                        fields = t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                    }
                    catch (Exception)
                    {
                        break;
                    }
                    for (int i = 0; i < fields.Length; i++)
                    {
                        var f = fields[i];
                        if (f.IsStatic || f.IsLiteral) continue;
                        if (instMap.ContainsKey(f.Name)) continue; // derived field shadows base
                        Type fieldType;
                        string skipReason;
                        try
                        {
                            fieldType = f.FieldType;
                            if (coroutineMode)
                            {
                                // Inside coroutine state machines/closures, only raw pointers/byrefs are
                                // rejected statically; every other field's runtime value is validated
                                // strictly at capture time so a null Task/Stream local does not falsely
                                // reject a coroutine while a live one cleanly skips only that coroutine.
                                skipReason = (fieldType.IsPointer || fieldType.IsByRef || fieldType.IsByRefLike)
                                    ? "native_pointer_or_handle"
                                    : null;
                            }
                            else
                            {
                                skipReason = GetNonSerializableReason(fieldType, f);
                            }
                        }
                        catch (Exception)
                        {
                            skippedInst.Add(new SkippedFieldSpec(f.Name, "<unloadable>", "field_type_load_error"));
                            continue;
                        }
                        if (skipReason != null)
                        {
                            if (IsNativePointerSkipReason(skipReason))
                                ownsNativePtr = true;
                            hasRuntimeField = true;
                            skippedInst.Add(new SkippedFieldSpec(f.Name, SafeTypeName(fieldType), skipReason));
                            continue;
                        }
                        inst.Add(f);
                        instMap[f.Name] = f;
                    }

                    try { t = t.BaseType; }
                    catch (Exception) { break; }
                }

                var stat = new List<FieldInfo>();
                var skippedStat = new List<SkippedFieldSpec>();
                var statMap = new Dictionary<string, FieldInfo>(StringComparer.Ordinal);
                FieldInfo[] staticFields = Array.Empty<FieldInfo>();
                if (!coroutineMode)
                {
                    try
                    {
                        staticFields = type.GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                    }
                    catch (Exception)
                    {
                        staticFields = Array.Empty<FieldInfo>();
                    }
                }
                for (int i = 0; i < staticFields.Length; i++)
                {
                    var f = staticFields[i];
                    if (f.IsLiteral || f.IsInitOnly) continue; // skip const & readonly
                    bool isThreadStatic;
                    try { isThreadStatic = f.IsDefined(typeof(ThreadStaticAttribute), false); }
                    catch (Exception) { continue; }
                    if (isThreadStatic) continue;
                    if (f.Name.IndexOf('<') >= 0 && f.Name.IndexOf("k__BackingField", StringComparison.Ordinal) < 0)
                        continue; // skip compiler-generated closure/cached delegate fields
                    Type fieldType;
                    string skipReason;
                    try
                    {
                        fieldType = f.FieldType;
                        skipReason = GetNonSerializableReason(fieldType, f);
                    }
                    catch (Exception)
                    {
                        skippedStat.Add(new SkippedFieldSpec(f.Name, "<unloadable>", "field_type_load_error"));
                        continue;
                    }
                    if (skipReason != null)
                    {
                        skippedStat.Add(new SkippedFieldSpec(f.Name, SafeTypeName(fieldType), skipReason));
                        continue;
                    }
                    stat.Add(f);
                    statMap[f.Name] = f;
                }

                InstanceFields = inst.ToArray();
                SkippedInstanceFields = skippedInst.ToArray();
                StaticFields = stat.ToArray();
                SkippedStaticFields = skippedStat.ToArray();
                InstanceByName = instMap;
                StaticByName = statMap;
                OwnsNativePointer = ownsNativePtr;
                HasNonSerializableRuntimeField = hasRuntimeField;

                // Optional uGUI Graphic.SetAllDirty() hook (zero hard dependency on UnityEngine.UI)
                UiSetAllDirty = FindUiDirtyMethod(type);
            }
        }

        static string SafeTypeName(Type t)
        {
            if (t == null) return "<null>";
            try
            {
                if (t.IsGenericType)
                {
                    string baseName = t.Name;
                    int tick = baseName.IndexOf('`');
                    if (tick > 0) baseName = baseName.Substring(0, tick);
                    string ns = t.Namespace;
                    var args = t.GetGenericArguments();
                    var sb = new System.Text.StringBuilder(64);
                    if (!string.IsNullOrEmpty(ns)) { sb.Append(ns); sb.Append('.'); }
                    sb.Append(baseName);
                    sb.Append('<');
                    for (int i = 0; i < args.Length; i++)
                    {
                        if (i > 0) sb.Append(',');
                        sb.Append(args[i].Name);
                    }
                    sb.Append('>');
                    return sb.ToString();
                }
                return t.FullName ?? t.Name;
            }
            catch (Exception) { return t.Name; }
        }

        static bool IsNativePointerSkipReason(string reason) =>
            reason == "native_pointer_or_handle"
            || reason == "native_engine_handle"
            || reason == "input_runtime_handle"
            || reason == "ui_runtime_handle"
            || reason == "threading_handle"
            || reason == "io_or_network_handle";

        static readonly Dictionary<Type, TypePlan> s_TypePlans = new Dictionary<Type, TypePlan>();
        static readonly Dictionary<Type, (MethodInfo Clear, MethodInfo Add)> s_CollectionMethods =
            new Dictionary<Type, (MethodInfo, MethodInfo)>();
        static readonly object s_FieldReadFailedSentinel = new object();
        static List<Type> s_CachedStaticCandidateTypes;
        static string s_CachedStaticCandidateHash;
        internal static Type[] s_TestExtraStaticTypes;

        internal static void ClearTier2Caches()
        {
            s_TypePlans.Clear();
            s_CollectionMethods.Clear();
            s_CachedStaticCandidateTypes = null;
            s_CachedStaticCandidateHash = null;
            ClearCoroutineCaches();
            ClearNativeCollectionCaches();
        }

        static (MethodInfo Clear, MethodInfo Add) GetCollectionMethods(Type closedCollectionType, string addMethodName, Type elemType)
        {
            if (s_CollectionMethods.TryGetValue(closedCollectionType, out var cached))
                return cached;
            var clear = closedCollectionType.GetMethod("Clear", Type.EmptyTypes);
            var add = closedCollectionType.GetMethod(addMethodName, new[] { elemType });
            var pair = (clear, add);
            s_CollectionMethods[closedCollectionType] = pair;
            return pair;
        }

        static TypePlan GetTypePlan(Type type)
        {
            if (s_TypePlans.TryGetValue(type, out var plan)) return plan;
            plan = new TypePlan(type);
            s_TypePlans[type] = plan;
            return plan;
        }

        internal static void InspectTypePlanForTest(
            Type type,
            out int instanceFields,
            out int skippedInstanceFields,
            out int staticFields,
            out int skippedStaticFields,
            out string[] skippedReasons)
        {
            var plan = new TypePlan(type);
            instanceFields = plan.InstanceFields.Length;
            skippedInstanceFields = plan.SkippedInstanceFields.Length;
            staticFields = plan.StaticFields.Length;
            skippedStaticFields = plan.SkippedStaticFields.Length;
            var reasons = new List<string>(skippedInstanceFields + skippedStaticFields);
            for (int i = 0; i < plan.SkippedInstanceFields.Length; i++)
                reasons.Add(plan.SkippedInstanceFields[i].SkipReason);
            for (int i = 0; i < plan.SkippedStaticFields.Length; i++)
                reasons.Add(plan.SkippedStaticFields[i].SkipReason);
            skippedReasons = reasons.ToArray();
        }

        static bool IsTier1BaseStopType(Type t) =>
            t == typeof(object)
            || t == typeof(ValueType)
            || t == typeof(Object)
            || t == typeof(Component)
            || t == typeof(Behaviour)
            || t == typeof(MonoBehaviour)
            || t == typeof(ScriptableObject);

        static MethodInfo FindUiDirtyMethod(Type type)
        {
            try
            {
                for (var t = type; t != null && t != typeof(MonoBehaviour) && t != typeof(object); t = t.BaseType)
                {
                    if (t.FullName == "UnityEngine.UI.Graphic")
                        return t.GetMethod("SetAllDirty", BindingFlags.Instance | BindingFlags.Public, null, Type.EmptyTypes, null);
                }
            }
            catch (Exception) { }
            return null;
        }

        internal static byte ClassifyFieldKind(Type t)
        {
            if (t == typeof(bool)) return ValBool;
            if (t == typeof(int)) return ValInt32;
            if (t == typeof(float)) return ValSingle;
            if (t == typeof(double)) return ValDouble;
            if (t == typeof(string)) return ValString;
            if (t == typeof(Vector3)) return ValVector3;
            if (t == typeof(Vector2)) return ValVector2;
            if (t == typeof(Quaternion)) return ValQuaternion;
            if (t == typeof(Color)) return ValColor;
            if (typeof(Object).IsAssignableFrom(t)) return ValUnityObject;
            if (t.IsEnum) return ValEnum;
            if (t.IsArray) return ValObjectArray;
            if (t.IsValueType) return ValStruct;
            return ValManagedObject;
        }

        /// <summary>Returns a non-null reason string when a field/object type is a non-serializable
        /// runtime handle (delegates, tasks, threads, native pointers, IO/network streams, coroutines,
        /// reflection handles, input/UI/render runtime handles), or null when it can be serialized.</summary>
        internal static string GetNonSerializableReason(Type t, FieldInfo field = null)
        {
            if (t == null) return "unknown_type";
            if (t.IsPointer || t.IsByRef || t.IsByRefLike || t == typeof(IntPtr) || t == typeof(UIntPtr)
                || t == typeof(HandleRef) || typeof(SafeHandle).IsAssignableFrom(t))
                return "native_pointer_or_handle";
            if (typeof(Delegate).IsAssignableFrom(t)
                || (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(Lazy<>)))
                return "delegate_or_event";
            if (typeof(Task).IsAssignableFrom(t)
                || t == typeof(ValueTask)
                || (t.IsGenericType && (t.GetGenericTypeDefinition() == typeof(ValueTask<>) || t.GetGenericTypeDefinition() == typeof(TaskCompletionSource<>))))
                return "async_task";
            if (t == typeof(Thread)
                || t == typeof(CancellationToken)
                || t == typeof(CancellationTokenSource)
                || typeof(WaitHandle).IsAssignableFrom(t)
                || t == typeof(SemaphoreSlim)
                || t == typeof(ReaderWriterLock)
                || t == typeof(ReaderWriterLockSlim)
                || t == typeof(SpinLock))
                return "threading_handle";
            if (typeof(Stream).IsAssignableFrom(t)
                || typeof(TextReader).IsAssignableFrom(t)
                || typeof(TextWriter).IsAssignableFrom(t)
                || typeof(Socket).IsAssignableFrom(t)
                || t.FullName == "System.Net.Http.HttpClient"
                || t.FullName == "System.Net.Sockets.TcpClient"
                || t.FullName == "System.Net.Sockets.UdpClient"
                || t.FullName == "System.IO.FileSystemWatcher")
                return "io_or_network_handle";
            // Phase 2: live Coroutine handles and built-in YieldInstructions are captured natively.
            if (t == typeof(Coroutine)
                || t == typeof(WaitForFixedUpdate)
                || t == typeof(WaitForEndOfFrame)
                || t == typeof(WaitForSeconds)
                || t == typeof(WaitForSecondsRealtime))
                return null;
            if (typeof(AsyncOperation).IsAssignableFrom(t)
                || typeof(CustomYieldInstruction).IsAssignableFrom(t)
                || typeof(YieldInstruction).IsAssignableFrom(t))
                return "coroutine_or_async_op";
            if (t == typeof(IEnumerator) || (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(IEnumerator<>)))
                return "coroutine_or_enumerator";
            if (t.IsDefined(typeof(CompilerGeneratedAttribute), false) && typeof(IEnumerator).IsAssignableFrom(t))
                return "coroutine_state_machine";
            if (t != typeof(Type) && (typeof(MemberInfo).IsAssignableFrom(t) || typeof(Assembly).IsAssignableFrom(t)
                || t == typeof(RuntimeTypeHandle) || t == typeof(RuntimeMethodHandle) || t == typeof(RuntimeFieldHandle)
                || typeof(System.Text.RegularExpressions.Regex).IsAssignableFrom(t)))
                return "reflection_handle";

            // Non-UnityEngine.Object engine/UPM runtime handles backed by unmanaged buffers, GPU handles,
            // live input bindings, UI Toolkit DOM/Yoga trees, async resource operations, or runtime
            // delegate call lists.
            // (UnityEngine.Object assets like InputActionAsset/InputActionReference/VisualTreeAsset/PanelSettings
            // are serialized as compact asset references via ObjRefAsset, so skip this check for Object subclasses.)
            if (!typeof(Object).IsAssignableFrom(t))
            {
                if (IsNativeArrayType(t) || IsNativeListType(t))
                {
                    var elemType = t.GetGenericArguments()[0];
                    return IsSafeNativeElementType(elemType) ? null : "native_engine_handle";
                }

                string fullName = t.FullName;
                if (fullName != null)
                {
                    if (fullName.StartsWith("Unity.Collections.NativeHashMap", StringComparison.Ordinal)
                        || fullName.StartsWith("Unity.Jobs.JobHandle", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Rendering.CommandBuffer", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Playables.PlayableGraph", StringComparison.Ordinal)
                        || fullName == "UnityEngine.ComputeBuffer"
                        || fullName == "UnityEngine.GraphicsBuffer"
                        || fullName == "UnityEngine.TextGenerator"
                        || fullName.StartsWith("UnityEngine.Rendering.RTHandle", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Rendering.BufferedRTHandleSystem", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Rendering.RenderPipeline", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Rendering.Universal.ScriptableRenderer", StringComparison.Ordinal)
                        || fullName.StartsWith("UnityEngine.Rendering.Universal.UniversalCameraHistory", StringComparison.Ordinal))
                        return "native_engine_handle";

                    if (fullName == "UnityEngine.Events.InvokableCallList"
                        || fullName == "UnityEngine.Events.BaseInvokableCall"
                        || fullName.StartsWith("UnityEngine.Events.InvokableCall", StringComparison.Ordinal))
                        return "delegate_or_event";

                    if (fullName.StartsWith("UnityEngine.ResourceManagement.AsyncOperations.", StringComparison.Ordinal)
                        || fullName == "UnityEngine.ResourceManagement.ResourceManager"
                        || fullName.StartsWith("Cysharp.Threading.Tasks.", StringComparison.Ordinal))
                        return "coroutine_or_async_op";

                    if (fullName.StartsWith("Google.Protobuf.Reflection.", StringComparison.Ordinal)
                        || fullName.StartsWith("Google.Protobuf.MessageParser", StringComparison.Ordinal)
                        || fullName.StartsWith("System.Text.RegularExpressions.", StringComparison.Ordinal))
                        return "reflection_handle";

                    if (fullName.StartsWith("UnityEngine.InputSystem.", StringComparison.Ordinal))
                    {
                        if (fullName == "UnityEngine.InputSystem.InputAction"
                            || fullName == "UnityEngine.InputSystem.InputActionMap"
                            || fullName == "UnityEngine.InputSystem.InputActionState"
                            || fullName == "UnityEngine.InputSystem.InputActionState+UnmanagedMemory"
                            || fullName == "UnityEngine.InputSystem.InputControl"
                            || fullName == "UnityEngine.InputSystem.InputDevice"
                            || fullName == "UnityEngine.InputSystem.InputManager"
                            || fullName == "UnityEngine.InputSystem.Users.InputUser"
                            || fullName.StartsWith("UnityEngine.InputSystem.LowLevel.", StringComparison.Ordinal)
                            || fullName.StartsWith("UnityEngine.InputSystem.Controls.", StringComparison.Ordinal))
                            return "input_runtime_handle";
                    }

                    if (fullName.StartsWith("UnityEngine.UIElements.", StringComparison.Ordinal))
                    {
                        if (fullName == "UnityEngine.UIElements.VisualElement"
                            || fullName == "UnityEngine.UIElements.IPanel"
                            || fullName == "UnityEngine.UIElements.BaseVisualElementPanel"
                            || fullName == "UnityEngine.UIElements.RuntimePanel"
                            || fullName == "UnityEngine.UIElements.YogaNode"
                            || fullName == "UnityEngine.UIElements.EventDispatcher"
                            || fullName == "UnityEngine.UIElements.TextEventHandler"
                            || fullName == "UnityEngine.UIElements.UaDynamicAtlas"
                            || fullName == "UnityEngine.UIElements.UaDataBindingSystem"
                            || fullName.StartsWith("UnityEngine.UIElements.UIR.", StringComparison.Ordinal))
                            return "ui_runtime_handle";
                    }
                }

                // Check base types across ALL namespaces so user subclasses of VisualElement
                // (e.g. custom UI Toolkit widgets), BaseVisualElementPanel,
                // InputControl, or AsyncOperationBase<T> are never shallow-cloned!
                if (HasBaseTypeNamed(t, "UnityEngine.UIElements.VisualElement")
                    || HasBaseTypeNamed(t, "UnityEngine.UIElements.BaseVisualElementPanel"))
                    return "ui_runtime_handle";
                if (HasBaseTypeNamed(t, "UnityEngine.InputSystem.InputControl"))
                    return "input_runtime_handle";
                if (HasBaseTypePrefix(t, "UnityEngine.ResourceManagement.AsyncOperations.AsyncOperationBase"))
                    return "coroutine_or_async_op";
            }
            else if (t.FullName == "UnityEngine.ResourceManagement.Util.DelayedActionManager"
                || t.FullName == "UnityEngine.ResourceManagement.Util.MonoBehaviourCallbackHooks")
            {
                return "coroutine_or_async_op";
            }

            // Skip homogeneous arrays/collections whose element/key/value type is itself non-serializable
            // (e.g. Action[], List<Delegate>, List<IntPtr>, List<InputAction>, List<VisualElement>) so we
            // don't replace a live callback/handle collection with nulls on restore.
            if (t.IsArray)
            {
                var elem = t.GetElementType();
                if (elem != null && elem != t)
                {
                    string elemSkip = GetNonSerializableReason(elem);
                    if (elemSkip != null) return elemSkip;
                }
            }
            else if (t.IsGenericType)
            {
                var def = t.GetGenericTypeDefinition();
                if (def == typeof(List<>) || def == typeof(HashSet<>) || def == typeof(LinkedList<>) || def == typeof(Queue<>) || def == typeof(Stack<>))
                {
                    var elem = t.GetGenericArguments()[0];
                    string elemSkip = GetNonSerializableReason(elem);
                    if (elemSkip != null) return elemSkip;
                }
                else if (def == typeof(Dictionary<,>))
                {
                    var args = t.GetGenericArguments();
                    string kSkip = GetNonSerializableReason(args[0]);
                    if (kSkip != null) return kSkip;
                    string vSkip = GetNonSerializableReason(args[1]);
                    if (vSkip != null) return vSkip;
                }
            }

            return null;
        }

        static bool HasBaseTypeNamed(Type t, string targetFullName)
        {
            for (var cur = t; cur != null && cur != typeof(object); )
            {
                if (cur.FullName == targetFullName) return true;
                try { cur = cur.BaseType; }
                catch (Exception) { return false; }
            }
            return false;
        }

        static bool HasBaseTypePrefix(Type t, string targetPrefix)
        {
            for (var cur = t; cur != null && cur != typeof(object); )
            {
                string fn = cur.FullName;
                if (fn != null && fn.StartsWith(targetPrefix, StringComparison.Ordinal)) return true;
                try { cur = cur.BaseType; }
                catch (Exception) { return false; }
            }
            return false;
        }

        internal static bool IsUserGameScriptType(Type type)
        {
            if (type == null) return false;
            var asmName = type.Assembly.GetName().Name ?? "";
            if (string.IsNullOrEmpty(asmName)) return false;
            if (asmName.Equals("UnityEngine.Tests", StringComparison.Ordinal))
                return true;
            if (asmName.StartsWith("System", StringComparison.Ordinal)
                || asmName.StartsWith("Microsoft.", StringComparison.Ordinal)
                || asmName.Equals("mscorlib", StringComparison.Ordinal)
                || asmName.Equals("netstandard", StringComparison.Ordinal)
                || asmName.StartsWith("UnityEngine", StringComparison.Ordinal)
                || asmName.StartsWith("UnityEditor", StringComparison.Ordinal)
                || asmName.StartsWith("Unbound.", StringComparison.Ordinal)
                || asmName.StartsWith("Unity.", StringComparison.Ordinal))
                return false;
            return true;
        }

        static bool IsStaticCaptureAssembly(Assembly asm)
        {
            if (asm == null || asm.IsDynamic) return false;
            string name = asm.GetName().Name ?? "";
            if (string.IsNullOrEmpty(name)) return false;
            // Exclude .NET BCL, Unity/Unbound engine core, Editor, and well-known third-party SDK,
            // DI, async-pool, protobuf, ad-mediation, analytics, and logging DLLs whose statics
            // hold immutable reflection descriptors, native bridges, ad callbacks, or task queues.
            if (name.StartsWith("System", StringComparison.Ordinal)
                || name.StartsWith("Microsoft.", StringComparison.Ordinal)
                || name.Equals("mscorlib", StringComparison.Ordinal)
                || name.Equals("netstandard", StringComparison.Ordinal)
                || name.StartsWith("UnityEngine", StringComparison.Ordinal)
                || name.StartsWith("UnityEditor", StringComparison.Ordinal)
                || name.StartsWith("Unbound.", StringComparison.Ordinal)
                || name.StartsWith("Unity.", StringComparison.Ordinal)
                || name.StartsWith("Newtonsoft.", StringComparison.Ordinal)
                || name.StartsWith("nunit.", StringComparison.OrdinalIgnoreCase)
                || name.StartsWith("Mono.", StringComparison.Ordinal)
                || name.StartsWith("Google.", StringComparison.Ordinal)
                || name.StartsWith("Firebase.", StringComparison.Ordinal)
                || name.StartsWith("Grpc.", StringComparison.Ordinal)
                || name.StartsWith("MaxSdk", StringComparison.Ordinal)
                || name.StartsWith("AppLovin", StringComparison.Ordinal)
                || name.StartsWith("Facebook.", StringComparison.Ordinal)
                || name.StartsWith("AudienceNetwork", StringComparison.Ordinal)
                || name.StartsWith("Adjust", StringComparison.Ordinal)
                || name.StartsWith("AppsFlyer", StringComparison.Ordinal)
                || name.StartsWith("Tenjin", StringComparison.Ordinal)
                || name.StartsWith("AppMetrica", StringComparison.Ordinal)
                || name.StartsWith("Yandex", StringComparison.Ordinal)
                || name.StartsWith("IronSource", StringComparison.Ordinal)
                || name.StartsWith("AdMob", StringComparison.Ordinal)
                || name.StartsWith("Gadsme", StringComparison.Ordinal)
                || name.StartsWith("Sentry", StringComparison.Ordinal)
                || name.StartsWith("log4net", StringComparison.OrdinalIgnoreCase)
                || name.StartsWith("NLog", StringComparison.Ordinal)
                || name.StartsWith("Serilog", StringComparison.Ordinal)
                || name.StartsWith("Sirenix.", StringComparison.Ordinal)
                || name.StartsWith("StompyRobot.", StringComparison.Ordinal)
                || name.StartsWith("SRDebugger", StringComparison.Ordinal)
                || name.StartsWith("UniTask", StringComparison.Ordinal)
                || name.StartsWith("Cysharp.", StringComparison.Ordinal)
                || name.StartsWith("Zenject", StringComparison.Ordinal)
                || name.StartsWith("Extenject", StringComparison.Ordinal)
                || name.StartsWith("ModestTree", StringComparison.Ordinal)
                || name.StartsWith("ICSharpCode.", StringComparison.Ordinal)
                || name.StartsWith("BouncyCastle", StringComparison.Ordinal)
                || name.StartsWith("SQLite", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Editor", StringComparison.Ordinal))
                return false;
            return true;
        }

        static List<Type> GetStaticCandidateTypes()
        {
            string currentHash = GameDomain.AllAssembliesContentHash ?? "";
            List<Type> baseList;
            if (s_CachedStaticCandidateTypes != null && string.Equals(s_CachedStaticCandidateHash, currentHash, StringComparison.Ordinal))
            {
                baseList = s_CachedStaticCandidateTypes;
            }
            else
            {
                var result = new List<Type>();
                var visited = new HashSet<Assembly>();
                foreach (var asm in GameDomain.Assemblies())
                {
                    if (asm == null || !visited.Add(asm) || !IsStaticCaptureAssembly(asm)) continue;
                    Type[] types;
                    try { types = asm.GetTypes(); }
                    catch (ReflectionTypeLoadException ex) { types = ex.Types; }
                    catch (Exception) { continue; }

                    if (types == null) continue;
                    for (int i = 0; i < types.Length; i++)
                    {
                        var t = types[i];
                        if (t == null) continue;
                        try
                        {
                            if (t.ContainsGenericParameters || t.IsInterface || t.IsEnum) continue;
                            if (t.IsDefined(typeof(CompilerGeneratedAttribute), false)) continue;
                            if (typeof(Delegate).IsAssignableFrom(t) || typeof(Attribute).IsAssignableFrom(t) || typeof(Exception).IsAssignableFrom(t))
                                continue;
                            var plan = GetTypePlan(t);
                            if (plan.StaticFields.Length > 0 || plan.SkippedStaticFields.Length > 0)
                                result.Add(t);
                        }
                        catch (Exception)
                        {
                            // Skip third-party types whose metadata/fields reference platform-specific missing types.
                        }
                    }
                }
                s_CachedStaticCandidateTypes = result;
                s_CachedStaticCandidateHash = currentHash;
                baseList = result;
            }
            if (s_TestExtraStaticTypes != null && s_TestExtraStaticTypes.Length > 0)
            {
                var combined = new List<Type>(baseList.Count + s_TestExtraStaticTypes.Length);
                combined.AddRange(baseList);
                for (int i = 0; i < s_TestExtraStaticTypes.Length; i++)
                {
                    var t = s_TestExtraStaticTypes[i];
                    if (t != null && !combined.Contains(t))
                        combined.Add(t);
                }
                return combined;
            }
            return baseList;
        }

        // ------------------------------------------------------------------ Tier 2 Capture

        static void CaptureTier2(CaptureContext ctx, BinWriter w)
        {
            var recBuf = new BinWriter(512);

            // 0. Index live coroutines BEFORE scanning MonoBehaviours so any MonoBehaviour field holding
            //    a Coroutine handle can encode ValCoroutineRef(cid).
            IndexActiveCoroutines(ctx);

            // 1. MonoBehaviour instance fields (all MonoBehaviours on checkpointed GameObjects,
            //    including user scripts and UPM packages like UnityEngine.UI / TMPro!).
            //    Skip engine/UPM runtime-scheduler behaviours (e.g. DelayedActionManager) whose internal
            //    state consists of live delegate/async-op queues.
            var capturableMbs = new List<(MonoBehaviour Mb, uint CompId, Type Type, TypePlan Plan)>(ctx.MonoBehaviours.Count);
            for (int i = 0; i < ctx.MonoBehaviours.Count; i++)
            {
                var (mb, compId) = ctx.MonoBehaviours[i];
                var type = mb.GetType();
                string mbSkip = GetNonSerializableReason(type);
                if (mbSkip != null)
                {
                    ctx.RecordSkipped(mbSkip, SafeTypeName(type), $"{type.Name} (MonoBehaviour)");
                    continue;
                }
                capturableMbs.Add((mb, compId, type, GetTypePlan(type)));
            }

            w.WriteVarU32((uint)capturableMbs.Count);
            for (int i = 0; i < capturableMbs.Count; i++)
            {
                var (mb, compId, type, plan) = capturableMbs[i];
                uint schemaId = ctx.Tables.InternSchema(type, isStatic: false, plan.InstanceFields);

                for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                {
                    var sf = plan.SkippedInstanceFields[s];
                    ctx.RecordSkipped(sf.SkipReason, sf.TypeName, $"{type.Name}.{sf.FieldName}");
                }

                recBuf.Reset();
                uint fieldsWritten = WriteFieldBag(ctx, mb, plan.InstanceFields, recBuf, depth: 0);
                w.WriteVarU32(compId);
                w.WriteVarU32(schemaId);
                w.WriteLengthPrefixed(recBuf);

                ctx.Tier2BehaviourCount++;
                ctx.Tier2FieldCount += fieldsWritten;
            }

            // 2. Game/package assembly static fields (recorded before ScriptableObject drain so any
            //    ScriptableObject referenced only by a static field is also enqueued and captured!).
            var staticEntries = new List<(uint SchemaId, byte[] Payload)>();
            if ((ctx.Flags & FlagIncludeStatics) != 0)
            {
                var staticTypes = GetStaticCandidateTypes();
                for (int i = 0; i < staticTypes.Count; i++)
                {
                    var type = staticTypes[i];
                    var plan = GetTypePlan(type);
                    for (int s = 0; s < plan.SkippedStaticFields.Length; s++)
                    {
                        var sf = plan.SkippedStaticFields[s];
                        ctx.RecordSkipped(sf.SkipReason, sf.TypeName, $"{type.Name}.{sf.FieldName} (static)");
                    }
                    if (plan.StaticFields.Length == 0) continue;

                    recBuf.Reset();
                    uint fieldsWritten = WriteFieldBag(ctx, target: null, plan.StaticFields, recBuf, depth: 0, isStatic: true);
                    uint schemaId = ctx.Tables.InternSchema(type, isStatic: true, plan.StaticFields);
                    staticEntries.Add((schemaId, recBuf.ToArray()));
                    ctx.Tier2StaticFieldCount += fieldsWritten;
                }
            }

            // 3. Drain all enqueued runtime & user-game ScriptableObjects (transitively discovered).
            var soEntries = new List<(uint ManagedId, int OrigInstId, bool IsAssetBacked, uint AssetIdx, uint NameIdx, uint SchemaId, byte[] Payload)>();
            if ((ctx.Flags & FlagIncludeScriptableObjects) != 0)
            {
                while (ctx.PendingScriptableObjects.Count > 0)
                {
                    var (so, mId, isAssetBacked, assetIdx) = ctx.PendingScriptableObjects.Dequeue();
                    if (so == null || so.m_Destroyed) continue;
                    var type = so.GetType();
                    var plan = GetTypePlan(type);
                    for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                    {
                        var sf = plan.SkippedInstanceFields[s];
                        ctx.RecordSkipped(sf.SkipReason, sf.TypeName, $"{type.Name}.{sf.FieldName}");
                    }
                    uint schemaId = ctx.Tables.InternSchema(type, isStatic: false, plan.InstanceFields);
                    recBuf.Reset();
                    uint fieldsWritten = WriteFieldBag(ctx, so, plan.InstanceFields, recBuf, depth: 0);
                    soEntries.Add((mId, so.m_InstanceID, isAssetBacked, assetIdx, ctx.Tables.InternString(so.m_Name), schemaId, recBuf.ToArray()));
                    ctx.Tier2ScriptableObjectCount++;
                    ctx.Tier2FieldCount += fieldsWritten;
                }
            }

            // Write ScriptableObject section
            w.WriteVarU32((uint)soEntries.Count);
            for (int i = 0; i < soEntries.Count; i++)
            {
                var e = soEntries[i];
                w.WriteVarU32(e.ManagedId);
                w.WriteI32(e.OrigInstId);
                w.WriteBool(e.IsAssetBacked);
                if (e.IsAssetBacked) w.WriteVarU32(e.AssetIdx);
                w.WriteVarU32(e.NameIdx);
                w.WriteVarU32(e.SchemaId);
                w.WriteVarU32((uint)e.Payload.Length);
                w.WriteBytes(e.Payload);
            }

            // Write Static fields section
            w.WriteVarU32((uint)staticEntries.Count);
            for (int i = 0; i < staticEntries.Count; i++)
            {
                w.WriteVarU32(staticEntries[i].SchemaId);
                w.WriteVarU32((uint)staticEntries[i].Payload.Length);
                w.WriteBytes(staticEntries[i].Payload);
            }

            // 4. Active coroutines (captured AFTER MonoBehaviours, Statics, and ScriptableObjects so
            //    every shared managed object back-reference matches exact restore population order).
            var coroutineEntries = CaptureActiveCoroutines(ctx);
            w.WriteVarU32((uint)coroutineEntries.Count);
            for (int i = 0; i < coroutineEntries.Count; i++)
            {
                var ce = coroutineEntries[i];
                w.WriteVarU32(ce.Cid);
                w.WriteVarU32(ce.OwnerCompId);
                w.WriteVarU32(ce.MethodNameIdx);
                w.WriteVarU32((uint)ce.Payload.Length);
                w.WriteBytes(ce.Payload);
            }

            // Write capture-time skipped-field summary + warnings for RestoreFidelityReport.
            w.WriteVarU32((uint)ctx.SkippedGroups.Count);
            for (int i = 0; i < ctx.SkippedGroups.Count; i++)
            {
                var g = ctx.SkippedGroups[i];
                w.WriteVarU32(ctx.Tables.InternString(g.Reason));
                w.WriteVarU32(ctx.Tables.InternString(g.TypeName));
                w.WriteVarU32(ctx.Tables.InternString(g.SampleField));
                w.WriteVarU32(g.Count);
            }
            w.WriteVarU32((uint)ctx.Warnings.Count);
            for (int i = 0; i < ctx.Warnings.Count; i++)
                w.WriteVarU32(ctx.Tables.InternString(ctx.Warnings[i]));
        }

        /// <summary>Writes a compact non-default bitset followed by only the non-default field values.
        /// Default CLR values (0, false, null, Vector3.zero, etc.) take 1 bit and are still cleanly
        /// reset on in-place restore.</summary>
        static uint WriteFieldBag(CaptureContext ctx, object target, FieldInfo[] fields, BinWriter w, int depth, bool isStatic = false)
        {
            int count = fields.Length;
            if (count == 0) return 0;

            var values = new object[count];
            int bitsetBytes = (count + 7) >> 3;
            Span<byte> bitset = bitsetBytes <= 64 ? stackalloc byte[bitsetBytes] : new byte[bitsetBytes];
            bitset.Clear();

            for (int i = 0; i < count; i++)
            {
                if (ctx.InCoroutineCapture && ctx.CoroutineCaptureFailed) return 0;
                object val;
                try
                {
                    val = fields[i].GetValue(target);
                }
                catch (Exception ex)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("field_read_exception", SafeTypeName(fields[i].FieldType),
                            $"{fields[i].DeclaringType?.Name}.{fields[i].Name}: {ex.Message}");
                        return 0;
                    }
                    ctx.RecordSkipped("field_read_exception", SafeTypeName(fields[i].FieldType),
                        $"{fields[i].DeclaringType?.Name}.{fields[i].Name}: {ex.Message}");
                    // Emit bit=1 + ValSkipped so restore leaves the field untouched rather than
                    // resetting it to CLR default (null/0).
                    values[i] = s_FieldReadFailedSentinel;
                    bitset[i >> 3] |= (byte)(1 << (i & 7));
                    continue;
                }
                if (IsClrDefaultValue(val, fields[i].FieldType)) continue;
                values[i] = val;
                bitset[i >> 3] |= (byte)(1 << (i & 7));
            }

            w.WriteBytes(bitset);
            uint written = 0;
            for (int i = 0; i < count; i++)
            {
                if (ctx.InCoroutineCapture && ctx.CoroutineCaptureFailed) return written;
                if ((bitset[i >> 3] & (1 << (i & 7))) == 0) continue;
                if (ReferenceEquals(values[i], s_FieldReadFailedSentinel))
                {
                    w.WriteU8(ValSkipped);
                }
                else
                {
                    WriteValue(ctx, values[i], fields[i].FieldType, w, depth + 1, $"{fields[i].DeclaringType?.Name}.{fields[i].Name}");
                }
                written++;
            }
            return (uint)count;
        }

        static bool IsClrDefaultValue(object val, Type declaredType)
        {
            if (val == null) return true;
            if (val is Object uo && uo.m_Destroyed) return true;
            // For reference types and Nullable<T>, a non-null boxed value (e.g. (object)0 or (int?)0)
            // is NOT the default (null) — eliding it would restore null instead of 0!
            if (!declaredType.IsValueType || Nullable.GetUnderlyingType(declaredType) != null) return false;
            switch (val)
            {
                case bool b: return !b;
                case byte b: return b == 0;
                case sbyte b: return b == 0;
                case short s: return s == 0;
                case ushort s: return s == 0;
                case int n: return n == 0;
                case uint n: return n == 0u;
                case long n: return n == 0L;
                case ulong n: return n == 0UL;
                case float f: return BitConverter.SingleToInt32Bits(f) == 0;
                case double d: return BitConverter.DoubleToInt64Bits(d) == 0;
                case char c: return c == '\0';
                case decimal m: return m == 0m;
                case Vector2 v2: return v2.x == 0f && v2.y == 0f;
                case Vector3 v3: return v3.x == 0f && v3.y == 0f && v3.z == 0f;
                case Vector4 v4: return v4.x == 0f && v4.y == 0f && v4.z == 0f && v4.w == 0f;
                case Color c: return c.r == 0f && c.g == 0f && c.b == 0f && c.a == 0f;
                case Color32 c32: return c32.r == 0 && c32.g == 0 && c32.b == 0 && c32.a == 0;
                case Vector2Int v2i: return v2i.x == 0 && v2i.y == 0;
                case Vector3Int v3i: return v3i.x == 0 && v3i.y == 0 && v3i.z == 0;
                case LayerMask lm: return lm.value == 0;
                case Enum e: return EnumToInt64Unchecked(e) == 0L;
                default: return false;
            }
        }

        static long EnumToInt64Unchecked(object enumVal)
        {
            var underlying = Enum.GetUnderlyingType(enumVal.GetType());
            if (underlying == typeof(ulong))
                return unchecked((long)Convert.ToUInt64(enumVal));
            return Convert.ToInt64(enumVal);
        }

        static object Int64ToEnum(Type enumType, long raw)
        {
            var underlying = Enum.GetUnderlyingType(enumType);
            if (underlying == typeof(ulong))
                return Enum.ToObject(enumType, unchecked((ulong)raw));
            return Enum.ToObject(enumType, raw);
        }

        static void WriteValue(CaptureContext ctx, object val, Type declaredType, BinWriter w, int depth, string fieldPath)
        {
            if (ctx.InCoroutineCapture && ctx.CoroutineCaptureFailed) return;
            if (val == null) { w.WriteU8(ValNull); return; }
            if (val is Object uo)
            {
                if (uo.m_Destroyed) { w.WriteU8(ValNull); return; }
                w.WriteU8(ValUnityObject);
                ctx.WriteObjectRef(w, uo);
                return;
            }
            if (depth > MaxGraphDepth)
            {
                if (ctx.InCoroutineCapture)
                {
                    ctx.FailCoroutineCapture("max_depth_exceeded", val.GetType().Name, fieldPath);
                    return;
                }
                ctx.RecordSkipped("max_depth_exceeded", val.GetType().Name, fieldPath);
                w.WriteU8(ValSkipped);
                return;
            }

            var rt = val.GetType();
            if (rt == typeof(bool)) { w.WriteU8(ValBool); w.WriteBool((bool)val); return; }
            if (rt == typeof(byte)) { w.WriteU8(ValByte); w.WriteU8((byte)val); return; }
            if (rt == typeof(sbyte)) { w.WriteU8(ValSByte); w.WriteU8(unchecked((byte)(sbyte)val)); return; }
            if (rt == typeof(short)) { w.WriteU8(ValInt16); w.WriteI16((short)val); return; }
            if (rt == typeof(ushort)) { w.WriteU8(ValUInt16); w.WriteU16((ushort)val); return; }
            if (rt == typeof(int)) { w.WriteU8(ValInt32); w.WriteZigZag32((int)val); return; }
            if (rt == typeof(uint)) { w.WriteU8(ValUInt32); w.WriteVarU32((uint)val); return; }
            if (rt == typeof(long)) { w.WriteU8(ValInt64); w.WriteZigZag64((long)val); return; }
            if (rt == typeof(ulong)) { w.WriteU8(ValUInt64); w.WriteVarU64((ulong)val); return; }
            if (rt == typeof(float)) { w.WriteU8(ValSingle); w.WriteF32((float)val); return; }
            if (rt == typeof(double)) { w.WriteU8(ValDouble); w.WriteF64((double)val); return; }
            if (rt == typeof(char)) { w.WriteU8(ValChar); w.WriteU16((char)val); return; }
            if (rt == typeof(decimal))
            {
                w.WriteU8(ValDecimal);
                int[] bits = decimal.GetBits((decimal)val);
                w.WriteI32(bits[0]); w.WriteI32(bits[1]); w.WriteI32(bits[2]); w.WriteI32(bits[3]);
                return;
            }
            if (rt == typeof(string))
            {
                w.WriteU8(ValString);
                w.WriteVarU32(ctx.Tables.InternString((string)val));
                return;
            }
            if (rt.IsEnum)
            {
                w.WriteU8(ValEnum);
                w.WriteVarU32(ctx.Tables.InternType(rt));
                w.WriteZigZag64(EnumToInt64Unchecked(val));
                return;
            }
            if (rt == typeof(Vector2)) { w.WriteU8(ValVector2); w.WriteVector2((Vector2)val); return; }
            if (rt == typeof(Vector3)) { w.WriteU8(ValVector3); w.WriteVector3((Vector3)val); return; }
            if (rt == typeof(Vector4)) { w.WriteU8(ValVector4); w.WriteVector4((Vector4)val); return; }
            if (rt == typeof(Quaternion)) { w.WriteU8(ValQuaternion); w.WriteQuaternion((Quaternion)val); return; }
            if (rt == typeof(Color)) { w.WriteU8(ValColor); w.WriteColor((Color)val); return; }
            if (rt == typeof(Color32))
            {
                var c = (Color32)val;
                w.WriteU8(ValColor32);
                w.WriteU8(c.r); w.WriteU8(c.g); w.WriteU8(c.b); w.WriteU8(c.a);
                return;
            }
            if (rt == typeof(Rect)) { w.WriteU8(ValRect); w.WriteRect((Rect)val); return; }
            if (rt == typeof(Bounds)) { w.WriteU8(ValBounds); w.WriteBounds((Bounds)val); return; }
            if (rt == typeof(Matrix4x4)) { w.WriteU8(ValMatrix4x4); w.WriteMatrix4x4((Matrix4x4)val); return; }
            if (rt == typeof(Vector2Int)) { var v = (Vector2Int)val; w.WriteU8(ValVector2Int); w.WriteZigZag32(v.x); w.WriteZigZag32(v.y); return; }
            if (rt == typeof(Vector3Int)) { var v = (Vector3Int)val; w.WriteU8(ValVector3Int); w.WriteZigZag32(v.x); w.WriteZigZag32(v.y); w.WriteZigZag32(v.z); return; }
            if (rt == typeof(LayerMask)) { w.WriteU8(ValLayerMask); w.WriteI32(((LayerMask)val).value); return; }
            if (rt == typeof(DateTime)) { w.WriteU8(ValDateTime); w.WriteI64(((DateTime)val).ToBinary()); return; }
            if (rt == typeof(TimeSpan)) { w.WriteU8(ValTimeSpan); w.WriteI64(((TimeSpan)val).Ticks); return; }
            if (rt == typeof(Guid)) { w.WriteU8(ValGuid); w.WriteBytes(((Guid)val).ToByteArray()); return; }
            if (val is Type sysType)
            {
                w.WriteU8(ValSystemType);
                w.WriteVarU32(ctx.Tables.InternType(sysType));
                return;
            }

            // Phase 2: Live Coroutine handles (for MonoBehaviour fields and coroutine locals).
            if (val is Coroutine co)
            {
                if (co.m_Ptr != IntPtr.Zero && ctx.CoroutineHandleToId.TryGetValue(co.m_Ptr, out uint cid))
                {
                    w.WriteU8(ValCoroutineRef);
                    w.WriteVarU32(cid);
                    return;
                }
                var resolvedCo = co.m_Ptr != IntPtr.Zero ? Coroutines.Find(co.m_Ptr) : null;
                if (resolvedCo == null || resolvedCo.Done)
                {
                    // Finished or zeroed coroutine handle: safe to clear on coroutine restore or leave skipped.
                    w.WriteU8(ctx.InCoroutineCapture ? ValNull : ValSkipped);
                    return;
                }
                if (ctx.InCoroutineCapture)
                {
                    ctx.FailCoroutineCapture("untracked_coroutine_ref", nameof(Coroutine), fieldPath);
                    return;
                }
                ctx.RecordSkipped("coroutine_or_async_op", nameof(Coroutine), fieldPath);
                w.WriteU8(ValSkipped);
                return;
            }

            // Phase 2: Built-in YieldInstructions (WaitForFixedUpdate, WaitForEndOfFrame, WaitForSeconds,
            // WaitForSecondsRealtime, plus WaitUntil/WaitWhile inside coroutines).
            if (TryWriteYieldInstructionValue(ctx, val, w, depth, fieldPath))
                return;

            // Phase 2: NativeArray<T> and NativeList<T> unmanaged bulk buffers.
            if (TryWriteNativeContainer(ctx, val, rt, w, fieldPath))
                return;

            // Phase 2: Inside coroutine state machines, support single-cast restorable delegates
            // and VisualElement references belonging to a captured UIDocument.
            if (ctx.InCoroutineCapture)
            {
                if (val is Delegate del)
                {
                    w.WriteU8(ValRestorableDelegate);
                    TryWriteRestorableDelegate(ctx, del, w, depth, fieldPath);
                    return;
                }
                if (val is VisualElement ve)
                {
                    if (ctx.VisualElementPaths.TryGetValue(ve, out var veLoc))
                    {
                        w.WriteU8(ValVisualElementRef);
                        w.WriteVarU32(veLoc.UiDocCompId);
                        w.WriteVarU32((uint)veLoc.Path.Length);
                        for (int p = 0; p < veLoc.Path.Length; p++)
                            w.WriteVarU32((uint)veLoc.Path[p]);
                        return;
                    }
                    ctx.FailCoroutineCapture("detached_visual_element", SafeTypeName(rt), fieldPath);
                    return;
                }
            }

            string skip = GetNonSerializableReason(rt);
            if (skip != null)
            {
                bool allowInCoroutine = ctx.InCoroutineCapture
                    && (typeof(IEnumerator).IsAssignableFrom(rt) || typeof(CustomYieldInstruction).IsAssignableFrom(rt))
                    && !typeof(AsyncOperation).IsAssignableFrom(rt);
                if (!allowInCoroutine)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture(skip, SafeTypeName(rt), fieldPath);
                        return;
                    }
                    ctx.RecordSkipped(skip, SafeTypeName(rt), fieldPath);
                    w.WriteU8(ValSkipped);
                    return;
                }
            }

            // Struct (value type): serialized inline using its TypeSchema.
            // Non-user engine/framework structs that directly hold delegates, tasks, or native pointers
            // (e.g. UnmanagedMemory, DelayedActionManager.DelegateInfo, CallbackArray<T>) cannot be
            // safely reconstructed with null delegates/pointers — skip them cleanly.
            if (rt.IsValueType)
            {
                var plan = ctx.InCoroutineCapture ? GetCoroutineTypePlan(rt) : GetTypePlan(rt);
                if (ctx.InCoroutineCapture)
                {
                    if (plan.SkippedInstanceFields.Length > 0)
                    {
                        ctx.FailCoroutineCapture(plan.SkippedInstanceFields[0].SkipReason, SafeTypeName(rt),
                            $"{fieldPath}.{plan.SkippedInstanceFields[0].FieldName}");
                        return;
                    }
                }
                else
                {
                    if (plan.HasNonSerializableRuntimeField && !IsUserGameScriptType(rt))
                    {
                        string reason = plan.OwnsNativePointer ? "native_pointer_or_handle"
                            : (plan.SkippedInstanceFields.Length > 0 ? plan.SkippedInstanceFields[0].SkipReason : "runtime_handle");
                        ctx.RecordSkipped(reason, SafeTypeName(rt), fieldPath);
                        w.WriteU8(ValSkipped);
                        return;
                    }
                    for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                        ctx.RecordSkipped(plan.SkippedInstanceFields[s].SkipReason,
                            plan.SkippedInstanceFields[s].TypeName, $"{rt.Name}.{plan.SkippedInstanceFields[s].FieldName}");
                }
                uint schemaId = ctx.Tables.InternSchema(rt, isStatic: false, plan.InstanceFields);
                var sub = new BinWriter(64);
                WriteFieldBag(ctx, val, plan.InstanceFields, sub, depth);
                if (ctx.InCoroutineCapture && ctx.CoroutineCaptureFailed) return;
                w.WriteU8(ValStruct);
                w.WriteVarU32(schemaId);
                w.WriteLengthPrefixed(sub);
                return;
            }

            // Non-user engine/framework reference types that directly own native pointers (e.g. unmanaged buffers)
            // must not be shallow-cloned with null pointers on restore — skip cleanly unless they are plain
            // managed wrappers like AnimationCurve (whose m_Ptr is unused in Unbound).
            if (!rt.IsArray && !rt.IsGenericType && !IsUserGameScriptType(rt) && rt != typeof(AnimationCurve))
            {
                var prePlan = GetTypePlan(rt);
                if (prePlan.OwnsNativePointer)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("native_pointer_or_handle", SafeTypeName(rt), fieldPath);
                        return;
                    }
                    ctx.RecordSkipped("native_pointer_or_handle", SafeTypeName(rt), fieldPath);
                    w.WriteU8(ValSkipped);
                    return;
                }
            }

            // Reference types: preserve shared & circular identity via ManagedObjIds!
            if (ctx.ManagedObjIds.TryGetValue(val, out uint existingId))
            {
                w.WriteU8(ValManagedBackRef);
                w.WriteVarU32(existingId);
                return;
            }

            // Pre-validate oversized collections BEFORE assigning an mId in ManagedObjIds so a second
            // field aliasing the skipped collection never emits a dangling ValManagedBackRef.
            if (rt.IsArray)
            {
                var arr = (Array)val;
                if (arr.Length > MaxCollectionElements)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("collection_too_large", rt.Name, $"{fieldPath} (len={arr.Length})");
                        return;
                    }
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (len={arr.Length})");
                    w.WriteU8(ValSkipped);
                    return;
                }
            }
            else if (rt.IsGenericType)
            {
                var gdef = rt.GetGenericTypeDefinition();
                if (gdef == typeof(List<>) && ((IList)val).Count > MaxCollectionElements)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("collection_too_large", rt.Name, $"{fieldPath} (count={((IList)val).Count})");
                        return;
                    }
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (count={((IList)val).Count})");
                    w.WriteU8(ValSkipped);
                    return;
                }
                if (gdef == typeof(Dictionary<,>) && ((IDictionary)val).Count > MaxCollectionElements)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("collection_too_large", rt.Name, $"{fieldPath} (count={((IDictionary)val).Count})");
                        return;
                    }
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (count={((IDictionary)val).Count})");
                    w.WriteU8(ValSkipped);
                    return;
                }
                if ((gdef == typeof(HashSet<>) || gdef == typeof(LinkedList<>)) && val is ICollection col && col.Count > MaxCollectionElements)
                {
                    if (ctx.InCoroutineCapture)
                    {
                        ctx.FailCoroutineCapture("collection_too_large", rt.Name, $"{fieldPath} (count={col.Count})");
                        return;
                    }
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (count={col.Count})");
                    w.WriteU8(ValSkipped);
                    return;
                }
            }

            uint mId = ctx.NextManagedId++;
            ctx.ManagedObjIds[val] = mId;
            ctx.TrackCoroutineManagedObject(val);

            // Arrays
            if (rt.IsArray)
            {
                var arr = (Array)val;
                var elemType = rt.GetElementType();
                if (arr.Rank == 1 && TryWritePrimitiveArray(arr, elemType, mId, w))
                    return;

                if (arr.Rank == 1)
                {
                    w.WriteU8(ValObjectArray);
                    w.WriteVarU32(mId);
                    w.WriteVarU32(ctx.Tables.InternType(elemType));
                    w.WriteVarU32((uint)arr.Length);
                    for (int i = 0; i < arr.Length; i++)
                        WriteValue(ctx, arr.GetValue(i), elemType, w, depth + 1, fieldPath);
                    return;
                }
                else
                {
                    w.WriteU8(ValMultiDimArray);
                    w.WriteVarU32(mId);
                    w.WriteVarU32(ctx.Tables.InternType(elemType));
                    w.WriteU8((byte)arr.Rank);
                    for (int d = 0; d < arr.Rank; d++)
                        w.WriteVarU32((uint)arr.GetLength(d));
                    foreach (var item in arr)
                        WriteValue(ctx, item, elemType, w, depth + 1, fieldPath);
                    return;
                }
            }

            // Generic List<T>
            if (rt.IsGenericType && rt.GetGenericTypeDefinition() == typeof(List<>))
            {
                var list = (IList)val;
                var elemType = rt.GetGenericArguments()[0];
                w.WriteU8(ValList);
                w.WriteVarU32(mId);
                w.WriteVarU32(ctx.Tables.InternType(elemType));
                w.WriteVarU32((uint)list.Count);
                for (int i = 0; i < list.Count; i++)
                    WriteValue(ctx, list[i], elemType, w, depth + 1, fieldPath);
                return;
            }

            // Generic Dictionary<K,V>
            if (rt.IsGenericType && rt.GetGenericTypeDefinition() == typeof(Dictionary<,>))
            {
                var dict = (IDictionary)val;
                var args = rt.GetGenericArguments();
                w.WriteU8(ValDictionary);
                w.WriteVarU32(mId);
                w.WriteVarU32(ctx.Tables.InternType(args[0]));
                w.WriteVarU32(ctx.Tables.InternType(args[1]));
                w.WriteVarU32((uint)dict.Count);
                var en = dict.GetEnumerator();
                while (en.MoveNext())
                {
                    WriteValue(ctx, en.Key, args[0], w, depth + 1, fieldPath);
                    WriteValue(ctx, en.Value, args[1], w, depth + 1, fieldPath);
                }
                return;
            }

            // Generic HashSet<T>
            if (rt.IsGenericType && rt.GetGenericTypeDefinition() == typeof(HashSet<>))
            {
                var elemType = rt.GetGenericArguments()[0];
                var items = new List<object>();
                foreach (var item in (IEnumerable)val)
                {
                    items.Add(item);
                    if (items.Count > MaxCollectionElements)
                    {
                        ctx.ManagedObjIds.Remove(val);
                        ctx.RecordSkipped("collection_too_large", rt.Name, fieldPath);
                        w.WriteU8(ValSkipped);
                        return;
                    }
                }
                w.WriteU8(ValHashSet);
                w.WriteVarU32(mId);
                w.WriteVarU32(ctx.Tables.InternType(elemType));
                w.WriteVarU32((uint)items.Count);
                for (int i = 0; i < items.Count; i++)
                    WriteValue(ctx, items[i], elemType, w, depth + 1, fieldPath);
                return;
            }

            // Generic LinkedList<T> (serialized flat so deep lists never hit MaxGraphDepth or
            // corrupt circular doubly-linked node pointers).
            if (rt.IsGenericType && rt.GetGenericTypeDefinition() == typeof(LinkedList<>))
            {
                var elemType = rt.GetGenericArguments()[0];
                var items = new List<object>();
                foreach (var item in (IEnumerable)val)
                {
                    items.Add(item);
                    if (items.Count > MaxCollectionElements)
                    {
                        ctx.ManagedObjIds.Remove(val);
                        ctx.RecordSkipped("collection_too_large", rt.Name, fieldPath);
                        w.WriteU8(ValSkipped);
                        return;
                    }
                }
                w.WriteU8(ValLinkedList);
                w.WriteVarU32(mId);
                w.WriteVarU32(ctx.Tables.InternType(elemType));
                w.WriteVarU32((uint)items.Count);
                for (int i = 0; i < items.Count; i++)
                    WriteValue(ctx, items[i], elemType, w, depth + 1, fieldPath);
                return;
            }

            // Arbitrary managed class (plain C# state objects, Queue<T>, Stack<T>, user data classes, etc.)
            {
                var plan = ctx.InCoroutineCapture ? GetCoroutineTypePlan(rt) : GetTypePlan(rt);
                if (ctx.InCoroutineCapture)
                {
                    if (plan.SkippedInstanceFields.Length > 0)
                    {
                        ctx.FailCoroutineCapture(plan.SkippedInstanceFields[0].SkipReason, SafeTypeName(rt),
                            $"{fieldPath}.{plan.SkippedInstanceFields[0].FieldName}");
                        return;
                    }
                }
                else
                {
                    for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                        ctx.RecordSkipped(plan.SkippedInstanceFields[s].SkipReason,
                            plan.SkippedInstanceFields[s].TypeName, $"{rt.Name}.{plan.SkippedInstanceFields[s].FieldName}");
                }
                uint schemaId = ctx.Tables.InternSchema(rt, isStatic: false, plan.InstanceFields);
                var sub = new BinWriter(128);
                WriteFieldBag(ctx, val, plan.InstanceFields, sub, depth);
                if (ctx.InCoroutineCapture && ctx.CoroutineCaptureFailed) return;
                w.WriteU8(ValManagedObject);
                w.WriteVarU32(mId);
                w.WriteVarU32(schemaId);
                w.WriteLengthPrefixed(sub);
            }
        }

        static bool TryWritePrimitiveArray(Array arr, Type elemType, uint mId, BinWriter w)
        {
            byte primTag;
            int elemSize;
            if (elemType == typeof(byte)) { primTag = ValByte; elemSize = 1; }
            else if (elemType == typeof(int)) { primTag = ValInt32; elemSize = 4; }
            else if (elemType == typeof(float)) { primTag = ValSingle; elemSize = 4; }
            else if (elemType == typeof(double)) { primTag = ValDouble; elemSize = 8; }
            else if (elemType == typeof(short)) { primTag = ValInt16; elemSize = 2; }
            else if (elemType == typeof(uint)) { primTag = ValUInt32; elemSize = 4; }
            else if (elemType == typeof(long)) { primTag = ValInt64; elemSize = 8; }
            else if (elemType == typeof(bool)) { primTag = ValBool; elemSize = 1; }
            else return false;

            int byteLen = checked(arr.Length * elemSize);
            w.WriteU8(ValPrimitiveArray);
            w.WriteVarU32(mId);
            w.WriteU8(primTag);
            w.WriteVarU32((uint)arr.Length);
            if (byteLen > 0)
                w.WriteArrayBytes(arr, byteLen);
            return true;
        }

        // ------------------------------------------------------------------ Tier 2 Restore

        static void RestoreTier2(RestoreContext ctx, ref BinReader r)
        {
            // Pre-build resolved FieldInfo[] per schema once so restoring N instances is O(1) array indexing!
            var schemaFieldCache = new FieldInfo[ctx.Tables.Schemas.Length][];
            var schemaStaticCache = new FieldInfo[ctx.Tables.Schemas.Length][];

            // 1. Parse MonoBehaviour records first (we'll pre-allocate ScriptableObjects before applying fields
            //    so cross-references from MonoBehaviours -> runtime ScriptableObjects resolve immediately!).
            int mbCount = (int)r.ReadVarU32();
            var mbRecords = new (uint CompId, uint SchemaId, BinReader Payload)[mbCount];
            for (int i = 0; i < mbCount; i++)
            {
                uint compId = r.ReadVarU32();
                uint schemaId = r.ReadVarU32();
                var payload = r.ReadSubSlice();
                mbRecords[i] = (compId, schemaId, payload);
            }

            // 2. Parse and pre-allocate ScriptableObjects so ManagedObjects[mId] exists for all references!
            int soCount = (int)r.ReadVarU32();
            var soRecords = new (ScriptableObject So, uint SchemaId, BinReader Payload)[soCount];
            for (int i = 0; i < soCount; i++)
            {
                uint mId = r.ReadVarU32();
                int origInstId = r.ReadI32();
                bool isAssetBacked = r.ReadBool();
                uint assetIdx = isAssetBacked ? r.ReadVarU32() : 0;
                string soName = ctx.Tables.GetString(r.ReadVarU32());
                uint schemaId = r.ReadVarU32();
                var payload = r.ReadSubSlice();

                ScriptableObject so = null;
                if (isAssetBacked)
                {
                    so = ctx.Tables.ResolveAsset(assetIdx) as ScriptableObject;
                }
                else
                {
                    var live = ObjectRegistry.FindById(origInstId) as ScriptableObject;
                    var expectedType = schemaId < (uint)ctx.Tables.Schemas.Length
                        ? ctx.Tables.GetTypeByIndex(ctx.Tables.Schemas[schemaId].TypeIdx)
                        : null;
                    if (live != null && !live.m_Destroyed && (expectedType == null || live.GetType() == expectedType))
                    {
                        so = live;
                    }
                    else if (expectedType != null && typeof(ScriptableObject).IsAssignableFrom(expectedType)
                        && !expectedType.IsAbstract)
                    {
                        try { so = ScriptableObject.CreateInstance(expectedType); }
                        catch (Exception) { }
                    }
                }
                if (so != null)
                {
                    so.m_Name = soName;
                    ctx.ManagedObjects[mId] = so;
                }
                soRecords[i] = (so, schemaId, payload);
            }

            // 3. Parse Static field records
            int staticCount = (int)r.ReadVarU32();
            var staticRecords = new (uint SchemaId, BinReader Payload)[staticCount];
            for (int i = 0; i < staticCount; i++)
            {
                uint schemaId = r.ReadVarU32();
                var payload = r.ReadSubSlice();
                staticRecords[i] = (schemaId, payload);
            }

            // 4. Parse and pre-allocate active Coroutine shells so MonoBehaviour/Static/SO fields
            //    holding ValCoroutineRef(cid) bind to the live restored Coroutine handles!
            var coroutineRecords = ParseAndPreallocateCoroutines(ctx, ref r);
            bool coroutinesFinalized = false;
            try
            {
                // 5. Read capture-time skipped-field summary & warnings into RestoreReport.
                if (!r.AtEnd)
                {
                    int skipCount = (int)r.ReadVarU32();
                    for (int i = 0; i < skipCount; i++)
                    {
                        string reason = ctx.Tables.GetString(r.ReadVarU32());
                        string typeName = ctx.Tables.GetString(r.ReadVarU32());
                        string sample = ctx.Tables.GetString(r.ReadVarU32());
                        uint cnt = r.ReadVarU32();
                        ctx.Report.RecordSkipped(reason, typeName, sample, cnt);
                    }
                }
                if (!r.AtEnd)
                {
                    int warnCount = (int)r.ReadVarU32();
                    for (int i = 0; i < warnCount; i++)
                        ctx.Report.AddWarning(ctx.Tables.GetString(r.ReadVarU32()));
                }

                // 6. Apply MonoBehaviour instance fields
                for (int i = 0; i < mbRecords.Length; i++)
                {
                    var rec = mbRecords[i];
                    if (!ctx.IdToObject.TryGetValue(rec.CompId, out var obj) || obj is not MonoBehaviour mb || mb.m_Destroyed)
                        continue;
                    var sub = rec.Payload;
                    uint applied = ApplyFieldBag(ctx, mb, rec.SchemaId, isStatic: false, ref sub, schemaFieldCache, schemaStaticCache);
                    ctx.Report.Tier2BehavioursRestored++;
                    ctx.Report.Tier2FieldsRestored += applied;

                    // Mark uGUI Graphics dirty so restored text/color/fillAmount re-meshes immediately!
                    var plan = GetTypePlan(mb.GetType());
                    if (plan.UiSetAllDirty != null)
                    {
                        try { plan.UiSetAllDirty.Invoke(mb, null); } catch (Exception) { }
                    }
                }

                // 7. Apply Static fields BEFORE ScriptableObject fields — matching CaptureTier2 order
                //    (MonoBehaviours -> Statics -> ScriptableObjects -> Coroutines) so every ValManagedBackRef
                //    resolves deterministically!
                if ((ctx.Flags & FlagIncludeStatics) != 0)
                {
                    for (int i = 0; i < staticRecords.Length; i++)
                    {
                        var rec = staticRecords[i];
                        var sub = rec.Payload;
                        uint applied = ApplyFieldBag(ctx, target: null, rec.SchemaId, isStatic: true, ref sub, schemaFieldCache, schemaStaticCache);
                        ctx.Report.Tier2StaticFieldsRestored += applied;
                    }
                }

                // 8. Apply ScriptableObject fields
                if ((ctx.Flags & FlagIncludeScriptableObjects) != 0)
                {
                    for (int i = 0; i < soRecords.Length; i++)
                    {
                        var rec = soRecords[i];
                        if (rec.So == null || rec.So.m_Destroyed) continue;
                        var sub = rec.Payload;
                        uint applied = ApplyFieldBag(ctx, rec.So, rec.SchemaId, isStatic: false, ref sub, schemaFieldCache, schemaStaticCache);
                        ctx.Report.Tier2ScriptableObjectsRestored++;
                        ctx.Report.Tier2FieldsRestored += applied;
                    }
                }

                // 9. Populate active Coroutine state machines & enqueue in exact captured resume order.
                //    Use a separate schema field cache so coroutine-mode plans never pollute normal plans.
                if (coroutineRecords.Length > 0)
                {
                    var coroFieldCache = new FieldInfo[ctx.Tables.Schemas.Length][];
                    PopulateAndEnqueueCoroutines(ctx, coroutineRecords, coroFieldCache, schemaStaticCache);
                }
                coroutinesFinalized = true;
            }
            finally
            {
                if (!coroutinesFinalized)
                    DiscardPreallocatedCoroutines(ctx, coroutineRecords);
            }
        }

        static FieldInfo[] ResolveSchemaFields(RestoreContext ctx, uint schemaId, bool isStatic, FieldInfo[][] instCache, FieldInfo[][] statCache)
        {
            var cache = isStatic ? statCache : instCache;
            if (schemaId == 0 || schemaId >= (uint)cache.Length) return Array.Empty<FieldInfo>();
            if (cache[schemaId] != null) return cache[schemaId];

            var schema = ctx.Tables.Schemas[schemaId];
            var targetType = ctx.Tables.GetTypeByIndex(schema.TypeIdx);
            var resolved = new FieldInfo[schema.FieldNames.Length];
            if (targetType != null)
            {
                var plan = (!isStatic && ctx.InCoroutineRestore)
                    ? GetCoroutineTypePlan(targetType)
                    : GetTypePlan(targetType);
                var lookup = isStatic ? plan.StaticByName : plan.InstanceByName;
                for (int i = 0; i < schema.FieldNames.Length; i++)
                    lookup.TryGetValue(schema.FieldNames[i], out resolved[i]);
            }
            cache[schemaId] = resolved;
            return resolved;
        }

        static uint ApplyFieldBag(
            RestoreContext ctx,
            object target,
            uint schemaId,
            bool isStatic,
            ref BinReader r,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache)
        {
            if (schemaId == 0 || schemaId >= (uint)ctx.Tables.Schemas.Length) return 0;
            var schema = ctx.Tables.Schemas[schemaId];
            int count = schema.FieldNames.Length;
            if (count == 0 || r.AtEnd) return 0;

            var targetType = ctx.Tables.GetTypeByIndex(schema.TypeIdx);
            if (targetType == null)
            {
                if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                ctx.Report.RecordSkipped("schema_missing_type", ctx.Tables.GetTypeName(schema.TypeIdx), isStatic ? "(static)" : "(instance)");
                return 0;
            }

            var fields = ResolveSchemaFields(ctx, schemaId, isStatic, instCache, statCache);
            int bitsetBytes = (count + 7) >> 3;
            var bitset = r.ReadBytes(bitsetBytes);
            uint restored = 0;

            for (int i = 0; i < count; i++)
            {
                bool nonDefault = (bitset[i >> 3] & (1 << (i & 7))) != 0;
                var fi = fields[i];
                if (!nonDefault)
                {
                    if (fi != null)
                    {
                        try
                        {
                            object cur = fi.GetValue(target);
                            if (!IsClrDefaultValue(cur, fi.FieldType))
                                fi.SetValue(target, fi.FieldType.IsValueType ? Activator.CreateInstance(fi.FieldType) : null);
                            restored++;
                        }
                        catch (Exception)
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                        }
                    }
                    else
                    {
                        if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                        ctx.Report.RecordSkipped("schema_missing_field", targetType.Name, schema.FieldNames[i]);
                    }
                    continue;
                }

                object existing = null;
                if (fi != null)
                {
                    var ft = fi.FieldType;
                    // Fetch live target for composite reference types and custom structs so ReadValue
                    // can restore them in-place (preserving non-serializable delegates/handles & avoiding allocs).
                    if (!ft.IsPrimitive && !ft.IsEnum && ft != typeof(string) && !typeof(Object).IsAssignableFrom(ft))
                    {
                        try { existing = fi.GetValue(target); }
                        catch (Exception) { existing = null; }
                    }
                }

                bool wasSkipped;
                object parsed = ReadValue(ctx, ref r, fi?.FieldType, existing, instCache, statCache, out wasSkipped);
                if (fi == null)
                {
                    if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                    ctx.Report.RecordSkipped("schema_missing_field", targetType.Name, schema.FieldNames[i]);
                    continue;
                }
                if (wasSkipped)
                {
                    if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                    continue;
                }

                // If ReadValue restored the exact live reference object in-place, skip redundant SetValue.
                if (existing != null && !fi.FieldType.IsValueType && ReferenceEquals(existing, parsed))
                {
                    restored++;
                    continue;
                }

                if (TryAssignField(target, fi, parsed))
                {
                    restored++;
                }
                else
                {
                    if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                    ctx.Report.RecordSkipped("schema_type_mismatch",
                        $"{targetType.Name}.{fi.Name}",
                        $"expected={fi.FieldType.Name}, got={parsed?.GetType().Name ?? "null"}");
                }
            }
            return restored;
        }

        static bool TryCoerceForType(object value, Type targetType, out object coerced)
        {
            if (targetType == null)
            {
                coerced = value;
                return true;
            }
            if (value == null)
            {
                if (!targetType.IsValueType || Nullable.GetUnderlyingType(targetType) != null)
                {
                    coerced = null;
                    return true;
                }
                coerced = null;
                return false;
            }
            if (targetType.IsInstanceOfType(value))
            {
                coerced = value;
                return true;
            }
            try
            {
                var underlying = Nullable.GetUnderlyingType(targetType) ?? targetType;
                if (underlying.IsEnum)
                {
                    if (value is IConvertible)
                    {
                        coerced = Int64ToEnum(underlying, value is Enum ? EnumToInt64Unchecked(value) : Convert.ToInt64(value));
                        return true;
                    }
                }
                else if (underlying.IsPrimitive && value is IConvertible)
                {
                    coerced = Convert.ChangeType(value, underlying);
                    return true;
                }
            }
            catch (Exception) { }
            coerced = null;
            return false;
        }

        static object CreateDefaultValue(Type targetType)
        {
            if (targetType == null || !targetType.IsValueType || Nullable.GetUnderlyingType(targetType) != null)
                return null;
            try { return Activator.CreateInstance(targetType); }
            catch (Exception)
            {
                try { return RuntimeHelpers.GetUninitializedObject(targetType); }
                catch (Exception) { return null; }
            }
        }

        static bool TryAssignField(object target, FieldInfo fi, object value)
        {
            try
            {
                if (!TryCoerceForType(value, fi.FieldType, out object coerced))
                    return false;
                fi.SetValue(target, coerced);
                return true;
            }
            catch (Exception)
            {
                return false;
            }
        }

        static object ReadValue(
            RestoreContext ctx,
            ref BinReader r,
            Type expectedType,
            object existingTarget,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache,
            out bool wasSkipped)
        {
            wasSkipped = false;
            byte tag = r.ReadU8();
            switch (tag)
            {
                case ValNull: return null;
                case ValSkipped: wasSkipped = true; return null;
                case ValBool: return r.ReadBool();
                case ValByte: return r.ReadU8();
                case ValSByte: return unchecked((sbyte)r.ReadU8());
                case ValInt16: return r.ReadI16();
                case ValUInt16: return r.ReadU16();
                case ValInt32: return r.ReadZigZag32();
                case ValUInt32: return r.ReadVarU32();
                case ValInt64: return r.ReadZigZag64();
                case ValUInt64: return r.ReadVarU64();
                case ValSingle: return r.ReadF32();
                case ValDouble: return r.ReadF64();
                case ValChar: return (char)r.ReadU16();
                case ValDecimal:
                {
                    int b0 = r.ReadI32(), b1 = r.ReadI32(), b2 = r.ReadI32(), b3 = r.ReadI32();
                    return new decimal(new[] { b0, b1, b2, b3 });
                }
                case ValString: return ctx.Tables.GetString(r.ReadVarU32());
                case ValEnum:
                {
                    var enumType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    long raw = r.ReadZigZag64();
                    if (enumType != null && enumType.IsEnum) return Int64ToEnum(enumType, raw);
                    return raw;
                }
                case ValVector2: return r.ReadVector2();
                case ValVector3: return r.ReadVector3();
                case ValVector4: return r.ReadVector4();
                case ValQuaternion: return r.ReadQuaternion();
                case ValColor: return r.ReadColor();
                case ValColor32: return new Color32(r.ReadU8(), r.ReadU8(), r.ReadU8(), r.ReadU8());
                case ValRect: return r.ReadRect();
                case ValBounds: return r.ReadBounds();
                case ValMatrix4x4: return r.ReadMatrix4x4();
                case ValVector2Int: return new Vector2Int(r.ReadZigZag32(), r.ReadZigZag32());
                case ValVector3Int: return new Vector3Int(r.ReadZigZag32(), r.ReadZigZag32(), r.ReadZigZag32());
                case ValLayerMask: return (LayerMask)r.ReadI32();
                case ValDateTime: return DateTime.FromBinary(r.ReadI64());
                case ValTimeSpan: return new TimeSpan(r.ReadI64());
                case ValGuid: return new Guid(r.ReadBytes(16));
                case ValUnityObject: return ctx.ReadObjectRef(ref r);
                case ValSystemType: return ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                case ValManagedBackRef:
                {
                    uint mId = r.ReadVarU32();
                    if (ctx.ManagedObjects.TryGetValue(mId, out var obj))
                        return obj;
                    // Never clobber a live field with null if the referenced object was skipped or missing.
                    wasSkipped = true;
                    return null;
                }
                case ValPrimitiveArray:
                {
                    uint mId = r.ReadVarU32();
                    byte primTag = r.ReadU8();
                    uint rawLen = r.ReadVarU32();
                    if (rawLen > (uint)MaxCollectionElements)
                        throw new InvalidDataException($"Checkpoint primitive array length {rawLen} exceeds limit {MaxCollectionElements}.");
                    int len = (int)rawLen;
                    int elemSize = primTag switch
                    {
                        ValByte => 1,
                        ValBool => 1,
                        ValInt16 => 2,
                        ValInt32 => 4,
                        ValUInt32 => 4,
                        ValInt64 => 8,
                        ValSingle => 4,
                        ValDouble => 8,
                        _ => throw new InvalidDataException($"Unknown primitive array tag {primTag}."),
                    };
                    int byteLen = checked(len * elemSize);
                    if (byteLen > r.Remaining)
                        throw new InvalidDataException($"Checkpoint primitive array needs {byteLen} bytes, remaining {r.Remaining}.");
                    Array arr = primTag switch
                    {
                        ValByte => new byte[len],
                        ValBool => new bool[len],
                        ValInt16 => new short[len],
                        ValInt32 => new int[len],
                        ValUInt32 => new uint[len],
                        ValInt64 => new long[len],
                        ValSingle => new float[len],
                        ValDouble => new double[len],
                        _ => Array.Empty<byte>(),
                    };
                    if (byteLen > 0)
                        r.CopyBytesToArray(arr, byteLen);
                    ctx.ManagedObjects[mId] = arr;
                    return arr;
                }
                case ValObjectArray:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    uint rawLen = r.ReadVarU32();
                    if (rawLen > (uint)MaxCollectionElements || rawLen > (uint)r.Remaining)
                        throw new InvalidDataException($"Checkpoint object array length {rawLen} out of bounds (remaining {r.Remaining}).");
                    int len = (int)rawLen;
                    Array arr = null;
                    if (elemType != null)
                    {
                        try
                        {
                            arr = Array.CreateInstance(elemType, len);
                            ctx.ManagedObjects[mId] = arr;
                        }
                        catch (Exception) { }
                    }
                    for (int i = 0; i < len; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, existingTarget: null, instCache, statCache, out bool elemSkip);
                        if (elemSkip && ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                        if (arr != null && !elemSkip && TryCoerceForType(elem, elemType, out object coerced))
                            arr.SetValue(coerced, i);
                        else if (ctx.InCoroutineRestore)
                            ctx.CoroutineRestoreFailed = true;
                    }
                    if (arr == null) { wasSkipped = true; return null; }
                    return arr;
                }
                case ValMultiDimArray:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    int rank = r.ReadU8();
                    if (rank <= 0 || rank > 32)
                        throw new InvalidDataException($"Checkpoint multi-dim array has invalid rank {rank}.");
                    var dims = new int[rank];
                    long totalLong = 1;
                    for (int d = 0; d < rank; d++)
                    {
                        uint dim = r.ReadVarU32();
                        if (dim > (uint)MaxCollectionElements)
                            throw new InvalidDataException($"Checkpoint multi-dim array dimension {dim} exceeds limit {MaxCollectionElements}.");
                        dims[d] = (int)dim;
                        totalLong = checked(totalLong * dim);
                        if (totalLong > MaxCollectionElements)
                            throw new InvalidDataException($"Checkpoint multi-dim array total length {totalLong} exceeds limit {MaxCollectionElements}.");
                    }
                    if (totalLong > r.Remaining)
                        throw new InvalidDataException($"Checkpoint multi-dim array total {totalLong} exceeds remaining {r.Remaining}.");
                    int total = (int)totalLong;
                    Array arr = null;
                    if (elemType != null)
                    {
                        try
                        {
                            arr = Array.CreateInstance(elemType, dims);
                            ctx.ManagedObjects[mId] = arr;
                        }
                        catch (Exception) { }
                    }
                    var indices = new int[rank];
                    for (int flat = 0; flat < total; flat++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, existingTarget: null, instCache, statCache, out bool elemSkip);
                        if (arr != null && !elemSkip && TryCoerceForType(elem, elemType, out object coerced))
                            arr.SetValue(coerced, indices);
                        else if (ctx.InCoroutineRestore)
                            ctx.CoroutineRestoreFailed = true;
                        for (int d = rank - 1; d >= 0; d--)
                        {
                            indices[d]++;
                            if (indices[d] < dims[d]) break;
                            indices[d] = 0;
                        }
                    }
                    if (arr == null) { wasSkipped = true; return null; }
                    return arr;
                }
                case ValList:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    uint rawCount = r.ReadVarU32();
                    if (rawCount > (uint)MaxCollectionElements || rawCount > (uint)r.Remaining)
                        throw new InvalidDataException($"Checkpoint List<T> count {rawCount} out of bounds (remaining {r.Remaining}).");
                    int count = (int)rawCount;
                    IList list = null;
                    if (elemType != null)
                    {
                        try
                        {
                            var listType = typeof(List<>).MakeGenericType(elemType);
                            if (existingTarget != null && existingTarget.GetType() == listType && ctx.ReusedLiveObjects.Add(existingTarget))
                            {
                                list = (IList)existingTarget;
                                list.Clear();
                            }
                            else
                            {
                                list = (IList)Activator.CreateInstance(listType, count);
                            }
                            ctx.ManagedObjects[mId] = list;
                        }
                        catch (Exception) { }
                    }
                    for (int i = 0; i < count; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, existingTarget: null, instCache, statCache, out bool elemSkip);
                        if (list == null) { if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true; continue; }
                        if (elemSkip || !TryCoerceForType(elem, elemType, out object coerced))
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            coerced = CreateDefaultValue(elemType);
                        }
                        if (coerced != null || !elemType.IsValueType || Nullable.GetUnderlyingType(elemType) != null)
                        {
                            try { list.Add(coerced); }
                            catch (Exception) { if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true; }
                        }
                    }
                    if (list == null) { wasSkipped = true; return null; }
                    return list;
                }
                case ValDictionary:
                {
                    uint mId = r.ReadVarU32();
                    var kType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    var vType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    uint rawCount = r.ReadVarU32();
                    if (rawCount > (uint)MaxCollectionElements || rawCount > (uint)(r.Remaining / 2))
                        throw new InvalidDataException($"Checkpoint Dictionary<K,V> count {rawCount} out of bounds (remaining {r.Remaining}).");
                    int count = (int)rawCount;
                    IDictionary dict = null;
                    if (kType != null && vType != null)
                    {
                        try
                        {
                            var dictType = typeof(Dictionary<,>).MakeGenericType(kType, vType);
                            if (existingTarget != null && existingTarget.GetType() == dictType && ctx.ReusedLiveObjects.Add(existingTarget))
                            {
                                // In-place reuse preserves readonly container references AND custom IEqualityComparer<K>.
                                dict = (IDictionary)existingTarget;
                                dict.Clear();
                            }
                            else
                            {
                                dict = (IDictionary)Activator.CreateInstance(dictType, count);
                            }
                            ctx.ManagedObjects[mId] = dict;
                        }
                        catch (Exception) { }
                    }
                    for (int i = 0; i < count; i++)
                    {
                        object k = ReadValue(ctx, ref r, kType, existingTarget: null, instCache, statCache, out bool kSkip);
                        object v = ReadValue(ctx, ref r, vType, existingTarget: null, instCache, statCache, out bool vSkip);
                        if (dict == null || kSkip || !TryCoerceForType(k, kType, out object ck) || ck == null)
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            continue;
                        }
                        if (vSkip || !TryCoerceForType(v, vType, out object cv))
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            cv = CreateDefaultValue(vType);
                        }
                        if (cv != null || !vType.IsValueType || Nullable.GetUnderlyingType(vType) != null)
                        {
                            try { dict[ck] = cv; }
                            catch (Exception) { if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true; }
                        }
                    }
                    if (dict == null) { wasSkipped = true; return null; }
                    return dict;
                }
                case ValHashSet:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    uint rawCount = r.ReadVarU32();
                    if (rawCount > (uint)MaxCollectionElements || rawCount > (uint)r.Remaining)
                        throw new InvalidDataException($"Checkpoint HashSet<T> count {rawCount} out of bounds (remaining {r.Remaining}).");
                    int count = (int)rawCount;
                    object set = null;
                    MethodInfo addMethod = null;
                    if (elemType != null)
                    {
                        try
                        {
                            var setType = typeof(HashSet<>).MakeGenericType(elemType);
                            var methods = GetCollectionMethods(setType, "Add", elemType);
                            if (existingTarget != null && existingTarget.GetType() == setType && ctx.ReusedLiveObjects.Add(existingTarget))
                            {
                                set = existingTarget;
                                methods.Clear?.Invoke(set, null);
                            }
                            else
                            {
                                set = Activator.CreateInstance(setType);
                            }
                            addMethod = methods.Add;
                            ctx.ManagedObjects[mId] = set;
                        }
                        catch (Exception) { }
                    }
                    var argArr = new object[1];
                    for (int i = 0; i < count; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, existingTarget: null, instCache, statCache, out bool elemSkip);
                        if (set == null || elemSkip || addMethod == null)
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            continue;
                        }
                        if (!TryCoerceForType(elem, elemType, out object ce))
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            continue;
                        }
                        if (ce == null && elemType.IsValueType && Nullable.GetUnderlyingType(elemType) == null)
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            continue;
                        }
                        argArr[0] = ce;
                        try { addMethod.Invoke(set, argArr); }
                        catch (Exception) { if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true; }
                    }
                    if (set == null) { wasSkipped = true; return null; }
                    return set;
                }
                case ValLinkedList:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                    uint rawCount = r.ReadVarU32();
                    if (rawCount > (uint)MaxCollectionElements || rawCount > (uint)r.Remaining)
                        throw new InvalidDataException($"Checkpoint LinkedList<T> count {rawCount} out of bounds (remaining {r.Remaining}).");
                    int count = (int)rawCount;
                    object linked = null;
                    MethodInfo addLastMethod = null;
                    if (elemType != null)
                    {
                        try
                        {
                            var linkedType = typeof(LinkedList<>).MakeGenericType(elemType);
                            var methods = GetCollectionMethods(linkedType, "AddLast", elemType);
                            if (existingTarget != null && existingTarget.GetType() == linkedType && ctx.ReusedLiveObjects.Add(existingTarget))
                            {
                                linked = existingTarget;
                                methods.Clear?.Invoke(linked, null);
                            }
                            else
                            {
                                linked = Activator.CreateInstance(linkedType);
                            }
                            addLastMethod = methods.Add;
                            ctx.ManagedObjects[mId] = linked;
                        }
                        catch (Exception) { }
                    }
                    var argArr = new object[1];
                    for (int i = 0; i < count; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, existingTarget: null, instCache, statCache, out bool elemSkip);
                        if (linked == null || addLastMethod == null)
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            continue;
                        }
                        if (elemSkip || !TryCoerceForType(elem, elemType, out object coerced))
                        {
                            if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true;
                            coerced = CreateDefaultValue(elemType);
                        }
                        if (coerced != null || !elemType.IsValueType || Nullable.GetUnderlyingType(elemType) != null)
                        {
                            argArr[0] = coerced;
                            try { addLastMethod.Invoke(linked, argArr); }
                            catch (Exception) { if (ctx.InCoroutineRestore) ctx.CoroutineRestoreFailed = true; }
                        }
                    }
                    if (linked == null) { wasSkipped = true; return null; }
                    return linked;
                }
                case ValStruct:
                {
                    uint schemaId = r.ReadVarU32();
                    var sub = r.ReadSubSlice();
                    if (schemaId == 0 || schemaId >= (uint)ctx.Tables.Schemas.Length) { wasSkipped = true; return null; }
                    var stType = ctx.Tables.GetTypeByIndex(ctx.Tables.Schemas[schemaId].TypeIdx);
                    if (stType == null) { wasSkipped = true; return null; }
                    // Reuse existing boxed copy when types match so non-serializable fields inside the struct survive.
                    object boxed = (existingTarget != null && existingTarget.GetType() == stType)
                        ? existingTarget
                        : CreateDefaultValue(stType);
                    if (boxed == null) { wasSkipped = true; return null; }
                    ApplyFieldBag(ctx, boxed, schemaId, isStatic: false, ref sub, instCache, statCache);
                    return boxed;
                }
                case ValManagedObject:
                {
                    uint mId = r.ReadVarU32();
                    uint schemaId = r.ReadVarU32();
                    var sub = r.ReadSubSlice();
                    if (schemaId == 0 || schemaId >= (uint)ctx.Tables.Schemas.Length) { wasSkipped = true; return null; }
                    var objType = ctx.Tables.GetTypeByIndex(ctx.Tables.Schemas[schemaId].TypeIdx);
                    if (objType == null || objType.IsAbstract || objType.IsInterface) { wasSkipped = true; return null; }
                    object instance;
                    if (existingTarget != null && existingTarget.GetType() == objType && ctx.ReusedLiveObjects.Add(existingTarget))
                    {
                        // Restore surviving composite object in-place: preserves delegates, events,
                        // native handles, and eliminates heap churn while still preserving exact aliasing.
                        instance = existingTarget;
                    }
                    else
                    {
                        try { instance = RuntimeHelpers.GetUninitializedObject(objType); }
                        catch (Exception) { wasSkipped = true; return null; }
                    }
                    ctx.ManagedObjects[mId] = instance;
                    ApplyFieldBag(ctx, instance, schemaId, isStatic: false, ref sub, instCache, statCache);
                    return instance;
                }
                case ValNativeArray:
                    return ReadNativeArrayValue(ctx, ref r, existingTarget, out wasSkipped);
                case ValNativeList:
                    return ReadNativeListValue(ctx, ref r, existingTarget, out wasSkipped);
                case ValYieldInstruction:
                    return ReadYieldInstructionValue(ctx, ref r, instCache, statCache, out wasSkipped);
                case ValCoroutineRef:
                {
                    uint cid = r.ReadVarU32();
                    if (ctx.RestoredCoroutines.TryGetValue(cid, out var co))
                        return co;
                    if (ctx.InCoroutineRestore)
                    {
                        wasSkipped = true;
                        return null;
                    }
                    // The referenced coroutine was skipped during capture/restore; clear the handle
                    // to null so game scripts don't think a stopped coroutine is still running.
                    return null;
                }
                case ValVisualElementRef:
                {
                    uint uiDocCompId = r.ReadVarU32();
                    uint rawPathLen = r.ReadVarU32();
                    if (rawPathLen > (uint)MaxUiTreeDepth || rawPathLen > (uint)r.Remaining)
                        throw new InvalidDataException($"Checkpoint VisualElement path length {rawPathLen} out of bounds.");
                    int[] path = rawPathLen == 0 ? Array.Empty<int>() : new int[rawPathLen];
                    for (int i = 0; i < path.Length; i++)
                        path[i] = (int)r.ReadVarU32();
                    var ve = ResolveVisualElementByPath(ctx, uiDocCompId, path);
                    if (ve == null) { wasSkipped = true; return null; }
                    return ve;
                }
                case ValRestorableDelegate:
                {
                    var del = ReadRestorableDelegate(ctx, ref r, instCache, statCache);
                    if (del == null) { wasSkipped = true; return null; }
                    return del;
                }
                default:
                    throw new InvalidDataException($"Unknown Tier 2 value tag {tag}.");
            }
        }
    }
}
