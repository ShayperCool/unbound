using System;
using System.Collections.Generic;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Runtime;
using B2Settings = Unbound.Box2D.Common.Settings;
using B2Transform = Unbound.Box2D.Common.Transform;
using Q = Unbound.Runtime.Physics2DQueries;
using Shape = Unbound.Box2D.Collision.Shapes.Shape;
using W = Unbound.Runtime.Physics2DWorld;

namespace UnityEngine
{
    /// <summary>
    /// The global 2D physics settings (ProjectSettings/Physics2DSettings.asset) and queries. The
    /// simulation itself is <see cref="Physics2DWorld"/>.
    /// </summary>
    public partial class Physics2D
    {
        public const int IgnoreRaycastLayer = 4;
        public const int DefaultRaycastLayers = -5;
        public const int AllLayers = -1;
        public const int MaxPolygonShapeVertices = 8;

        // Unity 6000.0's defaults; the project's settings asset overrides them.
        internal static Vector2 s_Gravity = new Vector2(0f, -9.81f);
        internal static int s_VelocityIterations = 8;
        internal static int s_PositionIterations = 3;
        internal static bool s_QueriesHitTriggers = true;
        internal static bool s_QueriesStartInColliders = true;
        internal static bool s_CallbacksOnDisable = true;
        internal static bool s_ReuseCollisionCallbacks = true;
        internal static bool s_AutoSyncTransforms;
        internal static SimulationMode2D s_SimulationMode = SimulationMode2D.FixedUpdate;
        internal static int s_SimulationLayers = -1;
        internal static bool s_UseSubStepping;
        internal static bool s_UseSubStepContacts;
        internal static float s_MinSubStepFPS = 30f;
        internal static int s_MaxSubStepCount = 4;
        internal static float s_BounceThreshold = 1f;
        internal static float s_ContactThreshold;
        internal static float s_MaxLinearCorrection = 0.2f;
        internal static float s_MaxAngularCorrection = 8f;
        internal static float s_MaxTranslationSpeed = 100f;
        internal static float s_MaxRotationSpeed = 360f;
        internal static float s_DefaultContactOffset = 0.01f;
        internal static float s_BaumgarteScale = 0.2f;
        internal static float s_BaumgarteTOIScale = 0.75f;
        internal static float s_TimeToSleep = 0.5f;
        internal static float s_LinearSleepTolerance = 0.01f;
        internal static float s_AngularSleepTolerance = 2f;
        /// <summary>Bit j of entry i: layers i and j collide.</summary>
        internal static readonly int[] s_LayerCollisionMatrix = NewMatrix();
        static PhysicsMaterial2D s_DefaultMaterial;
        static ObjectRef s_DefaultMaterialRef;
        static bool s_DefaultMaterialResolved = true;
        static bool s_SettingsLoaded;

        static int[] NewMatrix()
        {
            var m = new int[32];
            for (int i = 0; i < 32; i++) m[i] = -1;
            return m;
        }

        // ------------------------------------------------------------------ settings

