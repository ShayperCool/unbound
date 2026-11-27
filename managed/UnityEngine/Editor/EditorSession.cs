using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Edit mode and Play mode of Unbound's Editor. `unbound run` starts in Play mode and leaving it
    /// ends the session; `unbound test` starts in Edit mode, where only the Editor's own updates run
    /// (no scene plays, scripts without [ExecuteAlways]/[ExecuteInEditMode] are not awakened), and
    /// editor code enters and leaves Play mode (<c>EditorApplication.isPlaying</c>) as in the
    /// Editor with "Enter Play Mode Options" skipping the domain reload: the objects of the open
    /// scenes wake up; on leaving, everything of Play mode is destroyed and an empty scene opens.
    /// </summary>
    internal static class EditorSession
    {
        /// <summary>The session started in Edit mode (`unbound test`).</summary>
        internal static bool StartedInEditMode;

        internal static bool IsPlaying = true;

        /// <summary>1: enter Play mode on the next update; -1: leave it.</summary>
        static int s_Request;
        static bool s_SingleSceneOpenedThisEditorUpdate;

        internal static void NoteSingleSceneOpened() => s_SingleSceneOpenedThisEditorUpdate = true;

        // Requests from an update are applied before the next Edit mode update starts.
        internal static void BeginEditModeFrame() => s_SingleSceneOpenedThisEditorUpdate = false;

        internal static bool WillChange => s_Request != 0 || s_EnteringPlayMode || s_LeavingPlayMode;

        /// <summary>Play mode is being left: `isPlaying` is still true and
        /// `isPlayingOrWillChangePlaymode` already false, from ExitingPlayMode until Edit mode
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/unchangedsaves open4.leaving:
        /// Application.quitting sees it false).</summary>
        static bool s_LeavingPlayMode;

        internal static void BeginLeavingPlayMode() => s_LeavingPlayMode = IsPlaying;

        internal static void EndLeavingPlayMode()
        {
            IsPlaying = false;
            s_LeavingPlayMode = false;
            // A Play mode left before its first frame has ended its entry too: Edit mode's
            // animation clocks are not held at the entry's zero step.
            AnimationSystem.EndPlayModeEntry();
        }

        /// <summary>The editor domain is loading for Play mode: `isPlaying` is still false and
        /// `isPlayingOrWillChangePlaymode` already true, until the runtime initialization starts
        /// (measured: tests/projects/editorcallbacks).</summary>
        static bool s_EnteringPlayMode;

        internal static void BeginEnteringPlayMode()
        {
            IsPlaying = false;
            s_EnteringPlayMode = true;
            // Entering Play mode answers a request to enter it (one an Edit-mode load made).
            if (s_Request > 0) s_Request = 0;
        }

        /// <summary>Runs what the Editor does in Edit mode before entering Play mode (the start's
        /// import, which Unbound's single editor domain does as Play mode is being entered):
        /// <c>isPlaying</c> and <c>isPlayingOrWillChangePlaymode</c> answer false meanwhile, and a
        /// request to enter Play mode made then is the entry already under way.</summary>
        internal static void AsEditMode(Action action)
        {
            bool playing = IsPlaying, entering = s_EnteringPlayMode;
            IsPlaying = false;
            s_EnteringPlayMode = false;
            try { action(); }
            finally
            {
                IsPlaying = playing;
                s_EnteringPlayMode = entering;
                if (entering && s_Request > 0) s_Request = 0;
            }
        }

        /// <summary>Play mode's build list, fixed as Play mode starts after Edit mode's editor code
        /// has run (a list it set counts): the build settings' scenes and the open ones, which take
        /// their indices in it (tests/projects/scenesave build-index-play start.*).</summary>
        internal static void FixPlayModeBuildList()
        {
            var open = new List<string>();
            foreach (var scene in SceneManagerInternal.Listed())
                if (scene.IsLoaded && scene.LoadKey == null) open.Add(scene.Path);
            EditorBuildSettings.BeginPlayModeList(open);
            EditorBuildSettings.RefreshOpenSceneIndices();
        }

        internal static void EndEnteringPlayMode()
        {
            s_EnteringPlayMode = false;
            IsPlaying = true;
        }

        internal static void Request(bool play)
        {
            // A request to enter Play mode while entering it is ignored: nothing stays pending
            // (matches the Unity 6000.0.71f1 Editor, tests/projects/toolapis playRequest.seen).
            if (play && s_EnteringPlayMode) return;
            if (play == IsPlaying)
            {
                s_Request = 0;
                return;
            }
            if (!play && !StartedInEditMode)
            {
                // Play mode is the whole session: leaving it ends the session.
                PlayerLoopDriver.RequestQuit(0);
                return;
            }
            s_Request = play ? 1 : -1;
        }

        /// <summary>Applies a requested change, at the start of a frame (the Editor applies it
        /// after the update that asked).</summary>
        internal static void ApplyRequest()
        {
            int request = s_Request;
            s_Request = 0;
            if (request > 0 && !IsPlaying) EnterPlayMode();
            else if (request < 0 && IsPlaying) ExitPlayMode();
        }

        /// <summary>Edit mode's end as Play mode is entered: the open scenes as the Editor's views
        /// drew them (their drawn materials validated, MaterialValidation.ValidateDrawnBeforePlay),
        /// then ExitingEditMode.</summary>
        internal static void LeaveEditModeForPlay()
        {
            foreach (var scene in SceneRegistry.Loaded.ToArray()) MaterialValidation.ValidateDrawnBeforePlay(scene);
            EditorApplication.Internal_PlayModeStateChanged(PlayModeStateChange.ExitingEditMode);
        }

        static void EnterPlayMode()
        {
            Application.Internal_PlayModeStarting();
            // As Direct Play enters it with the domain kept (EditorInitialization.LoadForPlayMode):
            // isPlaying false and isPlayingOrWillChangePlaymode true from here, Play mode's atlases
            // packed, ExitingEditMode, [InitializeOnEnterPlayMode] in Edit mode (matches the Unity
            // 6000.0.71f1 Editor, tests/projects/editorcallbacks: willPlay true, playing false), then,
            // with the options keeping the scenes, their objects stop in Edit mode
            // (tests/projects/scenereloadoff both.events: the probe enters Play mode from Edit mode).
            BeginEnteringPlayMode();
            bool keep;
            List<(SceneData Scene, List<YDocument> Documents)> reloads = null;
            try
            {
                UnityEngine.U2D.SpriteAtlasPacking.PackV1ForPlayMode();
                LeaveEditModeForPlay();
                EditorInitialization.EnterPlayModeMethodsKeepingTheDomain();
                keep = KeepsScenesForPlay;
                if (keep) StopOpenScenesForPlay();
                else if (ReloadsOpenScenesForPlay) reloads = PrepareOpenSceneReloads();
            }
            finally { EndEnteringPlayMode(); }
            FixPlayModeBuildList();
            Time.ResetForPlayMode();
            Dictionary<SceneData, IReadOnlyList<GameObject>> reloadedRoots = null;
            try
            {
                RuntimeInitializers.Run(RuntimeInitializeLoadType.SubsystemRegistration);
                RuntimeInitializers.Run(RuntimeInitializeLoadType.AfterAssembliesLoaded);
                RuntimeInitializers.Run(RuntimeInitializeLoadType.BeforeSplashScreen);
                if (reloads != null)
                {
                    reloadedRoots = new Dictionary<SceneData, IReadOnlyList<GameObject>>(ReferenceEqualityComparer.Instance);
                    var toBuild = new List<(SceneData Scene, List<YDocument> Documents)>(reloads.Count);
                    foreach (var entry in reloads)
                    {
                        if (entry.Scene.IsLoaded && SceneRegistry.Loaded.Contains(entry.Scene))
                            toBuild.Add(entry);
                    }
                    // When this batch rebuilds every currently loaded non-DDOL scene, scene 0
                    // resets baked lighting/LightProbes/DynamicGI/RealtimeGI once and later
                    // scenes add onto it (SceneRegistry.Loaded still lists all open scenes).
                    bool fullBatch = toBuild.Count > 0;
                    if (fullBatch)
                    {
                        var buildSet = new HashSet<SceneData>(ReferenceEqualityComparer.Instance);
                        foreach (var entry in toBuild) buildSet.Add(entry.Scene);
                        foreach (var s in SceneRegistry.Loaded)
                            if (!SceneRegistry.IsDontDestroyOnLoad(s) && s.IsLoaded && !buildSet.Contains(s))
                            {
                                fullBatch = false;
                                break;
                            }
                    }
                    for (int i = 0; i < toBuild.Count; i++)
                    {
                        var (scene, documents) = toBuild[i];
                        scene.LoadingState = Scene.LoadingState.Loading;
                        bool? firstOverride = fullBatch ? (i == 0) : (bool?)null;
                        var file = SceneLoader.BuildPrepared(scene, documents, firstOverride);
                        reloadedRoots[scene] = file.Roots;
                        foreach (var root in file.Roots) root.m_AwaitingSceneAwake = true;
                    }
                }
                try { RuntimeInitializers.Run(RuntimeInitializeLoadType.BeforeSceneLoad); }
                finally
                {
                    if (reloadedRoots != null)
                        foreach (var roots in reloadedRoots.Values)
                            foreach (var root in roots) root.m_AwaitingSceneAwake = false;
                }
                PlayOpenScenes(reloaded: !keep, reloadedRoots);
            }
            finally
            {
                if (reloadedRoots != null)
                {
                    foreach (var roots in reloadedRoots.Values)
                        foreach (var root in roots) root.m_AwaitingSceneAwake = false;
                    foreach (var scene in reloadedRoots.Keys)
                        if (SceneRegistry.Loaded.Contains(scene) && scene.LoadingState == Scene.LoadingState.Loading)
                            scene.LoadingState = Scene.LoadingState.Loaded;
                }
            }
            PlayerLoopDriver.SendPlayModeStart();
            RuntimeInitializers.Run(RuntimeInitializeLoadType.AfterSceneLoad);
            PlayerLoopDriver.RestartPlayMode(s_SingleSceneOpenedThisEditorUpdate);
        }

        /// <summary>Enter Play Mode Options keep the open scenes for Play mode (Reload Scene
        /// disabled).</summary>
        internal static bool KeepsScenesForPlay => Compat.EnterPlayModeEditStartMeasured
            && (EditorSettings.ActiveEnterPlayModeOptions & EnterPlayModeOptions.DisableSceneReload) != 0;

        /// <summary>Direct Play opens its start scene in Edit mode first, as the Editor has it open
        /// before entering Play mode (its [ExecuteAlways] and [ExecuteInEditMode] scripts awake
        /// there), when the options keep for Play mode what that Edit mode did: the domain (Reload
        /// Domain disabled) or the scene's objects (Reload Scene disabled). With both reloads on the
        /// Editor discards that domain and those objects before Play mode starts, and the start
        /// scene loads in Play mode only (a recorded residual of tests/projects/scenereloadoff).</summary>
        internal static bool OpensStartSceneInEditMode => Compat.EnterPlayModeEditStartMeasured
            && (EditorSettings.ActiveEnterPlayModeOptions & (EnterPlayModeOptions.DisableDomainReload | EnterPlayModeOptions.DisableSceneReload)) != 0;

        /// <summary>The roots the Edit-mode open of the start scene added, until Play mode takes
        /// them over (scene kept) or destroys them (scene reloaded).</summary>
        static List<GameObject> s_EditModeStartRoots;

        /// <summary>Opens Direct Play's start scene in Edit mode (<see cref="OpensStartSceneInEditMode"/>),
        /// once the editor domain has loaded and before ExitingEditMode.</summary>
        internal static void OpenStartSceneInEditMode(SceneData scene)
        {
            if (scene == null || !OpensStartSceneInEditMode) return;
            s_EditModeStartRoots = SceneManagerInternal.OpenStartSceneInEditMode(scene);
        }

        /// <summary>Whether Direct Play's start scene plays as Edit mode left it: opened in Edit
        /// mode and kept (<see cref="KeepsScenesForPlay"/>); then it is not loaded again.</summary>
        internal static bool PlaysStartSceneAsOpened => s_EditModeStartRoots != null && KeepsScenesForPlay;

        /// <summary>The Edit-mode start's end, after ExitingEditMode and the domain's
        /// [InitializeOnEnterPlayMode] methods (when the domain is kept; matches the Unity
        /// 6000.0.71f1 Editor, tests/projects/scenereloadoff), still in Edit mode: with the scene
        /// kept its objects stop (<see cref="StopOpenScenesForPlay"/>); with the scene reloaded the
        /// objects the open made are destroyed, before the reload loads the file in Play mode.</summary>
        internal static void EndEditModeStart()
        {
            var roots = s_EditModeStartRoots;
            if (roots == null) return;
            if (KeepsScenesForPlay)
            {
                StopOpenScenesForPlay();
                return;
            }
            s_EditModeStartRoots = null;
            // Roots a scene load keeps (DontSaveInEditor, as an [ExecuteAlways] script's helper
            // object) stay: the reload moves them out of the scene, as for any Single load.
            foreach (var root in roots)
                if (root != null && !SceneManagerInternal.KeptBySingleLoad(root)) Object.DestroyImmediate(root);
        }

        /// <summary>The components of the open scenes' active objects, in hierarchy order.</summary>
        static List<Component> OpenSceneComponents()
        {
            var components = new List<Component>();
            foreach (var scene in SceneRegistry.Loaded.ToArray())
                foreach (var root in scene.Roots.ToArray())
                    if (root != null) Collect(root.m_Transform, components);
            return components;
        }

        /// <summary>Entering Play mode with the open scenes kept: in Edit mode their enabled scripts
        /// get OnDisable (matches the Unity 6000.0.71f1 Editor, tests/projects/scenereloadoff: after
        /// ExitingEditMode, then OnEnable on the same instances in Play mode and no second Awake).
        /// Their engine components stop too, so that Play mode starts them as a loaded scene's
        /// (Play On Awake, for one); that part is Unbound's mechanism, not measured.</summary>
        internal static void StopOpenScenesForPlay() => Lifecycle.Deactivate(OpenSceneComponents());

        /// <summary>Whether entering Play mode from Edit mode should cleanly reload unmodified
        /// file-backed open scenes (gated on the measured scene-file ID family and Reload Scene
        /// enabled).</summary>
        static bool ReloadsOpenScenesForPlay => Compat.SceneFileInstanceIdsMeasured
            && (EditorSettings.ActiveEnterPlayModeOptions & EnterPlayModeOptions.DisableSceneReload) == 0;

        static readonly Dictionary<Type, FieldInfo[]> s_SnapshotFields = new Dictionary<Type, FieldInfo[]>();
        static readonly Dictionary<Object, long> s_EmptyIds = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance);

        static string SnapshotObjectRef(Object o) => o is null ? "{fileID: 0}" : o.m_Destroyed ? $"{{destroyed:{o.m_InstanceID}}}" : $"{{id:{o.m_InstanceID}}}";

        static bool IsEngineInternalType(Type type)
        {
            if (type == typeof(ObjectRef)) return false;
            var ns = type.Namespace;
            if (ns == null) return false;
            return ns == "Unbound" || ns.StartsWith("Unbound.", StringComparison.Ordinal)
                || ns == "System.Threading" || ns.StartsWith("System.Threading.", StringComparison.Ordinal);
        }

        static FieldInfo[] SnapshotFields(Type type)
        {
            lock (s_SnapshotFields)
            {
                if (s_SnapshotFields.TryGetValue(type, out var cached)) return cached;
            }
            var fields = new List<FieldInfo>();
            var engineAsm = typeof(Object).Assembly;
            for (var t = type; t != null && t != typeof(object); t = t.BaseType)
            {
                var declared = t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                Array.Sort(declared, (a, b) => string.CompareOrdinal(a.Name, b.Name));
                foreach (var f in declared)
                    if (!SkipSnapshotField(t, f, engineAsm)) fields.Add(f);
            }
            var result = fields.ToArray();
            lock (s_SnapshotFields) s_SnapshotFields[type] = result;
            return result;
        }

        static bool SkipSnapshotField(Type declaring, FieldInfo field, Assembly engineAsm)
        {
            var ft = field.FieldType;
            if (ft.IsPointer || ft.IsByRefLike || IsEngineInternalType(ft)) return true;
            var name = field.Name;
            // Base classes handled explicitly (Object header, Renderer/Collider Write*Data, Behaviour.m_Enabled).
            if (declaring == typeof(Object) || declaring == typeof(Component) || declaring == typeof(Renderer) || declaring == typeof(Collider))
                return true;
            if (declaring == typeof(Behaviour))
                return name != "m_Enabled";
            // Engine components with explicit serialized-state sections: allowlist only serialized fields.
            if (declaring == typeof(Collider2D))
                return name != "m_Density" && name != "m_IsTrigger" && name != "m_UsedByEffector"
                    && name != "m_CompositeOperation" && name != "m_CompositeOrder" && name != "m_Offset"
                    && name != "m_Material" && name != "m_LayerOverridePriority" && name != "m_IncludeLayers"
                    && name != "m_ExcludeLayers" && name != "m_ForceSendLayers" && name != "m_ForceReceiveLayers"
                    && name != "m_ContactCaptureLayers" && name != "m_CallbackLayers";
            if (declaring == typeof(Rigidbody2D))
                return name != "m_BodyType" && name != "m_Simulated" && name != "m_UseFullKinematicContacts"
                    && name != "m_UseAutoMass" && name != "m_Mass" && name != "m_LinearDamping"
                    && name != "m_AngularDamping" && name != "m_GravityScale" && name != "m_Material"
                    && name != "m_IncludeLayers" && name != "m_ExcludeLayers" && name != "m_Interpolate"
                    && name != "m_SleepingMode" && name != "m_CollisionDetection" && name != "m_Constraints";
            if (declaring == typeof(BoxCollider2D))
                return name == "m_CapturedSkin";
            if (declaring == typeof(CompositeCollider2D))
                return name == "m_GeneratedGeometryType" || name == "m_GeneratedUseDelaunayMesh"
                    || name == "m_GeneratedEdgeRadius" || name == "m_Paths" || name == "m_HavePaths";
            if (declaring == typeof(UnityEngine.Tilemaps.TilemapCollider2D))
                return name == "m_Cells" || name == "m_Processed" || name == "m_HashSteps"
                    || name == "m_HashPending" || name == "m_HashBase";
            if (declaring == typeof(Cloth))
                return name != "m_StretchingStiffness" && name != "m_BendingStiffness" && name != "m_UseTethers"
                    && name != "m_UseGravity" && name != "m_Damping" && name != "m_ExternalAcceleration"
                    && name != "m_RandomAcceleration" && name != "m_WorldVelocityScale"
                    && name != "m_WorldAccelerationScale" && name != "m_Friction" && name != "m_CollisionMassScale"
                    && name != "m_UseContinuousCollision" && name != "m_UseVirtualParticles"
                    && name != "m_SolverFrequency" && name != "m_StiffnessFrequency" && name != "m_SleepThreshold"
                    && name != "m_SelfCollisionDistance" && name != "m_SelfCollisionStiffness" && name != "m_Enabled"
                    && name != "m_Coefficients" && name != "m_CapsuleColliders" && name != "m_SphereColliders"
                    && name != "m_SelfAndInterCollisionIndices" && name != "m_VirtualParticleIndices"
                    && name != "m_VirtualParticleWeights";
            if (declaring == typeof(UnityEngine.AI.NavMeshAgent))
                return name != "m_AgentTypeID" && name != "m_Radius" && name != "m_Height" && name != "m_BaseOffset"
                    && name != "m_Speed" && name != "m_AngularSpeed" && name != "m_Acceleration"
                    && name != "m_StoppingDistance" && name != "m_AutoTraverseOffMeshLink" && name != "m_AutoBraking"
                    && name != "m_AutoRepath" && name != "m_AreaMask" && name != "m_ObstacleAvoidanceType"
                    && name != "m_AvoidancePriority" && name != "m_UpdatePosition" && name != "m_UpdateRotation"
                    && name != "m_UpdateUpAxis" && name != "m_IsStopped" && name != "m_AreaCosts";
            // Engine components with runtime render/layout/simulation caches beside serialized fields.
            if (declaring == typeof(Canvas))
                return name == "m_HasEnabled" || name == "m_AddedActive" || name == "m_DepthPass" || name == "m_NumbersRenderers";
            if (declaring == typeof(CanvasRenderer))
                return name == "m_AbsoluteDepth" || name == "m_RelativeDepth" || name == "m_DepthCanvas"
                    || name == "m_DepthRoot" || name == "m_DepthPass";
            if (declaring == typeof(Joint))
                return name == "m_Joint" || name == "m_Body0" || name == "m_Body1" || name == "m_ConnectedAnchorConfigured";
            if (declaring == typeof(Joint2D))
                return name == "m_Joint" || name == "m_SuspendedJoint" || name == "m_SuspendedImpulse"
                    || name == "m_SuspendedTorque" || name == "m_SuspendedMotor" || name == "m_Warned";
            if (declaring == typeof(LineRenderer) || declaring == typeof(TrailRenderer))
                return name == "m_Strip" || name == "m_Meshes" || name == "m_Points" || name == "m_Draw"
                    || name == "m_DrawWidths" || name == "m_LastPosition" || name == "m_HasLastPosition"
                    || name == "m_LastObserved" || name == "m_HadPoints" || name == "m_StaticPath"
                    || name == "m_Newest" || name == "m_HasAdded";
            if (declaring == typeof(ReflectionProbe))
                return name == "m_CustomFrame" || name == "m_Drawn" || name == "m_HasDrawn";
            if (declaring == typeof(AudioSource))
                return name == "m_Handle" || name == "m_StreamBuffers" || name == "m_RolloffReservedKeys"
                    || name == "m_SpatialBlendReservedKeys" || name == "m_SpreadReservedKeys"
                    || name == "m_ReverbZoneMixReservedKeys" || name == "m_Paused" || name == "m_KeepOutput"
                    || name == "m_HasFilter" || name == "m_ComponentsInactive" || name == "m_LastComponentActive"
                    || name == "m_ActivationPending" || name == "m_ReconnectOnChange" || name == "m_EffectsStopped"
                    || name == "m_ResetComponents" || name == "m_ReconnectionPending" || name == "m_FilterIdentity"
                    || name == "m_FilterScripts" || name == "m_NextFilterScripts" || name == "m_HasAudioFrame"
                    || name == "m_PlaybackDspTime" || name == "m_LastPosition" || name == "m_Velocity"
                    || name == "m_SampledListenerVelocity" || name == "m_ListenerPose"
                    || name == "m_DopplerListenerPosition" || name == "m_HasLastPosition"
                    || name == "m_MotionInFixedStep" || name == "m_RolloffTable" || name == "m_SpatialBlendTable"
                    || name == "m_SpreadTable" || name == "m_FilterTable" || name == "m_FilterChainError"
                    || name == "m_PendingPlayOnAwake" || name == "m_VideoAudioClaimed";
            if (declaring == typeof(ParticleSystem))
                return name == "m_Particles" || name == "m_Count" || name == "m_Custom" || name == "m_IsPlaying"
                    || name == "m_IsPaused" || name == "m_StopEmitting" || name == "m_StopPending"
                    || name == "m_PlaybackRestored" || name == "m_Time" || name == "m_TotalTime"
                    || name == "m_DelayRemaining" || name == "m_Loop" || name == "m_RateAccumulator"
                    || name == "m_StepRemainder" || name == "m_DistanceAccumulator" || name == "m_BurstCycles"
                    || name == "m_RandomState" || name == "m_SubEmitterParent" || name == "m_HasPlayed"
                    || name == "m_ProceduralLost" || name == "m_StoppedDelayTaken" || name == "m_SlotMarks"
                    || name == "m_SlotPoints" || name == "m_MarkedSlots" || name == "m_MarkedFrom"
                    || name == "m_CullingMissed" || name == "m_CullingMissedFrom" || name == "m_CullingGraceFrame"
                    || name == "m_HasBounds" || name == "m_BoundsFrozen" || name == "m_DrawPending"
                    || name == "m_BoundsGeneration" || name == "m_CullingRenderer" || name == "m_MostParticles";
            if (declaring == typeof(UnityEngine.Tilemaps.Tilemap))
                return name == "m_RenderVersion" || name == "m_ShapeVersion" || name == "m_ShapeChanges"
                    || name == "m_ITilemap" || name == "m_StartedUp";
            if (declaring == typeof(UnityEngine.Playables.PlayableDirector))
                return name == "m_Graph" || name == "m_Root" || name == "m_State" || name == "m_Time"
                    || name == "m_DeferredEvaluate" || name == "m_StopAtEnd";
            if (declaring == typeof(UnityEngine.Video.VideoPlayer))
                return name == "m_Prepared" || name == "m_Preparing" || name == "m_Playing" || name == "m_Paused"
                    || name == "m_StartPending" || name == "m_Frame" || name == "m_Time" || name == "m_Decoder"
                    || name == "m_Texture" || name == "m_Planes" || name == "m_Pending" || name == "m_PendingNext"
                    || name == "m_File" || name == "m_Name" || name == "m_Width" || name == "m_Height"
                    || name == "m_FrameRate" || name == "m_FrameCount" || name == "m_Length"
                    || name == "m_SourceAudioTracks" || name == "m_SourceAudioTrackInfo"
                    || name == "m_TargetDefaulted" || name == "m_UrlProbe" || name == "m_SourceAlpha"
                    || name == "m_SourceCodec" || name == "m_Composite";
            if (declaring == typeof(WheelCollider))
                return name == "m_MotorTorque" || name == "m_BrakeTorque" || name == "m_SteerAngle"
                    || name == "m_Omega" || name == "m_CorrectedOmega" || name == "m_RotationAngle"
                    || name == "m_PrevJounce" || name == "m_LowForwardTimer" || name == "m_LowSideTimer"
                    || name == "m_Jounce" || name == "m_Simulated" || name == "m_PoseSteer" || name == "m_InAir"
                    || name == "m_Hit" || name == "m_SprungMass";
            if (declaring == typeof(TerrainCollider))
                return name == "m_WarnedRigidbody" || name == "m_TreeMaterial" || name == "m_TreeMaterialVersion";
            if (declaring == typeof(Terrain))
                return name == "m_Renderer" || name == "m_OwnSplatProperties" || name == "m_RealtimeLightmapFromData";
            if (declaring.Assembly == engineAsm)
            {
                if (typeof(Delegate).IsAssignableFrom(ft) || ft == typeof(IntPtr) || ft == typeof(UIntPtr)) return true;
                if (name == "m_Registered" || name.EndsWith("Dirty", StringComparison.Ordinal) || name.StartsWith("m_Cached", StringComparison.Ordinal)) return true;
            }
            return false;
        }

        /// <summary>Computes a side-effect-free SHA-256 digest of a scene's serialized/authored
        /// Edit-mode hierarchy and state (excluding <see cref="SceneManagerInternal.KeptBySingleLoad"/>
        /// roots, shared engine worlds, runtime/render/physics caches and <c>[NonSerialized]</c> script
        /// fields, without invoking <c>OnBeforeSerialize</c>) so unmarked in-memory edits are detected
        /// before reloading from disk.</summary>
        internal static byte[] CaptureEditModeSnapshot(SceneData scene)
        {
            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            var visited = new Dictionary<object, int>(ReferenceEqualityComparer.Instance);
            var yamlBuffer = new StringBuilder(256);
            var yamlWriter = new UnityYamlWriter.Writer(yamlBuffer, s_EmptyIds, null, SnapshotObjectRef, null);
            void FeedByte(byte v) => hash.AppendData(new[] { v });
            void FeedBool(bool v) => FeedByte(v ? (byte)1 : (byte)0);
            void FeedString(string s)
            {
                if (s == null) { FeedByte(0); return; }
                FeedByte(1);
                var bytes = Encoding.UTF8.GetBytes(s);
                hash.AppendData(BitConverter.GetBytes(bytes.Length));
                hash.AppendData(bytes);
            }
            void FeedLong(long v) => hash.AppendData(BitConverter.GetBytes(v));
            void FeedInt(int v) => hash.AppendData(BitConverter.GetBytes(v));
            void FeedFloat(float v) => FeedInt(BitConverter.SingleToInt32Bits(v));
            void FeedObjectRef(Object uo)
            {
                if (uo is null) { FeedByte(0); return; }
                FeedByte(1);
                FeedBool(uo.m_Destroyed);
                FeedInt(uo.m_InstanceID);
            }
            void FeedVec2(Vector2 v) { FeedFloat(v.x); FeedFloat(v.y); }
            void FeedVec3(Vector3 v) { FeedFloat(v.x); FeedFloat(v.y); FeedFloat(v.z); }
            void FeedVec4(Vector4 v) { FeedFloat(v.x); FeedFloat(v.y); FeedFloat(v.z); FeedFloat(v.w); }
            void FeedColor(Color c) { FeedFloat(c.r); FeedFloat(c.g); FeedFloat(c.b); FeedFloat(c.a); }
            void FeedSerializedMembers(object target, Type targetType, bool guiStatePayload)
            {
                var members = SerializationRules.Members(targetType, guiStatePayload);
                FeedInt(members.Length);
                foreach (var m in members)
                {
                    FeedString(m.Name);
                    FeedSerializedValue(m.Field.GetValue(target), m.Shape, m.ElementShape);
                }
            }
            void FeedSerializedValue(object value, Shape shape, Shape elementShape)
            {
                if (value is null) { FeedByte(0); return; }
                switch (shape)
                {
                    case Shape.Bool: FeedByte(1); FeedBool((bool)value); return;
                    case Shape.SByte: FeedByte(2); FeedByte(unchecked((byte)(sbyte)value)); return;
                    case Shape.Byte: FeedByte(3); FeedByte((byte)value); return;
                    case Shape.Short: FeedByte(4); hash.AppendData(BitConverter.GetBytes((short)value)); return;
                    case Shape.UShort: FeedByte(5); hash.AppendData(BitConverter.GetBytes((ushort)value)); return;
                    case Shape.Int: FeedByte(6); FeedInt((int)value); return;
                    case Shape.UInt: FeedByte(7); hash.AppendData(BitConverter.GetBytes((uint)value)); return;
                    case Shape.Long: FeedByte(8); FeedLong((long)value); return;
                    case Shape.ULong: FeedByte(9); hash.AppendData(BitConverter.GetBytes((ulong)value)); return;
                    case Shape.Float: FeedByte(10); FeedFloat((float)value); return;
                    case Shape.Double: FeedByte(11); FeedLong(BitConverter.DoubleToInt64Bits((double)value)); return;
                    case Shape.Char: FeedByte(12); hash.AppendData(BitConverter.GetBytes((char)value)); return;
                    case Shape.String: FeedByte(13); FeedString((string)value); return;
                    case Shape.Enum:
                    {
                        var et = value.GetType();
                        FeedByte(14);
                        FeedString(et.FullName);
                        FeedLong(Enum.GetUnderlyingType(et) == typeof(ulong)
                            ? unchecked((long)Convert.ToUInt64(value))
                            : Convert.ToInt64(value));
                        return;
                    }
                    case Shape.UnityObject: FeedByte(15); FeedObjectRef(value as Object); return;
                    case Shape.LazyReference: FeedByte(16); FeedInt(LazyReferences.Id(value)); return;
                    case Shape.Vector2: FeedByte(17); FeedVec2((Vector2)value); return;
                    case Shape.Vector3: FeedByte(18); FeedVec3((Vector3)value); return;
                    case Shape.Vector4: FeedByte(19); FeedVec4((Vector4)value); return;
                    case Shape.Vector2Int:
                    {
                        var v = (Vector2Int)value;
                        FeedByte(20); FeedInt(v.x); FeedInt(v.y); return;
                    }
                    case Shape.Vector3Int:
                    {
                        var v = (Vector3Int)value;
                        FeedByte(21); FeedInt(v.x); FeedInt(v.y); FeedInt(v.z); return;
                    }
                    case Shape.Quaternion:
                    {
                        var q = (Quaternion)value;
                        FeedByte(22); FeedFloat(q.x); FeedFloat(q.y); FeedFloat(q.z); FeedFloat(q.w); return;
                    }
                    case Shape.Color: FeedByte(23); FeedColor((Color)value); return;
                    case Shape.Color32:
                    {
                        var c = (Color32)value;
                        FeedByte(24); FeedByte(c.r); FeedByte(c.g); FeedByte(c.b); FeedByte(c.a); return;
                    }
                    case Shape.Rect:
                    {
                        var r = (Rect)value;
                        FeedByte(25); FeedFloat(r.x); FeedFloat(r.y); FeedFloat(r.width); FeedFloat(r.height); return;
                    }
                    case Shape.RectInt:
                    {
                        var r = (RectInt)value;
                        FeedByte(26); FeedInt(r.x); FeedInt(r.y); FeedInt(r.width); FeedInt(r.height); return;
                    }
                    case Shape.Bounds:
                    {
                        var b = (Bounds)value;
                        FeedByte(27); FeedVec3(b.center); FeedVec3(b.extents); return;
                    }
                    case Shape.BoundsInt:
                    {
                        var b = (BoundsInt)value;
                        FeedByte(28);
                        FeedInt(b.xMin); FeedInt(b.yMin); FeedInt(b.zMin);
                        FeedInt(b.size.x); FeedInt(b.size.y); FeedInt(b.size.z);
                        return;
                    }
                    case Shape.Matrix4x4:
                    {
                        var m = (Matrix4x4)value;
                        FeedByte(29);
                        for (int i = 0; i < 16; i++) FeedFloat(m[i]);
                        return;
                    }
                    case Shape.LayerMask: FeedByte(30); FeedInt(((LayerMask)value).value); return;
                    case Shape.Hash128: FeedByte(31); FeedString(((Hash128)value).ToString()); return;
                    case Shape.RenderingLayerMask: FeedByte(32); hash.AppendData(BitConverter.GetBytes(((RenderingLayerMask)value).value)); return;
                    case Shape.SphericalHarmonicsL2:
                    {
                        var sh = (UnityEngine.Rendering.SphericalHarmonicsL2)value;
                        FeedByte(33);
                        for (int k = 0; k < UnityEngine.Rendering.SphericalHarmonicsL2.CoefficientCount; k++) FeedFloat(sh[k / 9, k % 9]);
                        return;
                    }
                    case Shape.PropertyName: FeedByte(34); FeedInt(((PropertyName)value).GetHashCode()); return;
                    case Shape.AnimationCurve:
                    {
                        var curve = (AnimationCurve)value;
                        FeedByte(35);
                        FeedInt((int)curve.preWrapMode);
                        FeedInt((int)curve.postWrapMode);
                        var keys = curve.keys;
                        FeedInt(keys.Length);
                        foreach (var k in keys)
                        {
                            FeedFloat(k.time); FeedFloat(k.value);
                            FeedFloat(k.inTangent); FeedFloat(k.outTangent);
                            FeedFloat(k.inWeight); FeedFloat(k.outWeight);
                            FeedInt((int)k.weightedMode);
                        }
                        return;
                    }
                    case Shape.Gradient:
                    {
                        var g = (Gradient)value;
                        FeedByte(36);
                        FeedInt((int)g.mode);
                        FeedInt((int)g.colorSpace);
                        var ckeys = g.colorKeys;
                        FeedInt(ckeys.Length);
                        foreach (var k in ckeys) { FeedColor(k.color); FeedFloat(k.time); }
                        var akeys = g.alphaKeys;
                        FeedInt(akeys.Length);
                        foreach (var k in akeys) { FeedFloat(k.alpha); FeedFloat(k.time); }
                        return;
                    }
                    case Shape.RectOffset:
                    {
                        var r = (RectOffset)value;
                        FeedByte(37);
                        FeedInt(r.left); FeedInt(r.right); FeedInt(r.top); FeedInt(r.bottom);
                        return;
                    }
                    case Shape.Array:
                    case Shape.List:
                    {
                        if (visited.TryGetValue(value, out int seenList)) { FeedByte(38); FeedInt(seenList); return; }
                        int listId = visited.Count;
                        visited[value] = listId;
                        FeedByte(39);
                        FeedInt(listId);
                        if (value is IList list)
                        {
                            FeedInt(list.Count);
                            for (int i = 0; i < list.Count; i++) FeedSerializedValue(list[i], elementShape, Shape.Unsupported);
                        }
                        return;
                    }
                    case Shape.Composite:
                    case Shape.GuiStyleState:
                    case Shape.ManagedReference:
                    {
                        var rt = value.GetType();
                        if (!rt.IsValueType)
                        {
                            if (visited.TryGetValue(value, out int seenObj)) { FeedByte(40); FeedInt(seenObj); return; }
                            int objId = visited.Count;
                            visited[value] = objId;
                            FeedByte(41);
                            FeedInt(objId);
                        }
                        else FeedByte(42);
                        FeedString(rt.FullName);
                        FeedSerializedMembers(value, rt, shape == Shape.GuiStyleState);
                        return;
                    }
                }
            }
            void FeedValue(object value)
            {
                if (value is null) { FeedByte(0); return; }
                if (value is Object uo) { FeedByte(1); FeedObjectRef(uo); return; }
                switch (value)
                {
                    case string s: FeedByte(2); FeedString(s); return;
                    case bool b: FeedByte(3); FeedBool(b); return;
                    case byte b8: FeedByte(4); FeedByte(b8); return;
                    case sbyte sb: FeedByte(5); FeedByte(unchecked((byte)sb)); return;
                    case short i16: FeedByte(6); hash.AppendData(BitConverter.GetBytes(i16)); return;
                    case ushort u16: FeedByte(7); hash.AppendData(BitConverter.GetBytes(u16)); return;
                    case int i32: FeedByte(8); FeedInt(i32); return;
                    case uint u32: FeedByte(9); hash.AppendData(BitConverter.GetBytes(u32)); return;
                    case long i64: FeedByte(10); FeedLong(i64); return;
                    case ulong u64: FeedByte(11); hash.AppendData(BitConverter.GetBytes(u64)); return;
                    case char ch: FeedByte(12); hash.AppendData(BitConverter.GetBytes(ch)); return;
                    case float f: FeedByte(13); FeedFloat(f); return;
                    case double d: FeedByte(14); FeedLong(BitConverter.DoubleToInt64Bits(d)); return;
                    case decimal m:
                        FeedByte(15);
                        foreach (int part in decimal.GetBits(m)) FeedInt(part);
                        return;
                    case IntPtr:
                    case UIntPtr:
                    case Delegate:
                    case Type:
                    case MemberInfo:
                    case Assembly:
                    case Module:
                    case SceneData:
                    case LoadedFile:
                        FeedByte(16);
                        return;
                }
                var type = value.GetType();
                if (IsEngineInternalType(type)) { FeedByte(17); return; }
                if (type.IsEnum)
                {
                    FeedByte(18);
                    FeedString(type.FullName);
                    if (Enum.GetUnderlyingType(type) == typeof(ulong))
                        FeedLong(unchecked((long)Convert.ToUInt64(value)));
                    else
                        FeedLong(Convert.ToInt64(value));
                    return;
                }
                if (!type.IsValueType)
                {
                    if (visited.TryGetValue(value, out int seenId))
                    {
                        FeedByte(21);
                        FeedInt(seenId);
                        return;
                    }
                    int id = visited.Count;
                    visited[value] = id;
                    FeedByte(22);
                    FeedInt(id);
                }
                if (value is Array arr)
                {
                    FeedByte(24);
                    FeedString(type.FullName);
                    FeedInt(arr.Rank);
                    for (int r = 0; r < arr.Rank; r++) FeedInt(arr.GetLength(r));
                    foreach (var item in arr) FeedValue(item);
                    return;
                }
                string ns = type.Namespace;
                if (ns != null && ns.StartsWith("System.Collections", StringComparison.Ordinal))
                {
                    if (value is IList list)
                    {
                        FeedByte(25);
                        FeedString(type.FullName);
                        FeedInt(list.Count);
                        for (int i = 0; i < list.Count; i++) FeedValue(list[i]);
                        return;
                    }
                    if (value is IDictionary dict)
                    {
                        FeedByte(26);
                        FeedString(type.FullName);
                        FeedInt(dict.Count);
                        foreach (DictionaryEntry entry in dict)
                        {
                            FeedValue(entry.Key);
                            FeedValue(entry.Value);
                        }
                        return;
                    }
                }
                FeedByte(27);
                FeedString(type.FullName);
                foreach (var f in SnapshotFields(type)) FeedValue(f.GetValue(value));
            }
            void FeedGameObject(GameObject go)
            {
                FeedString(go.m_Name);
                FeedString(go.m_Tag);
                FeedInt(go.m_Layer);
                FeedBool(go.m_IsActive);
                hash.AppendData(BitConverter.GetBytes(go.m_StaticEditorFlags));
                hash.AppendData(BitConverter.GetBytes(go.m_NavMeshLayer));
                FeedObjectRef(go.m_Icon);
                FeedInt((int)go.hideFlags);
                FeedBool(go.m_PendingDestroy);
            }
            void FeedComponent(Component c)
            {
                var type = c.GetType();
                FeedString(type.FullName);
                FeedString(c.m_Name);
                FeedInt((int)c.hideFlags);
                FeedBool(c.m_PendingDestroy);
                if (c is MonoBehaviour mb)
                {
                    FeedByte(1);
                    FeedBool(mb.m_Enabled);
                    FeedSerializedMembers(mb, type, false);
                    return;
                }
                if (SceneFiles.Writable(type))
                {
                    FeedByte(2);
                    yamlBuffer.Clear();
                    c.WriteSerialized(yamlWriter);
                    FeedString(yamlBuffer.ToString());
                    return;
                }
                FeedByte(3);
                if (c is Renderer r)
                {
                    yamlBuffer.Clear();
                    r.WriteRendererData(yamlWriter);
                    FeedString(yamlBuffer.ToString());
                }
                else if (c is Collider col)
                {
                    yamlBuffer.Clear();
                    col.WriteColliderData(yamlWriter);
                    FeedString(yamlBuffer.ToString());
                }
                foreach (var f in SnapshotFields(type)) FeedValue(f.GetValue(c));
            }
            void Visit(Transform t)
            {
                var go = t.m_GameObject;
                if (go == null || go.m_Destroyed) return;
                FeedLong(scene.FileIds.TryGetValue(go, out long goId) ? goId : -1L);
                FeedGameObject(go);
                FeedInt(go.m_Components.Count);
                foreach (var c in go.m_Components)
                {
                    if (c == null || c.m_Destroyed) { FeedInt(0); continue; }
                    FeedInt(1);
                    FeedLong(scene.FileIds.TryGetValue(c, out long cid) ? cid : -1L);
                    FeedComponent(c);
                }
                FeedInt(t.m_Children.Count);
                foreach (var child in t.m_Children) Visit(child);
            }
            int rootCount = 0;
            foreach (var root in scene.Roots)
            {
                if (root == null || root.m_Destroyed || SceneManagerInternal.KeptBySingleLoad(root)) continue;
                rootCount++;
                Visit(root.m_Transform);
            }
            FeedInt(rootCount);
            FeedObjectRef(scene.LightingSettings);
            return hash.GetHashAndReset();
        }

        /// <summary>Whether an open Edit-mode scene matches its file on disk with no unsaved
        /// in-memory additions, deletions, dirty flag or unmarked state edits, so entering Play
        /// mode with scene reload enabled can destroy its Edit-mode objects and reload it fresh via
        /// <see cref="SceneLoader.BuildPrepared"/>.</summary>
        static bool CanReloadFromFile(SceneData scene)
        {
            if (scene == null || !scene.IsLoaded || scene.IsDirty) return false;
            if (string.IsNullOrEmpty(scene.LoadKey ?? scene.Path)) return false;
            if (scene.EditModeSnapshot == null) return false;
            if (RenderSettings.IsModified(scene)) return false;
            foreach (var pair in scene.FileIds)
            {
                var obj = pair.Key;
                if (obj is null) return false;
                if (obj.m_Destroyed && !MissingScripts.IsMissing(obj)) return false;
            }
            foreach (var root in scene.Roots)
            {
                if (root == null || root.m_Destroyed || SceneManagerInternal.KeptBySingleLoad(root)) continue;
                if (!AllFromFile(root.m_Transform, scene.FileIds)) return false;
            }
            return CryptographicOperations.FixedTimeEquals(scene.EditModeSnapshot, CaptureEditModeSnapshot(scene));
        }

        static bool AllFromFile(Transform t, Dictionary<Object, long> fileIds)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed) return true;
            if (!fileIds.ContainsKey(go)) return false;
            foreach (var c in go.m_Components)
            {
                if (c == null || c.m_Destroyed) continue;
                if (!fileIds.ContainsKey(c)) return false;
            }
            foreach (var child in t.m_Children)
                if (!AllFromFile(child, fileIds)) return false;
            return true;
        }

        /// <summary>All-or-nothing Edit-mode teardown of open scenes before Play mode begins: if
        /// every loaded non-DDOL open scene matches its file on disk and can be re-read, destroys
        /// their Edit-mode objects (sending Edit-mode OnDisable/OnDestroy, matching
        /// tests/projects/scenereloadoff domain), tears down per-scene GI/NavMesh state, keeps
        /// DontSave roots in <see cref="SceneRegistry.Detached"/> and returns the pre-read
        /// documents to build fresh in Play mode. If any open scene cannot reload cleanly, leaves
        /// all open scenes untouched so baked lighting is never partially duplicated.</summary>
        static List<(SceneData Scene, List<YDocument> Documents)> PrepareOpenSceneReloads()
        {
            var eligible = new List<SceneData>();
            foreach (var scene in SceneRegistry.Loaded.ToArray())
            {
                if (SceneRegistry.IsDontDestroyOnLoad(scene) || !scene.IsLoaded) continue;
                if (!CanReloadFromFile(scene)) return null;
                eligible.Add(scene);
            }
            if (eligible.Count == 0) return null;
            var candidates = new List<(SceneData Scene, List<YDocument> Documents)>(eligible.Count);
            foreach (var scene in eligible)
            {
                var documents = SceneLoader.ReadDocumentsForReload(scene);
                if (documents == null) return null;
                candidates.Add((scene, documents));
            }
            foreach (var (scene, _) in candidates)
            {
                SceneNavMesh.SceneUnloaded(scene.Handle.Value);
                RealtimeGI.SceneUnloaded(scene.Handle.Value);
                foreach (var root in scene.Roots.ToArray())
                {
                    if (root == null) continue;
                    if (SceneManagerInternal.KeptBySingleLoad(root))
                        SceneRegistry.MoveToScene(root, SceneRegistry.Detached);
                    else
                        Object.DestroyImmediate(root);
                }
                scene.FileIds.Clear();
                scene.StrippedIds.Clear();
                scene.MissingPrefabErrors = null;
                scene.EditModeSnapshot = null;
            }
            LightmapSettings.Reset();
            return candidates;
        }

        /// <summary>The open scenes play, after the BeforeSceneLoad initializers: cleanly reloaded
        /// file-backed scenes wake as Play-mode loads (<see cref="SceneLoader.ActivateRoots"/>, fresh
        /// runtime ids for prefab instances and positive fileID-ordered ids for scene objects); kept
        /// scenes (<c>reloaded: false</c>) and dirty/untitled/edited open scenes wake their existing
        /// objects in hierarchy order (unmeasured). All scenes are processed (IProcessSceneWithReport,
        /// [PostProcessScene]). <paramref name="reloaded"/>: missing prefabs are reported again and
        /// sceneLoaded follows; kept scenes raise no sceneLoaded and no activeSceneChanged (matches
        /// the Unity 6000.0.71f1 Editor, tests/projects/scenereloadoff; whether a kept scene reports
        /// its missing prefabs again is not measured: it does not). Their objects are no prefab
        /// instances in Play mode (measured for reloaded scenes only).</summary>
        internal static void PlayOpenScenes(bool reloaded, Dictionary<SceneData, IReadOnlyList<GameObject>> reloadedRoots = null)
        {
            s_EditModeStartRoots = null;
            var scenes = SceneRegistry.Loaded.ToArray();
            try
            {
                var keptComponents = new List<Component>();
                foreach (var scene in scenes)
                {
                    if (reloadedRoots != null && reloadedRoots.ContainsKey(scene)) continue;
                    DisabledModules.PruneScene(scene);
                    foreach (var root in scene.Roots.ToArray())
                        if (root != null)
                        {
                            Unlink(root.m_Transform);
                            Collect(root.m_Transform, keptComponents);
                        }
                }
                if (keptComponents.Count != 0) Lifecycle.Activate(keptComponents);
                if (reloadedRoots != null)
                    foreach (var scene in scenes)
                        if (reloadedRoots.TryGetValue(scene, out var roots))
                            SceneLoader.ActivateRoots(roots);
                if (reloaded)
                    foreach (var scene in scenes) SceneLoader.LogMissingPrefabs(scene);
                foreach (var scene in scenes)
                    EditorInitialization.ProcessScene(new Scene(scene.Handle));
            }
            finally
            {
                if (reloadedRoots != null)
                    foreach (var scene in reloadedRoots.Keys)
                        if (SceneRegistry.Loaded.Contains(scene) && scene.LoadingState == Scene.LoadingState.Loading)
                            scene.LoadingState = Scene.LoadingState.Loaded;
            }
            if (!reloaded) return;
            foreach (var scene in scenes)
                SceneManager.Internal_SceneLoaded(new Scene(scene.Handle), SceneManagerInternal.PlayModeEntry);
        }

        static void Unlink(Transform t)
        {
            PrefabLinks.Unlink(t.m_GameObject);
            foreach (var c in t.m_GameObject.m_Components) PrefabLinks.Unlink(c);
            foreach (var child in t.m_Children) Unlink(child);
        }

        static void Collect(Transform t, List<Component> into)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed || !go.m_IsActive) return;
            foreach (var c in go.m_Components)
                if (!c.m_Destroyed) into.Add(c);
            foreach (var child in t.m_Children) Collect(child, into);
        }

        /// <summary>Destroys playing scene roots. Internal detached holders remain available in
        /// Edit mode and are destroyed only when the process shuts down.</summary>
        internal static void DestroyPlayModeObjects(bool destroyDetached = false)
        {
            var scenes = new List<SceneData>(SceneRegistry.Loaded);
            scenes.Add(SceneRegistry.DontDestroyOnLoad);
            if (destroyDetached) scenes.Add(SceneRegistry.Detached);
            foreach (var scene in scenes)
                foreach (var root in scene.Roots.ToArray())
                    if (root != null) Object.DestroyImmediate(root);
        }

        static void ExitPlayMode()
        {
            BeginLeavingPlayMode();
            EditorApplication.Internal_PlayModeStateChanged(PlayModeStateChange.ExitingPlayMode);
            Lifecycle.Broadcast(m => m.OnApplicationQuit, null);
            if (Compat.QuitCallbacksMeasured) Application.Internal_PlayModeQuitting();
            DestroyPlayModeObjects();
            EndLeavingPlayMode();
            SceneRegistry.ResetToUntitled();
            EditorApplication.Internal_PlayModeStateChanged(PlayModeStateChange.EnteredEditMode);
        }

        static bool s_EditModeUpdateRequested;

        internal static void QueuePlayerLoopUpdate() => s_EditModeUpdateRequested = true;

        internal static void RunQueuedEditModeUpdate()
        {
            if (!s_EditModeUpdateRequested) return;
            s_EditModeUpdateRequested = false;
            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            Lifecycle.RunLateUpdate();
        }

        static readonly Dictionary<Type, bool> s_RunsInEditMode = new Dictionary<Type, bool>();

        /// <summary>Whether a script's messages run now: always in Play mode; in Edit mode only
        /// for [ExecuteAlways] and [ExecuteInEditMode] scripts.</summary>
        internal static bool Runs(MonoBehaviour behaviour)
        {
            if (IsPlaying) return true;
            var type = behaviour.GetType();
            lock (s_RunsInEditMode)
            {
                if (!s_RunsInEditMode.TryGetValue(type, out var runs))
                {
                    runs = type.IsDefined(typeof(ExecuteAlways), true) || type.IsDefined(typeof(ExecuteInEditMode), true);
                    s_RunsInEditMode[type] = runs;
                }
                return runs;
            }
        }
    }
}
