using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using R = Unbound.Runtime.ParticleRandom;

namespace UnityEngine
{
    /// <summary>
    /// Draws its particle system's particles: every frame and camera it builds one world-space mesh
    /// of camera-facing quads (billboard, stretched, horizontal, vertical) or instanced meshes,
    /// sorted by the sort mode, with the particle colors as vertex colors and the texture sheet
    /// animation in the uvs, drawn with the first material; trails are ribbons drawn with the
    /// trail material.
    /// </summary>
    [ClassId(199)]
    [RequireComponent(typeof(Transform))]
    public sealed partial class ParticleSystemRenderer : Renderer
    {
        /// <summary>A flipped packed sprite in Texture Sheet Animation was reported.</summary>
        static bool s_WarnedFlippedSheetSprite;

        ParticleSystemRenderMode m_RenderMode;
        ParticleSystemSortMode m_SortMode;
        float m_MinParticleSize;
        float m_MaxParticleSize = 0.5f;
        float m_CameraVelocityScale;
        float m_VelocityScale;
        float m_LengthScale = 2f;
        float m_SortingFudge;
        float m_NormalDirection = 1f;
        float m_ShadowBias;
        ParticleSystemRenderSpace m_RenderAlignment;
        Vector3 m_Pivot;
        Vector3 m_Flip;
        SpriteMaskInteraction m_MaskInteraction;
        bool m_EnableGPUInstancing = true;
        bool m_AllowRoll = true;
        bool m_FreeformStretching;
        bool m_RotateWithStretchDirection = true;
        ParticleSystemMeshDistribution m_MeshDistribution;
        internal readonly List<Mesh> m_Meshes = new List<Mesh>();
        readonly List<float> m_MeshWeightings = new List<float>();
        readonly List<ParticleSystemVertexStream> m_VertexStreams = new List<ParticleSystemVertexStream>
        {
            ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Normal, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV,
        };
        readonly List<ParticleSystemVertexStream> m_TrailVertexStreams = new List<ParticleSystemVertexStream>
        {
            ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Normal, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV,
        };
        bool m_CustomTrailStreams;
        /// <summary>The main streams were chosen (SetActiveVertexStreams or the serialized
        /// m_UseCustomVertexStreams); otherwise mesh particles take the mesh's own vertex layout.</summary>
        bool m_CustomVertexStreams;
        static readonly List<ParticleSystemVertexStream> s_TrailUnlitStreams = new List<ParticleSystemVertexStream>
        { ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV };
        static readonly List<ParticleSystemVertexStream> s_TrailLitStreams = new List<ParticleSystemVertexStream>
        { ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Normal, ParticleSystemVertexStream.Tangent, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV };

        ParticleSystem m_System;
        readonly Dictionary<Camera, Mesh> m_CameraMeshes = new Dictionary<Camera, Mesh>();
        Mesh m_FallbackMesh;
        Mesh m_FallbackTrailMesh;
        static readonly List<Camera> s_DeadCameras = new List<Camera>();
        internal readonly Geometry m_Geometry = new Geometry();

        /// <summary>A renderer added by script neither casts nor receives shadows (6000.0.71f1,
        /// tests/projects/particlemeshshape component/*); serialized ones read their own.</summary>
        public ParticleSystemRenderer()
        {
            shadowCastingMode = UnityEngine.Rendering.ShadowCastingMode.Off;
            receiveShadows = false;
            if (Compat.DefaultConstructorStateMeasured)
            {
                lightProbeUsage = UnityEngine.Rendering.LightProbeUsage.Off;
                reflectionProbeUsage = UnityEngine.Rendering.ReflectionProbeUsage.Off;
            }
        }

        public ParticleSystemRenderSpace alignment { get => m_RenderAlignment; set => m_RenderAlignment = value; }
        /// <summary>Mesh mode needs the particles' axes of rotation: a system switched to it turns
        /// the particles it already holds about up (6000.0.71f1, tests/projects/particlerender
        /// bake/mesh against meshrot/*); setting Mesh again changes nothing.</summary>
        public ParticleSystemRenderMode renderMode
        {
            get => m_RenderMode;
            set
            {
                bool switched = value == ParticleSystemRenderMode.Mesh && m_RenderMode != ParticleSystemRenderMode.Mesh;
                m_RenderMode = value;
                if (switched) System?.MaterializeAxisOfRotation();
            }
        }

        public ParticleSystemMeshDistribution meshDistribution { get => m_MeshDistribution; set => m_MeshDistribution = value; }
        public ParticleSystemSortMode sortMode { get => m_SortMode; set => m_SortMode = value; }
        public float lengthScale { get => m_LengthScale; set => m_LengthScale = value; }
        public float velocityScale { get => m_VelocityScale; set => m_VelocityScale = value; }
        public float cameraVelocityScale { get => m_CameraVelocityScale; set => m_CameraVelocityScale = value; }
        public float normalDirection { get => m_NormalDirection; set => m_NormalDirection = value; }
        public float shadowBias { get => m_ShadowBias; set => m_ShadowBias = value; }
        public float sortingFudge { get => m_SortingFudge; set => m_SortingFudge = value; }
        public float minParticleSize { get => m_MinParticleSize; set => m_MinParticleSize = value; }
        public float maxParticleSize { get => m_MaxParticleSize; set => m_MaxParticleSize = value; }
        public Vector3 pivot { get => m_Pivot; set => m_Pivot = value; }
        public Vector3 flip { get => m_Flip; set => m_Flip = value; }
        public SpriteMaskInteraction maskInteraction { get => m_MaskInteraction; set => m_MaskInteraction = value; }
        internal override SpriteMaskInteraction MaskInteraction => m_MaskInteraction;
        public bool enableGPUInstancing { get => m_EnableGPUInstancing; set => m_EnableGPUInstancing = value; }
        public bool allowRoll { get => m_AllowRoll; set => m_AllowRoll = value; }
        public bool freeformStretching { get => m_FreeformStretching; set => m_FreeformStretching = value; }
        public bool rotateWithStretchDirection { get => m_RotateWithStretchDirection; set => m_RotateWithStretchDirection = value; }

        public Material trailMaterial
        {
            get => m_Materials.Length > 1 ? m_Materials[1] : null;
            set
            {
                var materials = m_Materials;
                if (materials.Length < 2)
                {
                    Array.Resize(ref materials, 2);
                    m_Materials = materials;
                }
                materials[1] = value;
            }
        }

        public Mesh mesh
        {
            get => m_Meshes.Count > 0 ? m_Meshes[0] : null;
            set
            {
                if (m_Meshes.Count == 0) m_Meshes.Add(value);
                else m_Meshes[0] = value;
            }
        }

        public int meshCount => m_Meshes.Count;
        public int activeVertexStreamsCount => m_VertexStreams.Count;
        public int activeTrailVertexStreamsCount => m_TrailVertexStreams.Count;
        /// <summary>Whether the material's shader can draw the particles instanced: a pass of its
        /// active SubShader declares procedural instancing (the built-in particle Standard
        /// shaders; Standard's ordinary instancing does not count), whatever the render mode
        /// (Unity 6000.0.71f1, tests/projects/particlerender instancing/*). Unbound still draws
        /// them one by one.</summary>
        public bool supportsMeshInstancing
        {
            get
            {
                var shader = sharedMaterial != null ? sharedMaterial.shader : null;
                if (shader == null) return false;
                return shader.HasProceduralInstancingPass("ParticleSystemRenderer.supportsMeshInstancing");
            }
        }

        public int GetMeshes([global::System.Runtime.InteropServices.Out] Mesh[] meshes)
        {
            if (meshes == null) throw new ArgumentNullException(nameof(meshes));
            int n = Math.Min(meshes.Length, m_Meshes.Count);
            for (int i = 0; i < n; i++) meshes[i] = m_Meshes[i];
            return n;
        }

        public void SetMeshes(Mesh[] meshes, int size)
        {
            m_Meshes.Clear();
            if (meshes == null) return;
            for (int i = 0; i < size && i < meshes.Length; i++) m_Meshes.Add(meshes[i]);
        }

        public void SetMeshes(Mesh[] meshes) => SetMeshes(meshes, meshes?.Length ?? 0);

        public int GetMeshWeightings([global::System.Runtime.InteropServices.Out] float[] weightings)
        {
            if (weightings == null) throw new ArgumentNullException(nameof(weightings));
            int n = Math.Min(weightings.Length, m_MeshWeightings.Count);
            for (int i = 0; i < n; i++) weightings[i] = m_MeshWeightings[i];
            return n;
        }

        public void SetMeshWeightings(float[] weightings, int size)
        {
            m_MeshWeightings.Clear();
            if (weightings == null) return;
            for (int i = 0; i < size && i < weightings.Length; i++) m_MeshWeightings.Add(weightings[i]);
        }

        public void SetMeshWeightings(float[] weightings) => SetMeshWeightings(weightings, weightings?.Length ?? 0);

        public void SetActiveVertexStreams(List<ParticleSystemVertexStream> streams)
        {
            m_VertexStreams.Clear();
            if (streams != null) m_VertexStreams.AddRange(streams);
            m_CustomVertexStreams = true;
        }

        public void GetActiveVertexStreams(List<ParticleSystemVertexStream> streams)
        {
            if (streams == null) throw new ArgumentNullException(nameof(streams));
            streams.Clear();
            streams.AddRange(m_VertexStreams);
        }

        public void SetActiveTrailVertexStreams(List<ParticleSystemVertexStream> streams)
        {
            m_CustomTrailStreams = true;
            m_TrailVertexStreams.Clear();
            if (streams != null) m_TrailVertexStreams.AddRange(streams);
        }

        public void GetActiveTrailVertexStreams(List<ParticleSystemVertexStream> streams)
        {
            if (streams == null) throw new ArgumentNullException(nameof(streams));
            streams.Clear();
            streams.AddRange(m_TrailVertexStreams);
        }

#pragma warning disable CS0618
        /// <summary>The streams each of the obsolete flags stands for: the one that says whether
        /// the flag is on, the ones enabling it adds after it, and the ones disabling it removes
        /// (Random removes StableRandomXYZW, not the XYZ it adds). Unity 6000.0.71f1,
        /// tests/projects/particlerender streams/*.</summary>
        static readonly (ParticleSystemVertexStreams Flag, ParticleSystemVertexStream[] Added, ParticleSystemVertexStream[] Removed)[] s_LegacyStreams =
        {
            Same(ParticleSystemVertexStreams.Position, ParticleSystemVertexStream.Position),
            Same(ParticleSystemVertexStreams.Normal, ParticleSystemVertexStream.Normal),
            Same(ParticleSystemVertexStreams.Tangent, ParticleSystemVertexStream.Tangent),
            Same(ParticleSystemVertexStreams.Color, ParticleSystemVertexStream.Color),
            Same(ParticleSystemVertexStreams.UV, ParticleSystemVertexStream.UV),
            Same(ParticleSystemVertexStreams.UV2BlendAndFrame, ParticleSystemVertexStream.UV2, ParticleSystemVertexStream.AnimBlend, ParticleSystemVertexStream.AnimFrame),
            Same(ParticleSystemVertexStreams.CenterAndVertexID, ParticleSystemVertexStream.Center, ParticleSystemVertexStream.VertexID),
            Same(ParticleSystemVertexStreams.Size, ParticleSystemVertexStream.SizeXYZ),
            Same(ParticleSystemVertexStreams.Rotation, ParticleSystemVertexStream.Rotation3D),
            Same(ParticleSystemVertexStreams.Velocity, ParticleSystemVertexStream.Velocity),
            Same(ParticleSystemVertexStreams.Lifetime, ParticleSystemVertexStream.AgePercent, ParticleSystemVertexStream.InvStartLifetime),
            Same(ParticleSystemVertexStreams.Custom1, ParticleSystemVertexStream.Custom1XYZW),
            Same(ParticleSystemVertexStreams.Custom2, ParticleSystemVertexStream.Custom2XYZW),
            (ParticleSystemVertexStreams.Random,
                new[] { ParticleSystemVertexStream.StableRandomXYZ, ParticleSystemVertexStream.VaryingRandomX },
                new[] { ParticleSystemVertexStream.StableRandomXYZW, ParticleSystemVertexStream.VaryingRandomX }),
        };

        static (ParticleSystemVertexStreams, ParticleSystemVertexStream[], ParticleSystemVertexStream[]) Same(ParticleSystemVertexStreams flag, params ParticleSystemVertexStream[] streams) =>
            (flag, streams, streams);

        void SetLegacyStreams(ParticleSystemVertexStreams streams, bool enabled)
        {
            var list = new List<ParticleSystemVertexStream>(m_VertexStreams);
            foreach (var (flag, added, removed) in s_LegacyStreams)
            {
                if ((streams & flag) == 0) continue;
                if (!enabled)
                    foreach (var s in removed) list.Remove(s);
                else if (!list.Contains(added[0]))
                    list.AddRange(added);
            }
            SetActiveVertexStreams(list);
        }

        [global::System.@ObsoleteAttribute("EnableVertexStreams is deprecated. Use SetActiveVertexStreams instead.", false)]
        public void EnableVertexStreams(ParticleSystemVertexStreams streams) => SetLegacyStreams(streams, true);

        [global::System.@ObsoleteAttribute("DisableVertexStreams is deprecated. Use SetActiveVertexStreams instead.", false)]
        public void DisableVertexStreams(ParticleSystemVertexStreams streams) => SetLegacyStreams(streams, false);

        [global::System.@ObsoleteAttribute("AreVertexStreamsEnabled is deprecated. Use GetActiveVertexStreams instead.", false)]
        public bool AreVertexStreamsEnabled(ParticleSystemVertexStreams streams) => GetEnabledVertexStreams(streams) == streams;

        [global::System.@ObsoleteAttribute("GetEnabledVertexStreams is deprecated. Use GetActiveVertexStreams instead.", false)]
        public ParticleSystemVertexStreams GetEnabledVertexStreams(ParticleSystemVertexStreams streams)
        {
            var enabled = ParticleSystemVertexStreams.None;
            foreach (var (flag, added, _) in s_LegacyStreams)
                if (m_VertexStreams.Contains(added[0])) enabled |= flag;
            return enabled & streams;
        }
#pragma warning restore CS0618

        static ParticleSystemBakeMeshOptions LegacyBakeOptions(bool useTransform) =>
            !useTransform ? ParticleSystemBakeMeshOptions.Default
            : Compat.ParticleTrailsAndBakeMeasured ? ParticleSystemBakeMeshOptions.BakeRotationAndScale
            : ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition;

        [Obsolete("BakeMesh with useTransform is deprecated. Use BakeMesh with ParticleSystemBakeMeshOptions instead.", false)]
        public void BakeMesh(Mesh mesh, bool useTransform = false) =>
            BakeMesh(mesh, Camera.main, LegacyBakeOptions(useTransform));

        [Obsolete("BakeMesh with useTransform is deprecated. Use BakeMesh with ParticleSystemBakeMeshOptions instead.", false)]
        public void BakeMesh(Mesh mesh, Camera camera, bool useTransform = false) =>
            BakeMesh(mesh, camera, LegacyBakeOptions(useTransform));

        [Obsolete("BakeTrailsMesh with useTransform is deprecated. Use BakeTrailsMesh with ParticleSystemBakeMeshOptions instead.", false)]
        public void BakeTrailsMesh(Mesh mesh, bool useTransform = false) =>
            BakeTrailsMesh(mesh, Camera.main, LegacyBakeOptions(useTransform));

