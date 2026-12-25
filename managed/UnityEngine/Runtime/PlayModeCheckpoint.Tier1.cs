using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class PlayModeCheckpoint
    {
        // Compact reference encoding for UnityEngine.Object references across Tier 1 and Tier 2.
        internal const byte ObjRefNull = 0;
        internal const byte ObjRefCheckpoint = 1; // varint checkpointObjId
        internal const byte ObjRefAsset = 2;      // varint assetTableIdx
        internal const byte ObjRefLiveId = 3;     // i32 live instanceId (runtime Material/Mesh/Texture created via new)
        internal const byte ObjRefManagedSO = 4;  // varint managedObjId (runtime ScriptableObject serialized in Tier 2)

        internal enum Tier1Kind : byte
        {
            None = 0,
            Transform = 1,
            RectTransform = 2,
            Camera = 3,
            Light = 4,
            MeshFilter = 5,
            MeshRenderer = 6,
            SkinnedMeshRenderer = 7,
            SpriteRenderer = 8,
            RendererGeneric = 9,
            Canvas = 10,
            CanvasGroup = 11,
            Rigidbody = 12,
            Rigidbody2D = 13,
            BoxCollider = 14,
            SphereCollider = 15,
            CapsuleCollider = 16,
            MeshCollider = 17,
            ColliderGeneric = 18,
            CharacterController = 19,
            BoxCollider2D = 20,
            CircleCollider2D = 21,
            CapsuleCollider2D = 22,
            Collider2DGeneric = 23,
            Animator = 24,
            NavMeshAgent = 25,
            AudioSource = 26,
            ParticleSystem = 27,
            Terrain = 28,
            MonoBehaviour = 29,
            BehaviourGeneric = 30,
            UIDocument = 31,
            Animation = 32,
        }

        internal sealed class CaptureContext
        {
            internal readonly CaptureTables Tables;
            internal readonly uint Flags;

            internal readonly List<(SceneData Scene, bool IsActive, bool IsDdol)> Scenes =
                new List<(SceneData, bool, bool)>();
            internal readonly List<(GameObject Go, uint GoId, uint SceneIndex, uint ParentGoId)> GameObjects =
                new List<(GameObject, uint, uint, uint)>();
            internal readonly Dictionary<Object, uint> ObjToCheckpointId =
                new Dictionary<Object, uint>(ReferenceEqualityComparer.Instance);
            internal readonly List<(MonoBehaviour Mb, uint CompId)> MonoBehaviours =
                new List<(MonoBehaviour, uint)>();

            // Tier 2 managed reference graph tracking
            internal readonly Dictionary<object, uint> ManagedObjIds =
                new Dictionary<object, uint>(ReferenceEqualityComparer.Instance);
            internal readonly Queue<(ScriptableObject So, uint ManagedId, bool IsAssetBacked, uint AssetIdx)> PendingScriptableObjects =
                new Queue<(ScriptableObject, uint, bool, uint)>();
            internal readonly HashSet<ScriptableObject> EnqueuedScriptableObjects =
                new HashSet<ScriptableObject>(ReferenceEqualityComparer.Instance);

            // Phase 2: UI Toolkit VisualElement paths & active Coroutine indexing/transactional capture.
            internal readonly Dictionary<VisualElement, (uint UiDocCompId, int[] Path)> VisualElementPaths =
                new Dictionary<VisualElement, (uint, int[])>(ReferenceEqualityComparer.Instance);
            internal readonly List<(uint Cid, uint OwnerCompId, CoroutineState State)> ActiveCoroutines =
                new List<(uint, uint, CoroutineState)>();
            internal readonly Dictionary<CoroutineState, uint> CoroutineStateToId =
                new Dictionary<CoroutineState, uint>(ReferenceEqualityComparer.Instance);
            internal readonly Dictionary<IntPtr, uint> CoroutineHandleToId =
                new Dictionary<IntPtr, uint>();

            internal bool InCoroutineCapture;
            internal bool CoroutineCaptureFailed;
            internal string CoroutineFailReason;
            internal string CoroutineFailType;
            internal string CoroutineFailField;
            readonly List<object> m_CoroutineAddedManagedObjs = new List<object>();
            uint m_SavedNextManagedId;

            internal uint NextCheckpointId = 1;
            internal uint NextManagedId = 1;
            internal uint TotalComponentCount;
            internal uint Tier2BehaviourCount;
            internal uint Tier2FieldCount;
            internal uint Tier2StaticFieldCount;
            internal uint Tier2ScriptableObjectCount;

            internal uint SkippedTotal;
            internal readonly Dictionary<(string Reason, string TypeName), SkippedFieldGroup> SkippedMap =
                new Dictionary<(string, string), SkippedFieldGroup>();
            internal readonly List<SkippedFieldGroup> SkippedGroups = new List<SkippedFieldGroup>();
            internal readonly List<string> Warnings = new List<string>();

            internal CaptureContext(CaptureTables tables, uint flags)
            {
                Tables = tables;
                Flags = flags;
            }

            internal void RecordSkipped(string reason, string typeName, string sampleField, uint count = 1)
            {
                if (count == 0) return;
                reason ??= "unsupported";
                typeName ??= "";
                sampleField ??= "";
                SkippedTotal += count;
                var key = (reason, typeName);
                if (SkippedMap.TryGetValue(key, out var g)) { g.Count += count; return; }
                g = new SkippedFieldGroup { Reason = reason, TypeName = typeName, SampleField = sampleField, Count = count };
                SkippedMap[key] = g;
                SkippedGroups.Add(g);
            }

            internal void AddWarning(string msg)
            {
                if (!string.IsNullOrEmpty(msg) && Warnings.Count < 256) Warnings.Add(msg);
            }

            internal void BeginCoroutineCapture()
            {
                InCoroutineCapture = true;
                CoroutineCaptureFailed = false;
                CoroutineFailReason = null;
                CoroutineFailType = null;
                CoroutineFailField = null;
                m_CoroutineAddedManagedObjs.Clear();
                m_SavedNextManagedId = NextManagedId;
            }

            internal void FailCoroutineCapture(string reason, string typeName, string fieldPath)
            {
                if (!CoroutineCaptureFailed)
                {
                    CoroutineCaptureFailed = true;
                    CoroutineFailReason = reason;
                    CoroutineFailType = typeName;
                    CoroutineFailField = fieldPath;
                }
            }

            internal void TrackCoroutineManagedObject(object obj)
            {
                if (InCoroutineCapture && obj != null)
                    m_CoroutineAddedManagedObjs.Add(obj);
            }

            internal void CommitCoroutineCapture(List<object> passAddedObjs = null)
            {
                if (passAddedObjs != null && m_CoroutineAddedManagedObjs.Count > 0)
                    passAddedObjs.AddRange(m_CoroutineAddedManagedObjs);
                InCoroutineCapture = false;
                CoroutineCaptureFailed = false;
                m_CoroutineAddedManagedObjs.Clear();
            }

            internal void RollbackManagedObjects(List<object> addedObjs, uint savedNextManagedId)
            {
                for (int i = 0; i < addedObjs.Count; i++)
                    ManagedObjIds.Remove(addedObjs[i]);
                addedObjs.Clear();
                NextManagedId = savedNextManagedId;
            }

            internal void RollbackCoroutineCapture()
            {
                for (int i = 0; i < m_CoroutineAddedManagedObjs.Count; i++)
                    ManagedObjIds.Remove(m_CoroutineAddedManagedObjs[i]);
                m_CoroutineAddedManagedObjs.Clear();
                NextManagedId = m_SavedNextManagedId;
                InCoroutineCapture = false;
                CoroutineCaptureFailed = false;
            }

            internal void IndexLiveHierarchy()
            {
                var active = SceneRegistry.Active;
                var loaded = SceneRegistry.Loaded;
                for (int i = 0; i < loaded.Count; i++)
                {
                    var sc = loaded[i];
                    if (sc == null || sc.IsPreview) continue;
                    Scenes.Add((sc, ReferenceEquals(sc, active), false));
                }
                var ddol = SceneRegistry.ExistingDontDestroyOnLoad;
                if (ddol != null && !ddol.IsPreview)
                    Scenes.Add((ddol, ReferenceEquals(ddol, active), true));

                for (uint sIdx = 0; sIdx < (uint)Scenes.Count; sIdx++)
                {
                    var roots = Scenes[(int)sIdx].Scene.Roots;
                    for (int r = 0; r < roots.Count; r++)
                    {
                        var root = roots[r];
                        if (root != null && !root.m_Destroyed)
                            IndexGameObjectRecursive(root, sIdx, 0);
                    }
                }
            }

            void IndexGameObjectRecursive(GameObject go, uint sceneIdx, uint parentGoId)
            {
                if (go == null || go.m_Destroyed || ObjToCheckpointId.ContainsKey(go)) return;
                uint goId = NextCheckpointId++;
                ObjToCheckpointId[go] = goId;
                GameObjects.Add((go, goId, sceneIdx, parentGoId));

                var comps = go.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    var c = comps[i];
                    if (c == null || c.m_Destroyed) continue;
                    uint compId = NextCheckpointId++;
                    ObjToCheckpointId[c] = compId;
                    TotalComponentCount++;
                    if (c is MonoBehaviour mb && c is not UIDocument)
                        MonoBehaviours.Add((mb, compId));
                }

                var tr = go.m_Transform;
                if (tr != null)
                {
                    var children = tr.m_Children;
                    for (int i = 0; i < children.Count; i++)
                    {
                        var child = children[i];
                        if (child != null && !child.m_Destroyed && child.m_GameObject != null)
                            IndexGameObjectRecursive(child.m_GameObject, sceneIdx, goId);
                    }
                }
            }

            internal void WriteObjectRef(BinWriter w, Object obj)
            {
                if ((object)obj == null || obj.m_Destroyed)
                {
                    w.WriteU8(ObjRefNull);
                    return;
                }
                if (ObjToCheckpointId.TryGetValue(obj, out uint cpId))
                {
                    w.WriteU8(ObjRefCheckpoint);
                    w.WriteVarU32(cpId);
                    return;
                }
                if (Tables.AssetLocations.TryGet(obj, out string guid, out long fileId, out int refType))
                {
                    uint assetIdx = Tables.InternAsset(guid, fileId, refType, obj.GetType());
                    if (!InCoroutineCapture
                        && (Flags & FlagIncludeScriptableObjects) != 0
                        && obj is ScriptableObject assetSo
                        && IsUserGameScriptType(assetSo.GetType())
                        && EnqueuedScriptableObjects.Add(assetSo))
                    {
                        uint mId = NextManagedId++;
                        ManagedObjIds[assetSo] = mId;
                        PendingScriptableObjects.Enqueue((assetSo, mId, true, assetIdx));
                    }
                    w.WriteU8(ObjRefAsset);
                    w.WriteVarU32(assetIdx);
                    return;
                }
                if ((Flags & FlagIncludeScriptableObjects) != 0
                    && obj is ScriptableObject runtimeSo
                    && IsUserGameScriptType(runtimeSo.GetType()))
                {
                    if (ManagedObjIds.TryGetValue(runtimeSo, out uint existingSoId))
                    {
                        w.WriteU8(ObjRefManagedSO);
                        w.WriteVarU32(existingSoId);
                        return;
                    }
                    if (!InCoroutineCapture)
                    {
                        uint mId = NextManagedId++;
                        ManagedObjIds[runtimeSo] = mId;
                        if (EnqueuedScriptableObjects.Add(runtimeSo))
                            PendingScriptableObjects.Enqueue((runtimeSo, mId, false, 0));
                        w.WriteU8(ObjRefManagedSO);
                        w.WriteVarU32(mId);
                        return;
                    }
                }
                // Live runtime UnityEngine.Object (e.g. cloned Material / Mesh / Texture2D):
                // store its live instance ID so in-session restore rebinds it without copying GPU blobs.
                w.WriteU8(ObjRefLiveId);
                w.WriteI32(obj.m_InstanceID);
            }
        }

        internal sealed class RestoreContext
        {
            internal readonly RestoreTables Tables;
            internal readonly RestoreReport Report;
            internal readonly uint Flags;

            internal readonly Dictionary<uint, Object> IdToObject = new Dictionary<uint, Object>();
            internal readonly Dictionary<uint, object> ManagedObjects = new Dictionary<uint, object>();
            internal readonly HashSet<object> ReusedLiveObjects = new HashSet<object>(ReferenceEqualityComparer.Instance);
            internal readonly HashSet<GameObject> RestoredGameObjects = new HashSet<GameObject>(ReferenceEqualityComparer.Instance);
            internal readonly HashSet<Component> RestoredComponents = new HashSet<Component>(ReferenceEqualityComparer.Instance);
            internal readonly List<(Component Comp, bool WasActiveAndEnabled, bool IsRecreated)> EngineComponents =
                new List<(Component, bool, bool)>();
            internal readonly List<(Component Comp, Tier1Kind Kind, byte[] Payload)> DeferredTier1Payloads =
                new List<(Component, Tier1Kind, byte[])>();
            internal readonly List<(Rigidbody Rb, Vector3 Pos, Quaternion Rot, Vector3 LinVel, Vector3 AngVel, bool WasSleeping)> PendingRigidbodies =
                new List<(Rigidbody, Vector3, Quaternion, Vector3, Vector3, bool)>();
            internal readonly List<(Rigidbody2D Rb, Vector2 Pos, float Rot, Vector2 LinVel, float AngVel, bool WasSleeping)> PendingRigidbodies2D =
                new List<(Rigidbody2D, Vector2, float, Vector2, float, bool)>();
            internal readonly List<(NavMeshAgent Agent, bool WasOnNav, bool WasStopped, bool HadPath, Vector3 NextPos, Vector3 Vel, Vector3 Dest)> PendingNavMeshAgents =
                new List<(NavMeshAgent, bool, bool, bool, Vector3, Vector3, Vector3)>();
            internal readonly List<(AudioSource Src, bool WasPlaying, float SavedTime)> PendingAudioSources =
                new List<(AudioSource, bool, float)>();
            internal readonly List<(Animation Anim, byte[] Payload)> PendingAnimations =
                new List<(Animation, byte[])>();
            internal readonly Dictionary<uint, Coroutine> RestoredCoroutines = new Dictionary<uint, Coroutine>();
            internal readonly Dictionary<uint, CoroutineState> RestoredCoroutineStates = new Dictionary<uint, CoroutineState>();
            internal bool InCoroutineRestore;
            internal bool CoroutineRestoreFailed;

            internal RestoreContext(RestoreTables tables, RestoreReport report, uint flags)
            {
                Tables = tables;
                Report = report;
                Flags = flags;
            }

            internal Object ReadObjectRef(ref BinReader r)
            {
                byte kind = r.ReadU8();
                switch (kind)
                {
                    case ObjRefNull:
                        return null;
                    case ObjRefCheckpoint:
                    {
                        uint cpId = r.ReadVarU32();
                        return IdToObject.TryGetValue(cpId, out var obj) ? obj : null;
                    }
                    case ObjRefAsset:
                    {
                        uint assetIdx = r.ReadVarU32();
                        return Tables.ResolveAsset(assetIdx);
                    }
                    case ObjRefLiveId:
                    {
                        int instId = r.ReadI32();
                        var found = ObjectRegistry.FindById(instId);
                        return found != null && !found.m_Destroyed ? found : null;
                    }
                    case ObjRefManagedSO:
                    {
                        uint mId = r.ReadVarU32();
                        return ManagedObjects.TryGetValue(mId, out var obj) ? obj as Object : null;
                    }
                    default:
                        return null;
                }
            }
        }

        static Tier1Kind ClassifyComponent(Component c)
        {
            if (c is RectTransform) return Tier1Kind.RectTransform;
            if (c is Transform) return Tier1Kind.Transform;
            if (c is UIDocument) return Tier1Kind.UIDocument;
            if (c is MonoBehaviour) return Tier1Kind.MonoBehaviour;
            if (c is Camera) return Tier1Kind.Camera;
            if (c is Light) return Tier1Kind.Light;
            if (c is MeshFilter) return Tier1Kind.MeshFilter;
            if (c is SkinnedMeshRenderer) return Tier1Kind.SkinnedMeshRenderer;
            if (c is MeshRenderer) return Tier1Kind.MeshRenderer;
            if (c is SpriteRenderer) return Tier1Kind.SpriteRenderer;
            if (c is Renderer) return Tier1Kind.RendererGeneric;
            if (c is Canvas) return Tier1Kind.Canvas;
            if (c is CanvasGroup) return Tier1Kind.CanvasGroup;
            if (c is Rigidbody) return Tier1Kind.Rigidbody;
            if (c is Rigidbody2D) return Tier1Kind.Rigidbody2D;
            if (c is BoxCollider) return Tier1Kind.BoxCollider;
            if (c is SphereCollider) return Tier1Kind.SphereCollider;
            if (c is CapsuleCollider) return Tier1Kind.CapsuleCollider;
            if (c is MeshCollider) return Tier1Kind.MeshCollider;
            if (c is CharacterController) return Tier1Kind.CharacterController;
            if (c is Collider) return Tier1Kind.ColliderGeneric;
            if (c is BoxCollider2D) return Tier1Kind.BoxCollider2D;
            if (c is CircleCollider2D) return Tier1Kind.CircleCollider2D;
            if (c is CapsuleCollider2D) return Tier1Kind.CapsuleCollider2D;
            if (c is Collider2D) return Tier1Kind.Collider2DGeneric;
            if (c is Animator) return Tier1Kind.Animator;
            if (c is Animation) return Tier1Kind.Animation;
            if (c is NavMeshAgent) return Tier1Kind.NavMeshAgent;
            if (c is AudioSource) return Tier1Kind.AudioSource;
            if (c is ParticleSystem) return Tier1Kind.ParticleSystem;
            if (c is Terrain) return Tier1Kind.Terrain;
            if (c is Behaviour) return Tier1Kind.BehaviourGeneric;
            return Tier1Kind.None;
        }

        // ------------------------------------------------------------------ Tier 1 Capture

        static void CaptureTier1(CaptureContext ctx, BinWriter w)
        {
            // Scenes
            w.WriteVarU32((uint)ctx.Scenes.Count);
            for (int i = 0; i < ctx.Scenes.Count; i++)
            {
                var (sc, isActive, isDdol) = ctx.Scenes[i];
                w.WriteVarU32(ctx.Tables.InternString(sc.Name));
                w.WriteVarU32(ctx.Tables.InternString(sc.Path));
                w.WriteZigZag32(sc.BuildIndex);
                byte sFlags = 0;
                if (isActive) sFlags |= 1 << 0;
                if (isDdol) sFlags |= 1 << 1;
                w.WriteU8(sFlags);

                // Root GameObject checkpoint IDs in exact scene root order
                int rootCount = 0;
                for (int r = 0; r < sc.Roots.Count; r++)
                    if (sc.Roots[r] != null && ctx.ObjToCheckpointId.ContainsKey(sc.Roots[r])) rootCount++;
                w.WriteVarU32((uint)rootCount);
                for (int r = 0; r < sc.Roots.Count; r++)
                    if (sc.Roots[r] != null && ctx.ObjToCheckpointId.TryGetValue(sc.Roots[r], out uint rId))
                        w.WriteVarU32(rId);
            }

            // GameObjects + Components
            var compBuf = new BinWriter(256);
            w.WriteVarU32((uint)ctx.GameObjects.Count);
            for (int i = 0; i < ctx.GameObjects.Count; i++)
            {
                var (go, goId, sceneIdx, parentGoId) = ctx.GameObjects[i];
                w.WriteVarU32(goId);
                w.WriteI32(go.m_InstanceID);
                w.WriteVarU32(sceneIdx);
                w.WriteVarU32(parentGoId);
                w.WriteVarU32(ctx.Tables.InternString(go.m_Name));
                w.WriteVarU32(ctx.Tables.InternString(go.m_Tag));
                w.WriteU8((byte)(go.m_Layer & 0xFF));

                byte goFlags = 0;
                if (go.m_IsActive) goFlags |= 1 << 0;
                if (go.m_Transform is RectTransform) goFlags |= 1 << 1;
                HideFlags hf = go.HideFlagsNoThrow;
                if (hf != HideFlags.None) goFlags |= 1 << 2;
                if (go.m_StaticEditorFlags != 0) goFlags |= 1 << 3;
                w.WriteU8(goFlags);
                if (hf != HideFlags.None) w.WriteU32((uint)hf);
                if (go.m_StaticEditorFlags != 0) w.WriteU32(go.m_StaticEditorFlags);

                // Count live components
                var comps = go.m_Components;
                int liveComps = 0;
                for (int cIdx = 0; cIdx < comps.Count; cIdx++)
                    if (comps[cIdx] != null && !comps[cIdx].m_Destroyed && ctx.ObjToCheckpointId.ContainsKey(comps[cIdx]))
                        liveComps++;
                w.WriteVarU32((uint)liveComps);

                for (int cIdx = 0; cIdx < comps.Count; cIdx++)
                {
                    var comp = comps[cIdx];
                    if (comp == null || comp.m_Destroyed || !ctx.ObjToCheckpointId.TryGetValue(comp, out uint compId))
                        continue;

                    Tier1Kind kind = ClassifyComponent(comp);
                    w.WriteVarU32(compId);
                    w.WriteI32(comp.m_InstanceID);
                    w.WriteVarU32(ctx.Tables.InternType(comp.GetType()));
                    w.WriteU8((byte)kind);

                    byte baseFlags = 0;
                    if (comp is Behaviour beh)
                    {
                        baseFlags |= 1 << 0;
                        if (beh.m_Enabled) baseFlags |= 1 << 1;
                    }
                    if (comp is MonoBehaviour mb)
                    {
                        baseFlags |= 1 << 2;
                        if (mb.m_DidAwake) baseFlags |= 1 << 3;
                        if (mb.m_DidStart) baseFlags |= 1 << 4;
                        if (mb.m_EnabledState) baseFlags |= 1 << 5;
                        if (mb.m_ActiveAndEnabled) baseFlags |= 1 << 6;
                    }
                    HideFlags chf = comp.HideFlagsNoThrow;
                    if (chf != HideFlags.None) baseFlags |= 1 << 7;
                    w.WriteU8(baseFlags);
                    if (chf != HideFlags.None) w.WriteU32((uint)chf);

                    compBuf.Reset();
                    WriteTier1ComponentPayload(ctx, compId, comp, kind, compBuf);
                    w.WriteLengthPrefixed(compBuf);
                }
            }
        }

        static void WriteTier1ComponentPayload(CaptureContext ctx, uint compId, Component comp, Tier1Kind kind, BinWriter w)
        {
            switch (kind)
            {
                case Tier1Kind.Transform:
                    WriteTransformPayload((Transform)comp, w);
                    break;
                case Tier1Kind.RectTransform:
                    WriteRectTransformPayload((RectTransform)comp, w);
                    break;
                case Tier1Kind.Camera:
                    WriteCameraPayload(ctx, (Camera)comp, w);
                    break;
                case Tier1Kind.Light:
                    WriteLightPayload((Light)comp, w);
                    break;
                case Tier1Kind.MeshFilter:
                    ctx.WriteObjectRef(w, ((MeshFilter)comp).sharedMesh);
                    break;
                case Tier1Kind.MeshRenderer:
                case Tier1Kind.RendererGeneric:
                    WriteRendererPayload(ctx, (Renderer)comp, w);
                    break;
                case Tier1Kind.SkinnedMeshRenderer:
                    WriteSkinnedMeshRendererPayload(ctx, (SkinnedMeshRenderer)comp, w);
                    break;
                case Tier1Kind.SpriteRenderer:
                    WriteSpriteRendererPayload(ctx, (SpriteRenderer)comp, w);
                    break;
                case Tier1Kind.Canvas:
                    WriteCanvasPayload(ctx, (Canvas)comp, w);
                    break;
                case Tier1Kind.CanvasGroup:
                    WriteCanvasGroupPayload((CanvasGroup)comp, w);
                    break;
                case Tier1Kind.Rigidbody:
                    WriteRigidbodyPayload((Rigidbody)comp, w);
                    break;
                case Tier1Kind.Rigidbody2D:
                    WriteRigidbody2DPayload((Rigidbody2D)comp, w);
                    break;
                case Tier1Kind.BoxCollider:
                case Tier1Kind.SphereCollider:
                case Tier1Kind.CapsuleCollider:
                case Tier1Kind.MeshCollider:
                case Tier1Kind.ColliderGeneric:
                case Tier1Kind.CharacterController:
                    WriteCollider3DPayload(ctx, (Collider)comp, kind, w);
                    break;
                case Tier1Kind.BoxCollider2D:
                case Tier1Kind.CircleCollider2D:
                case Tier1Kind.CapsuleCollider2D:
                case Tier1Kind.Collider2DGeneric:
                    WriteCollider2DPayload(ctx, (Collider2D)comp, kind, w);
                    break;
                case Tier1Kind.Animator:
                    WriteAnimatorPayload(ctx, (Animator)comp, w);
                    break;
                case Tier1Kind.Animation:
                    WriteAnimationPayload(ctx, (Animation)comp, w);
                    break;
                case Tier1Kind.NavMeshAgent:
                    WriteNavMeshAgentPayload((NavMeshAgent)comp, w);
                    break;
                case Tier1Kind.AudioSource:
                    WriteAudioSourcePayload(ctx, (AudioSource)comp, w);
                    break;
                case Tier1Kind.ParticleSystem:
                    WriteParticleSystemPayload((ParticleSystem)comp, w);
                    break;
                case Tier1Kind.Terrain:
                    WriteTerrainPayload(ctx, (Terrain)comp, w);
                    break;
                case Tier1Kind.UIDocument:
                    WriteUIDocumentPayload(ctx, compId, (UIDocument)comp, w);
                    break;
                default:
                    break;
            }
        }

        // Default-value elided Transform payload (common identity fields take 0 bytes!)
        static void WriteTransformPayload(Transform t, BinWriter w)
        {
            Vector3 pos = t.m_LocalPosition;
            Quaternion rot = t.m_LocalRotation;
            Vector3 scale = t.m_LocalScale;
            byte mask = 0;
            if (pos != Vector3.zero) mask |= 1 << 0;
            if (rot != Quaternion.identity) mask |= 1 << 1;
            if (scale != Vector3.one) mask |= 1 << 2;
            if (t.m_LocalEulerAnglesHint != Vector3.zero) mask |= 1 << 3;
            if (t.m_ConstrainProportionsScale) mask |= 1 << 4;
            w.WriteU8(mask);
            if ((mask & (1 << 0)) != 0) w.WriteVector3(pos);
            if ((mask & (1 << 1)) != 0) w.WriteQuaternion(rot);
            if ((mask & (1 << 2)) != 0) w.WriteVector3(scale);
            if ((mask & (1 << 3)) != 0) w.WriteVector3(t.m_LocalEulerAnglesHint);
        }

        static void WriteRectTransformPayload(RectTransform rt, BinWriter w)
        {
            WriteTransformPayload(rt, w);
            byte rmask = 0;
            if (rt.m_AnchorMin != new Vector2(0.5f, 0.5f)) rmask |= 1 << 0;
            if (rt.m_AnchorMax != new Vector2(0.5f, 0.5f)) rmask |= 1 << 1;
            if (rt.m_AnchoredPosition != Vector2.zero) rmask |= 1 << 2;
            if (rt.m_SizeDelta != new Vector2(100f, 100f)) rmask |= 1 << 3;
            if (rt.m_Pivot != new Vector2(0.5f, 0.5f)) rmask |= 1 << 4;
            w.WriteU8(rmask);
            if ((rmask & (1 << 0)) != 0) w.WriteVector2(rt.m_AnchorMin);
            if ((rmask & (1 << 1)) != 0) w.WriteVector2(rt.m_AnchorMax);
            if ((rmask & (1 << 2)) != 0) w.WriteVector2(rt.m_AnchoredPosition);
            if ((rmask & (1 << 3)) != 0) w.WriteVector2(rt.m_SizeDelta);
            if ((rmask & (1 << 4)) != 0) w.WriteVector2(rt.m_Pivot);
        }

        static void WriteCameraPayload(CaptureContext ctx, Camera c, BinWriter w)
        {
            w.WriteF32(c.fieldOfView);
            w.WriteBool(c.orthographic);
            w.WriteF32(c.orthographicSize);
            w.WriteF32(c.nearClipPlane);
            w.WriteF32(c.farClipPlane);
            w.WriteF32(c.depth);
            w.WriteI32(c.cullingMask);
            w.WriteI32((int)c.clearFlags);
            w.WriteColor(c.backgroundColor);
            w.WriteRect(c.rect);
            w.WriteI32((int)c.renderingPath);
            byte flags = 0;
            if (c.allowHDR) flags |= 1 << 0;
            if (c.allowMSAA) flags |= 1 << 1;
            w.WriteU8(flags);
            w.WriteI32(c.targetDisplay);
            ctx.WriteObjectRef(w, c.targetTexture);
        }

        static void WriteLightPayload(Light l, BinWriter w)
        {
            w.WriteU8((byte)l.type);
            w.WriteColor(l.color);
            w.WriteF32(l.intensity);
            w.WriteF32(l.bounceIntensity);
            w.WriteF32(l.range);
            w.WriteF32(l.spotAngle);
            w.WriteF32(l.innerSpotAngle);
            w.WriteU8((byte)l.shadows);
            w.WriteF32(l.shadowStrength);
            w.WriteF32(l.shadowBias);
            w.WriteF32(l.shadowNormalBias);
            w.WriteI32(l.cullingMask);
            w.WriteBool(l.useColorTemperature);
            if (l.useColorTemperature) w.WriteF32(l.colorTemperature);
        }

        static void WriteRendererPayload(CaptureContext ctx, Renderer r, BinWriter w)
        {
            byte flags = 0;
            if (r.m_Enabled) flags |= 1 << 0;
            if (r.receiveShadows) flags |= 1 << 1;
            w.WriteU8(flags);
            w.WriteU8((byte)r.shadowCastingMode);
            w.WriteI32(r.sortingLayerID);
            w.WriteI32(r.sortingOrder);
            w.WriteU32(r.renderingLayerMask);
            var mats = r.m_Materials;
            int count = mats != null ? mats.Length : 0;
            w.WriteVarU32((uint)count);
            for (int i = 0; i < count; i++)
                ctx.WriteObjectRef(w, mats[i]);
        }

        static void WriteSkinnedMeshRendererPayload(CaptureContext ctx, SkinnedMeshRenderer smr, BinWriter w)
        {
            WriteRendererPayload(ctx, smr, w);
            ctx.WriteObjectRef(w, smr.sharedMesh);
            ctx.WriteObjectRef(w, smr.rootBone);
            w.WriteBool(smr.updateWhenOffscreen);
            int blendCount = smr.sharedMesh != null ? smr.sharedMesh.blendShapeCount : 0;
            if (blendCount > 0)
            {
                int nonZero = 0;
                for (int i = 0; i < blendCount; i++)
                    if (smr.GetBlendShapeWeight(i) != 0f) nonZero++;
                w.WriteVarU32((uint)blendCount);
                w.WriteVarU32((uint)nonZero);
                for (int i = 0; i < blendCount; i++)
                {
                    float weight = smr.GetBlendShapeWeight(i);
                    if (weight != 0f) { w.WriteVarU32((uint)i); w.WriteF32(weight); }
                }
            }
            else
            {
                w.WriteVarU32(0);
            }
        }

        static void WriteSpriteRendererPayload(CaptureContext ctx, SpriteRenderer sr, BinWriter w)
        {
            WriteRendererPayload(ctx, sr, w);
            ctx.WriteObjectRef(w, sr.sprite);
            w.WriteColor(sr.color);
            byte sFlags = 0;
            if (sr.flipX) sFlags |= 1 << 0;
            if (sr.flipY) sFlags |= 1 << 1;
            w.WriteU8(sFlags);
            w.WriteU8((byte)sr.drawMode);
            if (sr.drawMode != SpriteDrawMode.Simple) w.WriteVector2(sr.size);
            w.WriteU8((byte)sr.maskInteraction);
        }

        static void WriteCanvasPayload(CaptureContext ctx, Canvas c, BinWriter w)
        {
            w.WriteU8((byte)c.renderMode);
            byte flags = 0;
            if (c.overrideSorting) flags |= 1 << 0;
            if (c.pixelPerfect) flags |= 1 << 1;
            w.WriteU8(flags);
            w.WriteI32(c.sortingOrder);
            w.WriteI32(c.sortingLayerID);
            w.WriteF32(c.planeDistance);
            w.WriteI32((int)c.additionalShaderChannels);
            ctx.WriteObjectRef(w, c.worldCamera);
        }

        static void WriteCanvasGroupPayload(CanvasGroup cg, BinWriter w)
        {
            w.WriteF32(cg.alpha);
            byte flags = 0;
            if (cg.interactable) flags |= 1 << 0;
            if (cg.blocksRaycasts) flags |= 1 << 1;
            if (cg.ignoreParentGroups) flags |= 1 << 2;
            w.WriteU8(flags);
        }

        static void WriteRigidbodyPayload(Rigidbody rb, BinWriter w)
        {
            bool active = rb.m_GameObject != null && rb.m_GameObject.ActiveInHierarchyNoThrow;
            Vector3 pos = active ? rb.position : rb.m_InactivePosition;
            Quaternion rot = active ? rb.rotation : rb.m_InactiveRotation;
            Vector3 linVel = rb.linearVelocity;
            Vector3 angVel = rb.angularVelocity;
            bool sleeping = active && rb.IsSleeping();

            w.WriteVector3(pos);
            w.WriteQuaternion(rot);
            w.WriteVector3(linVel);
            w.WriteVector3(angVel);
            w.WriteF32(rb.m_Mass);
            w.WriteF32(rb.m_LinearDamping);
            w.WriteF32(rb.m_AngularDamping);
            byte flags = 0;
            if (rb.m_UseGravity) flags |= 1 << 0;
            if (rb.m_IsKinematic) flags |= 1 << 1;
            if (sleeping) flags |= 1 << 2;
            if (rb.m_DetectCollisions) flags |= 1 << 3;
            w.WriteU8(flags);
            w.WriteI32((int)rb.m_Constraints);
            w.WriteU8((byte)rb.m_Interpolation);
            w.WriteU8((byte)rb.m_CollisionDetection);
        }

        static void WriteRigidbody2DPayload(Rigidbody2D rb, BinWriter w)
        {
            w.WriteVector2(rb.position);
            w.WriteF32(rb.rotation);
            w.WriteVector2(rb.linearVelocity);
            w.WriteF32(rb.angularVelocity);
            w.WriteF32(rb.mass);
            w.WriteF32(rb.linearDamping);
            w.WriteF32(rb.angularDamping);
            w.WriteF32(rb.gravityScale);
            w.WriteU8((byte)rb.bodyType);
            byte flags = 0;
            if (rb.simulated) flags |= 1 << 0;
            if (rb.IsSleeping()) flags |= 1 << 1;
            w.WriteU8(flags);
            w.WriteI32((int)rb.constraints);
        }

        static void WriteCollider3DPayload(CaptureContext ctx, Collider col, Tier1Kind kind, BinWriter w)
        {
            byte flags = 0;
            if (col.m_Enabled) flags |= 1 << 0;
            if (col.isTrigger) flags |= 1 << 1;
            w.WriteU8(flags);
            ctx.WriteObjectRef(w, col.sharedMaterial);
            switch (kind)
            {
                case Tier1Kind.BoxCollider:
                    var box = (BoxCollider)col;
                    w.WriteVector3(box.center);
                    w.WriteVector3(box.size);
                    break;
                case Tier1Kind.SphereCollider:
                    var sph = (SphereCollider)col;
                    w.WriteVector3(sph.center);
                    w.WriteF32(sph.radius);
                    break;
                case Tier1Kind.CapsuleCollider:
                    var cap = (CapsuleCollider)col;
                    w.WriteVector3(cap.center);
                    w.WriteF32(cap.radius);
                    w.WriteF32(cap.height);
                    w.WriteU8((byte)cap.direction);
                    break;
                case Tier1Kind.MeshCollider:
                    var mc = (MeshCollider)col;
                    w.WriteBool(mc.convex);
                    ctx.WriteObjectRef(w, mc.sharedMesh);
                    break;
                case Tier1Kind.CharacterController:
                    var cc = (CharacterController)col;
                    w.WriteVector3(cc.center);
                    w.WriteF32(cc.radius);
                    w.WriteF32(cc.height);
                    w.WriteF32(cc.slopeLimit);
                    w.WriteF32(cc.stepOffset);
                    w.WriteF32(cc.skinWidth);
                    break;
            }
        }

        static void WriteCollider2DPayload(CaptureContext ctx, Collider2D col, Tier1Kind kind, BinWriter w)
        {
            byte flags = 0;
            if (col.m_Enabled) flags |= 1 << 0;
            if (col.isTrigger) flags |= 1 << 1;
            if (col.usedByEffector) flags |= 1 << 2;
            w.WriteU8(flags);
            w.WriteVector2(col.offset);
            ctx.WriteObjectRef(w, col.sharedMaterial);
            switch (kind)
            {
                case Tier1Kind.BoxCollider2D:
                    w.WriteVector2(((BoxCollider2D)col).size);
                    break;
                case Tier1Kind.CircleCollider2D:
                    w.WriteF32(((CircleCollider2D)col).radius);
                    break;
                case Tier1Kind.CapsuleCollider2D:
                    var c2 = (CapsuleCollider2D)col;
                    w.WriteVector2(c2.size);
                    w.WriteU8((byte)c2.direction);
                    break;
            }
        }

        static void WriteAnimatorPayload(CaptureContext ctx, Animator anim, BinWriter w)
        {
            ctx.WriteObjectRef(w, anim.m_Controller);
            ctx.WriteObjectRef(w, anim.avatar);
            w.WriteF32(anim.m_Speed);
            w.WriteBool(anim.applyRootMotion);
            w.WriteU8((byte)anim.updateMode);
            w.WriteU8((byte)anim.cullingMode);

            bool hasActivePlayer = anim.m_Player != null && anim.m_Controller != null && anim.isActiveAndEnabled;
            w.WriteBool(hasActivePlayer);
            if (!hasActivePlayer) return;

            int animDataStartPos = w.Position;
            try
            {
                var parameters = anim.parameters;
                int pCount = parameters != null ? parameters.Length : 0;
                w.WriteVarU32((uint)pCount);
                for (int i = 0; i < pCount; i++)
                {
                    var p = parameters[i];
                    w.WriteI32(p.nameHash);
                    w.WriteU8((byte)p.type);
                    switch (p.type)
                    {
                        case AnimatorControllerParameterType.Float:
                            w.WriteF32(anim.GetFloat(p.nameHash));
                            break;
                        case AnimatorControllerParameterType.Int:
                            w.WriteI32(anim.GetInteger(p.nameHash));
                            break;
                        case AnimatorControllerParameterType.Bool:
                        case AnimatorControllerParameterType.Trigger:
                            w.WriteBool(anim.GetBool(p.nameHash));
                            break;
                    }
                }

                int layerCount = anim.layerCount;
                w.WriteVarU32((uint)layerCount);
                for (int l = 0; l < layerCount; l++)
                {
                    w.WriteF32(anim.GetLayerWeight(l));
                    var st = anim.GetCurrentAnimatorStateInfo(l);
                    w.WriteI32(st.fullPathHash);
                    w.WriteF32(st.normalizedTime);
                }
            }
            catch (Exception)
            {
                // Roll back any partial writes before emitting empty parameter/layer counts
                // so the Animator payload stays well-formed.
                w.Truncate(animDataStartPos);
                w.WriteVarU32(0);
                w.WriteVarU32(0);
            }
        }

        static void WriteAnimationPayload(CaptureContext ctx, Animation anim, BinWriter w)
        {
            ctx.WriteObjectRef(w, anim.m_Animation);
            w.WriteU8((byte)anim.m_WrapMode);
            byte flags = 0;
            if (anim.m_PlayAutomatically) flags |= 1 << 0;
            if (anim.m_AnimatePhysics) flags |= 1 << 1;
            w.WriteU8(flags);
            w.WriteU8((byte)anim.m_CullingType);

            var states = anim.SnapshotStates;
            w.WriteVarU32((uint)states.Count);
            for (int i = 0; i < states.Count; i++)
            {
                var s = states[i];
                w.WriteVarU32(ctx.Tables.InternString(s.m_Name ?? ""));
                ctx.WriteObjectRef(w, s.m_Clip);
                ushort sf = 0;
                if (s.m_Enabled) sf |= 1 << 0;
                if (s.m_Playing) sf |= 1 << 1;
                if (s.m_Fresh) sf |= 1 << 2;
                if (s.m_EventsFromStart) sf |= 1 << 3;
                if (s.m_Fading) sf |= 1 << 4;
                if (s.m_StopWhenFaded) sf |= 1 << 5;
                if (s.m_EndFade) sf |= 1 << 6;
                if (s.m_WaitingInQueue) sf |= 1 << 7;
                if (s.m_HasSyncedSpeed) sf |= 1 << 8;
                if (s.m_Fading || s.m_FadeOutLength != 0f) sf |= 1 << 9;
                w.WriteU16(sf);
                w.WriteF64(s.m_Time);
                w.WriteF64(s.m_BeginTime);
                w.WriteF32(s.m_Weight);
                w.WriteF32(s.m_Speed);
                if (s.m_HasSyncedSpeed) w.WriteF32(s.m_SyncedSpeed);
                w.WriteU8((byte)s.m_WrapMode);
                w.WriteI32(s.m_Layer);
                w.WriteU8((byte)s.m_BlendMode);
                if ((sf & (1 << 9)) != 0)
                {
                    w.WriteF32(s.m_TargetWeight);
                    w.WriteF32(s.m_FadeSpeed);
                    w.WriteF32(s.m_FadeOutLength);
                }
            }
        }

        static void WriteNavMeshAgentPayload(NavMeshAgent agent, BinWriter w)
        {
            w.WriteF32(agent.speed);
            w.WriteF32(agent.angularSpeed);
            w.WriteF32(agent.acceleration);
            w.WriteF32(agent.stoppingDistance);
            w.WriteF32(agent.radius);
            w.WriteF32(agent.height);
            w.WriteF32(agent.baseOffset);
            byte flags = 0;
            if (agent.autoBraking) flags |= 1 << 0;
            if (agent.updatePosition) flags |= 1 << 1;
            if (agent.updateRotation) flags |= 1 << 2;
            if (agent.updateUpAxis) flags |= 1 << 3;
            bool onNav = agent.isOnNavMesh;
            if (onNav) flags |= 1 << 4;
            bool stopped = onNav && agent.isStopped;
            if (stopped) flags |= 1 << 5;
            bool hasPath = onNav && (agent.hasPath || agent.pathPending);
            if (hasPath) flags |= 1 << 6;
            w.WriteU8(flags);
            w.WriteVector3(agent.m_NextPosition);
            w.WriteVector3(agent.m_Velocity);
            if (hasPath) w.WriteVector3(agent.destination);
        }

        static void WriteAudioSourcePayload(CaptureContext ctx, AudioSource src, BinWriter w)
        {
            ctx.WriteObjectRef(w, src.m_Clip);
            w.WriteF32(src.m_Volume);
            w.WriteF32(src.m_Pitch);
            byte flags = 0;
            if (src.m_Loop) flags |= 1 << 0;
            if (src.mute) flags |= 1 << 1;
            if (src.playOnAwake) flags |= 1 << 2;
            bool playing = src.m_GameObject != null && src.m_GameObject.ActiveInHierarchyNoThrow && src.m_Enabled && src.isPlaying;
            if (playing) flags |= 1 << 3;
            w.WriteU8(flags);
            w.WriteF32(src.spatialBlend);
            w.WriteF32(src.minDistance);
            w.WriteF32(src.maxDistance);
            w.WriteF32(playing ? src.time : 0f);
        }

        static void WriteParticleSystemPayload(ParticleSystem ps, BinWriter w)
        {
            w.WriteU32(ps.randomSeed);
            w.WriteF32(ps.m_Time);
            byte flags = 0;
            if (ps.useAutoRandomSeed) flags |= 1 << 0;
            if (ps.m_IsPlaying) flags |= 1 << 1;
            if (ps.m_IsPaused) flags |= 1 << 2;
            w.WriteU8(flags);
        }

        static void WriteTerrainPayload(CaptureContext ctx, Terrain t, BinWriter w)
        {
            ctx.WriteObjectRef(w, t.terrainData);
            byte flags = 0;
            if (t.drawHeightmap) flags |= 1 << 0;
            if (t.drawTreesAndFoliage) flags |= 1 << 1;
            if (t.drawInstanced) flags |= 1 << 2;
            w.WriteU8(flags);
            w.WriteF32(t.heightmapPixelError);
            w.WriteF32(t.treeDistance);
            w.WriteF32(t.detailObjectDistance);
            w.WriteF32(t.detailObjectDensity);
        }

        // ------------------------------------------------------------------ Tier 1 Restore

        struct SceneRecord
        {
            public string Name;
            public string Path;
            public int BuildIndex;
            public bool IsActive;
            public bool IsDdol;
            public uint[] RootGoIds;
            public SceneData LiveScene;
        }

        struct GameObjectRecord
        {
            public uint GoId;
            public int OriginalInstanceId;
            public uint SceneIndex;
            public uint ParentGoId;
            public string Name;
            public string Tag;
            public int Layer;
            public bool ActiveSelf;
            public bool IsRectTransform;
            public HideFlags HideFlags;
            public uint StaticEditorFlags;
            public GameObject LiveGo;
            public bool WasRecreated;
            public ComponentRecord[] Components;
        }

        struct ComponentRecord
        {
            public uint CompId;
            public int OriginalInstanceId;
            public uint TypeIdx;
            public Tier1Kind Kind;
            public byte BaseFlags;
            public HideFlags HideFlags;
            public byte[] Payload;
            public Component LiveComp;
            public bool WasRecreated;
            public bool PrevEffectiveActive;
        }

        static void RestoreTier1(RestoreContext ctx, ref BinReader r)
        {
            // 1. Parse Scene & GameObject records into flat structs first so we know exact surviving IDs.
            int sceneCount = (int)r.ReadVarU32();
            var scenes = new SceneRecord[sceneCount];
            for (int i = 0; i < sceneCount; i++)
            {
                string name = ctx.Tables.GetString(r.ReadVarU32());
                string path = ctx.Tables.GetString(r.ReadVarU32());
                int buildIndex = r.ReadZigZag32();
                byte sFlags = r.ReadU8();
                int rootCount = (int)r.ReadVarU32();
                var roots = new uint[rootCount];
                for (int k = 0; k < rootCount; k++) roots[k] = r.ReadVarU32();
                scenes[i] = new SceneRecord
                {
                    Name = name,
                    Path = path,
                    BuildIndex = buildIndex,
                    IsActive = (sFlags & (1 << 0)) != 0,
                    IsDdol = (sFlags & (1 << 1)) != 0,
                    RootGoIds = roots,
                };
            }

            int goCount = (int)r.ReadVarU32();
            var gos = new GameObjectRecord[goCount];
            var expectedGoInstanceIds = new HashSet<int>();
            var expectedCompInstanceIds = new HashSet<int>();
            for (int i = 0; i < goCount; i++)
            {
                uint goId = r.ReadVarU32();
                int origInstId = r.ReadI32();
                uint sceneIdx = r.ReadVarU32();
                uint parentGoId = r.ReadVarU32();
                string name = ctx.Tables.GetString(r.ReadVarU32());
                string tag = ctx.Tables.GetString(r.ReadVarU32());
                int layer = r.ReadU8();
                byte goFlags = r.ReadU8();
                HideFlags hf = (goFlags & (1 << 2)) != 0 ? (HideFlags)r.ReadU32() : HideFlags.None;
                uint staticFlags = (goFlags & (1 << 3)) != 0 ? r.ReadU32() : 0u;
                expectedGoInstanceIds.Add(origInstId);

                int compCount = (int)r.ReadVarU32();
                var comps = new ComponentRecord[compCount];
                for (int c = 0; c < compCount; c++)
                {
                    uint compId = r.ReadVarU32();
                    int origCompId = r.ReadI32();
                    uint typeIdx = r.ReadVarU32();
                    var kind = (Tier1Kind)r.ReadU8();
                    byte baseFlags = r.ReadU8();
                    HideFlags chf = (baseFlags & (1 << 7)) != 0 ? (HideFlags)r.ReadU32() : HideFlags.None;
                    int payloadLen = (int)r.ReadVarU32();
                    byte[] payload = payloadLen > 0 ? r.ReadBytes(payloadLen).ToArray() : Array.Empty<byte>();
                    expectedCompInstanceIds.Add(origCompId);

                    comps[c] = new ComponentRecord
                    {
                        CompId = compId,
                        OriginalInstanceId = origCompId,
                        TypeIdx = typeIdx,
                        Kind = kind,
                        BaseFlags = baseFlags,
                        HideFlags = chf,
                        Payload = payload,
                    };
                }

                gos[i] = new GameObjectRecord
                {
                    GoId = goId,
                    OriginalInstanceId = origInstId,
                    SceneIndex = sceneIdx,
                    ParentGoId = parentGoId,
                    Name = name,
                    Tag = tag,
                    Layer = layer,
                    ActiveSelf = (goFlags & (1 << 0)) != 0,
                    IsRectTransform = (goFlags & (1 << 1)) != 0,
                    HideFlags = hf,
                    StaticEditorFlags = staticFlags,
                    Components = comps,
                };
            }

            // 2. Destroy all GameObjects spawned AFTER checkpoint (not in expectedGoInstanceIds).
            // Run up to 16 passes (exiting immediately when empty) to handle arbitrarily deep
            // alternating post-checkpoint / surviving hierarchies or OnDestroy spawns.
            for (int sweep = 0; sweep < 16; sweep++)
            {
                var toDestroy = new List<GameObject>();
                CollectPostCheckpointObjects(expectedGoInstanceIds, toDestroy);
                if (toDestroy.Count == 0) break;
                for (int i = toDestroy.Count - 1; i >= 0; i--)
                {
                    var extraGo = toDestroy[i];
                    if (extraGo != null && !extraGo.m_Destroyed)
                    {
                        try
                        {
                            Object.DestroyImmediate(extraGo);
                            ctx.Report.DestroyedObjects++;
                        }
                        catch (Exception ex)
                        {
                            ctx.Report.AddWarning($"Failed destroying post-checkpoint GameObject '{extraGo.m_Name}': {ex.Message}");
                        }
                    }
                }
            }

            // 3. Reconcile Scenes (reuse matching loaded scenes or recreate missing ones).
            var keptScenes = new HashSet<SceneData>(ReferenceEqualityComparer.Instance);
            SceneData activeTarget = null;
            for (int i = 0; i < scenes.Length; i++)
            {
                SceneData target;
                if (scenes[i].IsDdol)
                {
                    target = SceneRegistry.DontDestroyOnLoad;
                }
                else
                {
                    target = FindMatchingLoadedScene(scenes[i].Name, scenes[i].Path, keptScenes);
                    if (target == null)
                    {
                        target = SceneRegistry.Create(scenes[i].Name, scenes[i].Path, scenes[i].BuildIndex);
                        target.IsLoaded = true;
                        target.LoadingState = Scene.LoadingState.Loaded;
                        SceneRegistry.Loaded.Add(target);
                    }
                    else
                    {
                        target.BuildIndex = scenes[i].BuildIndex;
                    }
                }
                keptScenes.Add(target);
                scenes[i].LiveScene = target;
                if (scenes[i].IsActive) activeTarget = target;
            }
            // Remove any extra additive scenes loaded after T0
            for (int i = SceneRegistry.Loaded.Count - 1; i >= 0; i--)
            {
                var sc = SceneRegistry.Loaded[i];
                if (!keptScenes.Contains(sc))
                {
                    sc.IsLoaded = false;
                    SceneRegistry.Loaded.RemoveAt(i);
                }
            }

            // 4. Match existing live GameObjects by originalInstanceId OR recreate destroyed ones.
            for (int i = 0; i < gos.Length; i++)
            {
                ref var rec = ref gos[i];
                var targetScene = rec.SceneIndex < (uint)scenes.Length
                    ? scenes[rec.SceneIndex].LiveScene
                    : (activeTarget ?? SceneRegistry.Active ?? SceneRegistry.DontDestroyOnLoad);

                var liveObj = ObjectRegistry.FindById(rec.OriginalInstanceId) as GameObject;
                bool canReuse = liveObj != null && !liveObj.m_Destroyed
                    && ((liveObj.m_Transform is RectTransform) == rec.IsRectTransform);

                if (canReuse)
                {
                    rec.LiveGo = liveObj;
                    rec.WasRecreated = false;
                    ctx.Report.RestoredObjects++;
                }
                else
                {
                    var created = new GameObject(rec.Name, bare: true);
                    created.m_Scene = targetScene.Handle;
                    created.m_IsActive = rec.ActiveSelf;
                    created.AddTransform(rec.IsRectTransform ? typeof(RectTransform) : typeof(Transform));
                    rec.LiveGo = created;
                    rec.WasRecreated = true;
                    ctx.Report.RecreatedObjects++;
                }

                var go = rec.LiveGo;
                go.m_Name = rec.Name;
                go.m_Layer = rec.Layer;
                go.AssignSerializedTag(rec.Tag);
                go.SetHideFlagsQuietly(rec.HideFlags);
                go.m_StaticEditorFlags = rec.StaticEditorFlags;
                go.m_Scene = targetScene.Handle;
                ctx.IdToObject[rec.GoId] = go;
                ctx.RestoredGameObjects.Add(go);

                // Destroy any components added to a surviving GameObject after T0.
                if (!rec.WasRecreated)
                {
                    for (int c = go.m_Components.Count - 1; c >= 0; c--)
                    {
                        var existing = go.m_Components[c];
                        if (existing == null || existing.m_Destroyed || existing is Transform) continue;
                        if (!expectedCompInstanceIds.Contains(existing.m_InstanceID))
                        {
                            try { Object.DestroyImmediate(existing); }
                            catch (Exception) { }
                        }
                    }
                }

                // Reconcile each checkpointed Component on this GameObject.
                for (int c = 0; c < rec.Components.Length; c++)
                {
                    ref var crec = ref rec.Components[c];
                    Component comp = null;
                    bool compRecreated = false;
                    bool prevEffectiveActive = false;

                    if (crec.Kind == Tier1Kind.Transform || crec.Kind == Tier1Kind.RectTransform)
                    {
                        comp = go.m_Transform;
                        compRecreated = rec.WasRecreated;
                        prevEffectiveActive = !rec.WasRecreated && go.ActiveInHierarchyNoThrow;
                    }
                    else
                    {
                        var expectedType = ctx.Tables.GetTypeByIndex(crec.TypeIdx);
                        if (!rec.WasRecreated)
                        {
                            var found = ObjectRegistry.FindById(crec.OriginalInstanceId) as Component;
                            if (found != null && !found.m_Destroyed
                                && ReferenceEquals(found.m_GameObject, go)
                                && (expectedType == null || found.GetType() == expectedType))
                            {
                                comp = found;
                                prevEffectiveActive = go.ActiveInHierarchyNoThrow
                                    && (found is not Behaviour fb || fb.m_Enabled)
                                    && (found is not Renderer fr || fr.m_Enabled)
                                    && (found is not Collider fc || fc.m_Enabled);
                            }
                        }

                        if (comp == null)
                        {
                            if (expectedType != null && typeof(Component).IsAssignableFrom(expectedType)
                                && !expectedType.IsAbstract && !expectedType.ContainsGenericParameters)
                            {
                                try
                                {
                                    comp = ComponentFactory.Create(expectedType, go, deserializing: false);
                                    go.m_Components.Add(comp);
                                    compRecreated = true;
                                }
                                catch (Exception ex)
                                {
                                    ctx.Report.RecordSkipped("component_recreate_failed",
                                        ctx.Tables.GetTypeName(crec.TypeIdx), ex.Message);
                                    continue;
                                }
                            }
                            else
                            {
                                ctx.Report.RecordSkipped("schema_missing_component_type",
                                    ctx.Tables.GetTypeName(crec.TypeIdx), go.m_Name);
                                continue;
                            }
                        }
                    }

                    crec.LiveComp = comp;
                    crec.WasRecreated = compRecreated;
                    crec.PrevEffectiveActive = prevEffectiveActive;
                    comp.SetHideFlagsQuietly(crec.HideFlags);
                    ctx.IdToObject[crec.CompId] = comp;
                    ctx.RestoredComponents.Add(comp);
                }
            }

            // 5. Restore parent-child hierarchy, scene root lists, activeSelf flags, and Transform poses.
            // Clear existing root lists and rebuild in exact checkpoint order.
            for (int s = 0; s < scenes.Length; s++)
                scenes[s].LiveScene.Roots.Clear();

            // First detach/reparent transforms in checkpoint traversal order (parents always precede children).
            for (int i = 0; i < gos.Length; i++)
            {
                ref var rec = ref gos[i];
                var go = rec.LiveGo;
                if (go == null) continue;
                var tr = go.m_Transform;
                Transform targetParent = null;
                if (rec.ParentGoId != 0 && ctx.IdToObject.TryGetValue(rec.ParentGoId, out var pObj) && pObj is GameObject pGo)
                    targetParent = pGo.m_Transform;

                if (!ReferenceEquals(tr.m_Parent, targetParent))
                {
                    tr.SetParent(targetParent, worldPositionStays: false);
                }
            }

            // Restore exact child sibling order and scene root order.
            var childOrderCounters = new Dictionary<Transform, int>(ReferenceEqualityComparer.Instance);
            for (int i = 0; i < gos.Length; i++)
            {
                ref var rec = ref gos[i];
                var go = rec.LiveGo;
                if (go == null) continue;
                var tr = go.m_Transform;
                if (tr.m_Parent != null)
                {
                    childOrderCounters.TryGetValue(tr.m_Parent, out int idx);
                    if (tr.GetSiblingIndex() != idx) tr.SetSiblingIndex(idx);
                    childOrderCounters[tr.m_Parent] = idx + 1;
                }
                else
                {
                    var sc = rec.SceneIndex < (uint)scenes.Length ? scenes[rec.SceneIndex].LiveScene : null;
                    if (sc != null && !sc.Roots.Contains(go))
                        sc.Roots.Add(go);
                }
            }
            // Enforce exact scene root order from SceneRecord.RootGoIds.
            for (int s = 0; s < scenes.Length; s++)
            {
                var sc = scenes[s].LiveScene;
                var desired = scenes[s].RootGoIds;
                if (desired.Length > 0)
                {
                    sc.Roots.Clear();
                    for (int k = 0; k < desired.Length; k++)
                        if (ctx.IdToObject.TryGetValue(desired[k], out var ro) && ro is GameObject rgo && rgo.m_Transform.m_Parent == null)
                            sc.Roots.Add(rgo);
                }
            }
            if (activeTarget != null) SceneRegistry.Active = activeTarget;

            // Quietly set activeSelf on all GameObjects before restoring Transforms & engine components.
            for (int i = 0; i < gos.Length; i++)
            {
                if (gos[i].LiveGo != null)
                    gos[i].LiveGo.m_IsActive = gos[i].ActiveSelf;
            }

            // 6. Apply Transform / RectTransform payloads first (so world poses are accurate for Physics & Renderers).
            for (int i = 0; i < gos.Length; i++)
            {
                ref var rec = ref gos[i];
                if (rec.LiveGo == null) continue;
                for (int c = 0; c < rec.Components.Length; c++)
                {
                    ref var crec = ref rec.Components[c];
                    if (crec.LiveComp == null) continue;
                    if (crec.Kind == Tier1Kind.Transform || crec.Kind == Tier1Kind.RectTransform)
                    {
                        var pr = new BinReader(crec.Payload, 0, crec.Payload.Length);
                        if (crec.Kind == Tier1Kind.RectTransform)
                            ApplyRectTransformPayload((RectTransform)crec.LiveComp, ref pr);
                        else
                            ApplyTransformPayload((Transform)crec.LiveComp, ref pr);
                        ctx.Report.Tier1ComponentsRestored++;
                    }
                    else
                    {
                        // Restore base Behaviour / MonoBehaviour flags right now.
                        if (crec.LiveComp is Behaviour beh && (crec.BaseFlags & (1 << 0)) != 0)
                            beh.m_Enabled = (crec.BaseFlags & (1 << 1)) != 0;
                        if (crec.LiveComp is MonoBehaviour mb && (crec.BaseFlags & (1 << 2)) != 0)
                        {
                            mb.m_DidAwake = (crec.BaseFlags & (1 << 3)) != 0;
                            mb.m_DidStart = (crec.BaseFlags & (1 << 4)) != 0;
                            mb.m_EnabledState = (crec.BaseFlags & (1 << 5)) != 0;
                            mb.m_ActiveAndEnabled = (crec.BaseFlags & (1 << 6)) != 0;
                        }
                        ctx.EngineComponents.Add((crec.LiveComp, crec.PrevEffectiveActive, crec.WasRecreated));
                        if (crec.Kind != Tier1Kind.MonoBehaviour && crec.Kind != Tier1Kind.None && crec.Kind != Tier1Kind.BehaviourGeneric)
                            ctx.DeferredTier1Payloads.Add((crec.LiveComp, crec.Kind, crec.Payload));
                    }
                }
            }

            // 7. Apply all non-Transform Tier 1 component payloads (cross-object refs now resolve cleanly!).
            for (int i = 0; i < ctx.DeferredTier1Payloads.Count; i++)
            {
                var (comp, kind, payload) = ctx.DeferredTier1Payloads[i];
                if (comp == null || comp.m_Destroyed) continue;
                try
                {
                    var pr = new BinReader(payload, 0, payload.Length);
                    ApplyTier1ComponentPayload(ctx, comp, kind, ref pr);
                    ctx.Report.Tier1ComponentsRestored++;
                }
                catch (Exception ex)
                {
                    ctx.Report.AddWarning($"Tier 1 restore warning on {comp.GetType().Name} ({comp.m_GameObject?.m_Name}): {ex.Message}");
                }
            }

            // 8. Sync engine subsystem registration (OnEngineEnable / OnEngineDisable) for components
            //    that were recreated or changed effective active state.
            for (int i = 0; i < ctx.EngineComponents.Count; i++)
            {
                var (comp, prevActive, wasRecreated) = ctx.EngineComponents[i];
                if (comp == null || comp.m_Destroyed || comp is MonoBehaviour) continue;
                bool nowActive = comp.m_GameObject != null
                    && comp.m_GameObject.ActiveInHierarchyNoThrow
                    && (comp is not Behaviour b || b.m_Enabled)
                    && (comp is not Renderer rr || rr.m_Enabled)
                    && (comp is not Collider col || col.m_Enabled);

                if (wasRecreated)
                {
                    if (nowActive)
                    {
                        try { comp.OnEngineEnable(); } catch (Exception) { }
                    }
                }
                else if (prevActive != nowActive)
                {
                    try
                    {
                        if (nowActive) comp.OnEngineEnable();
                        else comp.OnEngineDisable();
                    }
                    catch (Exception) { }
                }
            }

            // 9. Sync Physics transforms & finalize Rigidbody / Rigidbody2D poses, velocities, and sleep states.
            try { Physics.SyncTransforms(); } catch (Exception) { }
            try { Physics2D.SyncTransforms(); } catch (Exception) { }
            for (int i = 0; i < ctx.PendingRigidbodies.Count; i++)
            {
                var item = ctx.PendingRigidbodies[i];
                var rb = item.Rb;
                if (rb == null || rb.m_Destroyed) continue;
                bool active = rb.m_GameObject != null && rb.m_GameObject.ActiveInHierarchyNoThrow;
                rb.m_InactivePosition = item.Pos;
                rb.m_InactiveRotation = item.Rot;
                if (active)
                {
                    rb.position = item.Pos;
                    rb.rotation = item.Rot;
                    if (!rb.m_IsKinematic)
                    {
                        rb.linearVelocity = item.LinVel;
                        rb.angularVelocity = item.AngVel;
                    }
                    if (item.WasSleeping) rb.Sleep();
                    else rb.WakeUp();
                }
                else
                {
                    rb.m_PendingVelocity = item.LinVel;
                    rb.m_PendingAngularVelocity = item.AngVel;
                }
            }
            for (int i = 0; i < ctx.PendingRigidbodies2D.Count; i++)
            {
                var item = ctx.PendingRigidbodies2D[i];
                var rb = item.Rb;
                if (rb == null || rb.m_Destroyed) continue;
                if (rb.m_GameObject != null && rb.m_GameObject.ActiveInHierarchyNoThrow)
                {
                    rb.position = item.Pos;
                    rb.rotation = item.Rot;
                    if (rb.bodyType == RigidbodyType2D.Dynamic)
                    {
                        rb.linearVelocity = item.LinVel;
                        rb.angularVelocity = item.AngVel;
                    }
                    if (item.WasSleeping) rb.Sleep();
                    else rb.WakeUp();
                }
            }

            // Finalize NavMeshAgent & AudioSource runtime state AFTER Step 8 OnEngineEnable(),
            // which otherwise zeroes NavMeshAgent velocity/path or auto-plays playOnAwake AudioSources.
            for (int i = 0; i < ctx.PendingNavMeshAgents.Count; i++)
            {
                var item = ctx.PendingNavMeshAgents[i];
                var agent = item.Agent;
                if (agent == null || agent.m_Destroyed) continue;
                if (item.WasOnNav && agent.m_GameObject != null && agent.m_GameObject.ActiveInHierarchyNoThrow && agent.m_Enabled)
                {
                    agent.Warp(item.NextPos);
                    agent.m_Velocity = item.Vel;
                    agent.isStopped = item.WasStopped;
                    if (item.HadPath) agent.SetDestination(item.Dest);
                }
                else
                {
                    agent.m_NextPosition = item.NextPos;
                    agent.m_Velocity = item.Vel;
                }
            }
            for (int i = 0; i < ctx.PendingAudioSources.Count; i++)
            {
                var item = ctx.PendingAudioSources[i];
                var src = item.Src;
                if (src == null || src.m_Destroyed) continue;
                if (src.m_GameObject != null && src.m_GameObject.ActiveInHierarchyNoThrow && src.m_Enabled)
                {
                    if (item.WasPlaying && src.m_Clip != null)
                    {
                        src.Play();
                        if (item.SavedTime > 0f) src.time = item.SavedTime;
                    }
                    else if (src.isPlaying)
                    {
                        src.Stop();
                    }
                }
            }
            for (int i = 0; i < ctx.PendingAnimations.Count; i++)
            {
                var (anim, payload) = ctx.PendingAnimations[i];
                if (anim == null || anim.m_Destroyed) continue;
                var ar = new BinReader(payload, 0, payload.Length);
                ApplyAnimationPayloadDeferred(ctx, anim, ref ar);
            }
        }

        static void CollectPostCheckpointObjects(HashSet<int> expectedIds, List<GameObject> outExtra)
        {
            var loaded = SceneRegistry.Loaded;
            for (int s = 0; s < loaded.Count; s++)
            {
                var sc = loaded[s];
                if (sc == null || sc.IsPreview) continue;
                for (int r = 0; r < sc.Roots.Count; r++)
                    CollectExtraRecursive(sc.Roots[r], expectedIds, outExtra);
            }
            var ddol = SceneRegistry.ExistingDontDestroyOnLoad;
            if (ddol != null && !ddol.IsPreview)
            {
                for (int r = 0; r < ddol.Roots.Count; r++)
                    CollectExtraRecursive(ddol.Roots[r], expectedIds, outExtra);
            }
        }

        static void CollectExtraRecursive(GameObject go, HashSet<int> expectedIds, List<GameObject> outExtra)
        {
            if (go == null || go.m_Destroyed) return;
            if (!expectedIds.Contains(go.m_InstanceID))
            {
                outExtra.Add(go);
                // Children of a destroyed extra root will be destroyed with it unless reparented;
                // we still check if any child is an expected survivor so we detach survivors first!
                DetachExpectedDescendants(go.m_Transform, expectedIds);
                return;
            }
            var tr = go.m_Transform;
            if (tr != null)
            {
                for (int i = 0; i < tr.m_Children.Count; i++)
                    CollectExtraRecursive(tr.m_Children[i]?.m_GameObject, expectedIds, outExtra);
            }
        }

        static void DetachExpectedDescendants(Transform t, HashSet<int> expectedIds)
        {
            if (t == null) return;
            for (int i = t.m_Children.Count - 1; i >= 0; i--)
            {
                var child = t.m_Children[i];
                if (child == null || child.m_Destroyed) continue;
                if (child.m_GameObject != null && expectedIds.Contains(child.m_GameObject.m_InstanceID))
                    child.SetParent(null, worldPositionStays: false);
                else
                    DetachExpectedDescendants(child, expectedIds);
            }
        }

        static SceneData FindMatchingLoadedScene(string name, string path, HashSet<SceneData> alreadyUsed)
        {
            var loaded = SceneRegistry.Loaded;
            for (int i = 0; i < loaded.Count; i++)
            {
                var sc = loaded[i];
                if (sc == null || sc.IsPreview || alreadyUsed.Contains(sc)) continue;
                if (!string.IsNullOrEmpty(path) && string.Equals(sc.Path, path, StringComparison.Ordinal))
                    return sc;
            }
            for (int i = 0; i < loaded.Count; i++)
            {
                var sc = loaded[i];
                if (sc == null || sc.IsPreview || alreadyUsed.Contains(sc)) continue;
                if (string.Equals(sc.Name, name, StringComparison.Ordinal))
                    return sc;
            }
            return null;
        }

        // ------------------------------------------------------------------ Tier 1 Apply Helpers

        static void ApplyTransformPayload(Transform t, ref BinReader r)
        {
            byte mask = r.ReadU8();
            Vector3 pos = (mask & (1 << 0)) != 0 ? r.ReadVector3() : Vector3.zero;
            Quaternion rot = (mask & (1 << 1)) != 0 ? r.ReadQuaternion() : Quaternion.identity;
            Vector3 scale = (mask & (1 << 2)) != 0 ? r.ReadVector3() : Vector3.one;
            Vector3 eulerHint = (mask & (1 << 3)) != 0 ? r.ReadVector3() : Vector3.zero;
            t.m_ConstrainProportionsScale = (mask & (1 << 4)) != 0;
            t.localPosition = pos;
            t.localRotation = rot;
            t.localScale = scale;
            t.m_LocalEulerAnglesHint = eulerHint;
        }

        static void ApplyRectTransformPayload(RectTransform rt, ref BinReader r)
        {
            ApplyTransformPayload(rt, ref r);
            byte rmask = r.ReadU8();
            rt.anchorMin = (rmask & (1 << 0)) != 0 ? r.ReadVector2() : new Vector2(0.5f, 0.5f);
            rt.anchorMax = (rmask & (1 << 1)) != 0 ? r.ReadVector2() : new Vector2(0.5f, 0.5f);
            rt.anchoredPosition = (rmask & (1 << 2)) != 0 ? r.ReadVector2() : Vector2.zero;
            rt.sizeDelta = (rmask & (1 << 3)) != 0 ? r.ReadVector2() : new Vector2(100f, 100f);
            rt.pivot = (rmask & (1 << 4)) != 0 ? r.ReadVector2() : new Vector2(0.5f, 0.5f);
        }

        static void ApplyTier1ComponentPayload(RestoreContext ctx, Component comp, Tier1Kind kind, ref BinReader r)
        {
            switch (kind)
            {
                case Tier1Kind.Camera:
                {
                    var c = (Camera)comp;
                    c.fieldOfView = r.ReadF32();
                    c.orthographic = r.ReadBool();
                    c.orthographicSize = r.ReadF32();
                    c.nearClipPlane = r.ReadF32();
                    c.farClipPlane = r.ReadF32();
                    c.depth = r.ReadF32();
                    c.cullingMask = r.ReadI32();
                    c.clearFlags = (CameraClearFlags)r.ReadI32();
                    c.backgroundColor = r.ReadColor();
                    c.rect = r.ReadRect();
                    c.renderingPath = (RenderingPath)r.ReadI32();
                    byte flags = r.ReadU8();
                    c.allowHDR = (flags & (1 << 0)) != 0;
                    c.allowMSAA = (flags & (1 << 1)) != 0;
                    c.targetDisplay = r.ReadI32();
                    c.targetTexture = ctx.ReadObjectRef(ref r) as RenderTexture;
                    break;
                }
                case Tier1Kind.Light:
                {
                    var l = (Light)comp;
                    l.type = (LightType)r.ReadU8();
                    l.color = r.ReadColor();
                    l.intensity = r.ReadF32();
                    l.bounceIntensity = r.ReadF32();
                    l.range = r.ReadF32();
                    l.spotAngle = r.ReadF32();
                    l.innerSpotAngle = r.ReadF32();
                    l.shadows = (LightShadows)r.ReadU8();
                    l.shadowStrength = r.ReadF32();
                    l.shadowBias = r.ReadF32();
                    l.shadowNormalBias = r.ReadF32();
                    l.cullingMask = r.ReadI32();
                    bool useTemp = r.ReadBool();
                    l.useColorTemperature = useTemp;
                    if (useTemp) l.colorTemperature = r.ReadF32();
                    break;
                }
                case Tier1Kind.MeshFilter:
                {
                    ((MeshFilter)comp).sharedMesh = ctx.ReadObjectRef(ref r) as Mesh;
                    break;
                }
                case Tier1Kind.MeshRenderer:
                case Tier1Kind.RendererGeneric:
                {
                    ApplyRendererPayload(ctx, (Renderer)comp, ref r);
                    break;
                }
                case Tier1Kind.SkinnedMeshRenderer:
                {
                    var smr = (SkinnedMeshRenderer)comp;
                    ApplyRendererPayload(ctx, smr, ref r);
                    smr.sharedMesh = ctx.ReadObjectRef(ref r) as Mesh;
                    smr.rootBone = ctx.ReadObjectRef(ref r) as Transform;
                    smr.updateWhenOffscreen = r.ReadBool();
                    int blendCount = (int)r.ReadVarU32();
                    if (blendCount > 0)
                    {
                        int actualCount = smr.sharedMesh != null ? smr.sharedMesh.blendShapeCount : 0;
                        for (int i = 0; i < actualCount; i++) smr.SetBlendShapeWeight(i, 0f);
                        int nonZero = (int)r.ReadVarU32();
                        for (int i = 0; i < nonZero; i++)
                        {
                            int idx = (int)r.ReadVarU32();
                            float weight = r.ReadF32();
                            if (idx < actualCount) smr.SetBlendShapeWeight(idx, weight);
                        }
                    }
                    break;
                }
                case Tier1Kind.SpriteRenderer:
                {
                    var sr = (SpriteRenderer)comp;
                    ApplyRendererPayload(ctx, sr, ref r);
                    sr.sprite = ctx.ReadObjectRef(ref r) as Sprite;
                    sr.color = r.ReadColor();
                    byte sFlags = r.ReadU8();
                    sr.flipX = (sFlags & (1 << 0)) != 0;
                    sr.flipY = (sFlags & (1 << 1)) != 0;
                    var dm = (SpriteDrawMode)r.ReadU8();
                    sr.drawMode = dm;
                    if (dm != SpriteDrawMode.Simple) sr.size = r.ReadVector2();
                    sr.maskInteraction = (SpriteMaskInteraction)r.ReadU8();
                    break;
                }
                case Tier1Kind.Canvas:
                {
                    var c = (Canvas)comp;
                    c.renderMode = (RenderMode)r.ReadU8();
                    byte flags = r.ReadU8();
                    c.overrideSorting = (flags & (1 << 0)) != 0;
                    c.pixelPerfect = (flags & (1 << 1)) != 0;
                    c.sortingOrder = r.ReadI32();
                    c.sortingLayerID = r.ReadI32();
                    c.planeDistance = r.ReadF32();
                    c.additionalShaderChannels = (AdditionalCanvasShaderChannels)r.ReadI32();
                    c.worldCamera = ctx.ReadObjectRef(ref r) as Camera;
                    break;
                }
                case Tier1Kind.CanvasGroup:
                {
                    var cg = (CanvasGroup)comp;
                    cg.alpha = r.ReadF32();
                    byte flags = r.ReadU8();
                    cg.interactable = (flags & (1 << 0)) != 0;
                    cg.blocksRaycasts = (flags & (1 << 1)) != 0;
                    cg.ignoreParentGroups = (flags & (1 << 2)) != 0;
                    break;
                }
                case Tier1Kind.Rigidbody:
                {
                    var rb = (Rigidbody)comp;
                    Vector3 pos = r.ReadVector3();
                    Quaternion rot = r.ReadQuaternion();
                    Vector3 linVel = r.ReadVector3();
                    Vector3 angVel = r.ReadVector3();
                    rb.mass = r.ReadF32();
                    rb.linearDamping = r.ReadF32();
                    rb.angularDamping = r.ReadF32();
                    byte flags = r.ReadU8();
                    rb.useGravity = (flags & (1 << 0)) != 0;
                    rb.isKinematic = (flags & (1 << 1)) != 0;
                    bool wasSleeping = (flags & (1 << 2)) != 0;
                    rb.detectCollisions = (flags & (1 << 3)) != 0;
                    rb.constraints = (RigidbodyConstraints)r.ReadI32();
                    rb.interpolation = (RigidbodyInterpolation)r.ReadU8();
                    rb.collisionDetectionMode = (CollisionDetectionMode)r.ReadU8();
                    ctx.PendingRigidbodies.Add((rb, pos, rot, linVel, angVel, wasSleeping));
                    break;
                }
                case Tier1Kind.Rigidbody2D:
                {
                    var rb = (Rigidbody2D)comp;
                    Vector2 pos = r.ReadVector2();
                    float rot = r.ReadF32();
                    Vector2 linVel = r.ReadVector2();
                    float angVel = r.ReadF32();
                    rb.mass = r.ReadF32();
                    rb.linearDamping = r.ReadF32();
                    rb.angularDamping = r.ReadF32();
                    rb.gravityScale = r.ReadF32();
                    rb.bodyType = (RigidbodyType2D)r.ReadU8();
                    byte flags = r.ReadU8();
                    rb.simulated = (flags & (1 << 0)) != 0;
                    bool wasSleeping = (flags & (1 << 1)) != 0;
                    rb.constraints = (RigidbodyConstraints2D)r.ReadI32();
                    ctx.PendingRigidbodies2D.Add((rb, pos, rot, linVel, angVel, wasSleeping));
                    break;
                }
                case Tier1Kind.BoxCollider:
                case Tier1Kind.SphereCollider:
                case Tier1Kind.CapsuleCollider:
                case Tier1Kind.MeshCollider:
                case Tier1Kind.ColliderGeneric:
                case Tier1Kind.CharacterController:
                {
                    var col = (Collider)comp;
                    byte flags = r.ReadU8();
                    col.m_Enabled = (flags & (1 << 0)) != 0;
                    col.isTrigger = (flags & (1 << 1)) != 0;
                    col.sharedMaterial = ctx.ReadObjectRef(ref r) as PhysicsMaterial;
                    switch (kind)
                    {
                        case Tier1Kind.BoxCollider:
                            var box = (BoxCollider)col;
                            box.center = r.ReadVector3();
                            box.size = r.ReadVector3();
                            break;
                        case Tier1Kind.SphereCollider:
                            var sph = (SphereCollider)col;
                            sph.center = r.ReadVector3();
                            sph.radius = r.ReadF32();
                            break;
                        case Tier1Kind.CapsuleCollider:
                            var cap = (CapsuleCollider)col;
                            cap.center = r.ReadVector3();
                            cap.radius = r.ReadF32();
                            cap.height = r.ReadF32();
                            cap.direction = r.ReadU8();
                            break;
                        case Tier1Kind.MeshCollider:
                            var mc = (MeshCollider)col;
                            mc.convex = r.ReadBool();
                            mc.sharedMesh = ctx.ReadObjectRef(ref r) as Mesh;
                            break;
                        case Tier1Kind.CharacterController:
                            var cc = (CharacterController)col;
                            cc.center = r.ReadVector3();
                            cc.radius = r.ReadF32();
                            cc.height = r.ReadF32();
                            cc.slopeLimit = r.ReadF32();
                            cc.stepOffset = r.ReadF32();
                            cc.skinWidth = r.ReadF32();
                            break;
                    }
                    break;
                }
                case Tier1Kind.BoxCollider2D:
                case Tier1Kind.CircleCollider2D:
                case Tier1Kind.CapsuleCollider2D:
                case Tier1Kind.Collider2DGeneric:
                {
                    var col = (Collider2D)comp;
                    byte flags = r.ReadU8();
                    col.m_Enabled = (flags & (1 << 0)) != 0;
                    col.isTrigger = (flags & (1 << 1)) != 0;
                    col.usedByEffector = (flags & (1 << 2)) != 0;
                    col.offset = r.ReadVector2();
                    col.sharedMaterial = ctx.ReadObjectRef(ref r) as PhysicsMaterial2D;
                    switch (kind)
                    {
                        case Tier1Kind.BoxCollider2D:
                            ((BoxCollider2D)col).size = r.ReadVector2();
                            break;
                        case Tier1Kind.CircleCollider2D:
                            ((CircleCollider2D)col).radius = r.ReadF32();
                            break;
                        case Tier1Kind.CapsuleCollider2D:
                            var c2 = (CapsuleCollider2D)col;
                            c2.size = r.ReadVector2();
                            c2.direction = (CapsuleDirection2D)r.ReadU8();
                            break;
                    }
                    break;
                }
                case Tier1Kind.Animator:
                {
                    var anim = (Animator)comp;
                    var controller = ctx.ReadObjectRef(ref r) as RuntimeAnimatorController;
                    var avatar = ctx.ReadObjectRef(ref r) as Avatar;
                    if (!ReferenceEquals(anim.m_Controller, controller))
                        anim.runtimeAnimatorController = controller;
                    if (!ReferenceEquals(anim.avatar, avatar))
                        anim.avatar = avatar;
                    anim.m_Speed = r.ReadF32();
                    anim.applyRootMotion = r.ReadBool();
                    anim.updateMode = (AnimatorUpdateMode)r.ReadU8();
                    anim.cullingMode = (AnimatorCullingMode)r.ReadU8();

                    bool hadPlayer = r.ReadBool();
                    if (hadPlayer && anim.m_Controller != null && anim.m_GameObject != null && anim.m_GameObject.ActiveInHierarchyNoThrow && anim.m_Enabled)
                    {
                        int pCount = (int)r.ReadVarU32();
                        for (int p = 0; p < pCount; p++)
                        {
                            int hash = r.ReadI32();
                            var pType = (AnimatorControllerParameterType)r.ReadU8();
                            switch (pType)
                            {
                                case AnimatorControllerParameterType.Float:
                                    anim.SetFloat(hash, r.ReadF32());
                                    break;
                                case AnimatorControllerParameterType.Int:
                                    anim.SetInteger(hash, r.ReadI32());
                                    break;
                                case AnimatorControllerParameterType.Bool:
                                    anim.SetBool(hash, r.ReadBool());
                                    break;
                                case AnimatorControllerParameterType.Trigger:
                                    if (r.ReadBool()) anim.SetTrigger(hash);
                                    else anim.ResetTrigger(hash);
                                    break;
                            }
                        }
                        int lCount = (int)r.ReadVarU32();
                        for (int l = 0; l < lCount; l++)
                        {
                            float weight = r.ReadF32();
                            int fullPathHash = r.ReadI32();
                            float normTime = r.ReadF32();
                            if (l < anim.layerCount)
                            {
                                if (l > 0) anim.SetLayerWeight(l, weight);
                                if (fullPathHash != 0) anim.Play(fullPathHash, l, normTime);
                            }
                        }
                        anim.Update(0f);
                    }
                    break;
                }
                case Tier1Kind.Animation:
                {
                    // Defer applying legacy Animation states until AFTER Step 8 OnEngineEnable(),
                    // which otherwise auto-starts playAutomatically clips or clears playback state.
                    int rem = r.Remaining;
                    byte[] copy = rem > 0 ? r.ReadBytes(rem).ToArray() : Array.Empty<byte>();
                    ctx.PendingAnimations.Add(((Animation)comp, copy));
                    break;
                }
                case Tier1Kind.NavMeshAgent:
                {
                    var agent = (NavMeshAgent)comp;
                    agent.speed = r.ReadF32();
                    agent.angularSpeed = r.ReadF32();
                    agent.acceleration = r.ReadF32();
                    agent.stoppingDistance = r.ReadF32();
                    agent.radius = r.ReadF32();
                    agent.height = r.ReadF32();
                    agent.baseOffset = r.ReadF32();
                    byte flags = r.ReadU8();
                    agent.autoBraking = (flags & (1 << 0)) != 0;
                    bool updatePos = (flags & (1 << 1)) != 0;
                    agent.updateRotation = (flags & (1 << 2)) != 0;
                    agent.updateUpAxis = (flags & (1 << 3)) != 0;
                    bool wasOnNav = (flags & (1 << 4)) != 0;
                    bool wasStopped = (flags & (1 << 5)) != 0;
                    bool hadPath = (flags & (1 << 6)) != 0;
                    Vector3 nextPos = r.ReadVector3();
                    Vector3 vel = r.ReadVector3();
                    Vector3 dest = hadPath ? r.ReadVector3() : Vector3.zero;

                    agent.updatePosition = updatePos;
                    // Defer Warp/velocity/SetDestination until after Step 8 OnEngineEnable().
                    ctx.PendingNavMeshAgents.Add((agent, wasOnNav, wasStopped, hadPath, nextPos, vel, dest));
                    break;
                }
                case Tier1Kind.AudioSource:
                {
                    var src = (AudioSource)comp;
                    src.clip = ctx.ReadObjectRef(ref r) as AudioClip;
                    src.volume = r.ReadF32();
                    src.pitch = r.ReadF32();
                    byte flags = r.ReadU8();
                    src.loop = (flags & (1 << 0)) != 0;
                    src.mute = (flags & (1 << 1)) != 0;
                    src.playOnAwake = (flags & (1 << 2)) != 0;
                    bool wasPlaying = (flags & (1 << 3)) != 0;
                    src.spatialBlend = r.ReadF32();
                    src.minDistance = r.ReadF32();
                    src.maxDistance = r.ReadF32();
                    float savedTime = r.ReadF32();
                    // Defer Play/Stop/time until after Step 8 OnEngineEnable() so playOnAwake does not clobber state.
                    ctx.PendingAudioSources.Add((src, wasPlaying, savedTime));
                    break;
                }
                case Tier1Kind.ParticleSystem:
                {
                    var ps = (ParticleSystem)comp;
                    uint seed = r.ReadU32();
                    float savedTime = r.ReadF32();
                    byte flags = r.ReadU8();
                    bool autoSeed = (flags & (1 << 0)) != 0;
                    bool wasPlaying = (flags & (1 << 1)) != 0;
                    bool wasPaused = (flags & (1 << 2)) != 0;

                    ps.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                    ps.useAutoRandomSeed = false;
                    ps.randomSeed = seed;
                    if (wasPlaying || wasPaused)
                    {
                        if (savedTime > 0f)
                            ps.Simulate(savedTime, withChildren: false, restart: true, fixedTimeStep: false);
                        if (wasPlaying && !wasPaused) ps.Play(false);
                        else ps.Pause(false);
                    }
                    else
                    {
                        ps.useAutoRandomSeed = autoSeed;
                    }
                    break;
                }
                case Tier1Kind.Terrain:
                {
                    var t = (Terrain)comp;
                    t.terrainData = ctx.ReadObjectRef(ref r) as TerrainData;
                    byte flags = r.ReadU8();
                    t.drawHeightmap = (flags & (1 << 0)) != 0;
                    t.drawTreesAndFoliage = (flags & (1 << 1)) != 0;
                    t.drawInstanced = (flags & (1 << 2)) != 0;
                    t.heightmapPixelError = r.ReadF32();
                    t.treeDistance = r.ReadF32();
                    t.detailObjectDistance = r.ReadF32();
                    t.detailObjectDensity = r.ReadF32();
                    break;
                }
                case Tier1Kind.UIDocument:
                {
                    ApplyUIDocumentPayload(ctx, (UIDocument)comp, ref r);
                    break;
                }
            }
        }

        static void ApplyAnimationPayloadDeferred(RestoreContext ctx, Animation anim, ref BinReader r)
        {
            anim.m_Animation = ctx.ReadObjectRef(ref r) as AnimationClip;
            anim.m_WrapMode = (WrapMode)r.ReadU8();
            byte flags = r.ReadU8();
            anim.m_PlayAutomatically = (flags & (1 << 0)) != 0;
            anim.m_AnimatePhysics = (flags & (1 << 1)) != 0;
            anim.m_CullingType = (AnimationCullingType)r.ReadU8();

            uint rawCount = r.ReadVarU32();
            if (rawCount > (uint)MaxCollectionElements || rawCount > (uint)r.Remaining)
                throw new System.IO.InvalidDataException($"Checkpoint Animation state count {rawCount} out of bounds.");

            var liveStates = anim.SnapshotStates;
            anim.ResetStepTrackingForRestore();
            for (int i = 0; i < liveStates.Count; i++)
            {
                var ls = liveStates[i];
                ls.m_Enabled = false;
                ls.m_Playing = false;
                ls.m_Fading = false;
                ls.m_Weight = 0f;
            }

            bool anyEnabled = false;
            for (int i = 0; i < (int)rawCount; i++)
            {
                string name = ctx.Tables.GetString(r.ReadVarU32());
                var clip = ctx.ReadObjectRef(ref r) as AnimationClip;
                ushort sf = r.ReadU16();
                double time = r.ReadF64();
                double beginTime = r.ReadF64();
                float weight = r.ReadF32();
                float speed = r.ReadF32();
                bool hasSynced = (sf & (1 << 8)) != 0;
                float syncedSpeed = hasSynced ? r.ReadF32() : 1f;
                var wrap = (WrapMode)r.ReadU8();
                int layer = r.ReadI32();
                var blend = (AnimationBlendMode)r.ReadU8();
                bool hasFade = (sf & (1 << 9)) != 0;
                float targetWeight = hasFade ? r.ReadF32() : 0f;
                float fadeSpeed = hasFade ? r.ReadF32() : 0f;
                float fadeOutLen = hasFade ? r.ReadF32() : 0f;

                var st = anim.GetOrCreateStateForRestore(clip, name);
                if (st == null) continue;
                st.m_Enabled = (sf & (1 << 0)) != 0;
                st.m_Playing = (sf & (1 << 1)) != 0;
                st.m_Fresh = (sf & (1 << 2)) != 0;
                st.m_EventsFromStart = (sf & (1 << 3)) != 0;
                st.m_Fading = (sf & (1 << 4)) != 0;
                st.m_StopWhenFaded = (sf & (1 << 5)) != 0;
                st.m_EndFade = (sf & (1 << 6)) != 0;
                st.m_WaitingInQueue = (sf & (1 << 7)) != 0;
                st.m_HasSyncedSpeed = hasSynced;
                st.m_Time = time;
                st.m_BeginTime = beginTime;
                st.m_Weight = weight;
                st.m_Speed = speed;
                st.m_SyncedSpeed = syncedSpeed;
                st.m_WrapMode = wrap;
                st.m_Layer = layer;
                st.m_BlendMode = blend;
                st.m_TargetWeight = targetWeight;
                st.m_FadeSpeed = fadeSpeed;
                st.m_FadeOutLength = fadeOutLen;
                if (st.m_Enabled) anyEnabled = true;
            }

            if (anyEnabled && anim.m_GameObject != null && anim.m_GameObject.ActiveInHierarchyNoThrow && anim.m_Enabled)
            {
                try { anim.Sample(); } catch (Exception) { }
            }
        }

        static void ApplyRendererPayload(RestoreContext ctx, Renderer r, ref BinReader reader)
        {
            byte flags = reader.ReadU8();
            r.m_Enabled = (flags & (1 << 0)) != 0;
            r.receiveShadows = (flags & (1 << 1)) != 0;
            r.shadowCastingMode = (ShadowCastingMode)reader.ReadU8();
            r.sortingLayerID = reader.ReadI32();
            r.sortingOrder = reader.ReadI32();
            r.renderingLayerMask = reader.ReadU32();
            int count = (int)reader.ReadVarU32();
            if (count > 0)
            {
                var mats = new Material[count];
                for (int i = 0; i < count; i++)
                    mats[i] = ctx.ReadObjectRef(ref reader) as Material;
                r.sharedMaterials = mats;
            }
            else if (r.m_Materials != null && r.m_Materials.Length > 0)
            {
                r.sharedMaterials = Array.Empty<Material>();
            }
        }
    }
}
