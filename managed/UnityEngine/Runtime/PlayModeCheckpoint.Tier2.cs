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

        const int MaxGraphDepth = 48;
        const int MaxCollectionElements = 262_144;

        // ------------------------------------------------------------------ Lazy TypePlan Cache
        // Populated ONLY on explicit Checkpoint Capture/Restore calls — zero cost during normal PlayMode!

        sealed class TypePlan
        {
            internal readonly FieldInfo[] InstanceFields;
            internal readonly (FieldInfo Field, string SkipReason)[] SkippedInstanceFields;
            internal readonly FieldInfo[] StaticFields;
            internal readonly (FieldInfo Field, string SkipReason)[] SkippedStaticFields;
            internal readonly Dictionary<string, FieldInfo> InstanceByName;
            internal readonly Dictionary<string, FieldInfo> StaticByName;
            internal readonly MethodInfo UiSetAllDirty;

            internal TypePlan(Type type)
            {
                var inst = new List<FieldInfo>();
                var skippedInst = new List<(FieldInfo, string)>();
                var instMap = new Dictionary<string, FieldInfo>(StringComparer.Ordinal);

                // Walk inheritance chain from derived to base, stopping at engine Component/Object base types
                // whose state Tier 1 already owns.
                for (var t = type; t != null && !IsTier1BaseStopType(t); t = t.BaseType)
                {
                    var fields = t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                    for (int i = 0; i < fields.Length; i++)
                    {
                        var f = fields[i];
                        if (f.IsStatic || f.IsLiteral) continue;
                        if (instMap.ContainsKey(f.Name)) continue; // derived field shadows base
                        string skipReason = GetNonSerializableReason(f.FieldType, f);
                        if (skipReason != null)
                        {
                            skippedInst.Add((f, skipReason));
                            continue;
                        }
                        inst.Add(f);
                        instMap[f.Name] = f;
                    }
                }

                var stat = new List<FieldInfo>();
                var skippedStat = new List<(FieldInfo, string)>();
                var statMap = new Dictionary<string, FieldInfo>(StringComparer.Ordinal);
                var staticFields = type.GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                for (int i = 0; i < staticFields.Length; i++)
                {
                    var f = staticFields[i];
                    if (f.IsLiteral || f.IsInitOnly) continue; // skip const & readonly
                    if (f.IsDefined(typeof(ThreadStaticAttribute), false)) continue;
                    if (f.Name.IndexOf('<') >= 0 && f.Name.IndexOf("k__BackingField", StringComparison.Ordinal) < 0)
                        continue; // skip compiler-generated closure/cached delegate fields
                    string skipReason = GetNonSerializableReason(f.FieldType, f);
                    if (skipReason != null)
                    {
                        skippedStat.Add((f, skipReason));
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

                // Optional uGUI Graphic.SetAllDirty() hook (zero hard dependency on UnityEngine.UI)
                UiSetAllDirty = FindUiDirtyMethod(type);
            }
        }

        static readonly Dictionary<Type, TypePlan> s_TypePlans = new Dictionary<Type, TypePlan>();
        static List<Type> s_CachedStaticCandidateTypes;
        static string s_CachedStaticCandidateHash;
        internal static Type[] s_TestExtraStaticTypes;

        internal static void ClearTier2Caches()
        {
            s_TypePlans.Clear();
            s_CachedStaticCandidateTypes = null;
            s_CachedStaticCandidateHash = null;
        }

        static TypePlan GetTypePlan(Type type)
        {
            if (s_TypePlans.TryGetValue(type, out var plan)) return plan;
            plan = new TypePlan(type);
            s_TypePlans[type] = plan;
            return plan;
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
            for (var t = type; t != null && t != typeof(MonoBehaviour) && t != typeof(object); t = t.BaseType)
            {
                if (t.FullName == "UnityEngine.UI.Graphic")
                    return t.GetMethod("SetAllDirty", BindingFlags.Instance | BindingFlags.Public, null, Type.EmptyTypes, null);
            }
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
        /// reflection handles), or null when it can be serialized.</summary>
        internal static string GetNonSerializableReason(Type t, FieldInfo field = null)
        {
            if (t == null) return "unknown_type";
            if (t.IsPointer || t.IsByRef || t.IsByRefLike || t == typeof(IntPtr) || t == typeof(UIntPtr) || typeof(SafeHandle).IsAssignableFrom(t))
                return "native_pointer_or_handle";
            if (typeof(Delegate).IsAssignableFrom(t))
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
            if (typeof(Coroutine).IsAssignableFrom(t)
                || typeof(AsyncOperation).IsAssignableFrom(t)
                || typeof(CustomYieldInstruction).IsAssignableFrom(t)
                || typeof(YieldInstruction).IsAssignableFrom(t))
                return "coroutine_or_async_op";
            if (t == typeof(IEnumerator) || (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(IEnumerator<>)))
                return "coroutine_or_enumerator";
            if (t.IsDefined(typeof(CompilerGeneratedAttribute), false) && typeof(IEnumerator).IsAssignableFrom(t))
                return "coroutine_state_machine";
            if (t != typeof(Type) && (typeof(MemberInfo).IsAssignableFrom(t) || typeof(Assembly).IsAssignableFrom(t)
                || t == typeof(RuntimeTypeHandle) || t == typeof(RuntimeMethodHandle) || t == typeof(RuntimeFieldHandle)))
                return "reflection_handle";
            if (t.FullName != null && (t.FullName.StartsWith("Unity.Collections.NativeArray", StringComparison.Ordinal)
                || t.FullName.StartsWith("Unity.Collections.NativeList", StringComparison.Ordinal)
                || t.FullName.StartsWith("Unity.Collections.NativeHashMap", StringComparison.Ordinal)
                || t.FullName.StartsWith("Unity.Jobs.JobHandle", StringComparison.Ordinal)
                || t.FullName.StartsWith("UnityEngine.Rendering.CommandBuffer", StringComparison.Ordinal)
                || t.FullName.StartsWith("UnityEngine.Playables.PlayableGraph", StringComparison.Ordinal)))
                return "native_engine_handle";
            return null;
        }

        internal static bool IsUserGameScriptType(Type type)
        {
            if (type == null) return false;
            var asmName = type.Assembly.GetName().Name ?? "";
            if (string.IsNullOrEmpty(asmName)) return false;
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
            // Exclude .NET BCL, Unity/Unbound engine core, Editor, and common third-party SDK/framework DLLs
            // whose statics hold native pointers, logger sinks, or immutable tables.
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
                        if (t == null || t.ContainsGenericParameters || t.IsInterface || t.IsEnum) continue;
                        if (t.IsDefined(typeof(CompilerGeneratedAttribute), false)) continue;
                        if (typeof(Delegate).IsAssignableFrom(t) || typeof(Attribute).IsAssignableFrom(t) || typeof(Exception).IsAssignableFrom(t))
                            continue;
                        var plan = GetTypePlan(t);
                        if (plan.StaticFields.Length > 0 || plan.SkippedStaticFields.Length > 0)
                            result.Add(t);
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

            // 1. MonoBehaviour instance fields (all MonoBehaviours on checkpointed GameObjects,
            //    including user scripts and UPM packages like UnityEngine.UI / TMPro!).
            int mbCount = ctx.MonoBehaviours.Count;
            w.WriteVarU32((uint)mbCount);
            for (int i = 0; i < mbCount; i++)
            {
                var (mb, compId) = ctx.MonoBehaviours[i];
                var type = mb.GetType();
                var plan = GetTypePlan(type);
                uint schemaId = ctx.Tables.InternSchema(type, isStatic: false, plan.InstanceFields);

                for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                {
                    var (sf, reason) = plan.SkippedInstanceFields[s];
                    ctx.RecordSkipped(reason, sf.FieldType.FullName ?? sf.FieldType.Name, $"{type.Name}.{sf.Name}");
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
                        var (sf, reason) = plan.SkippedStaticFields[s];
                        ctx.RecordSkipped(reason, sf.FieldType.FullName ?? sf.FieldType.Name, $"{type.Name}.{sf.Name} (static)");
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
                        var (sf, reason) = plan.SkippedInstanceFields[s];
                        ctx.RecordSkipped(reason, sf.FieldType.FullName ?? sf.FieldType.Name, $"{type.Name}.{sf.Name}");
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
                object val;
                try
                {
                    val = fields[i].GetValue(target);
                }
                catch (Exception ex)
                {
                    ctx.RecordSkipped("field_read_exception", fields[i].FieldType.Name,
                        $"{fields[i].DeclaringType?.Name}.{fields[i].Name}: {ex.Message}");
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
                if ((bitset[i >> 3] & (1 << (i & 7))) == 0) continue;
                WriteValue(ctx, values[i], fields[i].FieldType, w, depth + 1, $"{fields[i].DeclaringType?.Name}.{fields[i].Name}");
                written++;
            }
            return (uint)count;
        }

        static bool IsClrDefaultValue(object val, Type declaredType)
        {
            if (val == null) return true;
            if (val is Object uo && uo.m_Destroyed) return true;
            if (!declaredType.IsValueType) return false;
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
                case Enum e: return Convert.ToInt64(e) == 0L;
                default: return false;
            }
        }

        static void WriteValue(CaptureContext ctx, object val, Type declaredType, BinWriter w, int depth, string fieldPath)
        {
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
                w.WriteZigZag64(Convert.ToInt64(val));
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

            string skip = GetNonSerializableReason(rt);
            if (skip != null)
            {
                ctx.RecordSkipped(skip, rt.FullName ?? rt.Name, fieldPath);
                w.WriteU8(ValSkipped);
                return;
            }

            // Struct (value type): serialized inline using its TypeSchema
            if (rt.IsValueType)
            {
                var plan = GetTypePlan(rt);
                for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                    ctx.RecordSkipped(plan.SkippedInstanceFields[s].SkipReason,
                        plan.SkippedInstanceFields[s].Field.FieldType.Name, $"{rt.Name}.{plan.SkippedInstanceFields[s].Field.Name}");
                uint schemaId = ctx.Tables.InternSchema(rt, isStatic: false, plan.InstanceFields);
                var sub = new BinWriter(64);
                WriteFieldBag(ctx, val, plan.InstanceFields, sub, depth + 1);
                w.WriteU8(ValStruct);
                w.WriteVarU32(schemaId);
                w.WriteLengthPrefixed(sub);
                return;
            }

            // Reference types: preserve shared & circular identity via ManagedObjIds!
            if (ctx.ManagedObjIds.TryGetValue(val, out uint existingId))
            {
                w.WriteU8(ValManagedBackRef);
                w.WriteVarU32(existingId);
                return;
            }
            uint mId = ctx.NextManagedId++;
            ctx.ManagedObjIds[val] = mId;

            // Arrays
            if (rt.IsArray)
            {
                var arr = (Array)val;
                var elemType = rt.GetElementType();
                if (arr.Length > MaxCollectionElements)
                {
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (len={arr.Length})");
                    w.WriteU8(ValSkipped);
                    return;
                }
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
                if (list.Count > MaxCollectionElements)
                {
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (count={list.Count})");
                    w.WriteU8(ValSkipped);
                    return;
                }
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
                if (dict.Count > MaxCollectionElements)
                {
                    ctx.RecordSkipped("collection_too_large", rt.Name, $"{fieldPath} (count={dict.Count})");
                    w.WriteU8(ValSkipped);
                    return;
                }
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

            // Arbitrary managed class (plain C# state objects, Queue<T>, Stack<T>, user data classes, etc.)
            {
                var plan = GetTypePlan(rt);
                for (int s = 0; s < plan.SkippedInstanceFields.Length; s++)
                    ctx.RecordSkipped(plan.SkippedInstanceFields[s].SkipReason,
                        plan.SkippedInstanceFields[s].Field.FieldType.Name, $"{rt.Name}.{plan.SkippedInstanceFields[s].Field.Name}");
                uint schemaId = ctx.Tables.InternSchema(rt, isStatic: false, plan.InstanceFields);
                var sub = new BinWriter(128);
                WriteFieldBag(ctx, val, plan.InstanceFields, sub, depth + 1);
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

            int byteLen = arr.Length * elemSize;
            w.WriteU8(ValPrimitiveArray);
            w.WriteVarU32(mId);
            w.WriteU8(primTag);
            w.WriteVarU32((uint)arr.Length);
            if (byteLen > 0)
            {
                var tmp = new byte[byteLen];
                System.Buffer.BlockCopy(arr, 0, tmp, 0, byteLen);
                w.WriteBytes(tmp);
            }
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

            // 4. Read capture-time skipped-field summary & warnings into RestoreReport.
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

            // 5. Apply MonoBehaviour instance fields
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

            // 6. Apply ScriptableObject fields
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

            // 7. Apply Static fields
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
                var plan = GetTypePlan(targetType);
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
                        catch (Exception) { }
                    }
                    else
                    {
                        ctx.Report.RecordSkipped("schema_missing_field", targetType.Name, schema.FieldNames[i]);
                    }
                    continue;
                }

                bool wasSkipped;
                object parsed = ReadValue(ctx, ref r, fi?.FieldType, instCache, statCache, out wasSkipped);
                if (fi == null)
                {
                    ctx.Report.RecordSkipped("schema_missing_field", targetType.Name, schema.FieldNames[i]);
                    continue;
                }
                if (wasSkipped) continue;

                if (TryAssignField(target, fi, parsed))
                {
                    restored++;
                }
                else
                {
                    ctx.Report.RecordSkipped("schema_type_mismatch",
                        $"{targetType.Name}.{fi.Name}",
                        $"expected={fi.FieldType.Name}, got={parsed?.GetType().Name ?? "null"}");
                }
            }
            return restored;
        }

        static bool TryAssignField(object target, FieldInfo fi, object value)
        {
            try
            {
                var ft = fi.FieldType;
                if (value == null)
                {
                    if (!ft.IsValueType || Nullable.GetUnderlyingType(ft) != null)
                    {
                        fi.SetValue(target, null);
                        return true;
                    }
                    return false;
                }
                if (ft.IsInstanceOfType(value))
                {
                    fi.SetValue(target, value);
                    return true;
                }
                // Safe schema-tolerant conversions (e.g. int <-> long <-> float <-> double, enum <-> underlying int, Nullable<T>)
                var underlying = Nullable.GetUnderlyingType(ft) ?? ft;
                if (underlying.IsEnum)
                {
                    if (value is IConvertible)
                    {
                        fi.SetValue(target, Enum.ToObject(underlying, Convert.ToInt64(value)));
                        return true;
                    }
                }
                else if (underlying.IsPrimitive && value is IConvertible)
                {
                    fi.SetValue(target, Convert.ChangeType(value, underlying));
                    return true;
                }
                return false;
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
                    if (enumType != null && enumType.IsEnum) return Enum.ToObject(enumType, raw);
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
                    return ctx.ManagedObjects.TryGetValue(mId, out var obj) ? obj : null;
                }
                case ValPrimitiveArray:
                {
                    uint mId = r.ReadVarU32();
                    byte primTag = r.ReadU8();
                    int len = (int)r.ReadVarU32();
                    (Array arr, int elemSize) = primTag switch
                    {
                        ValByte => ((Array)new byte[len], 1),
                        ValBool => (new bool[len], 1),
                        ValInt16 => (new short[len], 2),
                        ValInt32 => (new int[len], 4),
                        ValUInt32 => (new uint[len], 4),
                        ValInt64 => (new long[len], 8),
                        ValSingle => (new float[len], 4),
                        ValDouble => (new double[len], 8),
                        _ => (new byte[0], 0),
                    };
                    if (elemSize > 0 && len > 0)
                    {
                        var bytes = r.ReadBytes(len * elemSize);
                        System.Buffer.BlockCopy(bytes.ToArray(), 0, arr, 0, bytes.Length);
                    }
                    ctx.ManagedObjects[mId] = arr;
                    return arr;
                }
                case ValObjectArray:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    int len = (int)r.ReadVarU32();
                    var arr = Array.CreateInstance(elemType, len);
                    ctx.ManagedObjects[mId] = arr;
                    for (int i = 0; i < len; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, instCache, statCache, out bool elemSkip);
                        if (!elemSkip && (elem == null || elemType.IsInstanceOfType(elem)))
                            arr.SetValue(elem, i);
                    }
                    return arr;
                }
                case ValMultiDimArray:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    int rank = r.ReadU8();
                    var dims = new int[rank];
                    int total = 1;
                    for (int d = 0; d < rank; d++) { dims[d] = (int)r.ReadVarU32(); total *= dims[d]; }
                    var arr = Array.CreateInstance(elemType, dims);
                    ctx.ManagedObjects[mId] = arr;
                    var indices = new int[rank];
                    for (int flat = 0; flat < total; flat++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, instCache, statCache, out bool elemSkip);
                        if (!elemSkip && (elem == null || elemType.IsInstanceOfType(elem)))
                            arr.SetValue(elem, indices);
                        for (int d = rank - 1; d >= 0; d--)
                        {
                            indices[d]++;
                            if (indices[d] < dims[d]) break;
                            indices[d] = 0;
                        }
                    }
                    return arr;
                }
                case ValList:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    int count = (int)r.ReadVarU32();
                    var listType = typeof(List<>).MakeGenericType(elemType);
                    var list = (IList)Activator.CreateInstance(listType, count);
                    ctx.ManagedObjects[mId] = list;
                    for (int i = 0; i < count; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, instCache, statCache, out _);
                        list.Add(elem);
                    }
                    return list;
                }
                case ValDictionary:
                {
                    uint mId = r.ReadVarU32();
                    var kType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    var vType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    int count = (int)r.ReadVarU32();
                    var dictType = typeof(Dictionary<,>).MakeGenericType(kType, vType);
                    var dict = (IDictionary)Activator.CreateInstance(dictType, count);
                    ctx.ManagedObjects[mId] = dict;
                    for (int i = 0; i < count; i++)
                    {
                        object k = ReadValue(ctx, ref r, kType, instCache, statCache, out bool kSkip);
                        object v = ReadValue(ctx, ref r, vType, instCache, statCache, out bool vSkip);
                        if (!kSkip && k != null) dict[k] = vSkip ? null : v;
                    }
                    return dict;
                }
                case ValHashSet:
                {
                    uint mId = r.ReadVarU32();
                    var elemType = ctx.Tables.GetTypeByIndex(r.ReadVarU32()) ?? typeof(object);
                    int count = (int)r.ReadVarU32();
                    var setType = typeof(HashSet<>).MakeGenericType(elemType);
                    var set = Activator.CreateInstance(setType);
                    var addMethod = setType.GetMethod("Add", new[] { elemType });
                    ctx.ManagedObjects[mId] = set;
                    var argArr = new object[1];
                    for (int i = 0; i < count; i++)
                    {
                        object elem = ReadValue(ctx, ref r, elemType, instCache, statCache, out bool elemSkip);
                        if (!elemSkip && addMethod != null)
                        {
                            argArr[0] = elem;
                            addMethod.Invoke(set, argArr);
                        }
                    }
                    return set;
                }
                case ValStruct:
                {
                    uint schemaId = r.ReadVarU32();
                    var sub = r.ReadSubSlice();
                    if (schemaId == 0 || schemaId >= (uint)ctx.Tables.Schemas.Length) return null;
                    var stType = ctx.Tables.GetTypeByIndex(ctx.Tables.Schemas[schemaId].TypeIdx);
                    if (stType == null) return null;
                    object boxed = Activator.CreateInstance(stType);
                    ApplyFieldBag(ctx, boxed, schemaId, isStatic: false, ref sub, instCache, statCache);
                    return boxed;
                }
                case ValManagedObject:
                {
                    uint mId = r.ReadVarU32();
                    uint schemaId = r.ReadVarU32();
                    var sub = r.ReadSubSlice();
                    if (schemaId == 0 || schemaId >= (uint)ctx.Tables.Schemas.Length) return null;
                    var objType = ctx.Tables.GetTypeByIndex(ctx.Tables.Schemas[schemaId].TypeIdx);
                    if (objType == null || objType.IsAbstract || objType.IsInterface) return null;
                    object instance;
                    try { instance = RuntimeHelpers.GetUninitializedObject(objType); }
                    catch (Exception) { return null; }
                    ctx.ManagedObjects[mId] = instance;
                    ApplyFieldBag(ctx, instance, schemaId, isStatic: false, ref sub, instCache, statCache);
                    return instance;
                }
                default:
                    throw new InvalidDataException($"Unknown Tier 2 value tag {tag}.");
            }
        }
    }
}
