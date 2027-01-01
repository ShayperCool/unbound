using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class RendererUiParticleHotpathTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;
        readonly float m_SavedDelta;
        readonly float m_SavedUnscaledDelta;
        readonly float m_SavedFixedDelta;

        public RendererUiParticleHotpathTests()
        {
            m_SavedVersion = ProjectInfo.UnityVersion;
            m_SavedDelta = Time.s_DeltaTime;
            m_SavedUnscaledDelta = Time.s_UnscaledDeltaTime;
            m_SavedFixedDelta = Time.s_FixedDeltaTime;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            Time.s_DeltaTime = 1f / 60f;
            Time.s_UnscaledDeltaTime = 1f / 60f;
            Time.s_FixedDeltaTime = 0.02f;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i], true);
            m_Owned.Clear();
            ProjectInfo.UnityVersion = m_SavedVersion;
            Time.s_DeltaTime = m_SavedDelta;
            Time.s_UnscaledDeltaTime = m_SavedUnscaledDelta;
            Time.s_FixedDeltaTime = m_SavedFixedDelta;
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        sealed class IdleWidgetBehaviour : MonoBehaviour { }

        sealed class JobListenerBehaviour : MonoBehaviour
        {
            internal int Calls;
            void OnParticleUpdateJobScheduled() => Calls++;
        }

        static Mesh MakeQuadMesh(Color32[] colors = null)
        {
            var mesh = new Mesh
            {
                vertices = new[]
                {
                    new Vector3(0f, 0f, 0f),
                    new Vector3(1f, 0f, 0f),
                    new Vector3(1f, 1f, 0f),
                    new Vector3(0f, 1f, 0f),
                },
                uv = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(1f, 1f),
                    new Vector2(0f, 1f),
                },
                triangles = new[] { 0, 1, 2, 0, 2, 3 },
            };
            if (colors != null) mesh.colors32 = colors;
            return mesh;
        }

        // =========================================================================
        // 1. Renderer / MeshFilter / MeshRenderer no-op guards & control tests
        // =========================================================================

        [Fact]
        public void RendererAndMeshFilterNoOpSetters_DoNotDirtyOrAllocate_AndChangedValuesStillDirty()
        {
            var go = Track(new GameObject("RendererNoOpTest"));
            var mf = go.AddComponent<MeshFilter>();
            var mr = go.AddComponent<MeshRenderer>();
            var meshA = Track(MakeQuadMesh());
            var meshB = Track(MakeQuadMesh());
            var shader = Track(Shader.Create("Tests/RendererUiParticleHotpath/Test", 2000));
            var matA = Track(new Material(shader));
            var matB = Track(new Material(shader));
            var anchor = Track(new GameObject("Anchor")).transform;
            var lppv = Track(new GameObject("LPPV"));

            mf.sharedMesh = meshA;
            mr.sharedMaterial = matA;
            mr.sortingLayerID = 0;
            mr.sortingOrder = 12;
            mr.forceRenderingOff = false;
            mr.shadowCastingMode = ShadowCastingMode.On;
            mr.receiveShadows = true;
            mr.staticShadowCaster = false;
            mr.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
            mr.lightProbeUsage = LightProbeUsage.BlendProbes;
            mr.reflectionProbeUsage = ReflectionProbeUsage.BlendProbes;
            mr.renderingLayerMask = 3u;
            mr.rendererPriority = 5;
            mr.allowOcclusionWhenDynamic = true;
            mr.lightmapIndex = 2;
            mr.realtimeLightmapIndex = 4;
            mr.lightmapScaleOffset = new Vector4(1f, 1f, 0f, 0f);
            mr.realtimeLightmapScaleOffset = new Vector4(2f, 2f, 0.5f, 0.5f);
            mr.probeAnchor = anchor;
            mr.lightProbeProxyVolumeOverride = lppv;
            mr.additionalVertexStreams = meshA;
            mr.enlightenVertexStream = meshB;
            mr.bounds = new Bounds(new Vector3(1f, 2f, 3f), new Vector3(4f, 5f, 6f));
            mr.localBounds = new Bounds(new Vector3(0f, 1f, 0f), new Vector3(2f, 2f, 2f));

            var matArray = new[] { matA };
            var matList = new List<Material> { matA };

            // Warm up once before measuring allocations (ensures static/JIT one-time init is outside window)
            mf.sharedMesh = meshA;
            mr.sharedMaterial = matA;
            mr.sharedMaterials = matArray;
            mr.SetSharedMaterials(matList);
            mr.SetMaterials(matList);
            mr.sortingLayerName = "Default";

            using var dispatcher = new ObjectDispatcher();
            dispatcher.EnableTypeTracking<MeshRenderer>();
            using (dispatcher.GetTypeChangesAndClear<MeshRenderer>(Unity.Collections.Allocator.Temp)) { }

            int CountMeshRendererDirtyEvents()
            {
                using var data = dispatcher.GetTypeChangesAndClear<MeshRenderer>(Unity.Collections.Allocator.Temp);
                return data.changed.Length;
            }

            int verBefore = Renderer.s_AnyStateVersion;
            int epochBefore = RenderWorldNative.DynamicSyncEpoch;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int i = 0; i < 64; i++)
            {
                mf.sharedMesh = meshA;
                mr.sharedMaterial = matA;
                mr.sharedMaterials = matArray;
                mr.SetSharedMaterials(matList);
                mr.SetMaterials(matList);
                mr.sortingLayerID = 0;
                mr.sortingLayerName = "Default";
                mr.sortingOrder = 12;
                mr.forceRenderingOff = false;
                mr.shadowCastingMode = ShadowCastingMode.On;
                mr.receiveShadows = true;
                mr.staticShadowCaster = false;
                mr.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
                mr.lightProbeUsage = LightProbeUsage.BlendProbes;
                mr.reflectionProbeUsage = ReflectionProbeUsage.BlendProbes;
                mr.renderingLayerMask = 3u;
                mr.rendererPriority = 5;
                mr.allowOcclusionWhenDynamic = true;
                mr.lightmapIndex = 2;
                mr.realtimeLightmapIndex = 4;
                mr.lightmapScaleOffset = new Vector4(1f, 1f, 0f, 0f);
                mr.realtimeLightmapScaleOffset = new Vector4(2f, 2f, 0.5f, 0.5f);
                mr.probeAnchor = anchor;
                mr.lightProbeProxyVolumeOverride = lppv;
                mr.additionalVertexStreams = meshA;
                mr.enlightenVertexStream = meshB;
                mr.bounds = new Bounds(new Vector3(1f, 2f, 3f), new Vector3(4f, 5f, 6f));
                mr.localBounds = new Bounds(new Vector3(0f, 1f, 0f), new Vector3(2f, 2f, 2f));
            }

            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            Assert.Equal(0L, allocAfter - allocBefore);
            Assert.Equal(verBefore, Renderer.s_AnyStateVersion);
            Assert.Equal(epochBefore, RenderWorldNative.DynamicSyncEpoch);
            Assert.Equal(0, CountMeshRendererDirtyEvents());

            // Clamped sortingOrder no-op vs changed control
            mr.sortingOrder = 40000; // clamps to short.MaxValue (32767)
            Assert.True(CountMeshRendererDirtyEvents() > 0);
            Assert.Equal(short.MaxValue, mr.sortingOrder);
            mr.sortingOrder = 50000; // clamps to same short.MaxValue -> no-op
            Assert.Equal(0, CountMeshRendererDirtyEvents());

            // Control tests: changed values MUST dirty immediately
            void AssertDirties(Action mutate, string name)
            {
                mutate();
                Assert.True(CountMeshRendererDirtyEvents() > 0, $"Expected {name} change to dirty renderer state");
            }

            AssertDirties(() => mf.sharedMesh = meshB, nameof(MeshFilter.sharedMesh));
            AssertDirties(() => mr.sharedMaterial = matB, nameof(Renderer.sharedMaterial));
            AssertDirties(() => mr.sharedMaterials = new[] { matA, matB }, nameof(Renderer.sharedMaterials));
            AssertDirties(() => mr.SetSharedMaterials(new List<Material> { matB }), nameof(Renderer.SetSharedMaterials));
            AssertDirties(() => mr.sortingOrder = 7, nameof(Renderer.sortingOrder));
            AssertDirties(() => mr.forceRenderingOff = true, nameof(Renderer.forceRenderingOff));
            AssertDirties(() => mr.shadowCastingMode = ShadowCastingMode.Off, nameof(Renderer.shadowCastingMode));
            AssertDirties(() => mr.receiveShadows = false, nameof(Renderer.receiveShadows));
            AssertDirties(() => mr.staticShadowCaster = true, nameof(Renderer.staticShadowCaster));
            AssertDirties(() => mr.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion, nameof(Renderer.motionVectorGenerationMode));
            AssertDirties(() => mr.lightProbeUsage = LightProbeUsage.Off, nameof(Renderer.lightProbeUsage));
            AssertDirties(() => mr.reflectionProbeUsage = ReflectionProbeUsage.Off, nameof(Renderer.reflectionProbeUsage));
            AssertDirties(() => mr.renderingLayerMask = 7u, nameof(Renderer.renderingLayerMask));
            AssertDirties(() => mr.rendererPriority = 9, nameof(Renderer.rendererPriority));
            AssertDirties(() => mr.allowOcclusionWhenDynamic = false, nameof(Renderer.allowOcclusionWhenDynamic));
            AssertDirties(() => mr.lightmapIndex = 3, nameof(Renderer.lightmapIndex));
            AssertDirties(() => mr.realtimeLightmapIndex = 5, nameof(Renderer.realtimeLightmapIndex));
            // Signed zero (-0.0f vs +0.0f) and NaN edge cases on Vector4
            AssertDirties(() => mr.lightmapScaleOffset = new Vector4(1f, 1f, -0f, 0f), "lightmapScaleOffset -0.0f");
            AssertDirties(() => mr.lightmapScaleOffset = new Vector4(float.NaN, 1f, 0f, 0f), "lightmapScaleOffset NaN");
            // Writing identical NaN bits is a no-op
            mr.lightmapScaleOffset = new Vector4(float.NaN, 1f, 0f, 0f);
            Assert.Equal(0, CountMeshRendererDirtyEvents());
            AssertDirties(() => mr.probeAnchor = null, nameof(Renderer.probeAnchor));
            AssertDirties(() => mr.lightProbeProxyVolumeOverride = null, nameof(Renderer.lightProbeProxyVolumeOverride));
            AssertDirties(() => mr.additionalVertexStreams = meshB, nameof(MeshRenderer.additionalVertexStreams));
            AssertDirties(() => mr.enlightenVertexStream = meshA, nameof(MeshRenderer.enlightenVertexStream));

            // Bounds reset & repeat reset
            Assert.True(mr.HasCustomBounds);
            mr.ResetBounds();
            mr.ResetLocalBounds();
            Assert.False(mr.HasCustomBounds);
            mr.ResetBounds();
            mr.ResetLocalBounds();
            Assert.False(mr.HasCustomBounds);
        }

        // =========================================================================
        // 2. SortingLayer & SpriteRenderer zero-alloc hot paths
        // =========================================================================

        [Fact]
        public void SortingLayerAndSpriteRendererFlippedMesh_ZeroAllocSteadyState()
        {
            // SortingLayer.IsValid / NameToID / IDToName must allocate 0 B
            Assert.True(SortingLayer.IsValid(0));
            Assert.False(SortingLayer.IsValid(999999));
            Assert.Equal(0, SortingLayer.NameToID("Default"));
            Assert.Equal("Default", SortingLayer.IDToName(0));

            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            bool valid = false;
            int id = 0;
            string name = null;
            for (int i = 0; i < 200; i++)
            {
                valid ^= SortingLayer.IsValid(0);
                valid ^= SortingLayer.IsValid(123456);
                id += SortingLayer.NameToID("Default");
                name = SortingLayer.IDToName(0);
            }
            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            Assert.Equal(0L, allocAfter - allocBefore);
            Assert.Equal(0, id);
            Assert.Equal("Default", name);

            // SpriteRenderer flipped mesh reuse across same-vertex-count sprites
            var texA = Track(new Texture2D(16, 16));
            var texB = Track(new Texture2D(16, 16));
            var spriteA = Track(Sprite.Create(texA, new Rect(0, 0, 16, 16), new Vector2(0.25f, 0.5f), 16f));
            var spriteB = Track(Sprite.Create(texB, new Rect(0, 0, 16, 16), new Vector2(0.75f, 0.5f), 16f));
            var go = Track(new GameObject("SpriteFlipPerf"));
            var sr = go.AddComponent<SpriteRenderer>();
            sr.flipX = true;
            sr.sprite = spriteA;

            // Warm up both meshes & internal flipped mesh buffer
            Assert.True(sr.MaskShape(out var mesh1, out _, out _));
            sr.sprite = spriteB;
            Assert.True(sr.MaskShape(out var mesh2, out _, out _));
            Assert.Same(mesh1, mesh2);

            // Verify exact flipped vertex parity (pivot 0.75 -> spriteB X spans [-0.75, 0.25], flipped -> [-0.25, 0.75])
            var flippedVerts = mesh2.m_Vertices;
            var srcVerts = spriteB.RenderMesh().m_Vertices;
            Assert.Equal(srcVerts.Length, flippedVerts.Length);
            for (int i = 0; i < srcVerts.Length; i++)
            {
                Assert.Equal(-srcVerts[i].x, flippedVerts[i].x, 5);
                Assert.Equal(srcVerts[i].y, flippedVerts[i].y, 5);
            }

            // Steady-state alternating between two same-vertex-count sprites reuses backing arrays
            var vertsBefore = mesh2.m_Vertices;
            var uvsBefore = mesh2.m_UVs[0];
            var subMeshBefore = mesh2.m_SubMeshes[0];
            var indicesBefore = subMeshBefore.Indices;
            for (int i = 0; i < 64; i++)
            {
                sr.sprite = (i & 1) == 0 ? spriteA : spriteB;
                Assert.True(sr.MaskShape(out var m, out _, out _));
                Assert.Same(mesh2, m);
            }
            Assert.Same(vertsBefore, mesh2.m_Vertices);
            Assert.Same(uvsBefore, mesh2.m_UVs[0]);
            Assert.Same(subMeshBefore, mesh2.m_SubMeshes[0]);
            Assert.Same(indicesBefore, mesh2.m_SubMeshes[0].Indices);

            // Signed-zero control on SpriteRenderer.size
            sr.size = new Vector2(0f, 1f);
            sr.size = new Vector2(-0f, 1f);
            Assert.Equal(BitConverter.SingleToInt32Bits(-0f), BitConverter.SingleToInt32Bits(sr.size.x));
        }

        // =========================================================================
        // 3. CanvasRenderer clip box cache (>4 masks) & PrepareCanvasMesh parity
        // =========================================================================

        [Fact]
        public void CanvasRendererClipBoxCacheAndPrepareMesh_ZeroAllocAndColorParity()
        {
            CanvasRenderer.ClearClippingDomainState();
            const int maskCount = 12; // > previous 4-slot cache, <= 16-slot cache
            var renderers = new CanvasRenderer[maskCount];
            var clipRects = new Rect[maskCount];

            for (int i = 0; i < maskCount; i++)
            {
                var go = Track(new GameObject($"ClipCR_{i}"));
                var cr = go.AddComponent<CanvasRenderer>();
                renderers[i] = cr;
                clipRects[i] = new Rect(i * 10f, i * 5f, 100f + i, 80f + i);
                cr.EnableRectClipping(clipRects[i]);
                _ = cr.CanvasProperties(alwaysGamma: false, drawSlot: 0);
            }

            // Warm up one full pass so each CanvasRenderer's own dictionary is allocated
            for (int i = 0; i < maskCount; i++)
            {
                renderers[i].EnableRectClipping(clipRects[(i + 1) % maskCount]);
                _ = renderers[i].CanvasProperties(alwaysGamma: false, drawSlot: 0);
            }

            // Steady state cycling through 12 distinct clip rects must allocate 0 B (no Vector4 boxing)
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int frame = 0; frame < 32; frame++)
            {
                for (int i = 0; i < maskCount; i++)
                {
                    renderers[i].EnableRectClipping(clipRects[(i + frame) % maskCount]);
                    _ = renderers[i].CanvasProperties(alwaysGamma: false, drawSlot: 0);
                }
            }
            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            Assert.Equal(0L, allocAfter - allocBefore);

            // PrepareCanvasMesh color parity with white tint & dynamic mesh updates
            var uiGo = Track(new GameObject("CanvasMeshParity"));
            var uiCr = uiGo.AddComponent<CanvasRenderer>();
            var colorsA = new[]
            {
                new Color32(255, 0, 0, 255),
                new Color32(0, 255, 0, 200),
                new Color32(0, 0, 255, 128),
                new Color32(128, 64, 32, 255),
            };
            var colorsB = new[]
            {
                new Color32(10, 20, 30, 40),
                new Color32(50, 60, 70, 80),
                new Color32(90, 100, 110, 120),
                new Color32(130, 140, 150, 160),
            };
            var dynMesh = Track(MakeQuadMesh(colorsA));
            uiCr.SetMesh(dynMesh);

            var prepared = uiCr.PrepareCanvasMesh(Color.white, convertToLinear: false, Matrix4x4.identity);
            Assert.Equal(4, prepared.m_Colors.Length);
            for (int i = 0; i < 4; i++) Assert.Equal(colorsA[i], prepared.m_Colors[i]);

            // Update source mesh colors in place and re-prepare with white tint (skips redundant second Array.Copy)
            dynMesh.colors32 = colorsB;
            uiCr.SetMesh(dynMesh);
            var prepared2 = uiCr.PrepareCanvasMesh(Color.white, convertToLinear: false, Matrix4x4.identity);
            Assert.Same(prepared, prepared2);
            for (int i = 0; i < 4; i++) Assert.Equal(colorsB[i], prepared2.m_Colors[i]);

            // Control: non-white tint modulates colors accurately
            var tint = new Color(0.5f, 1f, 0.5f, 0.5f);
            var preparedTinted = uiCr.PrepareCanvasMesh(tint, convertToLinear: false, Matrix4x4.identity);
            Assert.True(preparedTinted.m_Colors[3].r < colorsB[3].r);
            Assert.Equal(colorsB[3].g, preparedTinted.m_Colors[3].g);
            Assert.True(preparedTinted.m_Colors[3].a < colorsB[3].a);
        }

        // =========================================================================
        // 4. ParticleSystemRenderer no-op guards & control tests
        // =========================================================================

        [Fact]
        public void ParticleSystemRendererNoOpSetters_DoNotBumpVersion_AndChangedValuesDo()
        {
            var go = Track(new GameObject("PSRNoOpTest"));
            go.AddComponent<ParticleSystem>();
            var psr = go.GetComponent<ParticleSystemRenderer>();
            var meshA = Track(MakeQuadMesh());
            var meshB = Track(MakeQuadMesh());
            var shader = Track(Shader.Create("Tests/RendererUiParticleHotpath/Test", 2000));
            var trailMatA = Track(new Material(shader));
            var trailMatB = Track(new Material(shader));

            psr.alignment = ParticleSystemRenderSpace.View;
            psr.renderMode = ParticleSystemRenderMode.Billboard;
            psr.meshDistribution = ParticleSystemMeshDistribution.UniformRandom;
            psr.sortMode = ParticleSystemSortMode.Distance;
            psr.lengthScale = 2.5f;
            psr.velocityScale = 0.5f;
            psr.cameraVelocityScale = 0.25f;
            psr.normalDirection = 0.8f;
            psr.minParticleSize = 0.05f;
            psr.maxParticleSize = 0.75f;
            psr.pivot = new Vector3(0.1f, 0.2f, 0.3f);
            psr.flip = new Vector3(0f, 1f, 0f);
            psr.allowRoll = true;
            psr.freeformStretching = false;
            psr.rotateWithStretchDirection = true;
            psr.trailMaterial = trailMatA;
            psr.mesh = meshA;

            int verBefore = psr.m_SettingsVersion;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int i = 0; i < 64; i++)
            {
                psr.alignment = ParticleSystemRenderSpace.View;
                psr.renderMode = ParticleSystemRenderMode.Billboard;
                psr.meshDistribution = ParticleSystemMeshDistribution.UniformRandom;
                psr.sortMode = ParticleSystemSortMode.Distance;
                psr.lengthScale = 2.5f;
                psr.velocityScale = 0.5f;
                psr.cameraVelocityScale = 0.25f;
                psr.normalDirection = 0.8f;
                psr.minParticleSize = 0.05f;
                psr.maxParticleSize = 0.75f;
                psr.pivot = new Vector3(0.1f, 0.2f, 0.3f);
                psr.flip = new Vector3(0f, 1f, 0f);
                psr.allowRoll = true;
                psr.freeformStretching = false;
                psr.rotateWithStretchDirection = true;
                psr.trailMaterial = trailMatA;
                psr.mesh = meshA;
            }

            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            Assert.Equal(0L, allocAfter - allocBefore);
            Assert.Equal(verBefore, psr.m_SettingsVersion);

            // Control tests: changed values DO increment m_SettingsVersion
            void AssertBumps(Action mutate, string name)
            {
                int v = psr.m_SettingsVersion;
                mutate();
                Assert.True(psr.m_SettingsVersion > v, $"Expected {name} change to increment m_SettingsVersion");
            }

            AssertBumps(() => psr.alignment = ParticleSystemRenderSpace.Local, nameof(ParticleSystemRenderer.alignment));
            AssertBumps(() => psr.renderMode = ParticleSystemRenderMode.Mesh, nameof(ParticleSystemRenderer.renderMode));
            AssertBumps(() => psr.meshDistribution = ParticleSystemMeshDistribution.NonUniformRandom, nameof(ParticleSystemRenderer.meshDistribution));
            AssertBumps(() => psr.sortMode = ParticleSystemSortMode.OldestInFront, nameof(ParticleSystemRenderer.sortMode));
            AssertBumps(() => psr.lengthScale = 3f, nameof(ParticleSystemRenderer.lengthScale));
            AssertBumps(() => psr.velocityScale = 0f, nameof(ParticleSystemRenderer.velocityScale));
            AssertBumps(() => psr.velocityScale = -0f, "velocityScale -0.0f");
            AssertBumps(() => psr.cameraVelocityScale = 0.5f, nameof(ParticleSystemRenderer.cameraVelocityScale));
            AssertBumps(() => psr.normalDirection = 0.5f, nameof(ParticleSystemRenderer.normalDirection));
            AssertBumps(() => psr.minParticleSize = 0.1f, nameof(ParticleSystemRenderer.minParticleSize));
            AssertBumps(() => psr.maxParticleSize = 1f, nameof(ParticleSystemRenderer.maxParticleSize));
            AssertBumps(() => psr.pivot = new Vector3(0f, 0f, 0f), nameof(ParticleSystemRenderer.pivot));
            AssertBumps(() => psr.flip = new Vector3(1f, 0f, 0f), nameof(ParticleSystemRenderer.flip));
            AssertBumps(() => psr.allowRoll = false, nameof(ParticleSystemRenderer.allowRoll));
            AssertBumps(() => psr.freeformStretching = true, nameof(ParticleSystemRenderer.freeformStretching));
            AssertBumps(() => psr.rotateWithStretchDirection = false, nameof(ParticleSystemRenderer.rotateWithStretchDirection));
            AssertBumps(() => psr.mesh = meshB, nameof(ParticleSystemRenderer.mesh));

            psr.trailMaterial = trailMatB;
            Assert.Same(trailMatB, psr.trailMaterial);
        }

        // =========================================================================
        // 5. ParticleSystem Simulate + GetParticles hotpath, zero-alloc, dynamic sync & parity
        // =========================================================================

        static void ConfigureTestParticleSystem(ParticleSystem ps, bool randomCurves, bool worldSpace, bool withOrbital)
        {
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false;
            ps.randomSeed = 424242u;

            var main = ps.main;
            main.playOnAwake = false;
            main.loop = true;
            main.duration = 2f;
            main.maxParticles = 256;
            main.simulationSpace = worldSpace ? ParticleSystemSimulationSpace.World : ParticleSystemSimulationSpace.Local;
            main.scalingMode = ParticleSystemScalingMode.Shape;
            main.startLifetime = randomCurves ? new ParticleSystem.MinMaxCurve(0.8f, 1.4f) : new ParticleSystem.MinMaxCurve(1.1f);
            main.startSpeed = randomCurves ? new ParticleSystem.MinMaxCurve(2f, 5f) : new ParticleSystem.MinMaxCurve(3.5f);
            main.startSize = randomCurves ? new ParticleSystem.MinMaxCurve(0.5f, 1.5f) : new ParticleSystem.MinMaxCurve(1.2f);
            main.gravityModifier = randomCurves ? new ParticleSystem.MinMaxCurve(0.1f, 0.3f) : new ParticleSystem.MinMaxCurve(0.2f);

            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = 80f;

            var shape = ps.shape;
            shape.enabled = true;
            shape.shapeType = ParticleSystemShapeType.Cone;
            shape.radius = 1.5f;
            shape.angle = 25f;
            shape.position = new Vector3(0.5f, -0.25f, 0.1f);
            shape.rotation = new Vector3(15f, 30f, -10f);
            shape.scale = new Vector3(1.2f, 0.8f, 1.0f);

            var force = ps.forceOverLifetime;
            force.enabled = true;
            force.space = ParticleSystemSimulationSpace.Local;
            force.x = randomCurves ? new ParticleSystem.MinMaxCurve(-1f, 1f) : new ParticleSystem.MinMaxCurve(0.5f);
            force.y = randomCurves ? new ParticleSystem.MinMaxCurve(0.2f, 0.8f) : new ParticleSystem.MinMaxCurve(0.4f);
            force.z = randomCurves ? new ParticleSystem.MinMaxCurve(-0.5f, 0.5f) : new ParticleSystem.MinMaxCurve(-0.2f);

            var vel = ps.velocityOverLifetime;
            vel.enabled = true;
            vel.space = ParticleSystemSimulationSpace.Local;
            vel.x = randomCurves ? new ParticleSystem.MinMaxCurve(-0.5f, 0.5f) : new ParticleSystem.MinMaxCurve(0.3f);
            vel.y = randomCurves ? new ParticleSystem.MinMaxCurve(-0.5f, 0.5f) : new ParticleSystem.MinMaxCurve(0.2f);
            vel.z = randomCurves ? new ParticleSystem.MinMaxCurve(-0.5f, 0.5f) : new ParticleSystem.MinMaxCurve(0.1f);
            vel.speedModifier = randomCurves ? new ParticleSystem.MinMaxCurve(0.8f, 1.2f) : new ParticleSystem.MinMaxCurve(1.0f);
            if (withOrbital)
            {
                vel.orbitalX = new ParticleSystem.MinMaxCurve(0.5f);
                vel.orbitalY = new ParticleSystem.MinMaxCurve(0.25f);
                vel.orbitalZ = new ParticleSystem.MinMaxCurve(0f);
                vel.radial = new ParticleSystem.MinMaxCurve(0.4f);
            }

            var limit = ps.limitVelocityOverLifetime;
            limit.enabled = true;
            limit.limit = randomCurves ? new ParticleSystem.MinMaxCurve(3f, 6f) : new ParticleSystem.MinMaxCurve(4.5f);
            limit.dampen = 0.25f;
            limit.drag = randomCurves ? new ParticleSystem.MinMaxCurve(0.05f, 0.15f) : new ParticleSystem.MinMaxCurve(0.1f);

            var rot = ps.rotationOverLifetime;
            rot.enabled = true;
            rot.z = randomCurves ? new ParticleSystem.MinMaxCurve(-1.5f, 1.5f) : new ParticleSystem.MinMaxCurve(0.9f);

            var size = ps.sizeOverLifetime;
            size.enabled = true;
            size.size = randomCurves
                ? new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f), AnimationCurve.Linear(0f, 1f, 1f, 2f))
                : new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f));

            var col = ps.colorOverLifetime;
            col.enabled = true;
            var grad = new Gradient();
            grad.SetKeys(
                new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.cyan, 1f) },
                new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(0.2f, 1f) });
            col.color = randomCurves
                ? new ParticleSystem.MinMaxGradient(Color.yellow, Color.magenta)
                : new ParticleSystem.MinMaxGradient(grad);
        }

        [Fact]
        public void ParticleSystemSimulateUiWidgetHotpath_ZeroAllocAndNoSpuriousDynamicSync()
        {
            var go = Track(new GameObject("UiParticleWidget"));
            go.transform.position = new Vector3(1f, 2f, 3f);
            go.transform.rotation = Quaternion.Euler(10f, 20f, 30f);
            go.transform.localScale = new Vector3(1.5f, 1.5f, 1.5f);
            go.AddComponent<IdleWidgetBehaviour>();
            var ps = go.AddComponent<ParticleSystem>();
            var psr = go.GetComponent<ParticleSystemRenderer>();
            psr.enabled = false; // UI particle widgets render via CanvasRenderer, not ParticleSystemRenderer

            ConfigureTestParticleSystem(ps, randomCurves: false, worldSpace: false, withOrbital: false);
            // Start playback cleanly from the configured seed (matches UI particle widget startup)
            ps.Simulate(0f, withChildren: false, restart: true, fixedTimeStep: true);

            var buffer = new ParticleSystem.Particle[256];
            // Warm up past startLifetime (1.1s -> 90 frames = 1.5s) so particle buffers reach steady-state capacity
            for (int f = 0; f < 90; f++)
            {
                ps.Simulate(1f / 60f, withChildren: false, restart: false, fixedTimeStep: true);
                int n = ps.GetParticles(buffer);
                for (int i = 0; i < n; i++)
                {
                    _ = buffer[i].GetCurrentColor(ps);
                    _ = buffer[i].GetCurrentSize(ps);
                    _ = buffer[i].GetCurrentSize3D(ps);
                }
            }
            Assert.True(ps.particleCount > 10);

            int syncEpochBefore = RenderWorldNative.DynamicSyncEpoch;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            int totalRead = 0;
            uint colorAccum = 0;
            float sizeAccum = 0f;
            for (int f = 0; f < 60; f++)
            {
                ps.Simulate(1f / 60f, withChildren: false, restart: false, fixedTimeStep: true);
                int n = ps.GetParticles(buffer);
                totalRead += n;
                for (int i = 0; i < n; i++)
                {
                    var c = buffer[i].GetCurrentColor(ps);
                    colorAccum += (uint)(c.r + c.g + c.b + c.a);
                    sizeAccum += buffer[i].GetCurrentSize(ps);
                    sizeAccum += buffer[i].GetCurrentSize3D(ps).x;
                }
            }

            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            int syncEpochAfter = RenderWorldNative.DynamicSyncEpoch;

            Assert.True(totalRead > 0);
            Assert.True(colorAccum > 0);
            Assert.True(sizeAccum > 0f);
            Assert.Equal(0L, allocAfter - allocBefore);
            Assert.Equal(syncEpochBefore, syncEpochAfter);

            // Control test: enabling ParticleSystemRenderer MUST resume bumping DynamicSyncEpoch on Simulate
            psr.enabled = true;
            int enabledEpochBefore = RenderWorldNative.DynamicSyncEpoch;
            ps.Simulate(1f / 60f, withChildren: false, restart: false, fixedTimeStep: true);
            Assert.True(RenderWorldNative.DynamicSyncEpoch > enabledEpochBefore);
        }

        [Fact]
        public void ParticleJobMessageAddedByDeltaReachesExistingAndNewInstances()
        {
            // The engine starts CoreCLR with modifiable debug assemblies. Ordinary test hosts
            // don't, so run this single test in a host with the same setting.
            if (!System.Reflection.Metadata.MetadataUpdater.IsSupported)
            {
                Assert.NotEqual("debug", Environment.GetEnvironmentVariable("DOTNET_MODIFIABLE_ASSEMBLIES"));
                var host = Environment.GetEnvironmentVariable("DOTNET_HOST_PATH") ??
                    System.IO.Path.Combine(Environment.GetEnvironmentVariable("DOTNET_ROOT") ?? "", "dotnet");
                var start = new System.Diagnostics.ProcessStartInfo(host)
                {
                    UseShellExecute = false,
                    ArgumentList = { "vstest", GetType().Assembly.Location,
                        "--Tests:" + nameof(ParticleJobMessageAddedByDeltaReachesExistingAndNewInstances) },
                    Environment = { ["DOTNET_MODIFIABLE_ASSEMBLIES"] = "debug" },
                };
                using var process = System.Diagnostics.Process.Start(start);
                process.WaitForExit();
                Assert.Equal(0, process.ExitCode);
                return;
            }

            const string name = "ParticleJobDelta";
            var before = WideFloatsTests.Compilation("public class Listener : UnityEngine.MonoBehaviour { public int calls; }",
                Microsoft.CodeAnalysis.OptimizationLevel.Debug, name, engine: true);
            var (image, pdb) = WideFloatsTests.Emit(before);
            var assembly = System.Reflection.Assembly.Load(image, pdb);
            var type = assembly.GetType("Listener", throwOnError: true);
            var field = type.GetField("calls");
            Component Attach(out ParticleSystem system)
            {
                var go = Track(new GameObject("JobDelta"));
                system = go.AddComponent<ParticleSystem>();
                return go.AddComponent(type);
            }
            var existing = Attach(out var first);
            first.Simulate(0.02f, false, false);
            Assert.Equal(0, field.GetValue(existing));

            var session = new Unbound.Compiler.EditAndContinue();
            session.Begin(name, before, image, pdb);
            var delta = session.Emit(name, WideFloatsTests.Compilation(
                "public class Listener : UnityEngine.MonoBehaviour { public int calls; void OnParticleUpdateJobScheduled() => calls++; }",
                Microsoft.CodeAnalysis.OptimizationLevel.Debug, name, engine: true));
            Assert.NotNull(delta);
            System.Reflection.Metadata.MetadataUpdater.ApplyUpdate(assembly, delta.Metadata, delta.IL, delta.Pdb);
            GameDomain.AfterCodeUpdate();
            Assert.NotNull(ScriptMessages.Find(type, ParticleSystemManager.JobMessage, Type.EmptyTypes));

            var added = Attach(out var second);
            first.Simulate(0.02f, false, false);
            second.Simulate(0.02f, false, false);
            Assert.Equal((1, 1), ((int)field.GetValue(existing), (int)field.GetValue(added)));
        }

        [Fact]
        public void ParticleSystemSimulate_StillDeliversJobMessageWhenListenerAdded()
        {
            var go = Track(new GameObject("JobMessageControl"));
            go.AddComponent<IdleWidgetBehaviour>();
            var ps = go.AddComponent<ParticleSystem>();
            ConfigureTestParticleSystem(ps, randomCurves: false, worldSpace: false, withOrbital: false);

            // Warm the negative lookup for the idle component.
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);

            // Now add a JobListenerBehaviour dynamically -> SendJobMessage MUST detect it and deliver!
            var listener = go.AddComponent<JobListenerBehaviour>();
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            Assert.Equal(2, listener.Calls);

            // Unity 6000.0.71f1 particlejobs messages.Adisabled receives the same messages as A.
            listener.enabled = false;
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            Assert.Equal(3, listener.Calls);
            listener.enabled = true;
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            Assert.Equal(4, listener.Calls);
            Object.DestroyImmediate(listener);
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            Assert.Equal(4, listener.Calls);

            var replacement = go.AddComponent<JobListenerBehaviour>();
            ParticleSystemManager.SendJobMessage(ps);
            long start = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 1024; i++) ParticleSystemManager.SendJobMessage(ps);
            Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - start);
            Assert.Equal(1025, replacement.Calls);
            Assert.Equal(4, listener.Calls);
        }

        [Theory]
        [InlineData(false, false, false)]
        [InlineData(true, false, false)]
        [InlineData(false, true, true)]
        [InlineData(true, true, true)]
        public void ParticleSystemSingleSimulate_MatchesMultiSystemPathBitForBit(bool randomCurves, bool worldSpace, bool withOrbital)
        {
            var goSingle = Track(new GameObject("SingleSim"));
            goSingle.transform.position = new Vector3(2f, -1f, 0.5f);
            goSingle.transform.rotation = Quaternion.Euler(20f, 45f, -15f);
            goSingle.transform.localScale = new Vector3(1.25f, 0.75f, 1.1f);
            var psSingle = goSingle.AddComponent<ParticleSystem>();
            ConfigureTestParticleSystem(psSingle, randomCurves, worldSpace, withOrbital);

            var goMulti = Track(new GameObject("MultiSim"));
            goMulti.transform.position = goSingle.transform.position;
            goMulti.transform.rotation = goSingle.transform.rotation;
            goMulti.transform.localScale = goSingle.transform.localScale;
            var psMulti = goMulti.AddComponent<ParticleSystem>();
            ConfigureTestParticleSystem(psMulti, randomCurves, worldSpace, withOrbital);
            // Child object forces the multi-system Simulate path when withChildren: true
            var childGo = Track(new GameObject("DummyChild"));
            childGo.transform.SetParent(goMulti.transform, worldPositionStays: false);

            // Start both systems cleanly from the configured seed
            psSingle.Simulate(0f, withChildren: false, restart: true, fixedTimeStep: true);
            psMulti.Simulate(0f, withChildren: true, restart: true, fixedTimeStep: true);

            for (int f = 0; f < 40; f++)
            {
                psSingle.Simulate(1f / 60f, withChildren: false, restart: false, fixedTimeStep: true);
                psMulti.Simulate(1f / 60f, withChildren: true, restart: false, fixedTimeStep: true);
            }

            var bufSingle = new ParticleSystem.Particle[256];
            var bufMulti = new ParticleSystem.Particle[256];
            int nSingle = psSingle.GetParticles(bufSingle);
            int nMulti = psMulti.GetParticles(bufMulti);
            Assert.True(nSingle > 10);
            Assert.Equal(nSingle, nMulti);

            for (int i = 0; i < nSingle; i++)
            {
                Assert.Equal(bufMulti[i].randomSeed, bufSingle[i].randomSeed);
                Assert.Equal(bufMulti[i].position, bufSingle[i].position);
                Assert.Equal(bufMulti[i].velocity, bufSingle[i].velocity);
                Assert.Equal(bufMulti[i].rotation3D, bufSingle[i].rotation3D);
                Assert.Equal(bufMulti[i].angularVelocity3D, bufSingle[i].angularVelocity3D);
                Assert.Equal(bufMulti[i].GetCurrentSize3D(psMulti), bufSingle[i].GetCurrentSize3D(psSingle));
                Assert.Equal(bufMulti[i].GetCurrentColor(psMulti), bufSingle[i].GetCurrentColor(psSingle));
            }
        }

        [Fact]
        public void ParticleSystemGetParticles_PreservesUnallocatedAngularVelocity()
        {
            var go = Track(new GameObject("GetParticlesStorageTest"));
            var ps = go.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = false;
            main.startLifetime = 2f;
            var emission = ps.emission;
            emission.enabled = false;

            ps.Emit(4);
            var buf = new ParticleSystem.Particle[4];
            var sentinel = new Vector3(11f, 22f, 33f);
            for (int i = 0; i < buf.Length; i++) buf[i].angularVelocity3D = sentinel;

            int count = ps.GetParticles(buf);
            Assert.Equal(4, count);
            for (int i = 0; i < count; i++)
                Assert.Equal(sentinel, buf[i].angularVelocity3D);

            // Enable 1D rotation over lifetime -> allocates rotation speed (Z only), zeroes X/Y
            var rot = ps.rotationOverLifetime;
            rot.enabled = true;
            rot.z = 1.5f;
            ps.Simulate(0.02f, withChildren: false, restart: false, fixedTimeStep: true);
            for (int i = 0; i < buf.Length; i++) buf[i].angularVelocity3D = sentinel;
            count = ps.GetParticles(buf);
            Assert.Equal(4, count);
            for (int i = 0; i < count; i++)
            {
                Assert.Equal(0f, buf[i].angularVelocity3D.x);
                Assert.Equal(0f, buf[i].angularVelocity3D.y);
                Assert.NotEqual(0f, buf[i].angularVelocity3D.z);
            }
        }
    }
}