        /// <summary>Reads ProjectSettings/Physics2DSettings.asset once (when the native side is there).</summary>
        internal static void EnsureSettings()
        {
            if (s_SettingsLoaded) return;
            s_SettingsLoaded = true;
            try
            {
                if (Native.IsReady && !string.IsNullOrEmpty(ProjectInfo.ProjectPath))
                {
                    var path = System.IO.Path.Combine(ProjectInfo.ProjectPath, "ProjectSettings", "Physics2DSettings.asset");
                    if (System.IO.File.Exists(path))
                        foreach (var doc in Native.LoadDocuments(path))
                            if (doc.ClassId == 19) ReadSettings(doc.Body);
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading Physics2DSettings: {e.Message}");
            }
            ApplyTuning();
        }

        /// <summary>The fields of a Physics2DSettings document (older names where Unity renamed them).
        /// A setting the document lacks keeps its default, except autoSyncTransforms: a settings asset
        /// written before the setting existed always synced, and Unity keeps that for such projects.</summary>
        internal static void ReadSettings(YNode body)
        {
            var g = body.Get("m_Gravity");
            if (g != null) s_Gravity = body.Vector2("m_Gravity");
            s_VelocityIterations = body.Int("m_VelocityIterations", s_VelocityIterations);
            s_PositionIterations = body.Int("m_PositionIterations", s_PositionIterations);
            s_BounceThreshold = body.Float("m_BounceThreshold", body.Float("m_VelocityThreshold", s_BounceThreshold));
            s_ContactThreshold = body.Float("m_ContactThreshold", s_ContactThreshold);
            s_MaxLinearCorrection = body.Float("m_MaxLinearCorrection", s_MaxLinearCorrection);
            s_MaxAngularCorrection = body.Float("m_MaxAngularCorrection", s_MaxAngularCorrection);
            s_MaxTranslationSpeed = body.Float("m_MaxTranslationSpeed", s_MaxTranslationSpeed);
            s_MaxRotationSpeed = body.Float("m_MaxRotationSpeed", s_MaxRotationSpeed);
            s_BaumgarteScale = body.Float("m_BaumgarteScale", s_BaumgarteScale);
            s_BaumgarteTOIScale = body.Float("m_BaumgarteTimeOfImpactScale", s_BaumgarteTOIScale);
            s_TimeToSleep = body.Float("m_TimeToSleep", s_TimeToSleep);
            s_LinearSleepTolerance = body.Float("m_LinearSleepTolerance", s_LinearSleepTolerance);
            s_AngularSleepTolerance = body.Float("m_AngularSleepTolerance", s_AngularSleepTolerance);
            s_DefaultContactOffset = body.Float("m_DefaultContactOffset", s_DefaultContactOffset);
            s_QueriesHitTriggers = body.Bool("m_QueriesHitTriggers", body.Bool("m_RaycastsHitTriggers", s_QueriesHitTriggers));
            s_QueriesStartInColliders = body.Bool("m_QueriesStartInColliders", body.Bool("m_RaycastsStartInColliders", s_QueriesStartInColliders));
            s_CallbacksOnDisable = body.Bool("m_CallbacksOnDisable", s_CallbacksOnDisable);
            s_ReuseCollisionCallbacks = body.Bool("m_ReuseCollisionCallbacks", false);
            s_AutoSyncTransforms = body.Bool("m_AutoSyncTransforms", true);
            if (body.Get("m_SimulationMode") != null) s_SimulationMode = (SimulationMode2D)body.Int("m_SimulationMode");
            else if (body.Get("m_AutoSimulation") != null) s_SimulationMode = body.Bool("m_AutoSimulation", true) ? SimulationMode2D.FixedUpdate : SimulationMode2D.Script;
            if (body.Get("m_SimulationLayers") != null) s_SimulationLayers = Collider2D.ReadMask(body, "m_SimulationLayers", -1);
            s_UseSubStepping = body.Bool("m_UseSubStepping", s_UseSubStepping);
            s_UseSubStepContacts = body.Bool("m_UseSubStepContacts", s_UseSubStepContacts);
            s_MinSubStepFPS = body.Float("m_MinSubStepFPS", s_MinSubStepFPS);
            s_MaxSubStepCount = body.Int("m_MaxSubStepCount", s_MaxSubStepCount);
            var matrix = body.Str("m_LayerCollisionMatrix");
            if (matrix.Length >= 8)
            {
                for (int i = 0; i < 32 && (i + 1) * 8 <= matrix.Length; i++)
                {
                    // Little-endian 32-bit words, as Unity writes the array's bytes.
                    uint word = 0;
                    for (int b = 0; b < 4; b++)
                        word |= (uint)Convert.ToByte(matrix.Substring(i * 8 + b * 2, 2), 16) << (8 * b);
                    s_LayerCollisionMatrix[i] = unchecked((int)word);
                }
            }
            s_DefaultMaterialRef = body.Ref("m_DefaultMaterial");
            s_DefaultMaterialResolved = s_DefaultMaterialRef.IsNull;
            s_DefaultMaterial = null;
        }

        /// <summary>Box2D's tuning values from the settings.</summary>
        internal static void ApplyTuning()
        {
            bool measured = Compat.Physics2DSimulationMeasured;
            float offset = measured
                ? Mathf.Clamp(s_DefaultContactOffset, 0.0001f, 1.0f)
                : Mathf.Max(0.0001f, s_DefaultContactOffset);
            if (measured) s_DefaultContactOffset = offset;
            B2Settings.PolygonRadius = offset;
            // Unity 6000.0 keeps Box2D's linear slop constant while defaultContactOffset tunes polygon skin.
            B2Settings.LinearSlop = measured ? 0.005f : offset * 0.5f;
            B2Settings.VelocityThreshold = Mathf.Max(0f, s_BounceThreshold);
            B2Settings.MaxLinearCorrection = Mathf.Max(0.0001f, s_MaxLinearCorrection);
            B2Settings.MaxAngularCorrection = Mathf.Max(0.0001f, s_MaxAngularCorrection) * Mathf.Deg2Rad;
            // Unity's limits are per simulation step.
            B2Settings.SetMaxMotion(Mathf.Max(0.0001f, s_MaxTranslationSpeed), Mathf.Max(0.0001f, s_MaxRotationSpeed) * Mathf.Deg2Rad);
            B2Settings.Baumgarte = Mathf.Max(0f, s_BaumgarteScale);
            B2Settings.ToiBaumgarte = Mathf.Max(0f, s_BaumgarteTOIScale);
            B2Settings.TimeToSleep = Mathf.Max(0f, s_TimeToSleep);
            B2Settings.LinearSleepTolerance = Mathf.Max(0f, s_LinearSleepTolerance);
            B2Settings.AngularSleepTolerance = Mathf.Max(0f, s_AngularSleepTolerance) * Mathf.Deg2Rad;
        }

        /// <summary>The material a collider's shapes use: its own, its rigidbody's, or the default.</summary>
        internal static PhysicsMaterial2D MaterialOf(Collider2D c)
        {
            if (c == null) return DefaultMaterial;
            if (c.m_Material != null) return c.m_Material;
            var rb = c.m_Registered ? c.m_AttachedBody : null;
            if (rb != null && rb.m_Material != null) return rb.m_Material;
            return DefaultMaterial;
        }

        static PhysicsMaterial2D DefaultMaterial
        {
            get
            {
                if (!s_DefaultMaterialResolved)
                {
                    s_DefaultMaterialResolved = true;
                    try
                    {
                        if (Native.IsReady)
                            s_DefaultMaterial = AssetDatabaseRuntime.Load(s_DefaultMaterialRef.Guid, s_DefaultMaterialRef.FileId, typeof(PhysicsMaterial2D)) as PhysicsMaterial2D;
                    }
                    catch (Exception e)
                    {
                        Debug.LogWarning($"Unbound: the default 2D physics material: {e.Message}");
                    }
                }
                return s_DefaultMaterial;
            }
        }

        internal static float CombineFriction(Collider2D a, float frictionA, Collider2D b, float frictionB) =>
            PhysicsMaterial2D.GetCombinedValues(frictionA, frictionB, a != null ? a.m_EffectiveFrictionCombine : PhysicsMaterialCombine2D.Mean, b != null ? b.m_EffectiveFrictionCombine : PhysicsMaterialCombine2D.Mean);

        internal static float CombineBounciness(Collider2D a, float bouncinessA, Collider2D b, float bouncinessB) =>
            PhysicsMaterial2D.GetCombinedValues(bouncinessA, bouncinessB, a != null ? a.m_EffectiveBounceCombine : PhysicsMaterialCombine2D.Maximum, b != null ? b.m_EffectiveBounceCombine : PhysicsMaterialCombine2D.Maximum);

        /// <summary>The filter of a collider's or rigidbody's casts without one: the layers its own
        /// layer collides with.</summary>
        internal static ContactFilter2D DefaultCastFilter(GameObject go)
        {
            var filter = new ContactFilter2D().NoFilter();
            filter.useTriggers = s_QueriesHitTriggers;
            if (go != null) filter.SetLayerMask(GetLayerCollisionMask(go.m_Layer));
            return filter;
        }

        [Unbound.EditorFaithful("handle 0 is the default 2D physics scene (PhysicsScene2D.IsValid answers so)")]
        public static PhysicsScene2D defaultPhysicsScene => default;

        public static int velocityIterations
        {
            get { EnsureSettings(); return s_VelocityIterations; }
            set { EnsureSettings(); s_VelocityIterations = Math.Max(1, value); }
        }

        public static int positionIterations
        {
            get { EnsureSettings(); return s_PositionIterations; }
            set { EnsureSettings(); s_PositionIterations = Math.Max(1, value); }
        }

        public static Vector2 gravity
        {
            get { EnsureSettings(); return s_Gravity; }
            set
            {
                EnsureSettings();
                s_Gravity = value;
                // Sleeping bodies notice a new gravity.
                W.WakeAll();
            }
        }

        public static bool queriesHitTriggers { get { EnsureSettings(); return s_QueriesHitTriggers; } set { EnsureSettings(); s_QueriesHitTriggers = value; } }
        public static bool queriesStartInColliders { get { EnsureSettings(); return s_QueriesStartInColliders; } set { EnsureSettings(); s_QueriesStartInColliders = value; } }
        public static bool callbacksOnDisable { get { EnsureSettings(); return s_CallbacksOnDisable; } set { EnsureSettings(); s_CallbacksOnDisable = value; } }
        public static bool reuseCollisionCallbacks { get { EnsureSettings(); return s_ReuseCollisionCallbacks; } set { EnsureSettings(); s_ReuseCollisionCallbacks = value; } }
        public static bool autoSyncTransforms { get { EnsureSettings(); return s_AutoSyncTransforms; } set { EnsureSettings(); s_AutoSyncTransforms = value; } }
        public static SimulationMode2D simulationMode { get { EnsureSettings(); return s_SimulationMode; } set { EnsureSettings(); s_SimulationMode = value; } }
        public static LayerMask simulationLayers { get { EnsureSettings(); return s_SimulationLayers; } set { EnsureSettings(); s_SimulationLayers = value; } }
        public static bool useSubStepping { get { EnsureSettings(); return s_UseSubStepping; } set { EnsureSettings(); s_UseSubStepping = value; } }
        public static bool useSubStepContacts { get { EnsureSettings(); return s_UseSubStepContacts; } set { EnsureSettings(); s_UseSubStepContacts = value; } }
        public static float minSubStepFPS { get { EnsureSettings(); return s_MinSubStepFPS; } set { EnsureSettings(); s_MinSubStepFPS = Mathf.Max(1f, value); } }
        public static int maxSubStepCount { get { EnsureSettings(); return s_MaxSubStepCount; } set { EnsureSettings(); s_MaxSubStepCount = Math.Max(1, value); } }
        public static float bounceThreshold { get { EnsureSettings(); return s_BounceThreshold; } set { EnsureSettings(); s_BounceThreshold = Mathf.Max(0f, value); ApplyTuning(); } }
        public static float contactThreshold { get { EnsureSettings(); return s_ContactThreshold; } set { EnsureSettings(); s_ContactThreshold = Mathf.Max(0f, value); } }
        public static float maxLinearCorrection { get { EnsureSettings(); return s_MaxLinearCorrection; } set { EnsureSettings(); s_MaxLinearCorrection = Mathf.Max(0.0001f, value); ApplyTuning(); } }
        public static float maxAngularCorrection { get { EnsureSettings(); return s_MaxAngularCorrection; } set { EnsureSettings(); s_MaxAngularCorrection = Mathf.Max(0.0001f, value); ApplyTuning(); } }
        public static float maxTranslationSpeed { get { EnsureSettings(); return s_MaxTranslationSpeed; } set { EnsureSettings(); s_MaxTranslationSpeed = Mathf.Max(0.0001f, value); ApplyTuning(); } }
        public static float maxRotationSpeed { get { EnsureSettings(); return s_MaxRotationSpeed; } set { EnsureSettings(); s_MaxRotationSpeed = Mathf.Max(0.0001f, value); ApplyTuning(); } }
        public static float defaultContactOffset
        {
            get { EnsureSettings(); return s_DefaultContactOffset; }
            set
            {
                EnsureSettings();
                s_DefaultContactOffset = Compat.Physics2DSimulationMeasured
                    ? Mathf.Clamp(value, 0.0001f, 1.0f)
                    : Mathf.Max(0.0001f, value);
                ApplyTuning();
            }
        }
        public static float baumgarteScale { get { EnsureSettings(); return s_BaumgarteScale; } set { EnsureSettings(); s_BaumgarteScale = Mathf.Max(0f, value); ApplyTuning(); } }
        public static float baumgarteTOIScale { get { EnsureSettings(); return s_BaumgarteTOIScale; } set { EnsureSettings(); s_BaumgarteTOIScale = Mathf.Max(0f, value); ApplyTuning(); } }
        public static float timeToSleep { get { EnsureSettings(); return s_TimeToSleep; } set { EnsureSettings(); s_TimeToSleep = Mathf.Max(0f, value); ApplyTuning(); } }
        public static float linearSleepTolerance { get { EnsureSettings(); return s_LinearSleepTolerance; } set { EnsureSettings(); s_LinearSleepTolerance = Mathf.Max(0f, value); ApplyTuning(); } }
        public static float angularSleepTolerance { get { EnsureSettings(); return s_AngularSleepTolerance; } set { EnsureSettings(); s_AngularSleepTolerance = Mathf.Max(0f, value); ApplyTuning(); } }

        [global::System.@ObsoleteAttribute("Physics2D.raycastsHitTriggers is deprecated. Use Physics2D.queriesHitTriggers instead. (UnityUpgradable) -> queriesHitTriggers", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static bool raycastsHitTriggers { get => queriesHitTriggers; set => queriesHitTriggers = value; }
        [global::System.@ObsoleteAttribute("Physics2D.raycastsStartInColliders is deprecated. Use Physics2D.queriesStartInColliders instead. (UnityUpgradable) -> queriesStartInColliders", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static bool raycastsStartInColliders { get => queriesStartInColliders; set => queriesStartInColliders = value; }
        [global::System.@ObsoleteAttribute("Physics2D.velocityThreshold is deprecated. Use Physics2D.bounceThreshold instead. (UnityUpgradable) -> bounceThreshold", true)] public static float velocityThreshold { get => bounceThreshold; set => bounceThreshold = value; }
        [global::System.@ObsoleteAttribute("Physics2D.autoSimulation is deprecated. Use Physics2D.simulationMode instead.", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static bool autoSimulation
        {
            get { EnsureSettings(); return s_SimulationMode != SimulationMode2D.Script; }
            set { EnsureSettings(); s_SimulationMode = value ? SimulationMode2D.FixedUpdate : SimulationMode2D.Script; }
        }

        // ------------------------------------------------------------------ simulation

        public static bool Simulate(float deltaTime) => Simulate(deltaTime, AllLayers);

        public static bool Simulate(float deltaTime, int simulationLayers = -1)
        {
            W.EnsureRegistered();
            return W.Simulate(deltaTime, simulationLayers, fromLoop: false);
        }

        public static void SyncTransforms() => W.SyncTransforms();

        // ------------------------------------------------------------------ collision filtering

        public static void IgnoreCollision(Collider2D collider1, Collider2D collider2) => IgnoreCollision(collider1, collider2, true);

        public static void IgnoreCollision(Collider2D collider1, Collider2D collider2, bool ignore)
        {
            if (collider1 == null) throw new ArgumentNullException(nameof(collider1));
            if (collider2 == null) throw new ArgumentNullException(nameof(collider2));
            if (!collider1.m_Registered || !collider2.m_Registered)
            {
                Debug.LogWarning("Physics2D.IgnoreCollision needs both colliders to be active and enabled.", collider1);
                return;
            }
            W.SetIgnored(collider1, collider2, ignore);
        }

        public static bool GetIgnoreCollision(Collider2D collider1, Collider2D collider2)
        {
            if (collider1 == null) throw new ArgumentNullException(nameof(collider1));
            if (collider2 == null) throw new ArgumentNullException(nameof(collider2));
            return W.IsIgnored(collider1, collider2);
        }

        public static void IgnoreLayerCollision(int layer1, int layer2) => IgnoreLayerCollision(layer1, layer2, true);

        public static void IgnoreLayerCollision(int layer1, int layer2, bool ignore)
        {
            if (layer1 < 0 || layer1 > 31) throw new ArgumentOutOfRangeException(nameof(layer1), "layer1 is out of range. Layer numbers must be in the range 0 to 31.");
            if (layer2 < 0 || layer2 > 31) throw new ArgumentOutOfRangeException(nameof(layer2), "layer2 is out of range. Layer numbers must be in the range 0 to 31.");
            EnsureSettings();
            if (ignore)
            {
                s_LayerCollisionMatrix[layer1] &= ~(1 << layer2);
                s_LayerCollisionMatrix[layer2] &= ~(1 << layer1);
            }
            else
            {
                s_LayerCollisionMatrix[layer1] |= 1 << layer2;
                s_LayerCollisionMatrix[layer2] |= 1 << layer1;
            }
            W.Flush();
            W.RefilterAll();
        }

        public static bool GetIgnoreLayerCollision(int layer1, int layer2)
        {
            if (layer1 < 0 || layer1 > 31) throw new ArgumentOutOfRangeException(nameof(layer1), "layer1 is out of range. Layer numbers must be in the range 0 to 31.");
            if (layer2 < 0 || layer2 > 31) throw new ArgumentOutOfRangeException(nameof(layer2), "layer2 is out of range. Layer numbers must be in the range 0 to 31.");
            EnsureSettings();
            return (s_LayerCollisionMatrix[layer1] & (1 << layer2)) == 0;
        }

        public static void SetLayerCollisionMask(int layer, int layerMask)
        {
            if (layer < 0 || layer > 31) throw new ArgumentOutOfRangeException(nameof(layer), "layer is out of range. Layer numbers must be in the range 0 to 31.");
            EnsureSettings();
            for (int other = 0; other < 32; other++)
            {
                bool collide = (layerMask & (1 << other)) != 0;
                if (collide)
                {
                    s_LayerCollisionMatrix[layer] |= 1 << other;
                    s_LayerCollisionMatrix[other] |= 1 << layer;
                }
                else
                {
                    s_LayerCollisionMatrix[layer] &= ~(1 << other);
                    s_LayerCollisionMatrix[other] &= ~(1 << layer);
                }
            }
            W.Flush();
            W.RefilterAll();
        }

        public static int GetLayerCollisionMask(int layer)
        {
            if (layer < 0 || layer > 31) throw new ArgumentOutOfRangeException(nameof(layer), "layer is out of range. Layer numbers must be in the range 0 to 31.");
            EnsureSettings();
            return s_LayerCollisionMatrix[layer];
        }

        // ------------------------------------------------------------------ contacts

        [ThreadStatic] static Stack<List<ContactPoint2D>> s_ContactScratchPool;
        [ThreadStatic] static Stack<HashSet<Collider2D>> s_ColliderSeenPool;

        static List<ContactPoint2D> RentContactScratch()
        {
            var pool = s_ContactScratchPool;
            if (pool != null && pool.Count > 0) return pool.Pop();
            return new List<ContactPoint2D>(4);
        }

        static void ReturnContactScratch(List<ContactPoint2D> list)
        {
            list.Clear();
            var pool = s_ContactScratchPool ??= new Stack<List<ContactPoint2D>>(4);
            if (pool.Count < 8) pool.Push(list);
        }

        static HashSet<Collider2D> RentColliderSeen()
        {
            var pool = s_ColliderSeenPool;
            if (pool != null && pool.Count > 0) return pool.Pop();
            return new HashSet<Collider2D>(Q.ReferenceComparer.Instance);
        }

        static void ReturnColliderSeen(HashSet<Collider2D> set)
        {
            set.Clear();
            var pool = s_ColliderSeenPool ??= new Stack<HashSet<Collider2D>>(4);
            if (pool.Count < 8) pool.Push(set);
        }

        internal static void ClearCaches()
        {
            s_ContactScratchPool = null;
            s_ColliderSeenPool = null;
        }

        static bool PairPasses(W.Pair pair, Collider2D self, ContactFilter2D filter, bool requireEnabled = false)
        {
            var other = ReferenceEquals(pair.A, self) ? pair.B : pair.A;
            if (other == null || other.m_Destroyed) return false;
            if (requireEnabled && !W.HasEnabledContact(self, other)) return false;
            if (pair.IsTrigger && !filter.useTriggers) return false;
            if (filter.IsFilteringLayerMask(other.m_GameObject) || filter.IsFilteringDepth(other.m_GameObject)) return false;
            if (filter.useNormalAngle && !pair.IsTrigger)
            {
                var points = RentContactScratch();
                try
                {
                    W.CollectContacts(self, other, points);
                    for (int i = 0; i < points.Count; i++)
                    {
                        var p = points[i];
                        if ((!requireEnabled || p.enabled) && !filter.IsFilteringNormalAngle(p.normal)) return true;
                    }
                    return false;
                }
                finally { ReturnContactScratch(points); }
            }
            return true;
        }

        public static bool IsTouching(Collider2D collider1, Collider2D collider2)
        {
            if (collider1 == null) throw new ArgumentNullException(nameof(collider1));
            if (collider2 == null) throw new ArgumentNullException(nameof(collider2));
            var pair = W.FindPair(collider1, collider2);
            return pair != null && pair.Touching > 0 && W.HasEnabledContact(collider1, collider2);
        }

        public static bool IsTouching(Collider2D collider1, Collider2D collider2, ContactFilter2D contactFilter)
        {
            if (collider1 == null || collider2 == null) return false;
            var pair = W.FindPair(collider1, collider2);
            return pair != null && pair.Touching > 0 && PairPasses(pair, collider1, contactFilter, requireEnabled: true);
        }

        public static bool IsTouching(Collider2D collider, ContactFilter2D contactFilter)
        {
            if (collider == null) return false;
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null) return false;
            for (int i = 0; i < pairs.Count; i++)
            {
                var pair = pairs[i];
                if (pair.Touching > 0 && (ReferenceEquals(pair.A, collider) || ReferenceEquals(pair.B, collider))
                    && PairPasses(pair, collider, contactFilter, requireEnabled: true))
                    return true;
            }
            return false;
        }

        public static bool IsTouchingLayers(Collider2D collider) => IsTouchingLayers(collider, AllLayers);

        public static bool IsTouchingLayers(Collider2D collider, int layerMask)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null) return false;
            for (int i = 0; i < pairs.Count; i++)
            {
                var pair = pairs[i];
                if (pair.Touching <= 0) continue;
                Collider2D other;
                if (ReferenceEquals(pair.A, collider)) other = pair.B;
                else if (ReferenceEquals(pair.B, collider)) other = pair.A;
                else continue;
                if (other != null && !other.m_Destroyed && (layerMask & (1 << other.m_GameObject.m_Layer)) != 0 && W.HasEnabledContact(collider, other)) return true;
            }
            return false;
        }

        static int GetColliderContacts(Collider2D collider, Collider2D only, ContactFilter2D filter, ContactPoint2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            if (collider == null || results.Length == 0) return 0;
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null || pairs.Count == 0) return 0;
            var points = RentContactScratch();
            try
            {
                int written = 0;
                int limit = results.Length;
                for (int i = 0; i < pairs.Count && written < limit; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0 || pair.IsTrigger) continue;
                    Collider2D other;
                    if (ReferenceEquals(pair.A, collider)) other = pair.B;
                    else if (ReferenceEquals(pair.B, collider)) other = pair.A;
                    else continue;
                    if (only != null && !ReferenceEquals(other, only)) continue;
                    if (!PairPasses(pair, collider, filter)) continue;
                    points.Clear();
                    W.CollectContacts(collider, other, points);
                    for (int j = 0; j < points.Count && written < limit; j++)
                    {
                        var p = points[j];
                        if (!filter.IsFilteringNormalAngle(p.normal)) results[written++] = p;
                    }
                }
                return written;
            }
            finally { ReturnContactScratch(points); }
        }

        static int GetColliderContacts(Collider2D collider, Collider2D only, ContactFilter2D filter, List<ContactPoint2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            results.Clear();
            if (collider == null) return 0;
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null || pairs.Count == 0) return 0;
            var points = RentContactScratch();
            try
            {
                for (int i = 0; i < pairs.Count; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0 || pair.IsTrigger) continue;
                    Collider2D other;
                    if (ReferenceEquals(pair.A, collider)) other = pair.B;
                    else if (ReferenceEquals(pair.B, collider)) other = pair.A;
                    else continue;
                    if (only != null && !ReferenceEquals(other, only)) continue;
                    if (!PairPasses(pair, collider, filter)) continue;
                    points.Clear();
                    W.CollectContacts(collider, other, points);
                    for (int j = 0; j < points.Count; j++)
                    {
                        var p = points[j];
                        if (!filter.IsFilteringNormalAngle(p.normal)) results.Add(p);
                    }
                }
                return results.Count;
            }
            finally { ReturnContactScratch(points); }
        }