        [Obsolete("BakeTrailsMesh with useTransform is deprecated. Use BakeTrailsMesh with ParticleSystemBakeMeshOptions instead.", false)]
        public void BakeTrailsMesh(Mesh mesh, Camera camera, bool useTransform = false) =>
            BakeTrailsMesh(mesh, camera, LegacyBakeOptions(useTransform));

        public void BakeMesh(Mesh mesh, ParticleSystemBakeMeshOptions options) => BakeMesh(mesh, Camera.main, options);

        /// <summary>The camera-facing geometry with the selected parts of the simulation pose.
        /// World-space systems already contain their world pose.</summary>
        internal bool BuildDirectMesh(Camera camera, Mesh mesh, out Texture spriteTexture, out Vector3 center)
        {
            spriteTexture = null;
            center = transform.position;
            var ps = System;
            if (ps == null || ps.m_DrawPending || ps.m_Count == 0 || m_RenderMode == ParticleSystemRenderMode.None)
                return false;
            mesh.Clear(false);
            if (!m_Geometry.Build(this, ps, View.Of(camera))) return false;
            m_Geometry.WriteTo(mesh, Matrix4x4.identity);
            spriteTexture = m_Geometry.Texture;
            center = m_Geometry.Center;
            return mesh.m_Vertices != null && mesh.m_Vertices.Length > 0 && mesh.m_SubMeshes.Count > 0;
        }

        internal bool BuildDirectTrailsMesh(Camera camera, Mesh mesh, out Vector3 center)
        {
            center = transform.position;
            var ps = System;
            if (ps == null || ps.m_DrawPending || !ps.m_Trails.enabled) return false;
            mesh.Clear(false);
            if (!m_TrailGeometry.BuildTrails(ps, View.Of(camera), TrailStreams(ps))) return false;
            m_TrailGeometry.WriteTo(mesh, Matrix4x4.identity);
            center = m_TrailGeometry.Center;
            return mesh.m_Vertices != null && mesh.m_Vertices.Length > 0 && mesh.m_SubMeshes.Count > 0;
        }

        public void BakeMesh(Mesh mesh, Camera camera, ParticleSystemBakeMeshOptions options)
        {
            if (mesh == null) throw new ArgumentNullException(nameof(mesh), "The mesh to bake into is null.");
            if (camera == null) throw new ArgumentNullException(nameof(camera), "The camera used for baking is null.");
            var view = View.Of(camera);
            mesh.Clear(false);
            var system = System;
            if (system == null) return;
            var pose = Matrix4x4.identity;
            if (system.m_Main.simulationSpace != ParticleSystemSimulationSpace.World
                && (options & ParticleSystemBakeMeshOptions.BakeRotationAndScale) != 0)
            {
                pose = system.SimulationToWorld();
                if ((options & ParticleSystemBakeMeshOptions.BakePosition) == 0) pose.m03 = pose.m13 = pose.m23 = 0f;
            }
            m_Geometry.Baking = true;
            try
            {
                if (!m_Geometry.Build(this, system, view, pose)) return;
            }
            finally { m_Geometry.Baking = false; }
            // The Editor gathers the baked vertices' bounds in order, a NaN vertex replacing them
            // and the next finite one replacing that again: a mesh whose last vertex is NaN (a
            // freeform particle at rest drawn last) has no valid bounds and bakes empty
            // (6000.0.71f1, tests/projects/particlerender freemove/*/rest*, stretch/*freeform*).
            if (m_Geometry.VertexCount > 0 && !IsFinite(m_Geometry.Positions[m_Geometry.VertexCount - 1])) return;
            m_Geometry.WriteTo(mesh, Matrix4x4.identity);
        }

        static bool IsFinite(Vector3 v) => float.IsFinite(v.x) && float.IsFinite(v.y) && float.IsFinite(v.z);

        public void BakeTrailsMesh(Mesh mesh, ParticleSystemBakeMeshOptions options) => BakeTrailsMesh(mesh, Camera.main, options);

        List<ParticleSystemVertexStream> TrailStreams(ParticleSystem ps) => m_CustomTrailStreams ? m_TrailVertexStreams
            : ps.m_Trails.generateLightingData ? s_TrailLitStreams : s_TrailUnlitStreams;

        public void BakeTrailsMesh(Mesh mesh, Camera camera, ParticleSystemBakeMeshOptions options)
        {
            if (mesh == null) throw new ArgumentNullException(nameof(mesh), "The mesh to bake into is null.");
            if (camera == null) throw new ArgumentNullException(nameof(camera), "The camera used for baking is null.");
            mesh.Clear(false);
            var ps = System;
            if (ps == null || !ps.m_Trails.enabled) return;
            var pose = Matrix4x4.identity;
            if (!ps.m_Trails.worldSpace && ps.m_Main.simulationSpace != ParticleSystemSimulationSpace.World
                && (options & ParticleSystemBakeMeshOptions.BakeRotationAndScale) != 0)
            {
                pose = ps.SimulationToWorld();
                if ((options & ParticleSystemBakeMeshOptions.BakePosition) == 0) pose.m03 = pose.m13 = pose.m23 = 0f;
            }
            bool built = m_TrailGeometry.BuildTrails(ps, View.Of(camera), TrailStreams(ps), pose);
            if (ps.m_Trails.mode == ParticleSystemTrailMode.Ribbon && ps.m_Trails.ribbonCount > 1
                && ps.m_Count > 1 && Compat.ParticleRibbonBakeRejectsMultipleStrips)
            {
                Debug.LogError($"Failed setting triangles. Some indices are referencing out of bounds vertices. IndexCount: {(ps.m_Count - 1) * 6}, VertexCount: {ps.m_Count * 2}");
                m_TrailGeometry.IndexCount = 0;
            }
            if (built)
            {
                m_TrailGeometry.WriteTo(mesh, Matrix4x4.identity);
                mesh.m_SubMeshes[0].Measure(mesh.m_Vertices);
            }
            else if (ps.m_Count > 0)
                m_TrailGeometry.WriteEmptyStreamLayout(mesh);
        }

        public int BakeTexture(ref Texture2D verticesTexture, ParticleSystemBakeTextureOptions options) =>
            BakeTexture(ref verticesTexture, Camera.main, options);

        /// <summary>Mesh particles are only baked with an indices texture: without one the Editor
        /// throws (6000.0.71f1, tests/projects/particlerender meshrot/*/texture/noindices).</summary>
        public int BakeTexture(ref Texture2D verticesTexture, Camera camera, ParticleSystemBakeTextureOptions options)
        {
            if (m_RenderMode == ParticleSystemRenderMode.Mesh)
                throw new InvalidOperationException("Baking mesh particles to texture requires supplying an indices texture");
            Texture2D none = null;
            return BakeTextures(ref verticesTexture, ref none, false, camera, options, trails: false);
        }

        public int BakeTexture(ref Texture2D verticesTexture, ref Texture2D indicesTexture, ParticleSystemBakeTextureOptions options) =>
            BakeTexture(ref verticesTexture, ref indicesTexture, Camera.main, options);

        public int BakeTexture(ref Texture2D verticesTexture, ref Texture2D indicesTexture, Camera camera, ParticleSystemBakeTextureOptions options) =>
            BakeTextures(ref verticesTexture, ref indicesTexture, true, camera, options, trails: false);

        public int BakeTrailsTexture(ref Texture2D verticesTexture, ref Texture2D indicesTexture, ParticleSystemBakeTextureOptions options) =>
            BakeTrailsTexture(ref verticesTexture, ref indicesTexture, Camera.main, options);

        public int BakeTrailsTexture(ref Texture2D verticesTexture, ref Texture2D indicesTexture, Camera camera, ParticleSystemBakeTextureOptions options) =>
            BakeTextures(ref verticesTexture, ref indicesTexture, true, camera, options, trails: true);

        // ------------------------------------------------------------------ rendering

        ParticleSystem System
        {
            get
            {
                if (m_System == null || m_System.m_GameObject != m_GameObject)
                    m_System = m_GameObject != null ? m_GameObject.GetComponent<ParticleSystem>() : null;
                return m_System;
            }
        }

        ParticleSystem m_CachedLocalBoundsSystem;
        Transform m_CachedLocalBoundsTransform;
        int m_CachedLocalBoundsVersion = -1;
        int m_CachedLocalBoundsCount = -1;
        int m_CachedLocalBoundsTransformVersion = -1;
        Matrix4x4 m_CachedLocalBoundsToWorld;
        Vector3 m_CachedLocalBoundsScale;
        Bounds m_CachedLocalBounds;

        static bool SameMatrixBits(in Matrix4x4 a, in Matrix4x4 b) =>
            FloatBits.Same(a.m00, b.m00) && FloatBits.Same(a.m10, b.m10) && FloatBits.Same(a.m20, b.m20) && FloatBits.Same(a.m30, b.m30)
            && FloatBits.Same(a.m01, b.m01) && FloatBits.Same(a.m11, b.m11) && FloatBits.Same(a.m21, b.m21) && FloatBits.Same(a.m31, b.m31)
            && FloatBits.Same(a.m02, b.m02) && FloatBits.Same(a.m12, b.m12) && FloatBits.Same(a.m22, b.m22) && FloatBits.Same(a.m32, b.m32)
            && FloatBits.Same(a.m03, b.m03) && FloatBits.Same(a.m13, b.m13) && FloatBits.Same(a.m23, b.m23) && FloatBits.Same(a.m33, b.m33);

        internal override Bounds GetLocalBounds()
        {
            var ps = System;
            if (ps == null || ps.m_Count == 0) return default;
            var toWorld = ps.SimulationToWorld();
            var scale = ps.EmitterScale();
            var t = m_GameObject.m_Transform;
            int tVer = t.SyncedVersion;
            int psVer = ps.m_ParticleStateVersion;
            int count = ps.m_Count;
            if (ReferenceEquals(ps, m_CachedLocalBoundsSystem)
                && ReferenceEquals(t, m_CachedLocalBoundsTransform)
                && psVer == m_CachedLocalBoundsVersion
                && count == m_CachedLocalBoundsCount
                && tVer == m_CachedLocalBoundsTransformVersion
                && FloatBits.Same(scale, m_CachedLocalBoundsScale)
                && SameMatrixBits(in toWorld, in m_CachedLocalBoundsToWorld))
            {
                return m_CachedLocalBounds;
            }
            var world = WorldBounds(ps, in toWorld, scale);
            // The world box back in the transform's space (its corners' box).
            var inv = t.worldToLocalMatrix;
            var c = inv.MultiplyPoint3x4(world.center);
            var e = world.extents;
            var x = inv.MultiplyVector(new Vector3(e.x, 0, 0));
            var y = inv.MultiplyVector(new Vector3(0, e.y, 0));
            var z = inv.MultiplyVector(new Vector3(0, 0, e.z));
            var extents = new Vector3(
                Mathf.Abs(x.x) + Mathf.Abs(y.x) + Mathf.Abs(z.x),
                Mathf.Abs(x.y) + Mathf.Abs(y.y) + Mathf.Abs(z.y),
                Mathf.Abs(x.z) + Mathf.Abs(y.z) + Mathf.Abs(z.z));
            var local = new Bounds(c, extents * 2f);
            m_CachedLocalBoundsSystem = ps;
            m_CachedLocalBoundsTransform = t;
            m_CachedLocalBoundsVersion = psVer;
            m_CachedLocalBoundsCount = count;
            m_CachedLocalBoundsTransformVersion = tVer;
            m_CachedLocalBoundsToWorld = toWorld;
            m_CachedLocalBoundsScale = scale;
            m_CachedLocalBounds = local;
            return local;
        }

        // ------------------------------------------------------------------ culling bounds

        Bounds m_CullingBounds;
        bool m_CullingBoundsCoverDraw, m_ComputedApproximateBounds;
        /// <summary>The system's bounds generation and simulation-to-world matrix the culling
        /// bounds were computed with: frozen bounds follow the emitter's pose since then.</summary>
        int m_CullingBoundsGeneration = -1;
        Matrix4x4 m_CullingBoundsToWorld;
        Bounds m_ComputedCullingBounds;
        int m_CullingBoundsFrame = -1, m_CullingBoundsCount = -1;
        float m_CullingBoundsTime = -1f;

        /// <summary>Half the diagonal of a unit cube: a quad of a particle's size, at any rotation,
        /// lies within this many sizes of its centre.</summary>
        const float HalfCubeDiagonal = 0.8660254f;

        internal override Bounds CullingBounds => m_CullingBounds;

        internal bool UsesMeasuredAnimationVisibility
        {
            get
            {
                if (!Compat.RenderingMeasured || GraphicsSettings.currentRenderPipeline != null || RenderPipelineManager.currentPipeline != null)
                    return false;
                bool trailOnly = m_RenderMode == ParticleSystemRenderMode.None;
                if (!trailOnly && m_RenderMode != ParticleSystemRenderMode.Billboard
                    && (m_RenderMode != ParticleSystemRenderMode.Stretch || m_FreeformStretching))
                    return false;

                var ps = System;
                if (ps == null || ps.m_Main.simulationSpace == ParticleSystemSimulationSpace.Custom) return false;
                var trails = ps.m_Trails;
                if (!trails.enabled && !ps.HasAliveTrails) return !trailOnly;
                // Visibility follows the trail centerline and particle size with renderMode None
                // as well. Wide and narrow width curves produce the same edges (particleanimvisibility).
                return trails.mode == ParticleSystemTrailMode.PerParticle && trails.sizeAffectsWidth
                    && !(ps.m_BoundsFrozen && trails.worldSpace);
            }
        }

        internal override bool NothingToDraw => System is ParticleSystem ps && ps.m_DrawPending;

        internal bool CachedCullingBoundsCoverDraw => m_CullingBoundsCoverDraw;

        /// <summary>Whether <see cref="CullingBounds"/> cover everything the renderer draws, so
        /// cameras may cull it by them (see <see cref="ParticleSystem.CullingFrameUpdate"/>).</summary>
        internal bool CullingBoundsCoverDraw
        {
            get
            {
                PrepareCullingBounds();
                return m_CullingBoundsCoverDraw;
            }
        }

        // The simulation diagnostic checks eligibility without preparing a renderer that no camera has seen.
        internal bool DrawNeedsApproximateBounds => !BoundsCoverDraw(System);

        bool BoundsCoverDraw(ParticleSystem ps) =>
            ps != null && !ps.m_Trails.enabled && !ps.HasAliveTrails && !(m_MinParticleSize > 0f)
            && !(m_RenderMode == ParticleSystemRenderMode.Stretch && m_CameraVelocityScale != 0f);

