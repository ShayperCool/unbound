using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime.Vfx;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.VFX;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Binary serializer and deserializer for compiled <see cref="VisualEffectSettings"/> and
    /// <see cref="VisualEffectCompiledData"/>. Shared between the Editor's
    /// <c>VisualEffectCompiledCache</c> and standalone <c>SICO</c> baked scripted artifacts so
    /// compiled <see cref="VisualEffectAsset"/> graphs load in standalone players without
    /// <c>UnityEditor</c>.
    /// </summary>
    internal static class VisualEffectBinaryCodec
    {
        enum ValueKind : byte
        {
            Int = 1,
            UInt = 2,
            Float = 3,
            Vector2 = 4,
            Vector3 = 5,
            Vector4 = 6,
            Matrix4x4 = 7,
            Bool = 8,
            Curve = 9,
            Gradient = 10,
            TextureValue = 11,
            TextureObject = 12,
            MeshValue = 13,
            MeshObject = 14,
            NullSkinnedMesh = 15,
            NullGraphicsBuffer = 16,
        }

        enum ObjRefKind : byte
        {
            Null = 0,
            ExternalAsset = 1,
            DefaultTexture = 2,
        }

        internal static void WriteSettings(BinaryWriter w, VisualEffectSettings s)
        {
            w.Write((int)s.Renderer.motionVectorGenerationMode);
            w.Write((int)s.Renderer.shadowCastingMode);
            w.Write((int)s.Renderer.rayTracingMode);
            w.Write(s.Renderer.receiveShadows);
            w.Write((int)s.Renderer.reflectionProbeUsage);
            w.Write((int)s.Renderer.lightProbeUsage);
            w.Write((int)s.CullingFlags);
            w.Write((int)s.UpdateMode);
            w.Write(s.PreWarmDeltaTime);
            w.Write(s.PreWarmStepCount);
            w.Write(s.InitialEventName ?? "");
            w.Write((int)s.InstancingMode);
            w.Write(s.InstancingCapacity);
        }

        internal static VisualEffectSettings ReadSettings(BinaryReader r) => new VisualEffectSettings
        {
            Renderer = new VFXRendererSettings
            {
                motionVectorGenerationMode = (MotionVectorGenerationMode)r.ReadInt32(),
                shadowCastingMode = (ShadowCastingMode)r.ReadInt32(),
                rayTracingMode = (RayTracingAccelerationStructure.RayTracingModeMask)r.ReadInt32(),
                receiveShadows = r.ReadBoolean(),
                reflectionProbeUsage = (ReflectionProbeUsage)r.ReadInt32(),
                lightProbeUsage = (LightProbeUsage)r.ReadInt32(),
            },
            CullingFlags = (VFXCullingFlags)r.ReadInt32(),
            UpdateMode = (VFXUpdateMode)r.ReadInt32(),
            PreWarmDeltaTime = r.ReadSingle(),
            PreWarmStepCount = r.ReadUInt32(),
            InitialEventName = r.ReadString(),
            InstancingMode = (VFXInstancingMode)r.ReadInt32(),
            InstancingCapacity = r.ReadUInt32(),
        };

        internal static bool TryWriteCompiledData(
            BinaryWriter w,
            VisualEffectCompiledData d,
            int[][] sourceIndices,
            Dictionary<Object, long> procToId,
            string selfGuid,
            HashSet<string> externalGuids,
            out string skipReason)
        {
            skipReason = null;
            w.Write((int)d.ShadowCastingMode);
            w.Write((int)d.MotionVectorGenerationMode);
            w.Write((int)d.InstancingDisabledReason);
            w.Write(d.CompiledVersion);

            WriteExpressions(w, d.Expressions);
            WriteExpressions(w, d.ExpressionsPerSpawnEventAttribute);

            var values = d.Values ?? Array.Empty<VFXExpressionValueContainerDesc>();
            w.Write(values.Length);
            for (int i = 0; i < values.Length; i++)
            {
                if (!TryWriteValueContainer(w, values[i], selfGuid, externalGuids, out skipReason))
                    return false;
            }

            var exposed = d.Exposed ?? Array.Empty<VFXExposedMapping>();
            w.Write(exposed.Length);
            foreach (var e in exposed)
            {
                w.Write(e.mapping.name ?? "");
                w.Write(e.mapping.index);
                w.Write((int)e.space);
            }

            var systems = d.Systems ?? Array.Empty<VFXEditorSystemDesc>();
            w.Write(systems.Length);
            for (int s = 0; s < systems.Length; s++)
            {
                var sys = systems[s];
                w.Write((int)sys.type);
                w.Write((int)sys.flags);
                w.Write(sys.capacity);
                w.Write(sys.layer);
                w.Write(sys.name ?? "");
                WriteMappings(w, sys.buffers);
                WriteMappings(w, sys.values);
                var splits = sys.instanceSplitDescs ?? Array.Empty<VFXInstanceSplitDesc>();
                w.Write(splits.Length);
                foreach (var sp in splits) WriteUIntArray(w, sp.values);

                var tasks = sys.tasks ?? Array.Empty<VFXEditorTaskDesc>();
                w.Write(tasks.Length);
                for (int t = 0; t < tasks.Length; t++)
                {
                    var task = tasks[t];
                    w.Write((int)task.type);
                    WriteMappings(w, task.buffers);
                    var tempBufs = task.temporaryBuffers ?? Array.Empty<VFXMappingTemporary>();
                    w.Write(tempBufs.Length);
                    foreach (var tb in tempBufs)
                    {
                        w.Write(tb.mapping.name ?? "");
                        w.Write(tb.mapping.index);
                        w.Write(tb.pastFrameIndex);
                        w.Write(tb.perCameraBuffer);
                    }
                    WriteMappings(w, task.values);
                    WriteMappings(w, task.parameters);
                    w.Write(task.instanceSplitIndex);
                    w.Write(task.usesMaterialVariant);
                    int srcIdx = sourceIndices != null && s < sourceIndices.Length && t < sourceIndices[s].Length ? sourceIndices[s][t] : -1;
                    w.Write(srcIdx);
                    var proc = d.Processors != null && s < d.Processors.Length && t < d.Processors[s].Length ? d.Processors[s][t] : null;
                    if (proc == null)
                    {
                        w.Write((byte)0);
                    }
                    else if (procToId.TryGetValue(proc, out long fid))
                    {
                        w.Write((byte)1);
                        w.Write(fid);
                    }
                    else
                    {
                        skipReason = $"untracked task processor {proc.GetType().FullName}";
                        return false;
                    }
                    string refusal = d.OutputRefusals != null && s < d.OutputRefusals.Length && t < d.OutputRefusals[s].Length
                        ? d.OutputRefusals[s][t] : null;
                    w.Write(refusal != null);
                    if (refusal != null) w.Write(refusal);
                }
            }

            var events = d.Events ?? Array.Empty<VFXEventDesc>();
            w.Write(events.Length);
            foreach (var ev in events)
            {
                w.Write(ev.name ?? "");
                WriteUIntArray(w, ev.startSystems);
                WriteUIntArray(w, ev.stopSystems);
                WriteUIntArray(w, ev.initSystems);
            }

            var gpuBufs = d.GpuBuffers ?? Array.Empty<VFXGPUBufferDesc>();
            w.Write(gpuBufs.Length);
            foreach (var gb in gpuBufs) WriteGpuBuffer(w, gb);

            var cpuBufs = d.CpuBuffers ?? Array.Empty<VFXCPUBufferDesc>();
            w.Write(cpuBufs.Length);
            foreach (var cb in cpuBufs)
            {
                WriteLayout(w, cb.layout);
                w.Write(cb.capacity);
                w.Write(cb.stride);
            }

            var cpuWords = d.CpuInitialWords ?? Array.Empty<uint[]>();
            w.Write(cpuWords.Length);
            foreach (var row in cpuWords) WriteUIntArray(w, row);

            var tmpBufs = d.TemporaryBuffers ?? Array.Empty<VFXTemporaryGPUBufferDesc>();
            w.Write(tmpBufs.Length);
            foreach (var tb in tmpBufs)
            {
                WriteGpuBuffer(w, tb.desc);
                w.Write(tb.frameCount);
            }
            return true;
        }

        internal static VisualEffectCompiledData ReadCompiledData(
            BinaryReader r,
            Dictionary<long, Object> importedObjects,
            out int[][] sourceIndices,
            out bool ok)
        {
            ok = false;
            sourceIndices = Array.Empty<int[]>();
            var d = new VisualEffectCompiledData
            {
                ShadowCastingMode = (ShadowCastingMode)r.ReadInt32(),
                MotionVectorGenerationMode = (MotionVectorGenerationMode)r.ReadInt32(),
                InstancingDisabledReason = (VFXInstancingDisabledReason)r.ReadInt32(),
                CompiledVersion = r.ReadUInt32(),
                Expressions = ReadExpressions(r),
                ExpressionsPerSpawnEventAttribute = ReadExpressions(r),
            };

            int valCount = ScriptedArtifactReader.ReadCheckedCount(r, 5);
            d.Values = new VFXExpressionValueContainerDesc[valCount];
            for (int i = 0; i < valCount; i++)
            {
                d.Values[i] = ReadValueContainer(r, out bool vOk);
                if (!vOk) return null;
            }

            int expCount = ScriptedArtifactReader.ReadCheckedCount(r, 9);
            d.Exposed = new VFXExposedMapping[expCount];
            for (int i = 0; i < expCount; i++)
            {
                d.Exposed[i] = new VFXExposedMapping
                {
                    mapping = new VFXMapping(r.ReadString(), r.ReadInt32()),
                    space = (VFXSpace)r.ReadInt32(),
                };
            }

            int sysCount = ScriptedArtifactReader.ReadCheckedCount(r, 32);
            d.Systems = new VFXEditorSystemDesc[sysCount];
            d.Processors = new Object[sysCount][];
            d.OutputRefusals = new string[sysCount][];
            sourceIndices = new int[sysCount][];
            for (int s = 0; s < sysCount; s++)
            {
                var sys = new VFXEditorSystemDesc
                {
                    type = (VFXSystemType)r.ReadInt32(),
                    flags = (VFXSystemFlag)r.ReadInt32(),
                    capacity = r.ReadUInt32(),
                    layer = r.ReadUInt32(),
                    name = r.ReadString(),
                    buffers = ReadMappings(r),
                    values = ReadMappings(r),
                };
                int splitCount = ScriptedArtifactReader.ReadCheckedCount(r, 4);
                sys.instanceSplitDescs = new VFXInstanceSplitDesc[splitCount];
                for (int i = 0; i < splitCount; i++)
                    sys.instanceSplitDescs[i] = new VFXInstanceSplitDesc { values = ReadUIntArray(r) };

                int taskCount = ScriptedArtifactReader.ReadCheckedCount(r, 24);
                sys.tasks = new VFXEditorTaskDesc[taskCount];
                d.Processors[s] = new Object[taskCount];
                d.OutputRefusals[s] = new string[taskCount];
                sourceIndices[s] = new int[taskCount];
                for (int t = 0; t < taskCount; t++)
                {
                    var task = new VFXEditorTaskDesc
                    {
                        type = (VFXTaskType)r.ReadInt32(),
                        buffers = ReadMappings(r),
                    };
                    int tbCount = ScriptedArtifactReader.ReadCheckedCount(r, 10);
                    task.temporaryBuffers = new VFXMappingTemporary[tbCount];
                    for (int i = 0; i < tbCount; i++)
                        task.temporaryBuffers[i] = new VFXMappingTemporary(new VFXMapping(r.ReadString(), r.ReadInt32()), r.ReadUInt32(), r.ReadBoolean());
                    task.values = ReadMappings(r);
                    task.parameters = ReadMappings(r);
                    task.instanceSplitIndex = r.ReadUInt32();
                    task.usesMaterialVariant = r.ReadBoolean();
                    int srcIdx = r.ReadInt32();
                    sourceIndices[s][t] = srcIdx;
                    byte procMode = r.ReadByte();
                    Object proc = null;
                    if (procMode == 1)
                    {
                        long fid = r.ReadInt64();
                        if (!importedObjects.TryGetValue(fid, out proc)) return null;
                    }
                    else if (procMode != 0) return null;
                    if (srcIdx >= 0) task.shaderSourceIndex = srcIdx;
                    else task.externalProcessor = proc;
                    d.Processors[s][t] = proc;
                    bool hasRefusal = r.ReadBoolean();
                    d.OutputRefusals[s][t] = hasRefusal ? r.ReadString() : null;
                    sys.tasks[t] = task;
                }
                d.Systems[s] = sys;
            }

            int evCount = ScriptedArtifactReader.ReadCheckedCount(r, 13);
            d.Events = new VFXEventDesc[evCount];
            for (int i = 0; i < evCount; i++)
            {
                d.Events[i] = new VFXEventDesc
                {
                    name = r.ReadString(),
                    startSystems = ReadUIntArray(r),
                    stopSystems = ReadUIntArray(r),
                    initSystems = ReadUIntArray(r),
                };
            }

            int gpuCount = ScriptedArtifactReader.ReadCheckedCount(r, 24);
            d.GpuBuffers = new VFXGPUBufferDesc[gpuCount];
            for (int i = 0; i < gpuCount; i++) d.GpuBuffers[i] = ReadGpuBuffer(r);

            int cpuCount = ScriptedArtifactReader.ReadCheckedCount(r, 12);
            d.CpuBuffers = new VFXCPUBufferDesc[cpuCount];
            for (int i = 0; i < cpuCount; i++)
            {
                d.CpuBuffers[i] = new VFXCPUBufferDesc
                {
                    layout = ReadLayout(r),
                    capacity = r.ReadUInt32(),
                    stride = r.ReadUInt32(),
                };
            }

            int cwCount = ScriptedArtifactReader.ReadCheckedCount(r, 4);
            d.CpuInitialWords = new uint[cwCount][];
            for (int i = 0; i < cwCount; i++) d.CpuInitialWords[i] = ReadUIntArray(r);

            int tmpCount = ScriptedArtifactReader.ReadCheckedCount(r, 28);
            d.TemporaryBuffers = new VFXTemporaryGPUBufferDesc[tmpCount];
            for (int i = 0; i < tmpCount; i++)
            {
                d.TemporaryBuffers[i] = new VFXTemporaryGPUBufferDesc
                {
                    desc = ReadGpuBuffer(r),
                    frameCount = r.ReadUInt32(),
                };
            }

            ok = true;
            return d;
        }

        static bool TryWriteValueContainer(BinaryWriter w, VFXExpressionValueContainerDesc entry, string selfGuid, HashSet<string> externalGuids, out string skipReason)
        {
            skipReason = null;
            if (entry == null) { skipReason = "null value container"; return false; }
            switch (entry)
            {
                case VFXExpressionValueContainerDesc<int> v:
                    w.Write((byte)ValueKind.Int); w.Write(v.expressionIndex); w.Write(v.value); return true;
                case VFXExpressionValueContainerDesc<uint> v:
                    w.Write((byte)ValueKind.UInt); w.Write(v.expressionIndex); w.Write(v.value); return true;
                case VFXExpressionValueContainerDesc<float> v:
                    w.Write((byte)ValueKind.Float); w.Write(v.expressionIndex); w.Write(v.value); return true;
                case VFXExpressionValueContainerDesc<Vector2> v:
                    w.Write((byte)ValueKind.Vector2); w.Write(v.expressionIndex); w.Write(v.value.x); w.Write(v.value.y); return true;
                case VFXExpressionValueContainerDesc<Vector3> v:
                    w.Write((byte)ValueKind.Vector3); w.Write(v.expressionIndex); w.Write(v.value.x); w.Write(v.value.y); w.Write(v.value.z); return true;
                case VFXExpressionValueContainerDesc<Vector4> v:
                    w.Write((byte)ValueKind.Vector4); w.Write(v.expressionIndex); w.Write(v.value.x); w.Write(v.value.y); w.Write(v.value.z); w.Write(v.value.w); return true;
                case VFXExpressionValueContainerDesc<Matrix4x4> v:
                    w.Write((byte)ValueKind.Matrix4x4); w.Write(v.expressionIndex);
                    for (int i = 0; i < 16; i++) w.Write(v.value[i]);
                    return true;
                case VFXExpressionValueContainerDesc<bool> v:
                    w.Write((byte)ValueKind.Bool); w.Write(v.expressionIndex); w.Write(v.value); return true;
                case VFXExpressionValueContainerDesc<AnimationCurve> v:
                {
                    w.Write((byte)ValueKind.Curve); w.Write(v.expressionIndex);
                    var c = v.value;
                    w.Write(c != null);
                    if (c != null)
                    {
                        w.Write((int)c.preWrapMode);
                        w.Write((int)c.postWrapMode);
                        var keys = c.keys ?? Array.Empty<Keyframe>();
                        w.Write(keys.Length);
                        foreach (var k in keys)
                        {
                            w.Write(k.time); w.Write(k.value); w.Write(k.inTangent); w.Write(k.outTangent);
                            w.Write(k.inWeight); w.Write(k.outWeight); w.Write((int)k.weightedMode);
                        }
                    }
                    return true;
                }
                case VFXExpressionValueContainerDesc<Gradient> v:
                {
                    w.Write((byte)ValueKind.Gradient); w.Write(v.expressionIndex);
                    var g = v.value;
                    w.Write(g != null);
                    if (g != null)
                    {
                        w.Write((int)g.mode);
                        w.Write((int)g.colorSpace);
                        var ck = g.colorKeys ?? Array.Empty<GradientColorKey>();
                        w.Write(ck.Length);
                        foreach (var k in ck) { w.Write(k.color.r); w.Write(k.color.g); w.Write(k.color.b); w.Write(k.color.a); w.Write(k.time); }
                        var ak = g.alphaKeys ?? Array.Empty<GradientAlphaKey>();
                        w.Write(ak.Length);
                        foreach (var k in ak) { w.Write(k.alpha); w.Write(k.time); }
                    }
                    return true;
                }
                case VFXExpressionValueContainerDesc<Texture> v:
                    w.Write((byte)ValueKind.TextureValue); w.Write(v.expressionIndex);
                    return TryWriteExternalObjectRef(w, v.value, selfGuid, externalGuids, out skipReason);
                case VFXExpressionObjectValueContainerDesc<Texture> v:
                    w.Write((byte)ValueKind.TextureObject); w.Write(v.expressionIndex);
                    return TryWriteExternalObjectRef(w, v.instanceID != 0 ? ObjectRegistry.FindById(v.instanceID) : null, selfGuid, externalGuids, out skipReason);
                case VFXExpressionValueContainerDesc<Mesh> v:
                    w.Write((byte)ValueKind.MeshValue); w.Write(v.expressionIndex);
                    return TryWriteExternalObjectRef(w, v.value, selfGuid, externalGuids, out skipReason);
                case VFXExpressionObjectValueContainerDesc<Mesh> v:
                    w.Write((byte)ValueKind.MeshObject); w.Write(v.expressionIndex);
                    return TryWriteExternalObjectRef(w, v.instanceID != 0 ? ObjectRegistry.FindById(v.instanceID) : null, selfGuid, externalGuids, out skipReason);
                case VFXExpressionObjectValueContainerDesc<SkinnedMeshRenderer> v:
                    if (v.instanceID != 0) { skipReason = "non-null SkinnedMeshRenderer value"; return false; }
                    w.Write((byte)ValueKind.NullSkinnedMesh); w.Write(v.expressionIndex); return true;
                case VFXExpressionValueContainerDesc<GraphicsBuffer> v:
                    if (v.value != null) { skipReason = "non-null GraphicsBuffer value"; return false; }
                    w.Write((byte)ValueKind.NullGraphicsBuffer); w.Write(v.expressionIndex); return true;
                default:
                    skipReason = $"unsupported VFX value container {entry.GetType().FullName}";
                    return false;
            }
        }

        static bool TryWriteExternalObjectRef(BinaryWriter w, Object obj, string selfGuid, HashSet<string> externalGuids, out string skipReason)
        {
            skipReason = null;
            if (obj == null) { w.Write((byte)ObjRefKind.Null); return true; }
            if (AssetDatabaseRuntime.TryGetLocation(obj, out var guid, out var fileId)
                && !string.Equals(guid, selfGuid, StringComparison.OrdinalIgnoreCase))
            {
                if (!string.IsNullOrEmpty(guid) && !UnityYamlWriter.Writer.IsBuiltinGuid(guid))
                    externalGuids?.Add(guid.ToLowerInvariant());
                w.Write((byte)ObjRefKind.ExternalAsset);
                w.Write(guid);
                w.Write(fileId);
                return true;
            }
            if (obj is Texture t && ScriptedArtifactReader.DefaultTextureName(t) is { } defName)
            {
                w.Write((byte)ObjRefKind.DefaultTexture);
                w.Write(defName);
                return true;
            }
            skipReason = $"unlocatable VFX object value {obj.GetType().FullName} '{obj.name}'";
            return false;
        }

        static Object ReadExternalObjectRef(BinaryReader r, Type expected, out bool ok)
        {
            ok = true;
            var kind = (ObjRefKind)r.ReadByte();
            switch (kind)
            {
                case ObjRefKind.Null: return null;
                case ObjRefKind.ExternalAsset:
                {
                    string guid = r.ReadString();
                    long fileId = r.ReadInt64();
                    return AssetDatabaseRuntime.Load(guid, fileId, expected);
                }
                case ObjRefKind.DefaultTexture:
                    return ScriptedArtifactReader.ResolveDefaultTexture(r.ReadString());
                default:
                    ok = false;
                    return null;
            }
        }

        static VFXExpressionValueContainerDesc ReadValueContainer(BinaryReader r, out bool ok)
        {
            ok = true;
            var kind = (ValueKind)r.ReadByte();
            uint exprIdx = r.ReadUInt32();
            switch (kind)
            {
                case ValueKind.Int: return new VFXExpressionValueContainerDesc<int> { expressionIndex = exprIdx, value = r.ReadInt32() };
                case ValueKind.UInt: return new VFXExpressionValueContainerDesc<uint> { expressionIndex = exprIdx, value = r.ReadUInt32() };
                case ValueKind.Float: return new VFXExpressionValueContainerDesc<float> { expressionIndex = exprIdx, value = r.ReadSingle() };
                case ValueKind.Vector2: return new VFXExpressionValueContainerDesc<Vector2> { expressionIndex = exprIdx, value = new Vector2(r.ReadSingle(), r.ReadSingle()) };
                case ValueKind.Vector3: return new VFXExpressionValueContainerDesc<Vector3> { expressionIndex = exprIdx, value = new Vector3(r.ReadSingle(), r.ReadSingle(), r.ReadSingle()) };
                case ValueKind.Vector4: return new VFXExpressionValueContainerDesc<Vector4> { expressionIndex = exprIdx, value = new Vector4(r.ReadSingle(), r.ReadSingle(), r.ReadSingle(), r.ReadSingle()) };
                case ValueKind.Matrix4x4:
                {
                    Matrix4x4 m = default;
                    for (int i = 0; i < 16; i++) m[i] = r.ReadSingle();
                    return new VFXExpressionValueContainerDesc<Matrix4x4> { expressionIndex = exprIdx, value = m };
                }
                case ValueKind.Bool: return new VFXExpressionValueContainerDesc<bool> { expressionIndex = exprIdx, value = r.ReadBoolean() };
                case ValueKind.Curve:
                {
                    AnimationCurve curve = null;
                    if (r.ReadBoolean())
                    {
                        var pre = (WrapMode)r.ReadInt32();
                        var post = (WrapMode)r.ReadInt32();
                        int n = ScriptedArtifactReader.ReadCheckedCount(r, 28);
                        var keys = new Keyframe[n];
                        for (int i = 0; i < n; i++)
                        {
                            keys[i] = new Keyframe(r.ReadSingle(), r.ReadSingle(), r.ReadSingle(), r.ReadSingle(), r.ReadSingle(), r.ReadSingle())
                            {
                                weightedMode = (WeightedMode)r.ReadInt32(),
                            };
                        }
                        curve = new AnimationCurve(keys) { preWrapMode = pre, postWrapMode = post };
                    }
                    return new VFXExpressionValueContainerDesc<AnimationCurve> { expressionIndex = exprIdx, value = curve };
                }
                case ValueKind.Gradient:
                {
                    Gradient grad = null;
                    if (r.ReadBoolean())
                    {
                        var mode = (GradientMode)r.ReadInt32();
                        var cs = (ColorSpace)r.ReadInt32();
                        int cn = ScriptedArtifactReader.ReadCheckedCount(r, 20);
                        var ckeys = new GradientColorKey[cn];
                        for (int i = 0; i < cn; i++)
                            ckeys[i] = new GradientColorKey(new Color(r.ReadSingle(), r.ReadSingle(), r.ReadSingle(), r.ReadSingle()), r.ReadSingle());
                        int an = ScriptedArtifactReader.ReadCheckedCount(r, 8);
                        var akeys = new GradientAlphaKey[an];
                        for (int i = 0; i < an; i++)
                            akeys[i] = new GradientAlphaKey(r.ReadSingle(), r.ReadSingle());
                        grad = new Gradient { mode = mode, colorSpace = cs };
                        grad.SetKeys(ckeys, akeys);
                    }
                    return new VFXExpressionValueContainerDesc<Gradient> { expressionIndex = exprIdx, value = grad };
                }
                case ValueKind.TextureValue:
                    return new VFXExpressionValueContainerDesc<Texture> { expressionIndex = exprIdx, value = ReadExternalObjectRef(r, typeof(Texture), out ok) as Texture };
                case ValueKind.TextureObject:
                {
                    var obj = ReadExternalObjectRef(r, typeof(Texture), out ok);
                    return new VFXExpressionObjectValueContainerDesc<Texture> { expressionIndex = exprIdx, instanceID = obj != null ? obj.GetInstanceID() : 0 };
                }
                case ValueKind.MeshValue:
                    return new VFXExpressionValueContainerDesc<Mesh> { expressionIndex = exprIdx, value = ReadExternalObjectRef(r, typeof(Mesh), out ok) as Mesh };
                case ValueKind.MeshObject:
                {
                    var obj = ReadExternalObjectRef(r, typeof(Mesh), out ok);
                    return new VFXExpressionObjectValueContainerDesc<Mesh> { expressionIndex = exprIdx, instanceID = obj != null ? obj.GetInstanceID() : 0 };
                }
                case ValueKind.NullSkinnedMesh:
                    return new VFXExpressionObjectValueContainerDesc<SkinnedMeshRenderer> { expressionIndex = exprIdx, instanceID = 0 };
                case ValueKind.NullGraphicsBuffer:
                    return new VFXExpressionValueContainerDesc<GraphicsBuffer> { expressionIndex = exprIdx, value = null };
                default:
                    ok = false;
                    return null;
            }
        }

        static void WriteExpressions(BinaryWriter w, VFXExpressionDesc[] list)
        {
            list ??= Array.Empty<VFXExpressionDesc>();
            w.Write(list.Length);
            foreach (var e in list)
            {
                w.Write((int)e.op);
                WriteIntArray(w, e.data);
            }
        }

        static VFXExpressionDesc[] ReadExpressions(BinaryReader r)
        {
            int n = ScriptedArtifactReader.ReadCheckedCount(r, 8);
            var arr = new VFXExpressionDesc[n];
            for (int i = 0; i < n; i++)
                arr[i] = new VFXExpressionDesc { op = (VFXExpressionOperation)r.ReadInt32(), data = ReadIntArray(r) };
            return arr;
        }

        static void WriteMappings(BinaryWriter w, VFXMapping[] list)
        {
            list ??= Array.Empty<VFXMapping>();
            w.Write(list.Length);
            foreach (var m in list) { w.Write(m.name ?? ""); w.Write(m.index); }
        }

        static VFXMapping[] ReadMappings(BinaryReader r)
        {
            int n = ScriptedArtifactReader.ReadCheckedCount(r, 5);
            var arr = new VFXMapping[n];
            for (int i = 0; i < n; i++) arr[i] = new VFXMapping(r.ReadString(), r.ReadInt32());
            return arr;
        }

        static void WriteLayout(BinaryWriter w, VFXLayoutElementDesc[] layout)
        {
            layout ??= Array.Empty<VFXLayoutElementDesc>();
            w.Write(layout.Length);
            foreach (var e in layout)
            {
                w.Write(e.name ?? "");
                w.Write((int)e.type);
                w.Write(e.offset.bucket);
                w.Write(e.offset.structure);
                w.Write(e.offset.element);
            }
        }

        static VFXLayoutElementDesc[] ReadLayout(BinaryReader r)
        {
            int n = ScriptedArtifactReader.ReadCheckedCount(r, 17);
            var arr = new VFXLayoutElementDesc[n];
            for (int i = 0; i < n; i++)
                arr[i] = new VFXLayoutElementDesc
                {
                    name = r.ReadString(),
                    type = (VFXValueType)r.ReadInt32(),
                    offset = new VFXLayoutOffset { bucket = r.ReadUInt32(), structure = r.ReadUInt32(), element = r.ReadUInt32() },
                };
            return arr;
        }

        static void WriteGpuBuffer(BinaryWriter w, VFXGPUBufferDesc gb)
        {
            WriteLayout(w, gb.layout);
            w.Write(gb.capacity);
            w.Write((int)gb.target);
            w.Write(gb.size);
            w.Write(gb.stride);
            w.Write((int)gb.mode);
        }

        static VFXGPUBufferDesc ReadGpuBuffer(BinaryReader r) => new VFXGPUBufferDesc
        {
            layout = ReadLayout(r),
            capacity = r.ReadUInt32(),
            target = (GraphicsBuffer.Target)r.ReadInt32(),
            size = r.ReadUInt32(),
            stride = r.ReadUInt32(),
            mode = (ComputeBufferMode)r.ReadInt32(),
        };

        static void WriteIntArray(BinaryWriter w, int[] arr) => ScriptedArtifactReader.WriteBlittableArray(w, arr);
        static int[] ReadIntArray(BinaryReader r) => ScriptedArtifactReader.ReadBlittableArray<int>(r);
        static void WriteUIntArray(BinaryWriter w, uint[] arr) => ScriptedArtifactReader.WriteBlittableArray(w, arr);
        static uint[] ReadUIntArray(BinaryReader r) => ScriptedArtifactReader.ReadBlittableArray<uint>(r);
    }
}