        static int GetColliderContactColliders(Collider2D collider, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            if (collider == null || results.Length == 0) return 0;
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null || pairs.Count == 0) return 0;
            var seen = RentColliderSeen();
            try
            {
                int written = 0;
                int limit = results.Length;
                for (int i = 0; i < pairs.Count && written < limit; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0) continue;
                    Collider2D other;
                    if (ReferenceEquals(pair.A, collider)) other = pair.B;
                    else if (ReferenceEquals(pair.B, collider)) other = pair.A;
                    else continue;
                    if (!PairPasses(pair, collider, filter)) continue;
                    if (!pair.IsTrigger && !W.HasContactPoints(collider, other)) continue;
                    if (seen.Add(other)) results[written++] = other;
                }
                return written;
            }
            finally { ReturnColliderSeen(seen); }
        }

        static int GetColliderContactColliders(Collider2D collider, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            results.Clear();
            if (collider == null) return 0;
            var pairs = W.ContactPairsOf(collider);
            if (pairs == null || pairs.Count == 0) return 0;
            var seen = RentColliderSeen();
            try
            {
                for (int i = 0; i < pairs.Count; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0) continue;
                    Collider2D other;
                    if (ReferenceEquals(pair.A, collider)) other = pair.B;
                    else if (ReferenceEquals(pair.B, collider)) other = pair.A;
                    else continue;
                    if (!PairPasses(pair, collider, filter)) continue;
                    if (!pair.IsTrigger && !W.HasContactPoints(collider, other)) continue;
                    if (seen.Add(other)) results.Add(other);
                }
                return results.Count;
            }
            finally { ReturnColliderSeen(seen); }
        }

        static int GetBodyContacts(Rigidbody2D rigidbody, ContactFilter2D filter, ContactPoint2D[] results)
        {
            if (rigidbody == null) throw new ArgumentNullException(nameof(rigidbody));
            if (results == null) throw new ArgumentNullException(nameof(results));
            W.Flush();
            if (results.Length == 0) return 0;
            var pairs = W.ContactPairsOf(rigidbody);
            if (pairs == null || pairs.Count == 0) return 0;
            var points = RentContactScratch();
            try
            {
                int written = 0;
                int limit = results.Length;
                for (int i = 0; i < pairs.Count && written < limit; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0 || pair.IsTrigger) continue;
                    Collider2D self, other;
                    if (ReferenceEquals(pair.A.m_AttachedBody, rigidbody)) { self = pair.A; other = pair.B; }
                    else if (ReferenceEquals(pair.B.m_AttachedBody, rigidbody)) { self = pair.B; other = pair.A; }
                    else continue;
                    if (!PairPasses(pair, self, filter)) continue;
                    points.Clear();
                    W.CollectContacts(self, other, points);
                    for (int j = 0; j < points.Count && written < limit; j++)
                    {
                        var p = points[j];
                        if (!filter.IsFilteringNormalAngle(p.normal)) results[written++] = p;
                    }
                }
                return written;
            }
            finally { ReturnContactScratch(points); }
        }

        static int GetBodyContacts(Rigidbody2D rigidbody, ContactFilter2D filter, List<ContactPoint2D> results)
        {
            if (rigidbody == null) throw new ArgumentNullException(nameof(rigidbody));
            if (results == null) throw new ArgumentNullException(nameof(results));
            W.Flush();
            results.Clear();
            var pairs = W.ContactPairsOf(rigidbody);
            if (pairs == null || pairs.Count == 0) return 0;
            var points = RentContactScratch();
            try
            {
                for (int i = 0; i < pairs.Count; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0 || pair.IsTrigger) continue;
                    Collider2D self, other;
                    if (ReferenceEquals(pair.A.m_AttachedBody, rigidbody)) { self = pair.A; other = pair.B; }
                    else if (ReferenceEquals(pair.B.m_AttachedBody, rigidbody)) { self = pair.B; other = pair.A; }
                    else continue;
                    if (!PairPasses(pair, self, filter)) continue;
                    points.Clear();
                    W.CollectContacts(self, other, points);
                    for (int j = 0; j < points.Count; j++)
                    {
                        var p = points[j];
                        if (!filter.IsFilteringNormalAngle(p.normal)) results.Add(p);
                    }
                }
                return results.Count;
            }
            finally { ReturnContactScratch(points); }
        }

        static int GetBodyContactColliders(Rigidbody2D rigidbody, ContactFilter2D filter, Collider2D[] results)
        {
            if (rigidbody == null) throw new ArgumentNullException(nameof(rigidbody));
            if (results == null) throw new ArgumentNullException(nameof(results));
            W.Flush();
            if (results.Length == 0) return 0;
            var pairs = W.ContactPairsOf(rigidbody);
            if (pairs == null || pairs.Count == 0) return 0;
            var seen = RentColliderSeen();
            try
            {
                int written = 0;
                int limit = results.Length;
                for (int i = 0; i < pairs.Count && written < limit; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0) continue;
                    Collider2D self, other;
                    if (ReferenceEquals(pair.A.m_AttachedBody, rigidbody)) { self = pair.A; other = pair.B; }
                    else if (ReferenceEquals(pair.B.m_AttachedBody, rigidbody)) { self = pair.B; other = pair.A; }
                    else continue;
                    if (!PairPasses(pair, self, filter)) continue;
                    if (!pair.IsTrigger && !W.HasContactPoints(self, other)) continue;
                    if (seen.Add(other)) results[written++] = other;
                }
                return written;
            }
            finally { ReturnColliderSeen(seen); }
        }

        static int GetBodyContactColliders(Rigidbody2D rigidbody, ContactFilter2D filter, List<Collider2D> results)
        {
            if (rigidbody == null) throw new ArgumentNullException(nameof(rigidbody));
            if (results == null) throw new ArgumentNullException(nameof(results));
            W.Flush();
            results.Clear();
            var pairs = W.ContactPairsOf(rigidbody);
            if (pairs == null || pairs.Count == 0) return 0;
            var seen = RentColliderSeen();
            try
            {
                for (int i = 0; i < pairs.Count; i++)
                {
                    var pair = pairs[i];
                    if (pair.Touching <= 0) continue;
                    Collider2D self, other;
                    if (ReferenceEquals(pair.A.m_AttachedBody, rigidbody)) { self = pair.A; other = pair.B; }
                    else if (ReferenceEquals(pair.B.m_AttachedBody, rigidbody)) { self = pair.B; other = pair.A; }
                    else continue;
                    if (!PairPasses(pair, self, filter)) continue;
                    if (!pair.IsTrigger && !W.HasContactPoints(self, other)) continue;
                    if (seen.Add(other)) results.Add(other);
                }
                return results.Count;
            }
            finally { ReturnColliderSeen(seen); }
        }

        static IEnumerable<Collider2D> Attached(Rigidbody2D rigidbody)
        {
            if (rigidbody == null) throw new ArgumentNullException(nameof(rigidbody));
            return rigidbody.AttachedColliders(true);
        }

        public static int GetContacts(Collider2D collider1, Collider2D collider2, ContactFilter2D contactFilter, ContactPoint2D[] contacts)
        {
            if (contacts == null) throw new ArgumentNullException(nameof(contacts));
            if (collider1 == null || collider2 == null) return 0;
            return GetColliderContacts(collider1, collider2, contactFilter, contacts);
        }
        public static int GetContacts(Collider2D collider, ContactPoint2D[] contacts) => GetContacts(collider, new ContactFilter2D().NoFilter(), contacts);
        public static int GetContacts(Collider2D collider, ContactFilter2D contactFilter, ContactPoint2D[] contacts) => GetColliderContacts(collider, null, contactFilter, contacts);
        public static int GetContacts(Collider2D collider, Collider2D[] colliders) => GetContacts(collider, new ContactFilter2D().NoFilter(), colliders);
        public static int GetContacts(Collider2D collider, ContactFilter2D contactFilter, Collider2D[] colliders) => GetColliderContactColliders(collider, contactFilter, colliders);
        public static int GetContacts(Rigidbody2D rigidbody, ContactPoint2D[] contacts) => GetContacts(rigidbody, new ContactFilter2D().NoFilter(), contacts);
        public static int GetContacts(Rigidbody2D rigidbody, ContactFilter2D contactFilter, ContactPoint2D[] contacts) => GetBodyContacts(rigidbody, contactFilter, contacts);
        public static int GetContacts(Rigidbody2D rigidbody, Collider2D[] colliders) => GetContacts(rigidbody, new ContactFilter2D().NoFilter(), colliders);
        public static int GetContacts(Rigidbody2D rigidbody, ContactFilter2D contactFilter, Collider2D[] colliders) => GetBodyContactColliders(rigidbody, contactFilter, colliders);
        public static int GetContacts(Collider2D collider1, Collider2D collider2, ContactFilter2D contactFilter, List<ContactPoint2D> contacts)
        {
            if (contacts == null) throw new ArgumentNullException(nameof(contacts));
            contacts.Clear();
            if (collider1 == null || collider2 == null) return 0;
            return GetColliderContacts(collider1, collider2, contactFilter, contacts);
        }
        public static int GetContacts(Collider2D collider, List<ContactPoint2D> contacts) => GetContacts(collider, new ContactFilter2D().NoFilter(), contacts);
        public static int GetContacts(Collider2D collider, ContactFilter2D contactFilter, List<ContactPoint2D> contacts) => GetColliderContacts(collider, null, contactFilter, contacts);
        public static int GetContacts(Collider2D collider, List<Collider2D> colliders) => GetContacts(collider, new ContactFilter2D().NoFilter(), colliders);
        public static int GetContacts(Collider2D collider, ContactFilter2D contactFilter, List<Collider2D> colliders) => GetColliderContactColliders(collider, contactFilter, colliders);
        public static int GetContacts(Rigidbody2D rigidbody, List<ContactPoint2D> contacts) => GetContacts(rigidbody, new ContactFilter2D().NoFilter(), contacts);
        public static int GetContacts(Rigidbody2D rigidbody, ContactFilter2D contactFilter, List<ContactPoint2D> contacts) => GetBodyContacts(rigidbody, contactFilter, contacts);
        public static int GetContacts(Rigidbody2D rigidbody, List<Collider2D> colliders) => GetContacts(rigidbody, new ContactFilter2D().NoFilter(), colliders);
        public static int GetContacts(Rigidbody2D rigidbody, ContactFilter2D contactFilter, List<Collider2D> colliders) => GetBodyContactColliders(rigidbody, contactFilter, colliders);

        // ------------------------------------------------------------------ distance

        public static ColliderDistance2D Distance(Collider2D colliderA, Collider2D colliderB)
        {
            if (colliderA == null) throw new ArgumentNullException(nameof(colliderA));
            if (colliderB == null) throw new ArgumentNullException(nameof(colliderB));
            return Q.Distance(colliderA, null, colliderB, null, overrideB: false);
        }

        public static ColliderDistance2D Distance(Collider2D colliderA, Vector2 positionA, float angleA, Collider2D colliderB, Vector2 positionB, float angleB)
        {
            if (colliderA == null) throw new ArgumentNullException(nameof(colliderA));
            if (colliderB == null) throw new ArgumentNullException(nameof(colliderB));
            return Q.Distance(colliderA, new B2Transform(W.ToB2(positionA), angleA * Mathf.Deg2Rad), colliderB, new B2Transform(W.ToB2(positionB), angleB * Mathf.Deg2Rad), overrideB: true);
        }

        public static Vector2 ClosestPoint(Vector2 position, Collider2D collider)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            return Q.ClosestPoint(position, collider);
        }

        public static Vector2 ClosestPoint(Vector2 position, Rigidbody2D rigidbody) => Q.ClosestPoint(position, Attached(rigidbody));

        // ------------------------------------------------------------------ query cores

        static ContactFilter2D Legacy(int layerMask, float minDepth, float maxDepth) => ContactFilter2D.CreateLegacyFilter(layerMask, minDepth, maxDepth);

        static B2Transform Pose(Vector2 position, float angleDegrees) => new B2Transform(W.ToB2(position), angleDegrees * Mathf.Deg2Rad);

        static Shape CapsuleShape(Vector2 size, CapsuleDirection2D direction) =>
            CapsuleCollider2D.CapsuleShapeOf(Matrix4x4.identity, Vector2.zero, size, direction) ?? new CircleShape { Radius = B2Settings.LinearSlop };

        internal static RaycastHit2D RaycastFirstCore(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter) => Q.RaycastFirst(origin, direction, distance, filter);
        internal static int RaycastNonAllocCore(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results) => Q.RaycastNonAlloc(origin, direction, distance, filter, results);
        internal static int RaycastIntoCore(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results) => Q.RaycastInto(origin, direction, distance, filter, results);

        internal static RaycastHit2D LinecastFirstCore(Vector2 start, Vector2 end, ContactFilter2D filter) { var d = end - start; return Q.RaycastFirst(start, d, d.magnitude, filter); }
        internal static RaycastHit2D[] LinecastArrayCore(Vector2 start, Vector2 end, ContactFilter2D filter) { var d = end - start; return Q.RaycastToArray(start, d, d.magnitude, filter); }
        internal static int LinecastNonAllocCore(Vector2 start, Vector2 end, ContactFilter2D filter, RaycastHit2D[] results) { var d = end - start; return Q.RaycastNonAlloc(start, d, d.magnitude, filter, results); }
        internal static int LinecastIntoCore(Vector2 start, Vector2 end, ContactFilter2D filter, List<RaycastHit2D> results) { var d = end - start; return Q.RaycastInto(start, d, d.magnitude, filter, results); }

        internal static RaycastHit2D CircleCastFirstCore(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter) => Q.CircleCastFirst(origin, radius, direction, distance, filter);
        internal static int CircleCastNonAllocCore(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results) => Q.CircleCastNonAlloc(origin, radius, direction, distance, filter, results);
        internal static int CircleCastIntoCore(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results) => Q.CircleCastInto(origin, radius, direction, distance, filter, results);

        internal static RaycastHit2D BoxCastFirstCore(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter) => Q.BoxCastFirst(origin, size, angle, direction, distance, filter);
        internal static int BoxCastNonAllocCore(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results) => Q.BoxCastNonAlloc(origin, size, angle, direction, distance, filter, results);
        internal static int BoxCastIntoCore(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results) => Q.BoxCastInto(origin, size, angle, direction, distance, filter, results);

        internal static RaycastHit2D CapsuleCastFirstCore(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D filter) => Q.ShapeCastFirst(CapsuleShape(size, capsuleDirection), Pose(origin, angle), direction, distance, filter);
        internal static int CapsuleCastNonAllocCore(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results) => Q.ShapeCastNonAlloc(CapsuleShape(size, capsuleDirection), Pose(origin, angle), direction, distance, filter, results);
        internal static int CapsuleCastIntoCore(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results) => Q.ShapeCastInto(CapsuleShape(size, capsuleDirection), Pose(origin, angle), direction, distance, filter, results);

        internal static Collider2D OverlapPointFirstCore(Vector2 point, ContactFilter2D filter) => Q.OverlapPointFirst(point, filter);
        internal static int OverlapPointNonAllocCore(Vector2 point, ContactFilter2D filter, Collider2D[] results) => Q.OverlapPointNonAlloc(point, filter, results);
        internal static int OverlapPointIntoCore(Vector2 point, ContactFilter2D filter, List<Collider2D> results) => Q.OverlapPointInto(point, filter, results);

        internal static Collider2D OverlapCircleFirstCore(Vector2 point, float radius, ContactFilter2D filter) => Q.OverlapCircleFirst(point, radius, filter);
        internal static int OverlapCircleNonAllocCore(Vector2 point, float radius, ContactFilter2D filter, Collider2D[] results) => Q.OverlapCircleNonAlloc(point, radius, filter, results);
        internal static int OverlapCircleIntoCore(Vector2 point, float radius, ContactFilter2D filter, List<Collider2D> results) => Q.OverlapCircleInto(point, radius, filter, results);

        internal static Collider2D OverlapBoxFirstCore(Vector2 point, Vector2 size, float angle, ContactFilter2D filter) => Q.OverlapBoxFirst(point, size, angle, filter);
        internal static int OverlapBoxNonAllocCore(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, Collider2D[] results) => Q.OverlapBoxNonAlloc(point, size, angle, filter, results);
        internal static int OverlapBoxIntoCore(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, List<Collider2D> results) => Q.OverlapBoxInto(point, size, angle, filter, results);

        internal static Collider2D OverlapAreaFirstCore(Vector2 pointA, Vector2 pointB, ContactFilter2D filter)
        {
            var min = Vector2.Min(pointA, pointB);
            var max = Vector2.Max(pointA, pointB);
            return Q.OverlapBoxFirst((min + max) * 0.5f, max - min, 0f, filter);
        }
        internal static Collider2D[] OverlapAreaArrayCore(Vector2 pointA, Vector2 pointB, ContactFilter2D filter)
        {
            var min = Vector2.Min(pointA, pointB);
            var max = Vector2.Max(pointA, pointB);
            return Q.OverlapBoxToArray((min + max) * 0.5f, max - min, 0f, filter);
        }
        internal static int OverlapAreaNonAllocCore(Vector2 pointA, Vector2 pointB, ContactFilter2D filter, Collider2D[] results)
        {
            var min = Vector2.Min(pointA, pointB);
            var max = Vector2.Max(pointA, pointB);
            return Q.OverlapBoxNonAlloc((min + max) * 0.5f, max - min, 0f, filter, results);
        }
        internal static int OverlapAreaIntoCore(Vector2 pointA, Vector2 pointB, ContactFilter2D filter, List<Collider2D> results)
        {
            var min = Vector2.Min(pointA, pointB);
            var max = Vector2.Max(pointA, pointB);
            return Q.OverlapBoxInto((min + max) * 0.5f, max - min, 0f, filter, results);
        }

        const float Inf = float.PositiveInfinity;
        const float NegInf = float.NegativeInfinity;

        // ------------------------------------------------------------------ linecasts

        public static RaycastHit2D Linecast(Vector2 start, Vector2 end) => Linecast(start, end, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D Linecast(Vector2 start, Vector2 end, int layerMask) => Linecast(start, end, layerMask, NegInf, Inf);
        public static RaycastHit2D Linecast(Vector2 start, Vector2 end, int layerMask, float minDepth) => Linecast(start, end, layerMask, minDepth, Inf);
        public static RaycastHit2D Linecast(Vector2 start, Vector2 end, int layerMask, float minDepth, float maxDepth) => LinecastFirstCore(start, end, Legacy(layerMask, minDepth, maxDepth));
        public static int Linecast(Vector2 start, Vector2 end, ContactFilter2D contactFilter, RaycastHit2D[] results) => LinecastNonAllocCore(start, end, contactFilter, results);
        public static int Linecast(Vector2 start, Vector2 end, ContactFilter2D contactFilter, List<RaycastHit2D> results) => LinecastIntoCore(start, end, contactFilter, results);
        public static RaycastHit2D[] LinecastAll(Vector2 start, Vector2 end) => LinecastAll(start, end, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] LinecastAll(Vector2 start, Vector2 end, int layerMask) => LinecastAll(start, end, layerMask, NegInf, Inf);
        public static RaycastHit2D[] LinecastAll(Vector2 start, Vector2 end, int layerMask, float minDepth) => LinecastAll(start, end, layerMask, minDepth, Inf);
        public static RaycastHit2D[] LinecastAll(Vector2 start, Vector2 end, int layerMask, float minDepth, float maxDepth) => LinecastArrayCore(start, end, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.LinecastNonAlloc is deprecated. Use Physics2D.Linecast instead.", false)] public static int LinecastNonAlloc(Vector2 start, Vector2 end, RaycastHit2D[] results) => LinecastNonAlloc(start, end, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.LinecastNonAlloc is deprecated. Use Physics2D.Linecast instead.", false)] public static int LinecastNonAlloc(Vector2 start, Vector2 end, RaycastHit2D[] results, int layerMask) => LinecastNonAlloc(start, end, results, layerMask, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.LinecastNonAlloc is deprecated. Use Physics2D.Linecast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int LinecastNonAlloc(Vector2 start, Vector2 end, RaycastHit2D[] results, int layerMask, float minDepth) => LinecastNonAlloc(start, end, results, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.LinecastNonAlloc is deprecated. Use Physics2D.Linecast instead.", false)] public static int LinecastNonAlloc(Vector2 start, Vector2 end, RaycastHit2D[] results, int layerMask, float minDepth, float maxDepth) => LinecastNonAllocCore(start, end, Legacy(layerMask, minDepth, maxDepth), results);

        // ------------------------------------------------------------------ raycasts

        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction) => Raycast(origin, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance) => Raycast(origin, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance, int layerMask) => Raycast(origin, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance, int layerMask, float minDepth) => Raycast(origin, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.RaycastFirst(origin, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        public static int Raycast(Vector2 origin, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results) => Raycast(origin, direction, contactFilter, results, Inf);
        public static int Raycast(Vector2 origin, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results, float distance) => Q.RaycastNonAlloc(origin, direction, distance, contactFilter, results);
        public static int Raycast(Vector2 origin, Vector2 direction, ContactFilter2D contactFilter, List<RaycastHit2D> results, float distance = float.PositiveInfinity) => Q.RaycastInto(origin, direction, distance, contactFilter, results);
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction) => RaycastAll(origin, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction, float distance) => RaycastAll(origin, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction, float distance, int layerMask) => RaycastAll(origin, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction, float distance, int layerMask, float minDepth) => RaycastAll(origin, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D[] RaycastAll(Vector2 origin, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.RaycastToArray(origin, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.RaycastNonAlloc is deprecated. Use Physics2D.Raycast instead.", false)] public static int RaycastNonAlloc(Vector2 origin, Vector2 direction, RaycastHit2D[] results) => RaycastNonAlloc(origin, direction, results, Inf, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.RaycastNonAlloc is deprecated. Use Physics2D.Raycast instead.", false)] public static int RaycastNonAlloc(Vector2 origin, Vector2 direction, RaycastHit2D[] results, float distance) => RaycastNonAlloc(origin, direction, results, distance, DefaultRaycastLayers, NegInf, Inf);
        public static int RaycastNonAlloc(Vector2 origin, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask) => RaycastNonAlloc(origin, direction, results, distance, layerMask, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.RaycastNonAlloc is deprecated. Use Physics2D.Raycast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int RaycastNonAlloc(Vector2 origin, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth) => RaycastNonAlloc(origin, direction, results, distance, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.RaycastNonAlloc is deprecated. Use Physics2D.Raycast instead.", false)] public static int RaycastNonAlloc(Vector2 origin, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth, float maxDepth) => Q.RaycastNonAlloc(origin, direction, distance, Legacy(layerMask, minDepth, maxDepth), results);

        // ------------------------------------------------------------------ circle casts

        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction) => CircleCast(origin, radius, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance) => CircleCast(origin, radius, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask) => CircleCast(origin, radius, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask, float minDepth) => CircleCast(origin, radius, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.CircleCastFirst(origin, radius, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        public static int CircleCast(Vector2 origin, float radius, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results) => CircleCast(origin, radius, direction, contactFilter, results, Inf);
        public static int CircleCast(Vector2 origin, float radius, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results, float distance) => Q.CircleCastNonAlloc(origin, radius, direction, distance, contactFilter, results);
        public static int CircleCast(Vector2 origin, float radius, Vector2 direction, ContactFilter2D contactFilter, List<RaycastHit2D> results, float distance = float.PositiveInfinity) => Q.CircleCastInto(origin, radius, direction, distance, contactFilter, results);
        public static RaycastHit2D[] CircleCastAll(Vector2 origin, float radius, Vector2 direction) => CircleCastAll(origin, radius, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] CircleCastAll(Vector2 origin, float radius, Vector2 direction, float distance) => CircleCastAll(origin, radius, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] CircleCastAll(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask) => CircleCastAll(origin, radius, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D[] CircleCastAll(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask, float minDepth) => CircleCastAll(origin, radius, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D[] CircleCastAll(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.CircleCastToArray(origin, radius, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CircleCastNonAlloc is deprecated. Use Physics2D.CircleCast instead.", false)] public static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, RaycastHit2D[] results) => CircleCastNonAlloc(origin, radius, direction, results, Inf, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CircleCastNonAlloc is deprecated. Use Physics2D.CircleCast instead.", false)] public static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, RaycastHit2D[] results, float distance) => CircleCastNonAlloc(origin, radius, direction, results, distance, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.CircleCastNonAlloc is deprecated. Use Physics2D.CircleCast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask) => CircleCastNonAlloc(origin, radius, direction, results, distance, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CircleCastNonAlloc is deprecated. Use Physics2D.CircleCast instead.", false)] public static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth) => CircleCastNonAlloc(origin, radius, direction, results, distance, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CircleCastNonAlloc is deprecated. Use Physics2D.CircleCast instead.", false)] public static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth, float maxDepth) => Q.CircleCastNonAlloc(origin, radius, direction, distance, Legacy(layerMask, minDepth, maxDepth), results);

        // ------------------------------------------------------------------ box casts

        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction) => BoxCast(origin, size, angle, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance) => BoxCast(origin, size, angle, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask) => BoxCast(origin, size, angle, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask, float minDepth) => BoxCast(origin, size, angle, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.BoxCastFirst(origin, size, angle, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        public static int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results) => BoxCast(origin, size, angle, direction, contactFilter, results, Inf);
        public static int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results, float distance) => Q.BoxCastNonAlloc(origin, size, angle, direction, distance, contactFilter, results);
        public static int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, ContactFilter2D contactFilter, List<RaycastHit2D> results, float distance = float.PositiveInfinity) => Q.BoxCastInto(origin, size, angle, direction, distance, contactFilter, results);
        public static RaycastHit2D[] BoxCastAll(Vector2 origin, Vector2 size, float angle, Vector2 direction) => BoxCastAll(origin, size, angle, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] BoxCastAll(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance) => BoxCastAll(origin, size, angle, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] BoxCastAll(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask) => BoxCastAll(origin, size, angle, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D[] BoxCastAll(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask, float minDepth) => BoxCastAll(origin, size, angle, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D[] BoxCastAll(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.BoxCastToArray(origin, size, angle, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.BoxCastNonAlloc is deprecated. Use Physics2D.BoxCast instead.", false)] public static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, RaycastHit2D[] results) => BoxCastNonAlloc(origin, size, angle, direction, results, Inf, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.BoxCastNonAlloc is deprecated. Use Physics2D.BoxCast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, RaycastHit2D[] results, float distance) => BoxCastNonAlloc(origin, size, angle, direction, results, distance, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.BoxCastNonAlloc is deprecated. Use Physics2D.BoxCast instead.", false)] public static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask) => BoxCastNonAlloc(origin, size, angle, direction, results, distance, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.BoxCastNonAlloc is deprecated. Use Physics2D.BoxCast instead.", false)] public static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth) => BoxCastNonAlloc(origin, size, angle, direction, results, distance, layerMask, minDepth, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.BoxCastNonAlloc is deprecated. Use Physics2D.BoxCast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth, float maxDepth) => Q.BoxCastNonAlloc(origin, size, angle, direction, distance, Legacy(layerMask, minDepth, maxDepth), results);

        // ------------------------------------------------------------------ capsule casts

        public static RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction) => CapsuleCast(origin, size, capsuleDirection, angle, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance) => CapsuleCast(origin, size, capsuleDirection, angle, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask) => CapsuleCast(origin, size, capsuleDirection, angle, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask, float minDepth) => CapsuleCast(origin, size, capsuleDirection, angle, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => CapsuleCastFirstCore(origin, size, capsuleDirection, angle, direction, distance, Legacy(layerMask, minDepth, maxDepth));
        public static int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results) => CapsuleCast(origin, size, capsuleDirection, angle, direction, contactFilter, results, Inf);
        public static int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, ContactFilter2D contactFilter, RaycastHit2D[] results, float distance) => CapsuleCastNonAllocCore(origin, size, capsuleDirection, angle, direction, distance, contactFilter, results);
        public static int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, ContactFilter2D contactFilter, List<RaycastHit2D> results, float distance = float.PositiveInfinity) => CapsuleCastIntoCore(origin, size, capsuleDirection, angle, direction, distance, contactFilter, results);
        public static RaycastHit2D[] CapsuleCastAll(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction) => CapsuleCastAll(origin, size, capsuleDirection, angle, direction, Inf, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] CapsuleCastAll(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance) => CapsuleCastAll(origin, size, capsuleDirection, angle, direction, distance, DefaultRaycastLayers, NegInf, Inf);
        public static RaycastHit2D[] CapsuleCastAll(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask) => CapsuleCastAll(origin, size, capsuleDirection, angle, direction, distance, layerMask, NegInf, Inf);
        public static RaycastHit2D[] CapsuleCastAll(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask, float minDepth) => CapsuleCastAll(origin, size, capsuleDirection, angle, direction, distance, layerMask, minDepth, Inf);
        public static RaycastHit2D[] CapsuleCastAll(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask, float minDepth, float maxDepth) => Q.ShapeCastToArray(CapsuleShape(size, capsuleDirection), Pose(origin, angle), direction, distance, Legacy(layerMask, minDepth, maxDepth));
        [global::System.@ObsoleteAttribute("Physics2D.CapsuleCastNonAlloc is deprecated. Use Physics2D.CapsuleCast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int CapsuleCastNonAlloc(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, RaycastHit2D[] results) => CapsuleCastNonAlloc(origin, size, capsuleDirection, angle, direction, results, Inf, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.CapsuleCastNonAlloc is deprecated. Use Physics2D.CapsuleCast instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int CapsuleCastNonAlloc(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, RaycastHit2D[] results, float distance) => CapsuleCastNonAlloc(origin, size, capsuleDirection, angle, direction, results, distance, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CapsuleCastNonAlloc is deprecated. Use Physics2D.CapsuleCast instead.", false)] public static int CapsuleCastNonAlloc(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask) => CapsuleCastNonAlloc(origin, size, capsuleDirection, angle, direction, results, distance, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CapsuleCastNonAlloc is deprecated. Use Physics2D.CapsuleCast instead.", false)] public static int CapsuleCastNonAlloc(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth) => CapsuleCastNonAlloc(origin, size, capsuleDirection, angle, direction, results, distance, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.CapsuleCastNonAlloc is deprecated. Use Physics2D.CapsuleCast instead.", false)] public static int CapsuleCastNonAlloc(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, RaycastHit2D[] results, float distance, int layerMask, float minDepth, float maxDepth) => CapsuleCastNonAllocCore(origin, size, capsuleDirection, angle, direction, distance, Legacy(layerMask, minDepth, maxDepth), results);

        // ------------------------------------------------------------------ 3D ray intersection

        public static RaycastHit2D GetRayIntersection(Ray ray) => GetRayIntersection(ray, Inf, DefaultRaycastLayers);
        public static RaycastHit2D GetRayIntersection(Ray ray, float distance) => GetRayIntersection(ray, distance, DefaultRaycastLayers);
        public static RaycastHit2D GetRayIntersection(Ray ray, float distance, int layerMask = -5) => Q.GetRayIntersectionFirst(ray, distance, layerMask);
        public static int GetRayIntersection(Ray ray, float distance, List<RaycastHit2D> results, int layerMask = -5) => Q.GetRayIntersectionInto(ray, distance, results, layerMask);
        public static RaycastHit2D[] GetRayIntersectionAll(Ray ray) => GetRayIntersectionAll(ray, Inf, DefaultRaycastLayers);
        public static RaycastHit2D[] GetRayIntersectionAll(Ray ray, float distance) => GetRayIntersectionAll(ray, distance, DefaultRaycastLayers);
        public static RaycastHit2D[] GetRayIntersectionAll(Ray ray, float distance, int layerMask = -5) => Q.GetRayIntersectionToArray(ray, distance, layerMask);
        [global::System.@ObsoleteAttribute("Physics2D.GetRayIntersectionNonAlloc is deprecated. Use Physics2D.GetRayIntersection instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int GetRayIntersectionNonAlloc(Ray ray, RaycastHit2D[] results) => GetRayIntersectionNonAlloc(ray, results, Inf, DefaultRaycastLayers);
        [global::System.@ObsoleteAttribute("Physics2D.GetRayIntersectionNonAlloc is deprecated. Use Physics2D.GetRayIntersection instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int GetRayIntersectionNonAlloc(Ray ray, RaycastHit2D[] results, float distance) => GetRayIntersectionNonAlloc(ray, results, distance, DefaultRaycastLayers);
        public static int GetRayIntersectionNonAlloc(Ray ray, RaycastHit2D[] results, float distance, int layerMask = -5) => Q.GetRayIntersectionNonAlloc(ray, results, distance, layerMask);

        // ------------------------------------------------------------------ overlaps

        public static Collider2D OverlapPoint(Vector2 point) => OverlapPoint(point, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D OverlapPoint(Vector2 point, int layerMask) => OverlapPoint(point, layerMask, NegInf, Inf);
        public static Collider2D OverlapPoint(Vector2 point, int layerMask, float minDepth) => OverlapPoint(point, layerMask, minDepth, Inf);
        public static Collider2D OverlapPoint(Vector2 point, int layerMask, float minDepth, float maxDepth) => Q.OverlapPointFirst(point, Legacy(layerMask, minDepth, maxDepth));
        public static int OverlapPoint(Vector2 point, ContactFilter2D contactFilter, Collider2D[] results) => Q.OverlapPointNonAlloc(point, contactFilter, results);
        public static int OverlapPoint(Vector2 point, ContactFilter2D contactFilter, List<Collider2D> results) => Q.OverlapPointInto(point, contactFilter, results);
        public static Collider2D[] OverlapPointAll(Vector2 point) => OverlapPointAll(point, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D[] OverlapPointAll(Vector2 point, int layerMask) => OverlapPointAll(point, layerMask, NegInf, Inf);
        public static Collider2D[] OverlapPointAll(Vector2 point, int layerMask, float minDepth) => OverlapPointAll(point, layerMask, minDepth, Inf);
        public static Collider2D[] OverlapPointAll(Vector2 point, int layerMask, float minDepth, float maxDepth) => Q.OverlapPointToArray(point, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapPointNonAlloc is deprecated. Use Physics2D.OverlapPoint instead.", false)] public static int OverlapPointNonAlloc(Vector2 point, Collider2D[] results) => OverlapPointNonAlloc(point, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapPointNonAlloc is deprecated. Use Physics2D.OverlapPoint instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapPointNonAlloc(Vector2 point, Collider2D[] results, int layerMask) => OverlapPointNonAlloc(point, results, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapPointNonAlloc is deprecated. Use Physics2D.OverlapPoint instead.", false)] public static int OverlapPointNonAlloc(Vector2 point, Collider2D[] results, int layerMask, float minDepth) => OverlapPointNonAlloc(point, results, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapPointNonAlloc is deprecated. Use Physics2D.OverlapPoint instead.", false)] public static int OverlapPointNonAlloc(Vector2 point, Collider2D[] results, int layerMask, float minDepth, float maxDepth) => Q.OverlapPointNonAlloc(point, Legacy(layerMask, minDepth, maxDepth), results);

        public static Collider2D OverlapCircle(Vector2 point, float radius) => OverlapCircle(point, radius, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D OverlapCircle(Vector2 point, float radius, int layerMask) => OverlapCircle(point, radius, layerMask, NegInf, Inf);
        public static Collider2D OverlapCircle(Vector2 point, float radius, int layerMask, float minDepth) => OverlapCircle(point, radius, layerMask, minDepth, Inf);
        public static Collider2D OverlapCircle(Vector2 point, float radius, int layerMask, float minDepth, float maxDepth) => Q.OverlapCircleFirst(point, radius, Legacy(layerMask, minDepth, maxDepth));
        public static int OverlapCircle(Vector2 point, float radius, ContactFilter2D contactFilter, Collider2D[] results) => Q.OverlapCircleNonAlloc(point, radius, contactFilter, results);
        public static int OverlapCircle(Vector2 point, float radius, ContactFilter2D contactFilter, List<Collider2D> results) => Q.OverlapCircleInto(point, radius, contactFilter, results);
        public static Collider2D[] OverlapCircleAll(Vector2 point, float radius) => OverlapCircleAll(point, radius, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D[] OverlapCircleAll(Vector2 point, float radius, int layerMask) => OverlapCircleAll(point, radius, layerMask, NegInf, Inf);
        public static Collider2D[] OverlapCircleAll(Vector2 point, float radius, int layerMask, float minDepth) => OverlapCircleAll(point, radius, layerMask, minDepth, Inf);
        public static Collider2D[] OverlapCircleAll(Vector2 point, float radius, int layerMask, float minDepth, float maxDepth) => Q.OverlapCircleToArray(point, radius, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapCircleNonAlloc is deprecated. Use Physics2D.OverlapCircle instead.", false)] public static int OverlapCircleNonAlloc(Vector2 point, float radius, Collider2D[] results) => OverlapCircleNonAlloc(point, radius, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapCircleNonAlloc is deprecated. Use Physics2D.OverlapCircle instead.", false)] public static int OverlapCircleNonAlloc(Vector2 point, float radius, Collider2D[] results, int layerMask) => OverlapCircleNonAlloc(point, radius, results, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapCircleNonAlloc is deprecated. Use Physics2D.OverlapCircle instead.", false)] public static int OverlapCircleNonAlloc(Vector2 point, float radius, Collider2D[] results, int layerMask, float minDepth) => OverlapCircleNonAlloc(point, radius, results, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapCircleNonAlloc is deprecated. Use Physics2D.OverlapCircle instead.", false)] public static int OverlapCircleNonAlloc(Vector2 point, float radius, Collider2D[] results, int layerMask, float minDepth, float maxDepth) => Q.OverlapCircleNonAlloc(point, radius, Legacy(layerMask, minDepth, maxDepth), results);

        public static Collider2D OverlapBox(Vector2 point, Vector2 size, float angle) => OverlapBox(point, size, angle, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D OverlapBox(Vector2 point, Vector2 size, float angle, int layerMask) => OverlapBox(point, size, angle, layerMask, NegInf, Inf);
        public static Collider2D OverlapBox(Vector2 point, Vector2 size, float angle, int layerMask, float minDepth) => OverlapBox(point, size, angle, layerMask, minDepth, Inf);
        public static Collider2D OverlapBox(Vector2 point, Vector2 size, float angle, int layerMask, float minDepth, float maxDepth) => Q.OverlapBoxFirst(point, size, angle, Legacy(layerMask, minDepth, maxDepth));
        public static int OverlapBox(Vector2 point, Vector2 size, float angle, ContactFilter2D contactFilter, Collider2D[] results) => Q.OverlapBoxNonAlloc(point, size, angle, contactFilter, results);
        public static int OverlapBox(Vector2 point, Vector2 size, float angle, ContactFilter2D contactFilter, List<Collider2D> results) => Q.OverlapBoxInto(point, size, angle, contactFilter, results);
        public static Collider2D[] OverlapBoxAll(Vector2 point, Vector2 size, float angle) => OverlapBoxAll(point, size, angle, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D[] OverlapBoxAll(Vector2 point, Vector2 size, float angle, int layerMask) => OverlapBoxAll(point, size, angle, layerMask, NegInf, Inf);
        public static Collider2D[] OverlapBoxAll(Vector2 point, Vector2 size, float angle, int layerMask, float minDepth) => OverlapBoxAll(point, size, angle, layerMask, minDepth, Inf);
        public static Collider2D[] OverlapBoxAll(Vector2 point, Vector2 size, float angle, int layerMask, float minDepth, float maxDepth) => Q.OverlapBoxToArray(point, size, angle, Legacy(layerMask, minDepth, maxDepth));
        [global::System.@ObsoleteAttribute("Physics2D.OverlapBoxNonAlloc is deprecated. Use Physics2D.OverlapBox instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, Collider2D[] results) => OverlapBoxNonAlloc(point, size, angle, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapBoxNonAlloc is deprecated. Use Physics2D.OverlapBox instead.", false)] public static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, Collider2D[] results, int layerMask) => OverlapBoxNonAlloc(point, size, angle, results, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapBoxNonAlloc is deprecated. Use Physics2D.OverlapBox instead.", false)] public static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, Collider2D[] results, int layerMask, float minDepth) => OverlapBoxNonAlloc(point, size, angle, results, layerMask, minDepth, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapBoxNonAlloc is deprecated. Use Physics2D.OverlapBox instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, Collider2D[] results, int layerMask, float minDepth, float maxDepth) => Q.OverlapBoxNonAlloc(point, size, angle, Legacy(layerMask, minDepth, maxDepth), results);

        public static Collider2D OverlapArea(Vector2 pointA, Vector2 pointB) => OverlapArea(pointA, pointB, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D OverlapArea(Vector2 pointA, Vector2 pointB, int layerMask) => OverlapArea(pointA, pointB, layerMask, NegInf, Inf);
        public static Collider2D OverlapArea(Vector2 pointA, Vector2 pointB, int layerMask, float minDepth) => OverlapArea(pointA, pointB, layerMask, minDepth, Inf);
        public static Collider2D OverlapArea(Vector2 pointA, Vector2 pointB, int layerMask, float minDepth, float maxDepth) => OverlapAreaFirstCore(pointA, pointB, Legacy(layerMask, minDepth, maxDepth));
        public static int OverlapArea(Vector2 pointA, Vector2 pointB, ContactFilter2D contactFilter, Collider2D[] results) => OverlapAreaNonAllocCore(pointA, pointB, contactFilter, results);
        public static int OverlapArea(Vector2 pointA, Vector2 pointB, ContactFilter2D contactFilter, List<Collider2D> results) => OverlapAreaIntoCore(pointA, pointB, contactFilter, results);
        public static Collider2D[] OverlapAreaAll(Vector2 pointA, Vector2 pointB) => OverlapAreaAll(pointA, pointB, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D[] OverlapAreaAll(Vector2 pointA, Vector2 pointB, int layerMask) => OverlapAreaAll(pointA, pointB, layerMask, NegInf, Inf);
        public static Collider2D[] OverlapAreaAll(Vector2 pointA, Vector2 pointB, int layerMask, float minDepth) => OverlapAreaAll(pointA, pointB, layerMask, minDepth, Inf);
        public static Collider2D[] OverlapAreaAll(Vector2 pointA, Vector2 pointB, int layerMask, float minDepth, float maxDepth) => OverlapAreaArrayCore(pointA, pointB, Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapAreaNonAlloc is deprecated. Use Physics2D.OverlapArea instead.", false)] public static int OverlapAreaNonAlloc(Vector2 pointA, Vector2 pointB, Collider2D[] results) => OverlapAreaNonAlloc(pointA, pointB, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapAreaNonAlloc is deprecated. Use Physics2D.OverlapArea instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapAreaNonAlloc(Vector2 pointA, Vector2 pointB, Collider2D[] results, int layerMask) => OverlapAreaNonAlloc(pointA, pointB, results, layerMask, NegInf, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapAreaNonAlloc is deprecated. Use Physics2D.OverlapArea instead.", false)] public static int OverlapAreaNonAlloc(Vector2 pointA, Vector2 pointB, Collider2D[] results, int layerMask, float minDepth) => OverlapAreaNonAlloc(pointA, pointB, results, layerMask, minDepth, Inf);
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapAreaNonAlloc is deprecated. Use Physics2D.OverlapArea instead.", false)] public static int OverlapAreaNonAlloc(Vector2 pointA, Vector2 pointB, Collider2D[] results, int layerMask, float minDepth, float maxDepth) => OverlapAreaNonAllocCore(pointA, pointB, Legacy(layerMask, minDepth, maxDepth), results);

        public static Collider2D OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle) => OverlapCapsule(point, size, direction, angle, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask) => OverlapCapsule(point, size, direction, angle, layerMask, NegInf, Inf);
        public static Collider2D OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask, float minDepth) => OverlapCapsule(point, size, direction, angle, layerMask, minDepth, Inf);
        public static Collider2D OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask, float minDepth, float maxDepth) => Q.OverlapShapeFirst(CapsuleShape(size, direction), Pose(point, angle), Legacy(layerMask, minDepth, maxDepth));
        public static int OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, ContactFilter2D contactFilter, Collider2D[] results) => Q.OverlapShapeNonAlloc(CapsuleShape(size, direction), Pose(point, angle), contactFilter, results);
        public static int OverlapCapsule(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, ContactFilter2D contactFilter, List<Collider2D> results) => Q.OverlapShapeInto(CapsuleShape(size, direction), Pose(point, angle), contactFilter, results);
        public static Collider2D[] OverlapCapsuleAll(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle) => OverlapCapsuleAll(point, size, direction, angle, DefaultRaycastLayers, NegInf, Inf);
        public static Collider2D[] OverlapCapsuleAll(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask) => OverlapCapsuleAll(point, size, direction, angle, layerMask, NegInf, Inf);
        public static Collider2D[] OverlapCapsuleAll(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask, float minDepth) => OverlapCapsuleAll(point, size, direction, angle, layerMask, minDepth, Inf);
        public static Collider2D[] OverlapCapsuleAll(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, int layerMask, float minDepth, float maxDepth) => Q.OverlapShapeToArray(CapsuleShape(size, direction), Pose(point, angle), Legacy(layerMask, minDepth, maxDepth));
        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Physics2D.OverlapCapsuleNonAlloc is deprecated. Use Physics2D.OverlapCapsule instead.", false)] public static int OverlapCapsuleNonAlloc(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, Collider2D[] results) => OverlapCapsuleNonAlloc(point, size, direction, angle, results, DefaultRaycastLayers, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapCapsuleNonAlloc is deprecated. Use Physics2D.OverlapCapsule instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapCapsuleNonAlloc(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, Collider2D[] results, int layerMask) => OverlapCapsuleNonAlloc(point, size, direction, angle, results, layerMask, NegInf, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapCapsuleNonAlloc is deprecated. Use Physics2D.OverlapCapsule instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapCapsuleNonAlloc(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, Collider2D[] results, int layerMask, float minDepth) => OverlapCapsuleNonAlloc(point, size, direction, angle, results, layerMask, minDepth, Inf);
        [global::System.@ObsoleteAttribute("Physics2D.OverlapCapsuleNonAlloc is deprecated. Use Physics2D.OverlapCapsule instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] public static int OverlapCapsuleNonAlloc(Vector2 point, Vector2 size, CapsuleDirection2D direction, float angle, Collider2D[] results, int layerMask, float minDepth, float maxDepth) => Q.OverlapShapeNonAlloc(CapsuleShape(size, direction), Pose(point, angle), Legacy(layerMask, minDepth, maxDepth), results);

        public static int OverlapCollider(Collider2D collider, ContactFilter2D contactFilter, Collider2D[] results) =>
            Q.OverlapColliderNonAlloc(collider, null, contactFilter, results);

        public static int OverlapCollider(Collider2D collider, ContactFilter2D contactFilter, List<Collider2D> results) =>
            Q.OverlapColliderInto(collider, null, contactFilter, results);

        public static int OverlapCollider(Collider2D collider, List<Collider2D> results) => OverlapCollider(collider, new ContactFilter2D().NoFilter(), results);
    }

    /// <summary>
    /// A 2D physics scene: Physics2D.defaultPhysicsScene, or the local one a scene created or loaded
    /// with LocalPhysicsMode.Physics2D owns (6000.0 Scripting API: PhysicsScene2D, LocalPhysicsMode,
    /// PhysicsScene2D.Simulate, PhysicsSceneExtensions2D.GetPhysicsScene2D). Its queries search only
    /// its own colliders and its Simulate steps only its own components. A local physics scene is
    /// never simulated automatically, and a created scene's is no longer valid once the scene is
    /// unloaded, IsEmpty and Simulate then throwing InvalidOperationException and its queries finding
    /// nothing, while a scene loaded from a scene asset keeps its valid and empty, Simulate doing
    /// nothing (Unity 6000.0.71f1; Compat.LoadedScenePhysicsOutlivesUnload); the default one is
    /// always valid (measured: tests/projects/localphysics).
    /// </summary>
    public partial struct PhysicsScene2D : IEquatable<PhysicsScene2D>
    {
        int m_Handle;

        internal PhysicsScene2D(int handle) { m_Handle = handle; }

        /// <summary>The live physics scene this one names; null once it is gone.</summary>
        W.Space Live() => W.Find(m_Handle);

        Q.Target Searching() => Q.In(Live() ?? W.NoSpace);

        public override string ToString() => $"({m_Handle})";

        public static bool operator ==(PhysicsScene2D lhs, PhysicsScene2D rhs) => lhs.m_Handle == rhs.m_Handle;

        public static bool operator !=(PhysicsScene2D lhs, PhysicsScene2D rhs) => lhs.m_Handle != rhs.m_Handle;

        public override int GetHashCode() => m_Handle;

        public override bool Equals(object other) => other is PhysicsScene2D scene && scene.m_Handle == m_Handle;

        public bool Equals(PhysicsScene2D other) => other.m_Handle == m_Handle;

        public bool IsValid() => Live() != null;

        public bool IsEmpty() => W.IsEmpty(Valid("IsEmpty"));

        public int subStepCount => (Live() ?? W.NoSpace).SubStepCount;

        public float subStepLostTime => (Live() ?? W.NoSpace).SubStepLostTime;

        public bool Simulate(float deltaTime) => Simulate(deltaTime, Physics2D.AllLayers);

        public bool Simulate(float deltaTime, int simulationLayers = -1)
        {
            var space = Valid("Simulate");
            // A loaded scene's physics scene after its unload: nothing to step, as a step that ran
            // (measured: tests/projects/localphysics stale.simulate2d).
            if (space.Orphaned) return true;
            W.EnsureRegistered();
            return W.Simulate(space, deltaTime, simulationLayers);
        }

        W.Space Valid(string method) => Live()
            ?? throw new InvalidOperationException($"PhysicsScene2D.{method}: {this} is not valid (the Scene that owned it was unloaded or destroyed).");

        static ContactFilter2D Legacy(int layerMask) => ContactFilter2D.CreateLegacyFilter(layerMask, float.NegativeInfinity, float.PositiveInfinity);

        public RaycastHit2D Linecast(Vector2 start, Vector2 end, int layerMask = -5) { using (Searching()) return Physics2D.LinecastFirstCore(start, end, Legacy(layerMask)); }
        public RaycastHit2D Linecast(Vector2 start, Vector2 end, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.LinecastFirstCore(start, end, contactFilter); }
        public int Linecast(Vector2 start, Vector2 end, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.LinecastNonAllocCore(start, end, Legacy(layerMask), results); }
        public int Linecast(Vector2 start, Vector2 end, ContactFilter2D contactFilter, RaycastHit2D[] results) { using (Searching()) return Physics2D.LinecastNonAllocCore(start, end, contactFilter, results); }
        public int Linecast(Vector2 start, Vector2 end, ContactFilter2D contactFilter, List<RaycastHit2D> results) { using (Searching()) return Physics2D.LinecastIntoCore(start, end, contactFilter, results); }
        public RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance, int layerMask = -5) { using (Searching()) return Physics2D.RaycastFirstCore(origin, direction, distance, Legacy(layerMask)); }
        public RaycastHit2D Raycast(Vector2 origin, Vector2 direction, float distance, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.RaycastFirstCore(origin, direction, distance, contactFilter); }
        public int Raycast(Vector2 origin, Vector2 direction, float distance, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.RaycastNonAllocCore(origin, direction, distance, Legacy(layerMask), results); }
        public int Raycast(Vector2 origin, Vector2 direction, float distance, ContactFilter2D contactFilter, RaycastHit2D[] results) { using (Searching()) return Physics2D.RaycastNonAllocCore(origin, direction, distance, contactFilter, results); }
        public int Raycast(Vector2 origin, Vector2 direction, float distance, ContactFilter2D contactFilter, List<RaycastHit2D> results) { using (Searching()) return Physics2D.RaycastIntoCore(origin, direction, distance, contactFilter, results); }
        public RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, int layerMask = -5) { using (Searching()) return Physics2D.CircleCastFirstCore(origin, radius, direction, distance, Legacy(layerMask)); }
        public RaycastHit2D CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.CircleCastFirstCore(origin, radius, direction, distance, contactFilter); }
        public int CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.CircleCastNonAllocCore(origin, radius, direction, distance, Legacy(layerMask), results); }
        public int CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D contactFilter, RaycastHit2D[] results) { using (Searching()) return Physics2D.CircleCastNonAllocCore(origin, radius, direction, distance, contactFilter, results); }
        public int CircleCast(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D contactFilter, List<RaycastHit2D> results) { using (Searching()) return Physics2D.CircleCastIntoCore(origin, radius, direction, distance, contactFilter, results); }
        public RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, int layerMask = -5) { using (Searching()) return Physics2D.BoxCastFirstCore(origin, size, angle, direction, distance, Legacy(layerMask)); }
        public RaycastHit2D BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.BoxCastFirstCore(origin, size, angle, direction, distance, contactFilter); }
        public int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.BoxCastNonAllocCore(origin, size, angle, direction, distance, Legacy(layerMask), results); }
        public int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter, RaycastHit2D[] results) { using (Searching()) return Physics2D.BoxCastNonAllocCore(origin, size, angle, direction, distance, contactFilter, results); }
        public int BoxCast(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter, List<RaycastHit2D> results) { using (Searching()) return Physics2D.BoxCastIntoCore(origin, size, angle, direction, distance, contactFilter, results); }
        public RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, int layerMask = -5) { using (Searching()) return Physics2D.CapsuleCastFirstCore(origin, size, capsuleDirection, angle, direction, distance, Legacy(layerMask)); }
        public RaycastHit2D CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.CapsuleCastFirstCore(origin, size, capsuleDirection, angle, direction, distance, contactFilter); }
        public int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.CapsuleCastNonAllocCore(origin, size, capsuleDirection, angle, direction, distance, Legacy(layerMask), results); }
        public int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter, RaycastHit2D[] results) { using (Searching()) return Physics2D.CapsuleCastNonAllocCore(origin, size, capsuleDirection, angle, direction, distance, contactFilter, results); }
        public int CapsuleCast(Vector2 origin, Vector2 size, CapsuleDirection2D capsuleDirection, float angle, Vector2 direction, float distance, ContactFilter2D contactFilter, List<RaycastHit2D> results) { using (Searching()) return Physics2D.CapsuleCastIntoCore(origin, size, capsuleDirection, angle, direction, distance, contactFilter, results); }
        public RaycastHit2D GetRayIntersection(Ray ray, float distance, int layerMask = -5) { using (Searching()) return Physics2D.GetRayIntersection(ray, distance, layerMask); }
        public int GetRayIntersection(Ray ray, float distance, RaycastHit2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.GetRayIntersectionNonAlloc(ray, results, distance, layerMask); }
        public int GetRayIntersection(Ray ray, float distance, List<RaycastHit2D> results, int layerMask = -5) { using (Searching()) return Physics2D.GetRayIntersection(ray, distance, results, layerMask); }
        public Collider2D OverlapPoint(Vector2 point, int layerMask = -5) { using (Searching()) return Physics2D.OverlapPointFirstCore(point, Legacy(layerMask)); }
        public Collider2D OverlapPoint(Vector2 point, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.OverlapPointFirstCore(point, contactFilter); }
        public int OverlapPoint(Vector2 point, Collider2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.OverlapPointNonAllocCore(point, Legacy(layerMask), results); }
        public int OverlapPoint(Vector2 point, ContactFilter2D contactFilter, Collider2D[] results) { using (Searching()) return Physics2D.OverlapPointNonAllocCore(point, contactFilter, results); }
        public int OverlapPoint(Vector2 point, ContactFilter2D contactFilter, List<Collider2D> results) { using (Searching()) return Physics2D.OverlapPointIntoCore(point, contactFilter, results); }
        public Collider2D OverlapCircle(Vector2 point, float radius, int layerMask = -5) { using (Searching()) return Physics2D.OverlapCircleFirstCore(point, radius, Legacy(layerMask)); }
        public Collider2D OverlapCircle(Vector2 point, float radius, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.OverlapCircleFirstCore(point, radius, contactFilter); }
        public int OverlapCircle(Vector2 point, float radius, Collider2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.OverlapCircleNonAllocCore(point, radius, Legacy(layerMask), results); }
        public int OverlapCircle(Vector2 point, float radius, ContactFilter2D contactFilter, Collider2D[] results) { using (Searching()) return Physics2D.OverlapCircleNonAllocCore(point, radius, contactFilter, results); }
        public int OverlapCircle(Vector2 point, float radius, ContactFilter2D contactFilter, List<Collider2D> results) { using (Searching()) return Physics2D.OverlapCircleIntoCore(point, radius, contactFilter, results); }
        public Collider2D OverlapBox(Vector2 point, Vector2 size, float angle, int layerMask = -5) { using (Searching()) return Physics2D.OverlapBoxFirstCore(point, size, angle, Legacy(layerMask)); }
        public Collider2D OverlapBox(Vector2 point, Vector2 size, float angle, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.OverlapBoxFirstCore(point, size, angle, contactFilter); }
        public int OverlapBox(Vector2 point, Vector2 size, float angle, Collider2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.OverlapBoxNonAllocCore(point, size, angle, Legacy(layerMask), results); }
        public int OverlapBox(Vector2 point, Vector2 size, float angle, ContactFilter2D contactFilter, Collider2D[] results) { using (Searching()) return Physics2D.OverlapBoxNonAllocCore(point, size, angle, contactFilter, results); }
        public int OverlapBox(Vector2 point, Vector2 size, float angle, ContactFilter2D contactFilter, List<Collider2D> results) { using (Searching()) return Physics2D.OverlapBoxIntoCore(point, size, angle, contactFilter, results); }
        public Collider2D OverlapArea(Vector2 pointA, Vector2 pointB, int layerMask = -5) { using (Searching()) return Physics2D.OverlapAreaFirstCore(pointA, pointB, Legacy(layerMask)); }
        public Collider2D OverlapArea(Vector2 pointA, Vector2 pointB, ContactFilter2D contactFilter) { using (Searching()) return Physics2D.OverlapAreaFirstCore(pointA, pointB, contactFilter); }
        public int OverlapArea(Vector2 pointA, Vector2 pointB, Collider2D[] results, int layerMask = -5) { using (Searching()) return Physics2D.OverlapAreaNonAllocCore(pointA, pointB, Legacy(layerMask), results); }
        public int OverlapArea(Vector2 pointA, Vector2 pointB, ContactFilter2D contactFilter, Collider2D[] results) { using (Searching()) return Physics2D.OverlapAreaNonAllocCore(pointA, pointB, contactFilter, results); }
        public int OverlapArea(Vector2 pointA, Vector2 pointB, ContactFilter2D contactFilter, List<Collider2D> results) { using (Searching()) return Physics2D.OverlapAreaIntoCore(pointA, pointB, contactFilter, results); }
    }
}

namespace UnityEngine
{
    public static partial class PhysicsSceneExtensions2D
    {
        /// <summary>The scene's own local 2D physics scene, or Physics2D.defaultPhysicsScene when it
        /// has none (6000.0 Scripting API, PhysicsSceneExtensions2D.GetPhysicsScene2D; measured:
        /// tests/projects/localphysics `*.create.*`, `both.*`, `loaded*.distinct2d`).</summary>
        public static PhysicsScene2D GetPhysicsScene2D(this UnityEngine.SceneManagement.Scene scene)
        {
            // Unbound's choice (unmeasured), as for GetPhysicsScene: the 6000.0 Scripting API
            // documents only valid scenes.
            if (!scene.IsValid())
                throw new ArgumentException("GetPhysicsScene2D: the Scene is not valid (it does not exist or has been unloaded).", nameof(scene));
            var space = W.LocalOf(scene.handle);
            return space != null ? new PhysicsScene2D(space.Handle) : Physics2D.defaultPhysicsScene;
        }
    }
}