        /// <summary>Computes the renderer's visibility bounds once per frame and simulation state.
        /// The conservative draw bounds include render mode reach, size and pivot. Trails, minimum
        /// screen size and camera-velocity stretching use approximate visibility bounds.</summary>
        internal override void PrepareCullingBounds()
        {
            var ps = System;
            int frame = Time.frameCount;
            if (ps != null)
            {
                // Frames with zero frame time keep the bounds the system had (see
                // ParticleSystem.m_HasBounds); a render before any update gives it bounds.
                if (ps.m_BoundsFrozen && m_CullingBoundsFrame >= 0 && m_CullingBoundsGeneration == ps.m_BoundsGeneration)
                {
                    // The kept bounds move with the emitter (a local-space system moved while time
                    // stands still; world-space ones stay put).
                    if (m_CullingBoundsCoverDraw || (m_ComputedApproximateBounds && UsesMeasuredApproximateBounds))
                    {
                        var moved = ps.SimulationToWorld() * m_CullingBoundsToWorld.inverseDoublePrecision;
                        m_CullingBounds = TransformBounds(m_ComputedCullingBounds, moved);
                    }
                    else
                        m_CullingBounds = bounds;
                    return;
                }
                if (!ps.m_HasBounds && !ps.m_DrawPending) ps.m_HasBounds = true;
                m_CullingBoundsGeneration = ps.m_BoundsGeneration;
            }
            if (ps != null && frame == m_CullingBoundsFrame && ps.m_TotalTime == m_CullingBoundsTime && ps.m_Count == m_CullingBoundsCount) return;
            m_CullingBoundsFrame = frame;
            m_CullingBoundsTime = ps != null ? ps.m_TotalTime : -1f;
            m_CullingBoundsCount = ps != null ? ps.m_Count : -1;
            m_CullingBoundsCoverDraw = BoundsCoverDraw(ps);
            m_ComputedApproximateBounds = !m_CullingBoundsCoverDraw && ps != null && UsesMeasuredApproximateBounds;
            if (!m_CullingBoundsCoverDraw)
            {
                if (m_ComputedApproximateBounds)
                {
                    m_CullingBoundsToWorld = ps.SimulationToWorld();
                    m_CullingBounds = m_ComputedCullingBounds = ApproximateCullingBounds(ps, m_CullingBoundsToWorld);
                }
                else
                    m_CullingBounds = bounds;
                return;
            }
            float reach;
            switch (m_RenderMode)
            {
                case ParticleSystemRenderMode.Stretch: reach = HalfCubeDiagonal + Mathf.Abs(m_LengthScale); break;
                case ParticleSystemRenderMode.Mesh: reach = MeshReach(); break;
                case ParticleSystemRenderMode.None: reach = 0f; break;
                default: reach = HalfCubeDiagonal; break;
            }
            // A stretched quad's pivot moves it pivot.x sizes along and 2·pivot.y sizes across
            // (see Geometry.AddStretched); other quads move by the pivot in sizes. For 6000.0
            // meshes, MeshReach already includes the mesh-bounds-scaled pivot offset.
            if (!(Compat.ParticleTrailsAndBakeMeasured && m_RenderMode == ParticleSystemRenderMode.Mesh))
                reach += m_RenderMode == ParticleSystemRenderMode.Stretch ? Mathf.Abs(m_Pivot.x) + 2f * Mathf.Abs(m_Pivot.y) : m_Pivot.magnitude;
            // The speed part of a stretched length is the simulation-space speed, unscaled.
            float speedReach = m_RenderMode == ParticleSystemRenderMode.Stretch ? Mathf.Abs(m_VelocityScale) : 0f;
            var toWorld = ps.SimulationToWorld();
            var scale = ps.EmitterScale();
            float maxScale = LargestAxis(scale);
            bool hierarchyLocalAligned = Compat.ParticleTrailsAndBakeMeasured
                && ps.m_Main.scalingMode == ParticleSystemScalingMode.Hierarchy
                && ps.m_Main.simulationSpace == ParticleSystemSimulationSpace.Local
                && m_RenderAlignment == ParticleSystemRenderSpace.Local
                && (m_RenderMode == ParticleSystemRenderMode.Billboard || m_RenderMode == ParticleSystemRenderMode.Mesh);
            var linearScale = hierarchyLocalAligned
                ? new Vector3(RowLength(toWorld, 0), RowLength(toWorld, 1), RowLength(toWorld, 2))
                : Vector3.zero;
            // The particles' bounds; a system without one is a point at its emitter (6000.0.71f1,
            // particlerender firstvis/paused/stale: particles out of view, emitter in view, unseen).
            var emitter = m_GameObject.m_Transform.position;
            Vector3 min = new Vector3(float.MaxValue, float.MaxValue, float.MaxValue), max = -min;
            bool any = false;
            for (int i = 0; i < ps.m_Count; i++)
            {
                ref var p = ref ps.m_Particles[i];
                if (p.IsTrailCarrier) continue;
                var w = toWorld.MultiplyPoint3x4(p.m_Position);
                var s = ps.CurrentSize3D(ref p);
                float baseReach = reach * LargestAxis(s);
                float r = baseReach * maxScale;
                if (speedReach > 0f)
                {
                    var vel = p.m_Velocity + p.m_AnimatedVelocity;
                    r += speedReach * (Compat.ParticleTrailsAndBakeMeasured ? toWorld.MultiplyVector(vel).magnitude : vel.magnitude);
                }
                var ext = hierarchyLocalAligned
                    ? Vector3.Max(new Vector3(r, r, r), linearScale * baseReach)
                    : new Vector3(r, r, r);
                min = Vector3.Min(min, w - ext);
                max = Vector3.Max(max, w + ext);
                any = true;
            }
            if (!any) min = max = emitter;
            // Cameras treat bounds without extent as unknown (always seen); an empty system's
            // point at its emitter is seen only in view (6000.0.71f1, tests/projects/particlerender
            // firstvis/*_empty_*), so the point keeps a minimal extent.
            m_CullingBounds = new Bounds((min + max) * 0.5f, Vector3.Max(max - min, new Vector3(MinCullingExtent, MinCullingExtent, MinCullingExtent)));
            m_ComputedCullingBounds = m_CullingBounds;
            m_CullingBoundsToWorld = toWorld;
        }

        bool UsesMeasuredApproximateBounds => UsesMeasuredAnimationVisibility && !HasCustomBounds;

        // The measured bounds enclose particle positions and expand by a uniform margin from the
        // largest configured start size or sampled live size (particleanimvisibility).
        Bounds ApproximateCullingBounds(ParticleSystem ps, Matrix4x4 toWorld)
        {
            var scale = ps.EmitterScale();
            float largest = Mathf.Abs(ps.m_Main.startSizeX.MaxValue);
            if (ps.m_Main.startSize3D)
                largest = Mathf.Max(largest, Mathf.Max(Mathf.Abs(ps.m_Main.startSizeY.MaxValue), Mathf.Abs(ps.m_Main.startSizeZ.MaxValue)));

            Vector3 min = new Vector3(float.MaxValue, float.MaxValue, float.MaxValue), max = -min;
            void Include(Vector3 point)
            {
                min = Vector3.Min(min, point);
                max = Vector3.Max(max, point);
            }

            for (int i = 0; i < ps.m_Count; i++)
            {
                ref var particle = ref ps.m_Particles[i];
                if (particle.IsTrailCarrier) continue;
                var position = toWorld.MultiplyPoint3x4(particle.m_Position);
                Include(position);
                var size = ps.CurrentSize3D(ref particle);
                largest = Mathf.Max(largest, LargestAxis(size));
                if (m_RenderMode == ParticleSystemRenderMode.Stretch)
                {
                    var velocity = particle.m_Velocity + particle.m_AnimatedVelocity;
                    var worldVelocity = toWorld.MultiplyVector(velocity);
                    var direction = worldVelocity.normalized;
                    float length = size.y * Mathf.Abs(scale.x) * m_LengthScale
                        + (Compat.ParticleTrailsAndBakeMeasured ? worldVelocity.magnitude : velocity.magnitude) * m_VelocityScale;
                    Include(position - direction * length);
                }
            }

            if (ps.HasAliveTrails)
            {
                var trailToWorld = ps.m_Trails.worldSpace ? Matrix4x4.identity : toWorld;
                foreach (var trail in ps.m_TrailList)
                {
                    if (trail == null || trail.Points.Count == 0) continue;
                    Include(trailToWorld.MultiplyPoint3x4(trail.Head));
                    foreach (var point in trail.Points)
                        Include(trailToWorld.MultiplyPoint3x4(point));
                }
            }

            if (min.x > max.x) min = max = m_GameObject.m_Transform.position;
            float margin = Mathf.Max(MinCullingExtent, 2f * VisibilityRadiusPerSize * largest * LargestAxis(scale));
            return new Bounds((min + max) * .5f, max - min + margin * Vector3.one);
        }

        static float LargestAxis(Vector3 v) => Mathf.Max(Mathf.Abs(v.x), Mathf.Max(Mathf.Abs(v.y), Mathf.Abs(v.z)));

        static float RowLength(in Matrix4x4 m, int row) =>
            Mathf.Sqrt(m[row, 0] * m[row, 0] + m[row, 1] * m[row, 1] + m[row, 2] * m[row, 2]);

        const float VisibilityRadiusPerSize = .71f;

        /// <summary>The smallest size of particle culling bounds (see PrepareCullingBounds).</summary>
        const float MinCullingExtent = 1e-4f;

        /// <summary>How far from a particle's centre its mesh reaches, in particle sizes: the
        /// farthest corner of any of the renderer's meshes.</summary>
        float MeshReach()
        {
            float reach = 0f;
            bool scaledPivot = Compat.ParticleTrailsAndBakeMeasured && m_Pivot != Vector3.zero;
            foreach (var mesh in m_Meshes)
            {
                if (mesh == null) continue;
                var b = mesh.bounds;
                var center = b.center;
                if (scaledPivot)
                {
                    var s = b.size;
                    center += new Vector3(m_Pivot.x * s.x, m_Pivot.y * s.y, -m_Pivot.z * s.z);
                }
                reach = Mathf.Max(reach, center.magnitude + b.extents.magnitude);
            }
            return reach;
        }

        static Bounds WorldBounds(ParticleSystem ps, in Matrix4x4 toWorld, Vector3 scale)
        {
            float halfMaxScale = 0.5f * LargestAxis(scale);
            bool worldSpace = ps.m_Main.simulationSpace == ParticleSystemSimulationSpace.World;
            bool simpleSize = !ps.m_Size.enabled && !ps.m_SizeBySpeed.enabled && !ps.m_Noise.enabled;
            bool size3D = ps.m_Storage3DSize;
            float minX = float.MaxValue, minY = float.MaxValue, minZ = float.MaxValue;
            float maxX = -float.MaxValue, maxY = -float.MaxValue, maxZ = -float.MaxValue;
            var particles = ps.m_Particles;
            int count = ps.m_Count;
            for (int i = 0; i < count; i++)
            {
                ref var p = ref particles[i];
                Vector3 w = worldSpace ? p.m_Position : toWorld.MultiplyPoint3x4(p.m_Position);
                float maxAxisSize;
                if (simpleSize)
                {
                    maxAxisSize = size3D ? LargestAxis(p.m_StartSize) : Mathf.Abs(p.m_StartSize.x);
                }
                else
                {
                    maxAxisSize = LargestAxis(ps.CurrentSize3D(ref p));
                }
                float r = halfMaxScale * maxAxisSize;
                float lx = w.x - r, ly = w.y - r, lz = w.z - r;
                float hx = w.x + r, hy = w.y + r, hz = w.z + r;
                if (lx < minX) minX = lx;
                if (ly < minY) minY = ly;
                if (lz < minZ) minZ = lz;
                if (hx > maxX) maxX = hx;
                if (hy > maxY) maxY = hy;
                if (hz > maxZ) maxZ = hz;
            }
            var b = new Bounds();
            b.SetMinMax(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
            return b;
        }

        internal override void CollectDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var ps = System;
            if (ps == null || ps.m_DrawPending) return;
            CollectTrails(ps, camera, into);
            if (ps.m_Count == 0 || m_RenderMode == ParticleSystemRenderMode.None) return;
            // Without a material the particles draw with the error material (measured: magenta).
            var material = m_Materials.Length > 0 ? m_Materials[0] : null;
            if (material == null) material = Material.Error;
            if (material == null) return;
            // A renderer list that leaves the draw out gets no geometry built for it (the system
            // still requests its streams, as building them would).
            if (FrameBuilder.CollectingListDrops(material))
            {
                RequestStreams(ps);
                return;
            }
            if (!m_Geometry.BuildAndWriteStreaming(this, ps, View.Of(camera), camera.Camera, out var mesh)) return;
            float distance = FrameBuilder.Distance(camera, m_Geometry.Center);
            if (m_SortingFudge != 0f)
            {
                // Fudge moves the system's sorting distance (lower draws later, over other transparents).
                if (camera.Orthographic) distance += m_SortingFudge;
                else
                {
                    float d = Mathf.Max(0f, Mathf.Sqrt(Mathf.Max(0f, distance)) + m_SortingFudge);
                    distance = d * d;
                }
            }
            Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, 0, 1, out long tris, out long verts);
            into.Add(new FrameBuilder.DrawItem
            {
                Mesh = mesh.Sync(),
                Submesh = 0,
                Triangles = tris,
                Vertices = verts,
                Material = material,
                Model = Matrix4x4.identity,
                Color = Color.white,
                MainTexture = m_Geometry.Texture != null ? TextureHandles.Of(m_Geometry.Texture) : 0,
                Queue = material.renderQueue,
                SortingLayer = SortingLayer.GetLayerValueFromID(m_SortingLayerID),
                SortingOrder = m_SortingOrder,
                Distance = distance,
                Sequence = FrameBuilder.NextSequence(),
                Masked = this,
                Groups = FrameBuilder.GroupsOf(this, camera),
            });
        }

        /// <summary>The system keeps the optional per-particle sums the renderer's vertex streams
        /// request: native allocates them when geometry first requests them, and they keep
        /// accumulating if a later layout omits the stream, until restart.</summary>
        void RequestStreams(ParticleSystem ps)
        {
            foreach (var stream in m_VertexStreams)
                if (stream >= ParticleSystemVertexStream.NoiseSumX && stream <= ParticleSystemVertexStream.NoiseSumXYZ)
                    ps.m_NoiseSumEnabled = true;
        }

        readonly Geometry m_TrailGeometry = new Geometry();
        readonly Dictionary<Camera, Mesh> m_TrailMeshes = new Dictionary<Camera, Mesh>();

        void CollectTrails(ParticleSystem ps, FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            if (!ps.m_Trails.enabled || (ps.m_Trails.mode == ParticleSystemTrailMode.PerParticle && ps.m_TrailList.Count == 0)) return;
            var material = trailMaterial;
            if (material == null || FrameBuilder.CollectingListDrops(material)) return;
            if (!m_TrailGeometry.BuildTrailsAndWriteStreaming(this, ps, View.Of(camera), TrailStreams(ps), camera.Camera, out var mesh)) return;
            Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, 0, 1, out long trailTris, out long trailVerts);
            into.Add(new FrameBuilder.DrawItem
            {
                Mesh = mesh.Sync(),
                Submesh = 0,
                Triangles = trailTris,
                Vertices = trailVerts,
                Material = material,
                Model = Matrix4x4.identity,
                Color = Color.white,
                Queue = material.renderQueue,
                SortingLayer = SortingLayer.GetLayerValueFromID(m_SortingLayerID),
                SortingOrder = m_SortingOrder,
                Distance = FrameBuilder.Distance(camera, m_TrailGeometry.Center),
                Sequence = FrameBuilder.NextSequence(),
                Masked = this,
                Groups = FrameBuilder.GroupsOf(this, camera),
            });
        }

        /// <summary>The mesh drawn for one camera (draws are submitted after every camera built its own).</summary>
        Mesh MeshFor(Camera camera)
        {
            if (camera == null)
            {
                m_FallbackMesh ??= new Mesh { name = "ParticleSystemRenderer" };
                return m_FallbackMesh;
            }
            if (m_CameraMeshes.TryGetValue(camera, out var mesh) && mesh != null) return mesh;
            PruneDeadCameraMeshes(m_CameraMeshes);
            mesh = new Mesh { name = "ParticleSystemRenderer" };
            m_CameraMeshes[camera] = mesh;
            return mesh;
        }

        Mesh TrailMeshFor(Camera camera)
        {
            if (camera == null)
            {
                m_FallbackTrailMesh ??= new Mesh { name = "ParticleSystemRenderer Trails" };
                return m_FallbackTrailMesh;
            }
            if (m_TrailMeshes.TryGetValue(camera, out var mesh) && mesh != null) return mesh;
            PruneDeadCameraMeshes(m_TrailMeshes);
            mesh = new Mesh { name = "ParticleSystemRenderer Trails" };
            m_TrailMeshes[camera] = mesh;
            return mesh;
        }

        static void PruneDeadCameraMeshes(Dictionary<Camera, Mesh> map)
        {
            if (map.Count <= 8) return;
            s_DeadCameras.Clear();
            foreach (var pair in map)
                if (pair.Key == null) s_DeadCameras.Add(pair.Key);
            for (int i = 0; i < s_DeadCameras.Count; i++)
            {
                var c = s_DeadCameras[i];
                if (map[c] != null) DestroyImmediate(map[c]);
                map.Remove(c);
            }
            s_DeadCameras.Clear();
        }

        internal override void OnEngineDestroy()
        {
            base.OnEngineDestroy();
            foreach (var mesh in m_CameraMeshes.Values)
                if (mesh != null) DestroyImmediate(mesh);
            m_CameraMeshes.Clear();
            foreach (var mesh in m_TrailMeshes.Values)
                if (mesh != null) DestroyImmediate(mesh);
            m_TrailMeshes.Clear();
            if (m_FallbackMesh != null) DestroyImmediate(m_FallbackMesh);
            m_FallbackMesh = null;
            if (m_FallbackTrailMesh != null) DestroyImmediate(m_FallbackTrailMesh);
            m_FallbackTrailMesh = null;
        }

        /// <summary>What a camera contributes to particle geometry.</summary>
        internal struct View
        {
            internal Vector3 Position;
            internal Vector3 Right;
            internal Vector3 Up;
            internal Vector3 Forward;
            internal bool Orthographic;
            internal float OrthographicSize;
            internal float TanHalfFov;
            /// <summary>The camera's world-space velocity (stretched particles' camera velocity scale).</summary>
            internal Vector3 Velocity;
            /// <summary>The camera's width over height.</summary>
            internal float Aspect;

            internal static View Of(FrameBuilder.CameraContext camera) => FromMatrix(camera.View, camera.Position, camera.Orthographic, camera.Camera);

            internal static View Of(Camera camera) => FromMatrix(camera.worldToCameraMatrix, camera.transform.position, camera.orthographic, camera);

            /// <summary>The camera axes are the rows of the world-to-camera matrix (it looks down -Z).</summary>
            internal static View FromMatrix(Matrix4x4 worldToCamera, Vector3 position, bool orthographic, Camera camera)
            {
                var right = new Vector3(worldToCamera.m00, worldToCamera.m01, worldToCamera.m02).normalized;
                var up = new Vector3(worldToCamera.m10, worldToCamera.m11, worldToCamera.m12).normalized;
                var back = new Vector3(worldToCamera.m20, worldToCamera.m21, worldToCamera.m22).normalized;
                return new View
                {
                    Position = position,
                    Right = right,
                    Up = up,
                    Forward = -back,
                    Orthographic = orthographic,
                    OrthographicSize = camera != null ? camera.orthographicSize : 5f,
                    TanHalfFov = Mathf.Tan((camera != null ? camera.fieldOfView : 60f) * 0.5f * Mathf.Deg2Rad),
                    Velocity = camera != null ? camera.velocity : Vector3.zero,
                    Aspect = camera != null ? camera.aspect : 1f,
                };
            }
        }

        /// <summary>Builds the particles' vertices for one view, reusing its buffers.</summary>
        internal sealed partial class Geometry
        {
            /// <summary>The build is for a bake (BakeMesh, BakeTexture), not for drawing.</summary>
            internal bool Baking;
            internal Vector3[] Positions = new Vector3[64];
            internal Vector3[] Normals = new Vector3[64];
            internal Color32[] Colors = new Color32[64];
            internal Vector4[] Uvs = new Vector4[64];
            internal Vector4[] Tangents = new Vector4[64];
            internal int[] Indices = new int[96];
            internal int VertexCount;
            internal int IndexCount;
            internal Vector3 Center;
            internal Texture Texture;
            int[] m_Order = new int[16];
            float[] m_Keys = new float[16];

            void Reserve(int vertices, int indices)
            {
                if (Positions.Length < vertices)
                {
                    int n = Math.Max(vertices, Positions.Length * 2);
                    Array.Resize(ref Positions, n);
                    Array.Resize(ref Normals, n);
                    Array.Resize(ref Colors, n);
                    Array.Resize(ref Uvs, n);
                    Array.Resize(ref Tangents, n);
                }
                if (Indices.Length < indices) Array.Resize(ref Indices, Math.Max(indices, Indices.Length * 2));
            }

            /// <summary>The trails as camera-facing ribbons from each particle back along its points:
            /// width and color along the trail by the module's curves, u from the particle (0) to the
            /// tail (1).</summary>
            // Scratch lists reused by every build (per frame and per camera).
            readonly List<Mesh> m_LiveMeshes = new List<Mesh>();
            /// <summary>Whether a particle mesh of the last build has 32-bit indices.</summary>
            bool m_SourceIndex32;

            /// <summary>Whether the built geometry takes a 32-bit index buffer: more than 65534
            /// vertices on Unity 6000.0 (65535 on unmeasured releases), or a particle mesh with
            /// 32-bit indices (6000.0.71f1, tests/projects/particlerender meshindex/*,
            /// tests/projects/particletrailsbake baketrails.*).</summary>
            internal bool Index32 => VertexCount > (Compat.ParticleTrailsAndBakeMeasured ? 65534 : 65535) || m_SourceIndex32;
            readonly List<ParticleSystem.Trail> m_DrawTrails = new List<ParticleSystem.Trail>();
            readonly List<Vector3> m_TrailPoints = new List<Vector3>(), m_TrailSides = new List<Vector3>();
            readonly List<float> m_TrailWidths = new List<float>(), m_TrailDistances = new List<float>();
            readonly List<Color32> m_TrailColors = new List<Color32>();

            internal bool BuildTrails(ParticleSystem ps, View view, List<ParticleSystemVertexStream> streams, Matrix4x4? simulationPose = null)
            {
                if (TryBuildTrailsNative(ps, in view, streams, simulationPose, out bool nativeBuilt))
                    return nativeBuilt;
                return BuildTrailsManaged(ps, view, streams, simulationPose);
            }

            bool BuildTrailsManaged(ParticleSystem ps, View view, List<ParticleSystemVertexStream> streams, Matrix4x4? simulationPose = null)
            {
                ConfigureStreams(streams);
                VertexCount = 0; IndexCount = 0; Texture = null;
                var T = ps.m_Trails;
                var toWorld = simulationPose ?? (T.worldSpace ? Matrix4x4.identity : ps.SimulationToWorld());
                var scale = ps.EmitterScale();
                float uniformScale = Mathf.Pow(Mathf.Abs(scale.x * scale.y * scale.z), 1f / 3f);
                bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
                var points = m_TrailPoints; var widths = m_TrailWidths; var colors = m_TrailColors;
                var distances = m_TrailDistances;
                var segmentSides = m_TrailSides;
                bool meshMode = ps.CullingRenderer is ParticleSystemRenderer pr && pr.renderMode == ParticleSystemRenderMode.Mesh;
                float maximumSize = ps.m_Main.startSizeX.MaxValue;
                if (ps.m_Main.startSize3D)
                    maximumSize = meshMode ? Mathf.Pow(maximumSize * ps.m_Main.startSizeY.MaxValue * ps.m_Main.startSizeZ.MaxValue, 1f / 3f)
                        : Mathf.Sqrt(maximumSize * ps.m_Main.startSizeY.MaxValue);
                Vector3 min = new Vector3(float.MaxValue, float.MaxValue, float.MaxValue), max = -min;
                ps.RenderTrails(m_DrawTrails);
                foreach (var trail in m_DrawTrails)
                {
                    if (trail.Points.Count == 0) continue;
                    points.Clear(); widths.Clear(); colors.Clear();
                    void Add(Vector3 point, float width, Color32 color)
                    {
                        if (trail.Ribbon && points.Count > 0 && (point - points[points.Count - 1]).sqrMagnitude <= 1e-12f) return;
                        points.Add(point); widths.Add(width); colors.Add(color);
                    }
                    var head = toWorld.MultiplyPoint3x4(Compat.ParticleTrailsAndBakeMeasured
                        && ps.m_Trails.worldSpace
                        && ps.m_Main.simulationSpace != ParticleSystemSimulationSpace.World
                        && trail.Orphan
                        ? trail.Points[trail.Points.Count - 1]
                        : trail.Head);
                    Add(head, trail.Width, trail.Color);
                    if (Compat.ParticleTrailsAndBakeMeasured && !trail.Ribbon)
                    {
                        for (int i = trail.Points.Count - 1; i >= 0; i--)
                            Add(toWorld.MultiplyPoint3x4(trail.Points[i]), trail.Width, trail.Color);
                        if (points.Count >= 3)
                        {
                            float oldest = trail.Times[0];
                            float denom = trail.Times[1] - oldest;
                            if (denom > 0f)
                            {
                                float lerpT = Mathf.Clamp01(((float)(ps.m_TrailTime - oldest) - trail.Lifetime) / denom);
                                points[points.Count - 1] = Vector3.LerpUnclamped(points[points.Count - 1], points[points.Count - 2], lerpT);
                            }
                        }
                    }
                    else
                    {
                        float newerTime = trail.HeadTime;
                        float cutoff = (float)ps.m_TrailTime - trail.Lifetime;
                        for (int i = trail.Points.Count - 1; i >= 0; i--)
                        {
                            var point = toWorld.MultiplyPoint3x4(trail.Points[i]);
                            if (!trail.Ribbon && trail.Times[i] < cutoff)
                            {
                                if (newerTime > trail.Times[i])
                                    Add(Vector3.LerpUnclamped(point, points[points.Count - 1], (cutoff - trail.Times[i]) / (newerTime - trail.Times[i])), trail.Width, trail.Color);
                                break;
                            }
                            Add(point, trail.Ribbon ? trail.Widths[i] : trail.Width, trail.Ribbon ? trail.Colors[i] : trail.Color);
                            newerTime = trail.Times[i];
                        }
                    }
                    if (points.Count < 2) continue;
                    distances.Clear(); float total = 0f; distances.Add(0f);
                    for (int i = 1; i < points.Count; i++)
                    { total += (points[i] - points[i - 1]).magnitude; distances.Add(total); }
                    segmentSides.Clear();
                    if (Compat.ParticleTrailsAndBakeMeasured)
                    {
                        // Camera-space facing side with 0.01 per-component position floor,
                        // 1e-30 (2-point) / 1e-5 (>2-point) degenerate direction threshold,
                        // previous valid direction reuse, and camera +X fallback (6000.0.71f1,
                        // tests/projects/particletrails, tests/projects/particletrailsbake).
                        float dirCutoff = points.Count > 2 ? 1e-5f : 1e-30f;
                        bool hasPrevDir = false;
                        Vector3 prevDir = Vector3.zero;
                        for (int i = 0; i + 1 < points.Count; i++)
                        {
                            var dir = points[i] - points[i + 1];
                            bool hasDir = dir.sqrMagnitude >= dirCutoff;
                            if (!hasDir)
                            {
                                if (i + 2 < points.Count)
                                {
                                    dir = points[i + 1] - points[i + 2];
                                    hasDir = dir.sqrMagnitude >= dirCutoff;
                                }
                            }
                            if (hasDir)
                            {
                                hasPrevDir = true;
                                prevDir = dir;
                            }
                            else if (hasPrevDir)
                            {
                                dir = prevDir;
                                hasDir = true;
                            }
                            float dx, dy, dz;
                            if (hasDir)
                            {
                                dx = Vector3.Dot(dir, view.Right);
                                dy = Vector3.Dot(dir, view.Up);
                                dz = -Vector3.Dot(dir, view.Forward);
                            }
                            else
                            {
                                dx = 1f; dy = 0f; dz = 0f;
                            }
                            var camRel = points[i] - view.Position;
                            float cx = Vector3.Dot(camRel, view.Right);
                            float cy = Vector3.Dot(camRel, view.Up);
                            float cz = -Vector3.Dot(camRel, view.Forward);
                            cx = (cx < 0f ? -1f : 1f) * Mathf.Max(Mathf.Abs(cx), 0.01f);
                            cy = (cy < 0f ? -1f : 1f) * Mathf.Max(Mathf.Abs(cy), 0.01f);
                            cz = (cz < 0f ? -1f : 1f) * Mathf.Max(Mathf.Abs(cz), 0.01f);
                            float sx = cy * dz - cz * dy;
                            float sy = cz * dx - cx * dz;
                            float slen = Mathf.Sqrt(sx * sx + sy * sy);
                            segmentSides.Add(slen > 0f ? (view.Right * (sx / slen) + view.Up * (sy / slen)) : -view.Up);
                        }
                    }
                    else
                    {
                        for (int i = 0; i + 1 < points.Count; i++)
                        {
                            var direction = points[i + 1] - points[i];
                            for (int j = i + 2; direction.sqrMagnitude <= 1e-12f && j < points.Count; j++)
                                direction = points[j] - points[i];
                            var toCamera = view.Orthographic ? -view.Forward : (view.Position - points[i]).normalized;
                            var side = Vector3.Cross(direction.normalized, toCamera).normalized;
                            // Native stores the facing offset as two camera-plane components.
                            side = (side - view.Forward * Vector3.Dot(side, view.Forward)).normalized;
                            segmentSides.Add(side.sqrMagnitude > 0f ? side : view.Right);
                        }
                    }
                    float ribbonBaseWidth = T.sizeAffectsWidth || !Compat.ParticleTrailsAndBakeMeasured ? maximumSize : 1f;
                    float smoothingWidth = (trail.Ribbon ? ribbonBaseWidth * T.widthOverTrail.scalar : trail.Width) * uniformScale;
                    for (int i = 1; i < segmentSides.Count; i++)
                    {
                        float length = distances[i + 1] - distances[i];
                        if (smoothingWidth <= 0f || length >= 2f * smoothingWidth) continue;
                        float weight = Mathf.Max(0f, length / smoothingWidth - 1f);
                        var mean = (segmentSides[i - 1] + segmentSides[i]) * .5f;
                        segmentSides[i - 1] = (mean + (segmentSides[i - 1] - mean) * weight).normalized;
                        segmentSides[i] = (mean + (segmentSides[i] - mean) * weight).normalized;
                    }
                    Reserve(VertexCount + points.Count * 2, IndexCount + (points.Count - 1) * 6);
                    int start = VertexCount;
                    for (int i = 0; i < points.Count; i++)
                    {
                        float t = total > 0f ? distances[i] / total : 0f;
                        var previous = points[Math.Max(i - 1, 0)]; var next = points[Math.Min(i + 1, points.Count - 1)];
                        var toCamera = Compat.ParticleTrailsAndBakeMeasured || view.Orthographic ? -view.Forward : (view.Position - points[i]).normalized;
                        var side = segmentSides[Math.Min(i, segmentSides.Count - 1)];
                        var tangent = Vector3.Cross(toCamera, side).normalized;
                        if (i > 0 && i + 1 < points.Count)
                        {
                            var incoming = segmentSides[i - 1];
                            float denominator = 1f + Vector3.Dot(incoming, side);
                            if (denominator > 1e-6f)
                            {
                                // StoreLineData blends nearly parallel and reversing joins
                                // toward the incoming side before applying the length cap.
                                float blend = Mathf.Clamp01(50f * Mathf.Min((side - incoming).sqrMagnitude,
                                    (side + incoming).sqrMagnitude));
                                side = Vector3.LerpUnclamped(incoming, (incoming + side) / denominator, blend);
                            }
                            int capSegment = Math.Max(i - 1, 1);
                            float cap = smoothingWidth > 0f ? Mathf.Max(1f, 3f * Mathf.Clamp01(
                                (distances[capSegment] - distances[capSegment - 1]) / (2f * smoothingWidth))) : 3f;
                            if (side.sqrMagnitude > cap * cap) side = side.normalized * cap;
                        }
                        float width = widths[i] * uniformScale * T.widthOverTrail.Evaluate(t, trail.WidthRandom);
                        Color color = ParticleSystem.TrailTint(colors[i], ParticleSystem.TrailColor(T.colorOverTrail.Evaluate(t, trail.ColorRandom)));
                        Color32 c = linear ? ParticleSystem.TrailColor(color.linear) : ParticleSystem.TrailColor(color);
                        float u = T.textureMode switch
                        {
                            ParticleSystemTrailTextureMode.Tile => distances[i] * T.textureScale.x,
                            ParticleSystemTrailTextureMode.DistributePerSegment => (float)i / (points.Count - 1),
                            ParticleSystemTrailTextureMode.RepeatPerSegment => i,
                            _ => t,
                        };
                        int first = VertexCount;
                        for (int k = 0; k < 2; k++)
                        {
                            Positions[VertexCount] = points[i] + side * (width * (k == 0 ? .5f : -.5f));
                            Normals[VertexCount] = toCamera;
                            Tangents[VertexCount] = new Vector4(tangent.x, tangent.y, tangent.z, 1f);
                            Colors[VertexCount] = c;
                            Uvs[VertexCount] = new Vector4(u, k == 0 ? 1f : 0f, 0f, 0f);
                            VertexCount++;
                        }
                        WriteTrailStreams(first, next, previous, u, width);
                        min = Vector3.Min(min, points[i]); max = Vector3.Max(max, points[i]);
                    }
                    for (int i = 0; i < points.Count - 1; i++)
                    {
                        int a = start + i * 2;
                        Indices[IndexCount++] = a; Indices[IndexCount++] = a + 2; Indices[IndexCount++] = a + 1;
                        Indices[IndexCount++] = a + 1; Indices[IndexCount++] = a + 2; Indices[IndexCount++] = a + 3;
                    }
                }
                if (VertexCount == 0) return false;
                Center = (min + max) * .5f; return true;
            }

            internal bool Build(ParticleSystemRenderer r, ParticleSystem ps, View view, Matrix4x4? simulationPose = null)
            {
                if (TryBuildNative(r, ps, in view, simulationPose, out bool nativeBuilt))
                    return nativeBuilt;
                return BuildManaged(r, ps, view, simulationPose);
            }

            bool BuildManaged(ParticleSystemRenderer r, ParticleSystem ps, View view, Matrix4x4? simulationPose = null)
            {
                ConfigureStreams(r.m_VertexStreams);
                if (r.m_RenderMode == ParticleSystemRenderMode.Mesh && !r.m_CustomVertexStreams) ConfigureMeshLayout(r.m_Meshes);
                r.RequestStreams(ps);
                VertexCount = 0;
                IndexCount = 0;
                ParticleCount = 0;
                Texture = null;
                int count = ps.m_Count;
                if (count == 0) return false;
                var toWorld = simulationPose ?? ps.SimulationToWorld();
                var scale = ps.EmitterScale();
                var systemRotation = ps.transform.rotation;
                // Local-aligned meshes turn and scale with the emitter: its rotation and the scaling
                // mode's scale, or with Hierarchy scaling of a local simulation the pose itself (its
                // whole transform when drawn, none in a plain bake; tests/projects/particlerender
                // meshscale/Hierarchy/Local/Local).
                bool hierarchyLocal = ps.m_Main.scalingMode == ParticleSystemScalingMode.Hierarchy && ps.m_Main.simulationSpace == ParticleSystemSimulationSpace.Local;
                var localFrame = hierarchyLocal
                    ? LinearPart(toWorld) : Matrix4x4.TRS(Vector3.zero, systemRotation, scale);
                // The rotation from simulation space to the output (stretched quads scale their
                // corners along the simulation's axes).
                var outputRotation = r.m_RenderMode == ParticleSystemRenderMode.Stretch ? toWorld.rotation : Quaternion.identity;
                var sheet = ps.m_TextureSheet;
                if (sheet.enabled && sheet.mode == ParticleSystemAnimationMode.Sprites)
                    foreach (var s in sheet.sprites)
                        if (s != null) { Texture = s.texture; break; }

                count = Order(r, ps, view, toWorld);
                if (count == 0) return false;

                List<Mesh> meshes = null;
                bool rotation3D = ps.has3DParticleRotations;
                m_SourceIndex32 = false;
                if (r.m_RenderMode == ParticleSystemRenderMode.Mesh)
                {
                    meshes = m_LiveMeshes;
                    meshes.Clear();
                    foreach (var m in r.m_Meshes)
                        if (m != null)
                        {
                            meshes.Add(m);
                            m_SourceIndex32 |= m.indexFormat == IndexFormat.UInt32;
                        }
                    if (meshes.Count == 0) return false;
                }

                Vector3 min = new Vector3(float.MaxValue, float.MaxValue, float.MaxValue), max = -min;
                bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
                for (int o = 0; o < count; o++)
                {
                    int i = m_Order[o];
                    ref var p = ref ps.m_Particles[i];
                    var position = toWorld.MultiplyPoint3x4(p.m_Position);
                    var streamSize = ps.CurrentSize3D(ref p);
                    var size = Vector3.Scale(streamSize, scale);
                    Color32 color = ps.CurrentColor(ref p);
                    // Vertex colors reach the shader in the project's color space (measured).
                    if (linear) color = LinearParticleColor(color);
                    var uvRect = FrameRect(ps, ref p, out float animFrame);
                    uint seed = p.m_RandomSeed;
                    bool flipU = false, flipV = false, flipW = false;
                    if (Compat.ParticleTrailsAndBakeMeasured)
                    {
                        if (meshes != null)
                        {
                            if (r.m_Flip != Vector3.zero)
                            {
                                var flipState = Random.State.FromSeed(unchecked((int)(seed + MeshFlipSalt)));
                                float fx = flipState.NextValue();
                                float fy = flipState.NextValue();
                                float fz = flipState.NextValue();
                                flipU = r.m_Flip.x > 0f && fx < r.m_Flip.x;
                                flipV = r.m_Flip.y > 0f && fy < r.m_Flip.y;
                                flipW = r.m_Flip.z > 0f && fz < r.m_Flip.z;
                            }
                        }
                        else
                        {
                            flipU = r.m_Flip.x > 0f && ParticleSystem.ModuleValue(seed, BillboardFlipUSalt) < r.m_Flip.x;
                            flipV = r.m_Flip.y > 0f && ParticleSystem.ModuleValue(seed, BillboardFlipVSalt) < r.m_Flip.y;
                        }
                    }
                    else
                    {
                        flipU = r.m_Flip.x > 0f && R.Value(seed, R.FlipU) < r.m_Flip.x;
                        flipV = r.m_Flip.y > 0f && R.Value(seed, R.FlipV) < r.m_Flip.y;
                        flipW = r.m_Flip.z > 0f && R.Value(seed, R.FlipW) < r.m_Flip.z;
                    }
                    bool flipUv = meshes == null || !Compat.ParticleTrailsAndBakeMeasured;
                    if (flipUv)
                    {
                        if (flipU) uvRect = new Rect(uvRect.xMax, uvRect.y, -uvRect.width, uvRect.height);
                        if (flipV) uvRect = new Rect(uvRect.x, uvRect.yMax, uvRect.width, -uvRect.height);
                    }
                    // Billboards turn clockwise for a positive rotation, meshes counterclockwise
                    // (measured).
                    var euler = new Vector3(p.m_Rotation.x, p.m_Rotation.y, -p.m_Rotation.z) * Mathf.Rad2Deg;
                    var rotation = Quaternion.Euler(euler);

                    int firstVertex = VertexCount;
                    NoteParticle(firstVertex, position);
                    Mesh sourceMesh = null;
                    if (meshes != null)
                    {
                        var m = meshes[Math.Min(ps.MeshIndexOf(ref p), meshes.Count - 1) % meshes.Count];
                        sourceMesh = m;
                        // A 3D rotation (of a 3D-rotation system, or x and y angles a script wrote)
                        // turns the mesh by its Euler angles; a z angle alone turns it about the
                        // particle's axis of rotation (6000.0.71f1, tests/projects/particlerender
                        // meshrot/* and bake/mesh, particlestreams mesh.*).
                        var meshRotation = rotation3D || p.m_Rotation.x != 0f || p.m_Rotation.y != 0f
                            ? Quaternion.Euler(p.m_Rotation * Mathf.Rad2Deg)
                            : QuaternionMath.AngleAxis(p.m_Rotation.z * Mathf.Rad2Deg, p.m_AxisOfRotation);
                        var meshSize = Compat.ParticleTrailsAndBakeMeasured
                            ? new Vector3(flipU ? -streamSize.x : streamSize.x, flipV ? -streamSize.y : streamSize.y, flipW ? -streamSize.z : streamSize.z)
                            : streamSize;
                        var meshTransform = AddMesh(r, m, position, meshSize, scale, localFrame, meshRotation, color, uvRect, toWorld.MultiplyVector(p.m_Velocity + p.m_AnimatedVelocity), view);
                        NoteMeshParticle(meshTransform);
                    }
                    else
                    {
                        var quadSize = streamSize;
                        if (r.m_RenderMode != ParticleSystemRenderMode.Stretch)
                        {
                            var clamped = ClampToScreen(r, view, position, size);
                            float factor = size.x != 0f ? clamped.x / size.x : size.y != 0f ? clamped.y / size.y : 1f;
                            quadSize *= factor; size = clamped;
                        }
                        if (r.m_RenderMode == ParticleSystemRenderMode.Stretch)
                            AddStretched(r, position, quadSize, scale, outputRotation, toWorld, p.m_Velocity + p.m_AnimatedVelocity, p.m_Rotation.z, color, uvRect, view);
                        else
                            AddQuad(r, position, quadSize, scale, rotation, p.m_Rotation, systemRotation, hierarchyLocal, localFrame, color, uvRect, toWorld.MultiplyVector(p.m_Velocity + p.m_AnimatedVelocity), view);
                    }
                    var nextUv = FrameRect(ps, ref p, out _, 1);
                    if (flipUv)
                    {
                        if (flipU) nextUv = new Rect(nextUv.xMax, nextUv.y, -nextUv.width, nextUv.height);
                        if (flipV) nextUv = new Rect(nextUv.x, nextUv.yMax, nextUv.width, -nextUv.height);
                    }
                    WriteStreams(ps, ref p, i, firstVertex, position, streamSize, toWorld.MultiplyVector(p.m_Velocity + p.m_AnimatedVelocity), animFrame, nextUv, sourceMesh);
                    float extent = 0.5f * Mathf.Max(Mathf.Abs(size.x), Mathf.Max(Mathf.Abs(size.y), Mathf.Abs(size.z)));
                    min = Vector3.Min(min, position - new Vector3(extent, extent, extent));
                    max = Vector3.Max(max, position + new Vector3(extent, extent, extent));
                }
                Center = (min + max) * 0.5f;
                return VertexCount > 0;
            }

            /// <summary>Draw order by the sort mode (later particles draw over earlier ones); returns how
            /// many particles draw. A dead particle kept only for its fading trail does not draw (its
            /// trail does), 6000.0.71f1 tests/projects/particletrails images.</summary>
            int Order(ParticleSystemRenderer r, ParticleSystem ps, View view, Matrix4x4 toWorld)
            {
                int total = ps.m_Count;
                if (m_Order.Length < total)
                {
                    m_Order = new int[Math.Max(total, m_Order.Length * 2)];
                    m_Keys = new float[m_Order.Length];
                }
                if (ParticleMeshNative.TrySortParticles(ps.m_Particles, total, r.m_SortMode, in toWorld, in view, m_Order, out int nativeDrawn))
                    return nativeDrawn;
                int count = 0;
                for (int i = 0; i < total; i++)
                    if (!ps.m_Particles[i].IsTrailCarrier) m_Order[count++] = i;
                var mode = r.m_SortMode;
                if (mode == ParticleSystemSortMode.None) return count;
                for (int o = 0; o < count; o++)
                {
                    int i = m_Order[o];
                    ref var p = ref ps.m_Particles[i];
                    float key;
                    switch (mode)
                    {
                        case ParticleSystemSortMode.Distance:
                        case ParticleSystemSortMode.DistanceReverse:
                        {
                            var w = toWorld.MultiplyPoint3x4(p.m_Position);
                            // Far first: sort ascending by negative distance.
                            key = view.Orthographic ? -Vector3.Dot(w - view.Position, view.Forward) : -(w - view.Position).sqrMagnitude;
                            if (mode == ParticleSystemSortMode.DistanceReverse) key = -key;
                            break;
                        }
                        case ParticleSystemSortMode.Depth:
                        case ParticleSystemSortMode.DepthReverse:
                        {
                            var w = toWorld.MultiplyPoint3x4(p.m_Position);
                            key = -Vector3.Dot(w - view.Position, view.Forward);
                            if (mode == ParticleSystemSortMode.DepthReverse) key = -key;
                            break;
                        }
                        case ParticleSystemSortMode.OldestInFront:
                            // Youngest first, oldest drawn last, by the fraction of their life
                            // lived (6000.0.71f1, particlerender stretch/sort_*: equal ages,
                            // different lifetimes).
                            key = p.Age01;
                            break;
                        case ParticleSystemSortMode.YoungestInFront:
                            key = -p.Age01;
                            break;
                        default:
                            key = i;
                            break;
                    }
                    m_Keys[o] = key;
                }
                Array.Sort(m_Keys, m_Order, 0, count);
                return count;
            }

            static Vector3 ClampToScreen(ParticleSystemRenderer r, View view, Vector3 position, Vector3 size)
            {
                float extent = Mathf.Max(Mathf.Abs(size.x), Mathf.Abs(size.y));
                if (extent <= 0f) return size;
                float height;
                if (view.Orthographic) height = 2f * view.OrthographicSize;
                else
                {
                    float depth = Vector3.Dot(position - view.Position, view.Forward);
                    if (Compat.ParticleTrailsAndBakeMeasured && depth <= 0f) return size;
                    height = 2f * Mathf.Max(depth, 1e-4f) * view.TanHalfFov;
                }
                float viewport = Compat.ParticleTrailsAndBakeMeasured ? height * view.Aspect : height;
                if (viewport <= 0f) return size;
                float fraction = extent / viewport;
                float min = r.m_MinParticleSize, max = r.m_MaxParticleSize;
                if (max > 0f && fraction > max) return size * (max / fraction);
                if (min > 0f && fraction < min) return size * (min / fraction);
                return size;
            }

            /// <summary>Per-particle flip salts for 6000.0.71f1 (tests/projects/particletrailsbake
            /// bakemesh.flipFrac.*): mesh particles seed one generator with MeshFlipSalt and draw
            /// X, Y, Z in sequence; billboard particles draw U and V independently.</summary>
            const uint MeshFlipSalt = 0xee4f2bc1u;
            const uint BillboardFlipUSalt = 0x294fb5c7u;
            const uint BillboardFlipVSalt = 0x00d4cb82u;

            /// <summary>The Texture Sheet Animation module salts of the frame over time, start frame
            /// and random row values (6000.0.71f1, tests/projects/particlerender sheet/*).</summary>
            const uint SheetFrameSalt = 326370691u, SheetStartFrameSalt = 1454627760u, SheetRowSalt = 2941263940u;

            /// <summary>The particle's uv rectangle from the texture sheet animation.</summary>
            static Rect FrameRect(ParticleSystem ps, ref ParticleSystem.Particle p, out float animFrame, int frameOffset = 0)
            {
                animFrame = 0f;
                var T = ps.m_TextureSheet;
                if (!T.enabled) return new Rect(0f, 0f, 1f, 1f);
                uint seed = p.m_RandomSeed;
                float age = p.Age01;
                int frames;
                if (T.mode == ParticleSystemAnimationMode.Sprites) frames = Math.Max(1, T.sprites.Count);
                else frames = T.animation == ParticleSystemAnimationType.SingleRow ? Math.Max(1, T.numTilesX) : Math.Max(1, T.numTilesX * T.numTilesY);

                float phase;
                switch (T.timeMode)
                {
                    case ParticleSystemAnimationTimeMode.Speed:
                    {
                        float s = Mathf.InverseLerp(T.speedRange.x, T.speedRange.y, (p.m_Velocity + p.m_AnimatedVelocity).magnitude);
                        phase = T.frameOverTime.Evaluate(s, ParticleSystem.ModuleValue(seed, SheetFrameSalt));
                        break;
                    }
                    case ParticleSystemAnimationTimeMode.FPS:
                        phase = (p.m_StartLifetime - p.m_Lifetime) * T.fps / frames;
                        break;
                    default:
                    {
                        float cycles = Mathf.Max(1, T.cycleCount);
                        float t = age * cycles;
                        t = t - Mathf.Floor(t);
                        if (age >= 1f) t = 1f;
                        phase = T.frameOverTime.Evaluate(t, ParticleSystem.ModuleValue(seed, SheetFrameSalt));
                        break;
                    }
                }
                float f = T.startFrame.Evaluate(age, ParticleSystem.ModuleValue(seed, SheetStartFrameSalt)) + phase;
                f -= Mathf.Floor(f);
                animFrame = f * frames;
                int frame = (Math.Min((int)animFrame, frames - 1) + frameOffset) % frames;

                if (T.mode == ParticleSystemAnimationMode.Sprites)
                {
                    var sprite = T.sprites.Count > 0 ? T.sprites[frame] : null;
                    var tex = sprite != null ? sprite.texture : null;
                    if (tex == null || tex.width == 0 || tex.height == 0) return new Rect(0f, 0f, 1f, 1f);
                    var tr = sprite.textureRect;
                    // In the page's rect space (a variant's scaled page keeps its master's rects).
                    var space = sprite.RectSpace;
                    if (sprite.packed && sprite.packingRotation != SpritePackingRotation.None && !s_WarnedFlippedSheetSprite)
                    {
                        s_WarnedFlippedSheetSprite = true;
                        Debug.LogWarning($"Unbound: Texture Sheet Animation sprite {sprite.name} is flipped in its sprite atlas; particles draw it unflipped (unmeasured)");
                    }
                    return new Rect(tr.x / space.x, tr.y / space.y, tr.width / space.x, tr.height / space.y);
                }

                int tilesX = Math.Max(1, T.numTilesX), tilesY = Math.Max(1, T.numTilesY);
                int column, row;
                if (T.animation == ParticleSystemAnimationType.SingleRow)
                {
                    column = frame;
                    switch (T.rowMode)
                    {
                        case ParticleSystemAnimationRowMode.Random:
                            row = Math.Min((int)(ParticleSystem.ModuleValue(seed, SheetRowSalt) * tilesY), tilesY - 1);
                            break;
                        case ParticleSystemAnimationRowMode.MeshIndex:
                            row = ps.MeshIndexOf(ref p) % tilesY;
                            break;
                        default:
                            row = Mathf.Clamp(T.rowIndex, 0, tilesY - 1);
                            break;
                    }
                }
                else
                {
                    column = frame % tilesX;
                    row = frame / tilesX;
                }
                // Frame 0 is the top-left tile; uv (0,0) is the texture's bottom-left.
                float w = 1f / tilesX, h = 1f / tilesY;
                return new Rect(column * w, 1f - (row + 1) * h, w, h);
            }

            static readonly Vector2[] s_Corners = { new Vector2(-0.5f, 0.5f), new Vector2(0.5f, 0.5f), new Vector2(0.5f, -0.5f), new Vector2(-0.5f, -0.5f) };
            static readonly Vector2[] s_CornerUvs = { new Vector2(0f, 1f), new Vector2(1f, 1f), new Vector2(1f, 0f), new Vector2(0f, 0f) };

            void AddQuad(ParticleSystemRenderer r, Vector3 position, Vector3 size, Vector3 emitterScale, Quaternion rotation, Vector3 rawRotationRad, Quaternion systemRotation, bool hierarchyLocal, Matrix4x4 localFrame, Color32 color, Rect uv, Vector3 velocity, View view)
            {
                Vector3 right, up;
                var toCamera = view.Orthographic ? -view.Forward : (view.Position - position).normalized;
                switch (r.m_RenderMode)
                {
                    case ParticleSystemRenderMode.HorizontalBillboard:
                        right = Vector3.right;
                        up = Vector3.forward;
                        break;
                    case ParticleSystemRenderMode.VerticalBillboard:
                    {
                        up = Vector3.up;
                        if (Compat.ParticleTrailsAndBakeMeasured)
                        {
                            // Vertical billboards derive their horizontal axis from the view
                            // matrix's third column crossed with world up (6000.0.71f1,
                            // tests/projects/particletrailsbake bakemesh.vert.*).
                            var viewCol2 = new Vector3(view.Right.z, view.Up.z, -view.Forward.z);
                            right = Vector3.Cross(viewCol2, up);
                            if (right.sqrMagnitude < 1e-8f) right = Vector3.right;
                            else right.Normalize();
                        }
                        else
                        {
                            var facing = new Vector3(-view.Forward.x, 0f, -view.Forward.z);
                            if (facing.sqrMagnitude < 1e-8f) facing = Vector3.back;
                            right = Vector3.Cross(facing.normalized, up).normalized;
                        }
                        break;
                    }
                    default:
                        Axes(r.m_RenderAlignment, view, toCamera, systemRotation, velocity, out right, out up);
                        break;
                }
                // Horizontal and vertical billboards are 1/√2 of the particle's size (measured).
                bool planar = r.m_RenderMode == ParticleSystemRenderMode.HorizontalBillboard || r.m_RenderMode == ParticleSystemRenderMode.VerticalBillboard;
                float unscaledSizeX = size.x;
                if (planar) size *= 0.70710678f;
                var normal = Vector3.Cross(right, up);
                var pivot = new Vector3(r.m_Pivot.x * size.x, r.m_Pivot.y * size.y, r.m_Pivot.z * size.z);
                Reserve(VertexCount + 4, IndexCount + 6);
                int start = VertexCount;
                float spherical = Compat.ParticleTrailsAndBakeMeasured
                    ? Mathf.Cos(Mathf.Clamp01(r.m_NormalDirection) * (Mathf.PI * 0.5f)) * (planar ? 1f : 0.70710678f)
                    : Mathf.Sqrt(.5f * (1f - Mathf.Clamp01(r.m_NormalDirection)));
                float planarCos = planar ? Mathf.Cos(-rawRotationRad.z) : 0f;
                float planarSin = planar ? Mathf.Sin(-rawRotationRad.z) : 0f;
                var negRot = Compat.ParticleTrailsAndBakeMeasured && !planar
                    ? Quaternion.Euler(new Vector3(-rawRotationRad.x, -rawRotationRad.y, -rawRotationRad.z) * Mathf.Rad2Deg)
                    : Quaternion.identity;
                Vector3 Offset(Vector3 local)
                {
                    if (!Compat.ParticleTrailsAndBakeMeasured)
                    {
                        var o = Vector3.Scale(rotation * local, emitterScale);
                        return right * o.x + up * o.y + normal * o.z;
                    }
                    if (planar)
                    {
                        // Horizontal and vertical billboards turn only about Z, then scale by size and
                        // apply the emitter scale in world axes (6000.0.71f1, particletrailsbake).
                        float rx = (planarCos * local.x - planarSin * local.y) * size.x;
                        float ry = (planarSin * local.x + planarCos * local.y) * size.y;
                        return Vector3.Scale(right * rx + up * ry - normal * (local.z * unscaledSizeX), emitterScale);
                    }
                    var sized = new Vector3(local.x * size.x, local.y * size.y, local.z * size.x);
                    var rNeg = negRot * sized;
                    if (r.m_RenderAlignment == ParticleSystemRenderSpace.View)
                        return Vector3.Scale(right * rNeg.x + up * rNeg.y - view.Forward * rNeg.z, emitterScale);
                    if (r.m_RenderAlignment == ParticleSystemRenderSpace.Local)
                    {
                        if (hierarchyLocal) return localFrame.MultiplyVector(rNeg);
                        return Vector3.Scale(systemRotation * rNeg, emitterScale);
                    }
                    if (r.m_RenderAlignment == ParticleSystemRenderSpace.World)
                        return Vector3.Scale(rNeg, emitterScale);
                    // Facing / Velocity: scale in the alignment basis (normal = right × up is
                    // -toCamera for Facing and velocity.normalized for Velocity; 6000.0.71f1,
                    // tests/projects/particletrailsbake bakemesh.billFacing.*, bakemesh.billVelocity.*).
                    var scaled = Vector3.Scale(rNeg, emitterScale);
                    return right * scaled.x + up * scaled.y + normal * scaled.z;
                }
                Vector3 CornerOffset(int corner) =>
                    Compat.ParticleTrailsAndBakeMeasured
                        ? Offset(new Vector3(s_Corners[corner].x, s_Corners[corner].y, 0f))
                        : Offset(new Vector3(s_Corners[corner].x * size.x, s_Corners[corner].y * size.y, 0f));
                Vector3 pivotOffset;
                if (Compat.ParticleTrailsAndBakeMeasured && planar)
                {
                    float px = r.m_Pivot.x * (planarCos + planarSin) * size.x;
                    float py = r.m_Pivot.y * (planarCos - planarSin) * size.y;
                    pivotOffset = Vector3.Scale(right * px + up * py - normal * (r.m_Pivot.z * unscaledSizeX), emitterScale);
                }
                else
                    pivotOffset = Compat.ParticleTrailsAndBakeMeasured ? Offset(r.m_Pivot) : Offset(pivot);
                var diagonal0 = CornerOffset(0); var diagonal1 = CornerOffset(1);
                if (Compat.ParticleTrailsAndBakeMeasured && !planar) { diagonal0 += pivotOffset; diagonal1 += pivotOffset; }
                QuadFrame(diagonal0, diagonal1, out var flat, out var tangent);
                var d0 = diagonal0.normalized;
                var d1 = diagonal1.normalized;
                for (int c = 0; c < 4; c++)
                {
                    var offset = CornerOffset(c);
                    Positions[VertexCount] = position + offset + pivotOffset;
                    var sphereDir = Compat.ParticleTrailsAndBakeMeasured
                        ? (c == 0 ? d0 : c == 1 ? d1 : c == 2 ? -d0 : -d1)
                        : offset.normalized;
                    Normals[VertexCount] = flat * (1f - spherical) + sphereDir * spherical;
                    Tangents[VertexCount] = new Vector4(tangent.x, tangent.y, tangent.z, -1f);
                    Colors[VertexCount] = color;
                    Uvs[VertexCount] = new Vector4(uv.x + s_CornerUvs[c].x * uv.width, uv.y + s_CornerUvs[c].y * uv.height, 0f, 0f);
                    VertexCount++;
                }
                AddQuadIndices(start);
            }

            /// <summary>A quad's normal and tangent from the offsets of its first two corners from the
            /// particle: the cross product of their directions (shorter than one when they are not
            /// perpendicular) and the direction from the first to the second (6000.0.71f1,
            /// tests/projects/particlerender meshattr/* for billboards, freenorm/* for freeform
            /// stretched quads).</summary>
            static void QuadFrame(Vector3 offset0, Vector3 offset1, out Vector3 normal, out Vector3 tangent)
            {
                normal = Vector3.Cross(offset0.normalized, offset1.normalized);
                tangent = (offset1 - offset0).normalized;
            }

            static Matrix4x4 LinearPart(Matrix4x4 m)
            {
                m.m03 = m.m13 = m.m23 = 0f;
                return m;
            }

            void AddQuadIndices(int start)
            {
                Indices[IndexCount++] = start;
                Indices[IndexCount++] = start + 1;
                Indices[IndexCount++] = start + 2;
                Indices[IndexCount++] = start;
                Indices[IndexCount++] = start + 2;
                Indices[IndexCount++] = start + 3;
            }

            static void Axes(ParticleSystemRenderSpace alignment, View view, Vector3 toCamera, Quaternion systemRotation, Vector3 velocity, out Vector3 right, out Vector3 up)
            {
                switch (alignment)
                {
                    case ParticleSystemRenderSpace.World:
                        right = Vector3.right;
                        up = Vector3.up;
                        return;
                    case ParticleSystemRenderSpace.Local:
                        right = systemRotation * Vector3.right;
                        up = systemRotation * Vector3.up;
                        return;
                    case ParticleSystemRenderSpace.Facing:
                    {
                        // Faces the camera's position (not its plane), keeping the camera's up.
                        var f = -toCamera;
                        right = Vector3.Cross(view.Up, f);
                        if (right.sqrMagnitude < 1e-8f) right = view.Right;
                        right.Normalize();
                        up = Vector3.Cross(f, right).normalized;
                        return;
                    }
                    case ParticleSystemRenderSpace.Velocity:
                    {
                        if (Compat.ParticleTrailsAndBakeMeasured)
                        {
                            // Velocity-aligned billboards orient their forward axis along velocity
                            // using world +Z as reference up, falling back to world axes when
                            // stationary (6000.0.71f1, bakemesh.billVelocity.*). Divide by the
                            // actual length instead of Vector3.normalized (whose 1e-5f cutoff
                            // drops small nonzero velocities and near-parallel cross products).
                            const float MinSqrLength = 1e-30f;
                            float vSqr = velocity.sqrMagnitude;
                            if (!(vSqr > MinSqrLength) || !float.IsFinite(vSqr))
                            {
                                right = Vector3.right;
                                up = Vector3.up;
                                return;
                            }
                            var f = velocity / Mathf.Sqrt(vSqr);
                            right = Vector3.Cross(Vector3.forward, f);
                            float rSqr = right.sqrMagnitude;
                            if (rSqr > MinSqrLength && float.IsFinite(rSqr)) right /= Mathf.Sqrt(rSqr);
                            else right = Vector3.right;
                            up = Vector3.Cross(f, right);
                            float uSqr = up.sqrMagnitude;
                            if (uSqr > MinSqrLength && float.IsFinite(uSqr)) up /= Mathf.Sqrt(uSqr);
                            return;
                        }
                        if (velocity.sqrMagnitude > 1e-10f)
                        {
                            var q = QuaternionMath.LookRotation(velocity);
                            right = q * Vector3.right;
                            up = q * Vector3.up;
                            return;
                        }
                        right = view.Right;
                        up = view.Up;
                        return;
                    }
                    default:
                        right = view.Right;
                        up = view.Up;
                        return;
                }
            }

            /// <summary>A stretched billboard (6000.0.71f1, tests/projects/particlerender stretch/*,
            /// camvel/*). The stretch runs along the particle's world velocity less the camera's
            /// velocity times cameraVelocityScale; its length is size.y × lengthScale + that speed ×
            /// velocityScale (a negative length stretches forwards). The quad trails back from the
            /// particle by the stretch, size.x wide across the stretch's direction on screen (in the
            /// camera's plane); the pivot moves it by pivot.x sizes along the stretch and pivot.y
            /// twice the size across. Corners: head and tail on one side, then tail and head on the other, u along
            /// the length from 0 at the head; the normal faces back along the view. With no stretch
            /// direction (at rest) the quad collapses onto the particle. Freeform stretching: see
            /// <see cref="AddFreeform"/>.</summary>
            void AddStretched(ParticleSystemRenderer r, Vector3 position, Vector3 size, Vector3 emitterScale, Quaternion toOutput,
                Matrix4x4 toWorld, Vector3 localVelocity, float rotation, Color32 color, Rect uv, View view)
            {
                if (Compat.ParticleTrailsAndBakeMeasured)
                {
                    var vw = toWorld.MultiplyVector(localVelocity) - view.Velocity * r.m_CameraVelocityScale;
                    float worldSpeed = vw.magnitude;
                    if (r.m_FreeformStretching)
                    {
                        AddFreeform(r, position, size, emitterScale, vw, worldSpeed, rotation, color, uv, view);
                        return;
                    }
                    Vector3 mc0, mc1, mc2, mc3;
                    var mNormal = view.Forward;
                    if (!(worldSpeed > 1e-6f))
                        mc0 = mc1 = mc2 = mc3 = position;
                    else
                    {
                        var stretch = (vw / worldSpeed) * (size.y * emitterScale.x * r.m_LengthScale + worldSpeed * r.m_VelocityScale);
                        var axis = ScreenSide(stretch, position, view);
                        float width = StretchedWidth(r, view, position, size.x);
                        var half = Vector3.Scale(axis * (width * 0.5f), emitterScale);
                        var along = stretch.sqrMagnitude > 0f ? stretch.normalized : Vector3.zero;
                        var pivot = along * (r.m_Pivot.x * width * emitterScale.x) + half * (4f * r.m_Pivot.y);
                        var head = position + pivot;
                        mc0 = head + half;
                        mc1 = head - stretch + half;
                        mc2 = head - stretch - half;
                        mc3 = head - half;
                        if (half.sqrMagnitude > 1e-20f && stretch.sqrMagnitude > 1e-20f)
                            mNormal = Vector3.Cross(stretch.normalized, half.normalized);
                    }
                    var mTail = (mc1 - mc0).normalized;
                    AddStretchedCorners(mc0, mc1, mc2, mc3, mNormal, color, uv, new Vector4(mTail.x, mTail.y, mTail.z, -1f));
                    return;
                }
                // The quad is built along the simulation's axes and turned into the output space.
                var fromOutput = Quaternion.Inverse(toOutput);
                var v = localVelocity - fromOutput * view.Velocity * r.m_CameraVelocityScale;
                float speed = v.magnitude;
                if (r.m_FreeformStretching)
                {
                    // Freeform quads stretch along the velocity in the output space, its scale
                    // included (6000.0.71f1, tests/projects/particlerender
                    // freenorm/transform/*/front/transform; the camera velocity part on a scaled
                    // emitter is unmeasured).
                    AddFreeform(r, position, size, emitterScale, toWorld.MultiplyVector(v), speed, rotation, color, uv, view);
                    return;
                }
                Vector3 c0, c1, c2, c3;
                // A collapsed quad's normal is the view direction (measured).
                var normal = view.Forward;
                if (!(speed > 1e-6f))
                    c0 = c1 = c2 = c3 = position;
                else
                {
                    // The length takes the emitter's x scale; the width the scale along its axis
                    // (measured with a rotated, non-uniformly scaled emitter, stretch/transform).
                    var stretch = toOutput * (v / speed * (size.y * Mathf.Abs(emitterScale.x) * r.m_LengthScale + speed * r.m_VelocityScale));
                    var axis = ScreenSide(stretch, position, view);
                    float width = StretchedWidth(r, view, position, size.x);
                    var half = toOutput * Vector3.Scale(fromOutput * axis * (width * 0.5f), emitterScale);
                    // The pivot in particle sizes: x along the stretch, y across it in two sizes
                    // (measured, stretch/pivot and pivot_length1).
                    var along = stretch.sqrMagnitude > 0f ? stretch.normalized : Vector3.zero;
                    var pivot = along * (r.m_Pivot.x * width * Mathf.Abs(emitterScale.x)) + half * (4f * r.m_Pivot.y);
                    var head = position + pivot;
                    c0 = head + half;
                    c1 = head - stretch + half;
                    c2 = head - stretch - half;
                    c3 = head - half;
                    // The quad's own normal, turned towards the camera.
                    var face = Vector3.Cross(half, stretch);
                    var toCamera = view.Orthographic ? -view.Forward : view.Position - position;
                    if (face.sqrMagnitude > 1e-20f) normal = (Vector3.Dot(face, toCamera) < 0f ? -face : face).normalized;
                }
                // The tangent runs from the head to the tail (6000.0.71f1, particlerender
                // freenorm/*/plain: the stretch direction reversed, w -1).
                var tail = (c1 - c0).normalized;
                AddStretchedCorners(c0, c1, c2, c3, normal, color, uv, new Vector4(tail.x, tail.y, tail.z, -1f));
            }

            void AddStretchedCorners(Vector3 c0, Vector3 c1, Vector3 c2, Vector3 c3, Vector3 normal, Color32 color, Rect uv,
                Vector4 tangent = default)
            {
                Reserve(VertexCount + 4, IndexCount + 6);
                int start = VertexCount;
                Positions[VertexCount] = c0; Uvs[VertexCount++] = new Vector4(uv.x, uv.y + uv.height, 0f, 0f);
                Positions[VertexCount] = c1; Uvs[VertexCount++] = new Vector4(uv.x + uv.width, uv.y + uv.height, 0f, 0f);
                Positions[VertexCount] = c2; Uvs[VertexCount++] = new Vector4(uv.x + uv.width, uv.y, 0f, 0f);
                Positions[VertexCount] = c3; Uvs[VertexCount++] = new Vector4(uv.x, uv.y, 0f, 0f);
                for (int i = start; i < VertexCount; i++)
                {
                    Normals[i] = normal;
                    Tangents[i] = tangent;
                    Colors[i] = color;
                }
                AddQuadIndices(start);
            }

            /// <summary>A freeform stretched particle (6000.0.71f1, tests/projects/particlerender
            /// freemove/*, freenorm/*, camvel/*/freeform): a quad of the particle's size facing the
            /// camera's position (its right across the camera's up and the direction to the
            /// camera), turned by the particle's rotation plus, with rotateWithStretchDirection, the
            /// angle of the stretch direction in that quad's plane, with the pivot (pivot.x sizes
            /// against the turned right, pivot.y along the turned up), then scaled by the emitter
            /// along the camera's right and up (as a billboard), moved pivot.z sizes away from the
            /// camera, and scaled along the stretch direction by the stretched length over the size
            /// (size.y × lengthScale × the emitter's x scale + speed × velocityScale, over size.y).
            /// Corners in the stretched billboard's uv order. The normal and tangent are a
            /// billboard's (<see cref="QuadFrame"/>) from the first two corners' offsets from the
            /// particle, the pivot included, so a stretched quad's normal is shorter than one.
            /// Measured with rotated and scaled emitters for each scaling mode and simulation space
            /// (freenorm/transform/*); the stretch angle is <see cref="StretchAngle"/>'s (a bake in the
            /// emitter's frame of a rotated non-uniformly scaled emitter differs: known.json
            /// freeform-stretching). Unmeasured: a pivot on a scaled emitter; a
            /// normalDirection other than 1 (not applied: every corner takes the flat normal). A particle at rest has no
            /// stretch direction: the Editor's bake gives it NaN corners (drawn as nothing) and +Z
            /// as normal, which Unbound keeps for bakes and collapses onto the particle for
            /// drawing.</summary>
            void AddFreeform(ParticleSystemRenderer r, Vector3 position, Vector3 size, Vector3 emitterScale, Vector3 stretchVelocity,
                float speed, float rotation, Color32 color, Rect uv, View view)
            {
                var toCamera = view.Orthographic ? -view.Forward : (view.Position - position).normalized;
                if (!(speed > 0f))
                {
                    var rest = Baking ? new Vector3(float.NaN, float.NaN, float.NaN) : position;
                    // Its normal is +Z whatever the camera (6000.0.71f1, particlerender
                    // freemove/*/rest*/side).
                    AddStretchedCorners(rest, rest, rest, rest, Vector3.forward, color, uv);
                    return;
                }
                var right = Vector3.Cross(view.Up, toCamera).normalized;
                var up = Vector3.Cross(toCamera, right);
                float angle = rotation;
                if (r.m_RotateWithStretchDirection) angle += StretchAngle(stretchVelocity, right, up, emitterScale.y);
                float cos = Mathf.Cos(angle), sin = Mathf.Sin(angle);
                var direction = stretchVelocity / stretchVelocity.magnitude;
                float length = size.y * (Compat.ParticleTrailsAndBakeMeasured ? emitterScale.x : Mathf.Abs(emitterScale.x)) * r.m_LengthScale + speed * r.m_VelocityScale;
                if (Compat.ParticleTrailsAndBakeMeasured) length = Mathf.Abs(length);
                // The scale along the stretch direction (a zero size has no extent to scale).
                float along = size.y != 0f ? length / size.y - 1f : 0f;
                var pivotDepth = -r.m_Pivot.z * size.x * toCamera;
                // A corner (or the pivot) in the particle's turned frame, scaled by the emitter along
                // the camera's right and up, as a billboard's (AddQuad), then stretched.
                Vector3 Offset(float x, float y)
                {
                    float lx = (x * 0.5f - r.m_Pivot.x) * size.x, ly = (y * 0.5f + r.m_Pivot.y) * size.y;
                    var offset = right * ((cos * lx - sin * ly) * emitterScale.x) + up * ((sin * lx + cos * ly) * emitterScale.y) + pivotDepth;
                    return offset + direction * (Vector3.Dot(direction, offset) * along);
                }
                var o0 = Offset(1f, 1f); var o1 = Offset(-1f, 1f); var o2 = Offset(-1f, -1f); var o3 = Offset(1f, -1f);
                QuadFrame(o0, o1, out var normal, out var tangent);
                AddStretchedCorners(position + o0, position + o1, position + o2, position + o3, normal, color, uv,
                    new Vector4(tangent.x, tangent.y, tangent.z, -1f));
            }

            /// <summary>The angle a freeform quad turns by with rotateWithStretchDirection: the
            /// stretch's angle from the camera's right in the camera plane, taken from the cosine
            /// of its angle to the camera's up times the emitter's y scale, limited to [-1, 1]
            /// (6000.0.71f1, tests/projects/particlerender freenorm/transform/*: with a y scale of
            /// 1 the plain angle; with 2 a stretch leaning less than 60 degrees from up turns
            /// straight up). No stretch in the camera plane: 0.</summary>
            static float StretchAngle(Vector3 stretch, Vector3 right, Vector3 up, float scaleY)
            {
                float x = Vector3.Dot(stretch, right), y = Vector3.Dot(stretch, up);
                float length = Mathf.Sqrt(x * x + y * y);
                if (!(length > 0f)) return 0f;
                float fromUp = Mathf.Acos(Mathf.Clamp(y / length * scaleY, -1f, 1f));
                return x < 0f ? Mathf.PI * 0.5f + fromUp : Mathf.PI * 0.5f - fromUp;
            }

            /// <summary>The width min/maxParticleSize allow a stretched billboard: as a fraction of
            /// the viewport's width at the particle's depth (6000.0.71f1, particlerender
            /// stretch/minsize and maxsize; the length is not clamped).</summary>
            static float StretchedWidth(ParticleSystemRenderer r, View view, Vector3 position, float width)
            {
                float extent = Mathf.Abs(width);
                if (extent <= 0f || !(r.m_MinParticleSize > 0f || r.m_MaxParticleSize > 0f)) return width;
                float height;
                if (view.Orthographic) height = 2f * view.OrthographicSize;
                else
                {
                    float depth = Vector3.Dot(position - view.Position, view.Forward);
                    if (Compat.ParticleTrailsAndBakeMeasured && depth <= 0f) return width;
                    height = 2f * Mathf.Max(depth, 1e-4f) * view.TanHalfFov;
                }
                float viewport = height * view.Aspect;
                if (!(viewport > 0f)) return width;
                float fraction = extent / viewport;
                if (r.m_MaxParticleSize > 0f && fraction > r.m_MaxParticleSize) return width * (r.m_MaxParticleSize / fraction);
                if (r.m_MinParticleSize > 0f && fraction < r.m_MinParticleSize) return width * (r.m_MinParticleSize / fraction);
                return width;
            }

            /// <summary>The unit vector, in the camera's plane, across the stretch's direction on
            /// screen at the particle (perspective-correct); zero when the stretch points along the
            /// line of sight.</summary>
            static Vector3 ScreenSide(Vector3 stretch, Vector3 position, View view)
            {
                float ux = Vector3.Dot(stretch, view.Right), uy = Vector3.Dot(stretch, view.Up);
                float sx = ux, sy = uy;
                if (!view.Orthographic)
                {
                    var rel = position - view.Position;
                    float cx = Vector3.Dot(rel, view.Right), cy = Vector3.Dot(rel, view.Up), cz = Vector3.Dot(rel, view.Forward);
                    float uz = Vector3.Dot(stretch, view.Forward);
                    sx = ux * cz - cx * uz;
                    sy = uy * cz - cy * uz;
                }
                var side = view.Right * sy - view.Up * sx;
                float length = side.magnitude;
                return length > 1e-12f ? side / length : Vector3.zero;
            }

            /// <summary>Adds a mesh particle; returns the linear part of its transform (mesh to output
            /// space). The mesh is scaled by the particle's size, turned by its rotation and the
            /// alignment's orientation, then scaled by the emitter scale along the output's axes;
            /// with Local alignment it is turned and scaled by the emitter's frame instead
            /// (<paramref name="localFrame"/>: its rotation and scaling-mode scale, or with Hierarchy
            /// scaling of a local simulation the simulation pose itself). Normals take the inverse
            /// transpose of that transform, normalized. Measured in 6000.0.71f1,
            /// tests/projects/particlerender meshscale/* (every scaling mode and simulation space,
            /// View, World and Local alignment, default and transformed bakes; Facing and Velocity
            /// follow View, unmeasured) and bake/mesh.</summary>
            Matrix4x4 AddMesh(ParticleSystemRenderer r, Mesh mesh, Vector3 position, Vector3 size, Vector3 emitterScale,
                Matrix4x4 localFrame, Quaternion rotation, Color32 color, Rect uv, Vector3 velocity, View view)
            {
                mesh.EnsureModelLoaded();
                var vertices = mesh.m_Vertices;
                int n = vertices.Length;
                Quaternion orientation;
                switch (r.m_RenderAlignment)
                {
                    case ParticleSystemRenderSpace.View:
                        orientation = QuaternionMath.LookRotation(view.Forward, view.Up);
                        break;
                    case ParticleSystemRenderSpace.Local:
                        orientation = Quaternion.identity;
                        break;
                    case ParticleSystemRenderSpace.Facing:
                        orientation = QuaternionMath.LookRotation(position - view.Position, view.Up);
                        break;
                    case ParticleSystemRenderSpace.Velocity when velocity.sqrMagnitude > 1e-10f:
                        orientation = QuaternionMath.LookRotation(velocity);
                        break;
                    default:
                        orientation = Quaternion.identity;
                        break;
                }
                var linear = r.m_RenderAlignment == ParticleSystemRenderSpace.Local
                    ? localFrame * Matrix4x4.Rotate(rotation) * Matrix4x4.Scale(size)
                    : Compat.ParticleTrailsAndBakeMeasured
                        ? Matrix4x4.Rotate(orientation) * Matrix4x4.Scale(emitterScale) * Matrix4x4.Rotate(rotation) * Matrix4x4.Scale(size)
                        : Matrix4x4.Scale(emitterScale) * Matrix4x4.Rotate(orientation * rotation) * Matrix4x4.Scale(size);
                if (n == 0) return linear;
                Matrix4x4 normalMatrix = Compat.ParticleTrailsAndBakeMeasured
                    ? PseudoInverseTranspose3x3(linear)
                    : CofactorMatrix(linear, out _);
                var origin = position;
                if (Compat.ParticleTrailsAndBakeMeasured && r.m_Pivot != Vector3.zero)
                {
                    var bsize = mesh.bounds.size;
                    origin += linear.MultiplyVector(new Vector3(r.m_Pivot.x * bsize.x, r.m_Pivot.y * bsize.y, -r.m_Pivot.z * bsize.z));
                }
                var normals = mesh.m_Normals;
                var colors = mesh.m_Colors;
                var uvs = mesh.m_UVs[0];
                int indexTotal = 0;
                foreach (var s in mesh.m_SubMeshes) if (s.Topology == MeshTopology.Triangles) indexTotal += s.Indices.Length;
                Reserve(VertexCount + n, IndexCount + indexTotal);
                int start = VertexCount;
                Color tint = color;
                for (int v = 0; v < n; v++)
                {
                    Positions[VertexCount] = origin + linear.MultiplyVector(vertices[v]);
                    if (normals != null && v < normals.Length)
                    {
                        var nv = normalMatrix.MultiplyVector(normals[v]);
                        Normals[VertexCount] = Compat.ParticleTrailsAndBakeMeasured ? SafeNormalize(nv) : nv.normalized;
                    }
                    else Normals[VertexCount] = -view.Forward;
                    var tangent = mesh.m_Tangents != null && v < mesh.m_Tangents.Length ? mesh.m_Tangents[v] : new Vector4(1f, 0f, 0f, -1f);
                    var tangentVec = new Vector3(tangent.x, tangent.y, tangent.z);
                    var direction = Compat.ParticleTrailsAndBakeMeasured
                        ? SafeNormalize(normalMatrix.MultiplyVector(tangentVec))
                        : linear.MultiplyVector(tangentVec).normalized;
                    Tangents[VertexCount] = new Vector4(direction.x, direction.y, direction.z, tangent.w);
                    Colors[VertexCount] = colors != null && v < colors.Length ? (Color32)((Color)colors[v] * tint) : color;
                    var t = uvs != null && v < uvs.Length ? uvs[v] : Vector4.zero;
                    Uvs[VertexCount] = new Vector4(uv.x + t.x * uv.width, uv.y + t.y * uv.height, 0f, 0f);
                    VertexCount++;
                }
                foreach (var s in mesh.m_SubMeshes)
                {
                    if (s.Topology != MeshTopology.Triangles) continue;
                    foreach (var index in s.Indices) Indices[IndexCount++] = start + s.BaseVertex + index;
                }
                return linear;
            }

            static Vector3 SafeNormalize(Vector3 v)
            {
                float sqr = v.sqrMagnitude;
                return sqr > 1e-30f && float.IsFinite(sqr) ? v / Mathf.Sqrt(sqr) : Vector3.zero;
            }

            /// <summary>Inverse-transpose (or Moore-Penrose pseudoinverse transpose) of
            /// <paramref name="m"/>'s 3x3 linear part normalized by its RMS singular value
            /// (<c>rms = ||M||_F / sqrt(3)</c>). Takes the direct cofactor inverse when
            /// <c>|det(M / rms)| &gt; 1e-6</c>, otherwise falls back to 3x3 Jacobi SVD keeping
            /// singular values <c>&gt; rms * 1e-6</c> (zero heap allocations; measured to 6 digits
            /// on Unity 6000.0.71f1, tests/projects/particletrailsbake bakemesh.smallScale.*).</summary>
            static Matrix4x4 PseudoInverseTranspose3x3(Matrix4x4 m)
            {
                const double SingularRelTol = 1e-6;
                Span<double> mu = stackalloc double[9];
                double mMax = 0d;
                for (int r = 0; r < 3; r++)
                {
                    for (int c = 0; c < 3; c++)
                    {
                        double v = m[r, c];
                        mu[r * 3 + c] = v;
                        double av = Math.Abs(v);
                        if (av > mMax) mMax = av;
                    }
                }
                if (!(mMax > 0d) || !double.IsFinite(mMax)) return Matrix4x4.zero;
                // Compute rms = ||M||_F / sqrt(3) safely via mMax to prevent overflow/underflow.
                double invMax = 1d / mMax;
                double sumSq = 0d;
                for (int i = 0; i < 9; i++)
                {
                    double scaled = mu[i] * invMax;
                    mu[i] = scaled;
                    sumSq += scaled * scaled;
                }
                double rmsScaled = Math.Sqrt(sumSq / 3d);
                double rms = mMax * rmsScaled;
                if (!(rms > 0d) || !double.IsFinite(rms)) return Matrix4x4.zero;
                double invRmsScaled = 1d / rmsScaled;
                for (int i = 0; i < 9; i++) mu[i] *= invRmsScaled;
                double invRms = 1d / rms;

                // Fast path: direct cofactor inverse on unit-RMS matrix when |det(M / rms)| > 1e-6.
                double c00 = mu[4] * mu[8] - mu[5] * mu[7];
                double c01 = mu[5] * mu[6] - mu[3] * mu[8];
                double c02 = mu[3] * mu[7] - mu[4] * mu[6];
                double det = mu[0] * c00 + mu[1] * c01 + mu[2] * c02;
                if (Math.Abs(det) > SingularRelTol && double.IsFinite(det))
                {
                    double c10 = mu[2] * mu[7] - mu[1] * mu[8];
                    double c11 = mu[0] * mu[8] - mu[2] * mu[6];
                    double c12 = mu[1] * mu[6] - mu[0] * mu[7];
                    double c20 = mu[1] * mu[5] - mu[2] * mu[4];
                    double c21 = mu[2] * mu[3] - mu[0] * mu[5];
                    double c22 = mu[0] * mu[4] - mu[1] * mu[3];
                    double scale = invRms / det;
                    var direct = Matrix4x4.identity;
                    direct.m00 = (float)(c00 * scale); direct.m01 = (float)(c01 * scale); direct.m02 = (float)(c02 * scale);
                    direct.m10 = (float)(c10 * scale); direct.m11 = (float)(c11 * scale); direct.m12 = (float)(c12 * scale);
                    direct.m20 = (float)(c20 * scale); direct.m21 = (float)(c21 * scale); direct.m22 = (float)(c22 * scale);
                    return direct;
                }

                // Fallback: symmetric A = Mu^T * Mu Jacobi SVD, keeping singular values > rms * 1e-6 (sig2 > 1e-12 on Mu).
                Span<double> a = stackalloc double[9];
                for (int i = 0; i < 3; i++)
                {
                    for (int j = i; j < 3; j++)
                    {
                        double sum = mu[i] * mu[j] + mu[3 + i] * mu[3 + j] + mu[6 + i] * mu[6 + j];
                        a[i * 3 + j] = a[j * 3 + i] = sum;
                    }
                }
                Span<double> vec = stackalloc double[9];
                vec[0] = vec[4] = vec[8] = 1d;
                for (int iter = 0; iter < 12; iter++)
                {
                    int p = 0, q = 1;
                    double best = Math.Abs(a[1]);
                    double a02 = Math.Abs(a[2]);
                    if (a02 > best) { best = a02; p = 0; q = 2; }
                    double a12 = Math.Abs(a[5]);
                    if (a12 > best) { best = a12; p = 1; q = 2; }
                    double apq = a[p * 3 + q];
                    double app = a[p * 3 + p], aqq = a[q * 3 + q];
                    if (best <= 1e-15d * (Math.Abs(app) + Math.Abs(aqq))) break;
                    double tau = (aqq - app) / (2d * apq);
                    double t = tau >= 0d
                        ? 1d / (tau + Math.Sqrt(1d + tau * tau))
                        : -1d / (-tau + Math.Sqrt(1d + tau * tau));
                    double c = 1d / Math.Sqrt(1d + t * t);
                    double s = t * c;
                    a[p * 3 + p] = app - t * apq;
                    a[q * 3 + q] = aqq + t * apq;
                    a[p * 3 + q] = a[q * 3 + p] = 0d;
                    int r = 3 - p - q;
                    double arp = a[r * 3 + p], arq = a[r * 3 + q];
                    a[r * 3 + p] = a[p * 3 + r] = c * arp - s * arq;
                    a[r * 3 + q] = a[q * 3 + r] = s * arp + c * arq;
                    for (int row = 0; row < 3; row++)
                    {
                        double vp = vec[row * 3 + p], vq = vec[row * 3 + q];
                        vec[row * 3 + p] = c * vp - s * vq;
                        vec[row * 3 + q] = s * vp + c * vq;
                    }
                }

                // Columns b_k = Mu * v_k have ||b_k|| = sigma_k / rms; (Mu^+)^T = sum_{||b_k|| > 1e-6} (b_k * v_k^T) / ||b_k||^2.
                const double Thr2 = SingularRelTol * SingularRelTol;
                var result = Matrix4x4.identity;
                result.m00 = result.m01 = result.m02 = 0f;
                result.m10 = result.m11 = result.m12 = 0f;
                result.m20 = result.m21 = result.m22 = 0f;
                for (int k = 0; k < 3; k++)
                {
                    double vx = vec[k], vy = vec[3 + k], vz = vec[6 + k];
                    double bx = mu[0] * vx + mu[1] * vy + mu[2] * vz;
                    double by = mu[3] * vx + mu[4] * vy + mu[5] * vz;
                    double bz = mu[6] * vx + mu[7] * vy + mu[8] * vz;
                    double s2 = bx * bx + by * by + bz * bz;
                    if (!(s2 > Thr2)) continue;
                    double w = invRms / s2;
                    bx *= w; by *= w; bz *= w;
                    result.m00 += (float)(bx * vx); result.m01 += (float)(bx * vy); result.m02 += (float)(bx * vz);
                    result.m10 += (float)(by * vx); result.m11 += (float)(by * vy); result.m12 += (float)(by * vz);
                    result.m20 += (float)(bz * vx); result.m21 += (float)(bz * vy); result.m22 += (float)(bz * vz);
                }
                return result;
            }

            /// <summary>The cofactor matrix of <paramref name="m"/>'s linear part: its inverse
            /// transpose times its determinant, signed so that it keeps a normal's side (a mirroring
            /// transform flips it back). Normals only need its direction.</summary>
            static Matrix4x4 CofactorMatrix(Matrix4x4 m, out float determinant)
            {
                var c = Matrix4x4.identity;
                c.m00 = m.m11 * m.m22 - m.m12 * m.m21; c.m01 = m.m12 * m.m20 - m.m10 * m.m22; c.m02 = m.m10 * m.m21 - m.m11 * m.m20;
                c.m10 = m.m02 * m.m21 - m.m01 * m.m22; c.m11 = m.m00 * m.m22 - m.m02 * m.m20; c.m12 = m.m01 * m.m20 - m.m00 * m.m21;
                c.m20 = m.m01 * m.m12 - m.m02 * m.m11; c.m21 = m.m02 * m.m10 - m.m00 * m.m12; c.m22 = m.m00 * m.m11 - m.m01 * m.m10;
                determinant = m.m00 * c.m00 + m.m01 * c.m01 + m.m02 * c.m02;
                if (determinant < 0f)
                    for (int i = 0; i < 3; i++)
                        for (int j = 0; j < 3; j++) c[i, j] = -c[i, j];
                return c;
            }

            /// <summary>Writes the built geometry into a mesh (vertices transformed by `transform`).
            /// A draw mesh (<paramref name="streaming"/>) keeps its arrays at a capacity that only
            /// grows and uploads the built counts, so a mesh rebuilt every frame allocates nothing
            /// once its capacity covers the geometry; a baked mesh gets exact arrays.</summary>
            internal void WriteTo(Mesh mesh, Matrix4x4 transform, bool streaming = false)
            {
                bool identity = transform == Matrix4x4.identity;
                int n = VertexCount;
                int length = streaming ? Mesh.StreamCapacity(mesh.m_Vertices.Length, n) : n;
                var positions = mesh.m_Vertices.Length == length ? mesh.m_Vertices : new Vector3[length];
                if (identity) Array.Copy(Positions, positions, n);
                else for (int i = 0; i < n; i++) positions[i] = transform.MultiplyPoint3x4(Positions[i]);
                mesh.m_Vertices = positions;
                // A channel exists when its stream does (a streamed mesh keeps it across empty
                // frames; a baked one has none without vertices).
                if (m_StreamNormals && (n > 0 || streaming))
                {
                    var normals = mesh.m_Normals != null && mesh.m_Normals.Length == length ? mesh.m_Normals : new Vector3[length];
                    if (identity) Array.Copy(Normals, normals, n);
                    else for (int i = 0; i < n; i++) normals[i] = transform.MultiplyVector(Normals[i]).normalized;
                    mesh.m_Normals = normals;
                }
                else mesh.m_Normals = null;
                if (m_StreamColors && (n > 0 || streaming))
                {
                    var colors = mesh.m_Colors != null && mesh.m_Colors.Length == length ? mesh.m_Colors : new Color32[length];
                    Array.Copy(Colors, colors, n);
                    mesh.m_Colors = colors;
                }
                else mesh.m_Colors = null;
                WriteStreamAttributes(mesh, transform, identity, length, streaming);
                mesh.WriteStreamedTriangles(Indices, IndexCount, Index32, streaming);
                // A draw mesh's bounds are not used (its draw is culled by the particles').
                if (!streaming) mesh.UpdateBounds();
                mesh.FinishStreamedWrite(n, IndexCount, streaming);
            }
        }
    }
}
