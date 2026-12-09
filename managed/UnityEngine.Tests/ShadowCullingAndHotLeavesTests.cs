using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class ShadowCullingAndHotLeavesTests
    {
        static Mesh UnitCube()
        {
            var m = new Mesh();
            m.vertices = new[]
            {
                new Vector3(-0.5f, -0.5f, -0.5f),
                new Vector3(0.5f, 0.5f, 0.5f),
            };
            m.RecalculateBounds();
            return m;
        }

        [Fact]
        public void SpotLightUseViewFrustumForShadowCasterCullAndCullingMask()
        {
            var created = new List<GameObject>();
            var mesh = UnitCube();
            using var releasePin = TestRelease.Pin(TestRelease.Measured);
            try
            {
                var camGo = new GameObject("SC_Cam");
                created.Add(camGo);
                camGo.transform.position = new Vector3(0f, 0f, 0f);
                camGo.transform.rotation = Quaternion.identity; // looking +Z
                var cam = camGo.AddComponent<Camera>();
                cam.fieldOfView = 60f;
                cam.aspect = 16f / 9f;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 50f;
                cam.cullingMask = ~0;

                // Wide-angle spot light outside the view frustum to the left, shining +X into the view frustum.
                var lightGo = new GameObject("SC_Spot");
                created.Add(lightGo);
                lightGo.transform.position = new Vector3(-10f, 0f, 10f);
                lightGo.transform.rotation = Quaternion.LookRotation(Vector3.right, Vector3.up);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Spot;
                light.range = 25f;
                light.spotAngle = 150f;
                light.shadows = LightShadows.Hard;
                light.cullingMask = 1 << 0; // Layer 0 only

                // Caster A: outside the camera view frustum, but directly between the spot light and
                // the view frustum at (-8, 0, 10) -> casts a shadow into the view, MUST NOT be culled!
                var casterBetween = new GameObject("SC_BetweenLightAndView");
                created.Add(casterBetween);
                casterBetween.layer = 0;
                casterBetween.transform.position = new Vector3(-8f, 0f, 10f);
                casterBetween.AddComponent<MeshFilter>().sharedMesh = mesh;
                var rBetween = casterBetween.AddComponent<MeshRenderer>();

                // Caster B: inside the wide 150° spot cone at (-5, 14, 10), far above the swept
                // camera view-frustum hull -> cannot cast a shadow into the view, MUST be culled!
                var casterOffView = new GameObject("SC_OffView");
                created.Add(casterOffView);
                casterOffView.layer = 0;
                casterOffView.transform.position = new Vector3(-5f, 14f, 10f);
                casterOffView.AddComponent<MeshFilter>().sharedMesh = mesh;
                var rOffView = casterOffView.AddComponent<MeshRenderer>();

                // Caster C: inside the view & spot cone, but on layer 2 (excluded by light.cullingMask).
                var casterWrongLayer = new GameObject("SC_WrongLayer");
                created.Add(casterWrongLayer);
                casterWrongLayer.layer = 2;
                casterWrongLayer.transform.position = new Vector3(0f, 0f, 10f);
                casterWrongLayer.AddComponent<MeshFilter>().sharedMesh = mesh;
                var rWrongLayer = casterWrongLayer.AddComponent<MeshRenderer>();

                Assert.True(cam.TryGetCullingParameters(out var cp));
                cp.shadowDistance = 30f;

                // Case 1: useViewFrustumForShadowCasterCull = true (default).
                light.useViewFrustumForShadowCasterCull = true;
                var id1 = Culling.Cull(ref cp);
                var data1 = Culling.Get(id1);
                var cr1 = new CullingResults { ptr = id1 };
                int lightIdx1 = -1;
                for (int i = 0; i < data1.Lights.Length; i++)
                    if (data1.Lights[i].light == light) { lightIdx1 = i; break; }
                Assert.True(lightIdx1 >= 0, "spot light should be visible to camera");
                Assert.True(cr1.ComputeSpotShadowMatricesAndCullingPrimitives(lightIdx1, out _, out _, out var split1));

                var ctx1 = ShadowCasterCulling.SplitCullContext.Create(
                    data1, lightIdx1, 0, in split1, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data1));
                Assert.True(ctx1.Sees(rBetween.bounds, 0, true), "off-screen caster between light and view frustum must cast shadows into view");
                Assert.False(ctx1.Sees(rOffView.bounds, 0, true), "caster outside swept view frustum must be culled when useViewFrustumForShadowCasterCull=true");

                // Native CullShadowSplit parity check + light.cullingMask check.
                var np1 = new NativeShadowSplitCullParams
                {
                    CameraCullingMask = cp.cullingMask,
                    FilterLayerMask = (uint)light.cullingMask,
                    FilterRenderingLayerMask = uint.MaxValue,
                    AllSortingLayers = 1,
                    Lod = NativeLodParams.From(data1.HasCamera, in data1.LodParams),
                    FrameCount = Time.frameCount,
                    MarkVisible = 0,
                    TransformMeasured = 1,
                    BoundsMeasured = 1,
                };
                ctx1.FillNativeParams(ref np1);
                var counts1 = RenderWorldNative.CullShadowSplit(in np1, out var vis1, out _);
                var hit1 = new HashSet<Renderer>();
                for (int i = 0; i < counts1.VisibleCount; i++)
                    hit1.Add(RenderRegistry.Renderers.SlotAt((int)vis1[i]));
                Assert.Contains(rBetween, hit1);
                Assert.DoesNotContain(rOffView, hit1);
                Assert.DoesNotContain(rWrongLayer, hit1);
                Culling.EndFrame();

                // Case 2 (Control): useViewFrustumForShadowCasterCull = false keeps casterOffView!
                light.useViewFrustumForShadowCasterCull = false;
                var id2 = Culling.Cull(ref cp);
                var data2 = Culling.Get(id2);
                var cr2 = new CullingResults { ptr = id2 };
                int lightIdx2 = -1;
                for (int i = 0; i < data2.Lights.Length; i++)
                    if (data2.Lights[i].light == light) { lightIdx2 = i; break; }
                Assert.True(lightIdx2 >= 0);
                Assert.True(cr2.ComputeSpotShadowMatricesAndCullingPrimitives(lightIdx2, out _, out _, out var split2));

                var ctx2 = ShadowCasterCulling.SplitCullContext.Create(
                    data2, lightIdx2, 0, in split2, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data2));
                Assert.True(ctx2.Sees(rBetween.bounds, 0, true));
                Assert.True(ctx2.Sees(rOffView.bounds, 0, true), "disabling useViewFrustumForShadowCasterCull must keep off-frustum casters inside the spot cone");
                Culling.EndFrame();

                // Case 3 (Control): unmeasured release keeps off-frustum caster even when useViewFrustumForShadowCasterCull = true.
                light.useViewFrustumForShadowCasterCull = true;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var id3 = Culling.Cull(ref cp);
                    var data3 = Culling.Get(id3);
                    var cr3 = new CullingResults { ptr = id3 };
                    int lightIdx3 = -1;
                    for (int i = 0; i < data3.Lights.Length; i++)
                        if (data3.Lights[i].light == light) { lightIdx3 = i; break; }
                    Assert.True(lightIdx3 >= 0);
                    Assert.True(cr3.ComputeSpotShadowMatricesAndCullingPrimitives(lightIdx3, out _, out _, out var split3));
                    var ctx3 = ShadowCasterCulling.SplitCullContext.Create(
                        data3, lightIdx3, 0, in split3, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data3));
                    Assert.True(ctx3.Sees(rOffView.bounds, 0, true));
                    Culling.EndFrame();
                }
            }
            finally
            {
                foreach (var go in created) Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ShadowmaskLightmappedExclusionRespectsModeAndReleaseFamily()
        {
            var created = new List<GameObject>();
            var mesh = UnitCube();
            var prevMaps = LightmapSettings.lightmaps;
            var prevMode = QualitySettings.shadowmaskMode;
            var tex = new Texture2D(4, 4);
            using var releasePin = TestRelease.Pin(TestRelease.Measured);
            try
            {
                LightmapSettings.lightmaps = new[] { new LightmapData { lightmapColor = tex } };

                var camGo = new GameObject("SM_Cam");
                created.Add(camGo);
                camGo.transform.position = new Vector3(0f, 0f, 0f);
                var cam = camGo.AddComponent<Camera>();
                cam.farClipPlane = 50f;

                var lightGo = new GameObject("SM_Dir");
                created.Add(lightGo);
                lightGo.transform.rotation = Quaternion.Euler(45f, 0f, 0f);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Hard;
                light.bakingOutput = new LightBakingOutput
                {
                    isBaked = true,
                    lightmapBakeType = LightmapBakeType.Mixed,
                    mixedLightingMode = MixedLightingMode.Shadowmask,
                };

                var lmGo = new GameObject("SM_Lightmapped");
                created.Add(lmGo);
                lmGo.transform.position = new Vector3(0f, 0f, 5f);
                lmGo.AddComponent<MeshFilter>().sharedMesh = mesh;
                var rLm = lmGo.AddComponent<MeshRenderer>();
                rLm.lightmapIndex = 0;

                var dynGo = new GameObject("SM_Dynamic");
                created.Add(dynGo);
                dynGo.transform.position = new Vector3(1f, 0f, 5f);
                dynGo.AddComponent<MeshFilter>().sharedMesh = mesh;
                var rDyn = dynGo.AddComponent<MeshRenderer>();
                rDyn.lightmapIndex = -1;

                Assert.True(cam.TryGetCullingParameters(out var cp));
                cp.shadowDistance = 30f;

                // Shadowmask + NonLightmappedOnly: excludes rLm, keeps rDyn.
                QualitySettings.shadowmaskMode = ShadowmaskMode.Shadowmask;
                light.lightShadowCasterMode = LightShadowCasterMode.NonLightmappedOnly;
                var id1 = Culling.Cull(ref cp);
                var data1 = Culling.Get(id1);
                var ctx1 = ShadowCasterCulling.SplitCullContext.Create(
                    data1, 0, 0, default, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data1));
                var np1 = new NativeShadowSplitCullParams
                {
                    CameraCullingMask = cp.cullingMask,
                    FilterLayerMask = uint.MaxValue,
                    FilterRenderingLayerMask = uint.MaxValue,
                    AllSortingLayers = 1,
                    Lod = NativeLodParams.From(data1.HasCamera, in data1.LodParams),
                    FrameCount = Time.frameCount,
                    TransformMeasured = 1,
                    BoundsMeasured = 1,
                };
                ctx1.FillNativeParams(ref np1);
                Assert.True(ctx1.ExcludeLightmapped);
                Assert.False(ctx1.Sees(rLm.bounds, 0, false, isLightmapped: true));
                Assert.True(ctx1.Sees(rDyn.bounds, 0, false, isLightmapped: false));
                var c1 = RenderWorldNative.CullShadowSplit(in np1, out var v1, out _);
                var s1 = new HashSet<Renderer>();
                for (int i = 0; i < c1.VisibleCount; i++) s1.Add(RenderRegistry.Renderers.SlotAt((int)v1[i]));
                Assert.DoesNotContain(rLm, s1);
                Assert.Contains(rDyn, s1);
                Culling.EndFrame();

                // Control 1: LightShadowCasterMode.Everything keeps both rLm and rDyn.
                light.lightShadowCasterMode = LightShadowCasterMode.Everything;
                var id2 = Culling.Cull(ref cp);
                var data2 = Culling.Get(id2);
                var ctx2 = ShadowCasterCulling.SplitCullContext.Create(
                    data2, 0, 0, default, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data2));
                var np2 = np1;
                ctx2.FillNativeParams(ref np2);
                var c2 = RenderWorldNative.CullShadowSplit(in np2, out var v2, out _);
                var s2 = new HashSet<Renderer>();
                for (int i = 0; i < c2.VisibleCount; i++) s2.Add(RenderRegistry.Renderers.SlotAt((int)v2[i]));
                Assert.Contains(rLm, s2);
                Assert.Contains(rDyn, s2);
                Culling.EndFrame();

                // Control 2: Unmeasured release (6000.3.0f1) keeps rLm even under NonLightmappedOnly.
                light.lightShadowCasterMode = LightShadowCasterMode.NonLightmappedOnly;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var id3 = Culling.Cull(ref cp);
                    var data3 = Culling.Get(id3);
                    var ctx3 = ShadowCasterCulling.SplitCullContext.Create(
                        data3, 0, 0, default, light, null, false, cp.origin, ShadowCasterCulling.CameraForward(data3));
                    var np3 = np1;
                    ctx3.FillNativeParams(ref np3);
                    var c3 = RenderWorldNative.CullShadowSplit(in np3, out var v3, out _);
                    var s3 = new HashSet<Renderer>();
                    for (int i = 0; i < c3.VisibleCount; i++) s3.Add(RenderRegistry.Renderers.SlotAt((int)v3[i]));
                    Assert.Contains(rLm, s3);
                    Assert.Contains(rDyn, s3);
                    Culling.EndFrame();
                }
            }
            finally
            {
                QualitySettings.shadowmaskMode = prevMode;
                LightmapSettings.lightmaps = prevMaps;
                foreach (var go in created) Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void ParticleSystemRendererWorldBoundsCacheInvalidatesOnEveryMutation()
        {
            var go = new GameObject("PS_CacheTest");
            try
            {
                var ps = go.AddComponent<ParticleSystem>();
                var psr = go.GetComponent<ParticleSystemRenderer>();
                var main = ps.main;
                main.playOnAwake = false;
                main.simulationSpace = ParticleSystemSimulationSpace.World;
                main.startSize = 1f;
                main.startSpeed = 0f;

                Assert.Equal(default(Bounds), psr.localBounds);

                // Emit at (10, 0, 0) -> bounds centered around (10, 0, 0).
                ps.Emit(new ParticleSystem.EmitParams { position = new Vector3(10f, 0f, 0f), startSize = 2f, startLifetime = 5f }, 1);
                var b1 = psr.localBounds;
                var b1Repeat = psr.localBounds; // hits cache
                Assert.Equal(b1, b1Repeat);
                Assert.InRange(b1.center.x, 9.99f, 10.01f);
                Assert.InRange(b1.extents.x, 0.99f, 1.01f);

                // SetParticles moves particle to (25, 0, 0) -> cache must invalidate!
                var buf = new ParticleSystem.Particle[1];
                Assert.Equal(1, ps.GetParticles(buf));
                buf[0].position = new Vector3(25f, 0f, 0f);
                buf[0].startSize = 4f;
                ps.SetParticles(buf, 1);
                var b2 = psr.localBounds;
                Assert.InRange(b2.center.x, 24.99f, 25.01f);
                Assert.InRange(b2.extents.x, 1.99f, 2.01f);

                // Transform move changes localBounds of a world-space system -> cache must invalidate!
                go.transform.position = new Vector3(5f, 0f, 0f);
                var b3 = psr.localBounds;
                Assert.InRange(b3.center.x, 19.99f, 20.01f);

                // Module mutation (sizeOverLifetime) -> cache must invalidate!
                var sol = ps.sizeOverLifetime;
                sol.enabled = true;
                sol.size = new ParticleSystem.MinMaxCurve(3f);
                var b4 = psr.localBounds;
                Assert.InRange(b4.extents.x, 5.99f, 6.01f);

                // Clear -> empty bounds!
                ps.Clear();
                Assert.Equal(default(Bounds), psr.localBounds);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CompatCurrentFastPathPreservesPinUnmeasuredFreshStringNullAndMajor()
        {
            var initialFamily = Compat.Family;
            var initialMajor = Compat.Major;

            using (TestRelease.Pin(TestRelease.Measured))
            {
                Assert.Equal(ReleaseFamily.Unity6000_0, Compat.Family);
                Assert.Equal(6000, Compat.Major);
                Assert.True(Compat.RenderingMeasured);

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.Equal(ReleaseFamily.Unmeasured, Compat.Family);
                    Assert.Equal(6000, Compat.Major);
                    Assert.False(Compat.RenderingMeasured);
                }
                Assert.Equal(ReleaseFamily.Unity6000_0, Compat.Family);

                // Freshly allocated identical string still matches and refreshes ReferenceEquals fast path.
                string fresh = new string("6000.0.71f1".ToCharArray());
                Assert.False(ReferenceEquals(fresh, TestRelease.Measured));
                using (TestRelease.Pin(fresh))
                {
                    Assert.Equal(ReleaseFamily.Unity6000_0, Compat.Family);
                    Assert.Equal(6000, Compat.Major);
                    Assert.True(Compat.RenderingMeasured);
                }

                // Null version string and 2-part legacy version string.
                using (TestRelease.Pin(null))
                {
                    Assert.Equal(ReleaseFamily.Unmeasured, Compat.Family);
                    Assert.Equal(6000, Compat.Major);
                }
                using (TestRelease.Pin("2022.3"))
                {
                    Assert.Equal(ReleaseFamily.Unmeasured, Compat.Family);
                    Assert.Equal(2022, Compat.Major);
                }

                Assert.Equal(ReleaseFamily.Unity6000_0, Compat.Family);
                Assert.Equal(6000, Compat.Major);
            }

            Assert.Equal(initialFamily, Compat.Family);
            Assert.Equal(initialMajor, Compat.Major);
        }

        [Fact]
        public void SortingGroupNearestFromFastPathTracksAddDisableEnableReparentDestroy()
        {
            var root = new GameObject("SG_Root");
            var mid = new GameObject("SG_Mid");
            var leaf = new GameObject("SG_Leaf");
            var other = new GameObject("SG_Other");
            try
            {
                mid.transform.SetParent(root.transform, false);
                leaf.transform.SetParent(mid.transform, false);

                // Zero active groups fast path.
                Assert.Equal(0, SortingGroup.ActiveGroupCount);
                Assert.Null(SortingGroup.NearestFrom(leaf.transform));

                // Add active group on root -> found from leaf, not from other.
                var rootSg = root.AddComponent<SortingGroup>();
                Assert.Equal(1, SortingGroup.ActiveGroupCount);
                Assert.Same(rootSg, SortingGroup.NearestFrom(leaf.transform));
                Assert.Same(rootSg, SortingGroup.NearestFrom(root.transform));
                Assert.Null(SortingGroup.NearestFrom(other.transform));

                // Nested group on mid shadows rootSg for leaf.
                var midSg = mid.AddComponent<SortingGroup>();
                Assert.Same(midSg, SortingGroup.NearestFrom(leaf.transform));
                Assert.Same(rootSg, SortingGroup.NearestFrom(root.transform));

                // Disable midSg -> falls back to rootSg.
                midSg.enabled = false;
                Assert.Same(rootSg, SortingGroup.NearestFrom(leaf.transform));

                // Re-enable midSg -> found again.
                midSg.enabled = true;
                Assert.Same(midSg, SortingGroup.NearestFrom(leaf.transform));

                // Reparent leaf under other -> no enclosing group.
                leaf.transform.SetParent(other.transform, false);
                Assert.Null(SortingGroup.NearestFrom(leaf.transform));

                // Reparent leaf back under mid -> midSg found again.
                leaf.transform.SetParent(mid.transform, false);
                Assert.Same(midSg, SortingGroup.NearestFrom(leaf.transform));

                // Disable root GameObject -> both groups inactive -> ActiveGroupCount == 0 fast path!
                root.SetActive(false);
                Assert.Equal(0, SortingGroup.ActiveGroupCount);
                Assert.Null(SortingGroup.NearestFrom(leaf.transform));

                // Reactivate root -> both groups active again!
                root.SetActive(true);
                Assert.Equal(2, SortingGroup.ActiveGroupCount);
                Assert.Same(midSg, SortingGroup.NearestFrom(leaf.transform));

                // Destroy both -> back to 0 active groups.
                Object.DestroyImmediate(midSg);
                Assert.Same(rootSg, SortingGroup.NearestFrom(leaf.transform));
                Object.DestroyImmediate(rootSg);
                Assert.Equal(0, SortingGroup.ActiveGroupCount);
                Assert.Null(SortingGroup.NearestFrom(leaf.transform));
            }
            finally
            {
                Object.DestroyImmediate(leaf);
                Object.DestroyImmediate(mid);
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(other);
            }
        }

        [Fact]
        public void DrawShadowCastersRespectsLightCullingMaskAndReleaseFamily()
        {
            var created = new List<GameObject>();
            var mesh = UnitCube();
            try
            {
                var camGo = new GameObject("DSC_Cam");
                created.Add(camGo);
                camGo.transform.position = Vector3.zero;
                camGo.transform.rotation = Quaternion.identity;
                var cam = camGo.AddComponent<Camera>();
                cam.fieldOfView = 60f;
                cam.aspect = 16f / 9f;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 50f;
                cam.cullingMask = ~0;

                var lightGo = new GameObject("DSC_Spot");
                created.Add(lightGo);
                lightGo.transform.position = new Vector3(0f, 0f, 1f);
                lightGo.transform.rotation = Quaternion.identity;
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Spot;
                light.range = 25f;
                light.spotAngle = 90f;
                light.shadows = LightShadows.Hard;
                light.cullingMask = 1 << 0; // Layer 0 only

                var caster0 = new GameObject("DSC_Layer0") { layer = 0 };
                created.Add(caster0);
                caster0.transform.position = new Vector3(0f, 0f, 8f);
                caster0.AddComponent<MeshFilter>().sharedMesh = mesh;
                var r0 = caster0.AddComponent<MeshRenderer>();

                var caster2 = new GameObject("DSC_Layer2") { layer = 2 };
                created.Add(caster2);
                caster2.transform.position = new Vector3(1f, 0f, 8f);
                caster2.AddComponent<MeshFilter>().sharedMesh = mesh;
                var r2 = caster2.AddComponent<MeshRenderer>();

                Assert.True(cam.TryGetCullingParameters(out var cp));
                cp.shadowDistance = 30f;

                int frame = Time.frameCount;

                // Measured 6000.0: DrawShadowCasters applies light.cullingMask -> only r0 is drawn.
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    var id = Culling.Cull(ref cp);
                    var data = Culling.Get(id);
                    var cr = new CullingResults { ptr = id };
                    int lightIdx = -1;
                    for (int i = 0; i < data.Lights.Length; i++)
                        if (data.Lights[i].light == light) { lightIdx = i; break; }
                    Assert.True(lightIdx >= 0);
                    Assert.True(cr.ComputeSpotShadowMatricesAndCullingPrimitives(lightIdx, out _, out _, out var split));

                    r0.m_RenderedFrame = -1;
                    r2.m_RenderedFrame = -1;
                    var settings = new ShadowDrawingSettings(cr, lightIdx) { splitData = split };
                    RendererLists.Draw(RendererLists.Shadows(settings));
                    Assert.Equal(frame, r0.m_RenderedFrame);
                    Assert.Equal(-1, r2.m_RenderedFrame);
                    Culling.EndFrame();
                }

                // Control: unmeasured release (6000.3.0f1) leaves lightLayerMask as -1 -> both drawn.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var id = Culling.Cull(ref cp);
                    var data = Culling.Get(id);
                    var cr = new CullingResults { ptr = id };
                    int lightIdx = -1;
                    for (int i = 0; i < data.Lights.Length; i++)
                        if (data.Lights[i].light == light) { lightIdx = i; break; }
                    Assert.True(lightIdx >= 0);
                    Assert.True(cr.ComputeSpotShadowMatricesAndCullingPrimitives(lightIdx, out _, out _, out var split));

                    r0.m_RenderedFrame = -1;
                    r2.m_RenderedFrame = -1;
                    var settings = new ShadowDrawingSettings(cr, lightIdx) { splitData = split };
                    RendererLists.Draw(RendererLists.Shadows(settings));
                    Assert.Equal(frame, r0.m_RenderedFrame);
                    Assert.Equal(frame, r2.m_RenderedFrame);
                    Culling.EndFrame();
                }
            }
            finally
            {
                foreach (var go in created) Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ParticleSystemRendererWorldBoundsCacheInvalidatesOnWriteParticlesAtEmitFromParentAndRectTransform()
        {
            var created = new List<GameObject>();
            try
            {
                // 1. WriteParticlesAt (trigger write-back) moving a particle without changing m_Count.
                var go = new GameObject("PS_WriteAtTest");
                created.Add(go);
                var ps = go.AddComponent<ParticleSystem>();
                var psr = go.GetComponent<ParticleSystemRenderer>();
                var main = ps.main;
                main.playOnAwake = false;
                main.simulationSpace = ParticleSystemSimulationSpace.World;
                main.startSize = 2f;
                main.startSpeed = 0f;

                ps.Emit(new ParticleSystem.EmitParams { position = new Vector3(4f, 0f, 0f), startSize = 2f, startLifetime = 5f }, 1);
                var bInitial = psr.localBounds;
                Assert.InRange(bInitial.center.x, 3.99f, 4.01f);

                var buf = new ParticleSystem.Particle[1];
                Assert.Equal(1, ps.GetParticles(buf));
                buf[0].position = new Vector3(42f, 0f, 0f);
                ps.WriteParticlesAt(new[] { 0 }, buf, 1);
                var bAfterWrite = psr.localBounds;
                Assert.InRange(bAfterWrite.center.x, 41.99f, 42.01f);

                // 2. Sub-1e-5 scale / custom-space transform shift invalidates bitwise cache.
                var customGo = new GameObject("PS_CustomSpace");
                created.Add(customGo);
                main.simulationSpace = ParticleSystemSimulationSpace.Custom;
                main.customSimulationSpace = customGo.transform;
                var bCustom0 = psr.localBounds;
                customGo.transform.position = new Vector3(5e-6f, 0f, 0f);
                var bCustom1 = psr.localBounds;
                Assert.NotEqual(BitConverter.SingleToInt32Bits(bCustom0.center.x), BitConverter.SingleToInt32Bits(bCustom1.center.x));

                // 3. Transform -> RectTransform replacement invalidates cached local bounds.
                main.simulationSpace = ParticleSystemSimulationSpace.World;
                var bPreRect = psr.localBounds;
                var rt = go.AddComponent<RectTransform>();
                rt.position = new Vector3(12f, 0f, 0f);
                var bPostRect = psr.localBounds;
                Assert.InRange(bPostRect.center.x, 29.99f, 30.01f);
                Assert.NotEqual(bPreRect.center.x, bPostRect.center.x);

                // 4. EmitFromParent into a ring-buffer child at maxParticles=1 (count stays 1).
                var parentGo = new GameObject("PS_SubParent");
                var childGo = new GameObject("PS_SubChild");
                created.Add(parentGo);
                created.Add(childGo);
                childGo.transform.SetParent(parentGo.transform, false);
                var parentPs = parentGo.AddComponent<ParticleSystem>();
                var childPs = childGo.AddComponent<ParticleSystem>();
                var childPsr = childGo.GetComponent<ParticleSystemRenderer>();

                var pMain = parentPs.main;
                pMain.playOnAwake = false;
                pMain.simulationSpace = ParticleSystemSimulationSpace.World;
                pMain.startSpeed = 0f;
                var sub = parentPs.subEmitters;
                sub.enabled = true;
                sub.AddSubEmitter(childPs, ParticleSystemSubEmitterType.Manual, ParticleSystemSubEmitterProperties.InheritNothing);

                var cMain = childPs.main;
                cMain.playOnAwake = false;
                cMain.simulationSpace = ParticleSystemSimulationSpace.World;
                cMain.maxParticles = 1;
                cMain.ringBufferMode = ParticleSystemRingBufferMode.PauseUntilReplaced;
                cMain.startSpeed = 0f;
                cMain.startSize = 1f;
                cMain.startLifetime = 10f;
                var cShape = childPs.shape;
                cShape.enabled = false;
                var cEmit = childPs.emission;
                cEmit.enabled = true;
                cEmit.rateOverTime = 0f;
                cEmit.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });

                parentPs.Emit(new ParticleSystem.EmitParams { position = new Vector3(10f, 0f, 0f), startLifetime = 5f }, 1);
                parentPs.TriggerSubEmitter(0);
                Assert.Equal(1, childPs.particleCount);
                var cb1 = childPsr.localBounds;
                Assert.InRange(cb1.center.x, 9.99f, 10.01f);

                // Move parent particle to (50, 0, 0) and trigger sub-emitter again:
                // child count stays 1 (ring buffer overwrites slot 0), bounds must move to x=50.
                var pBuf = new ParticleSystem.Particle[1];
                Assert.Equal(1, parentPs.GetParticles(pBuf));
                pBuf[0].position = new Vector3(50f, 0f, 0f);
                parentPs.SetParticles(pBuf, 1);
                parentPs.TriggerSubEmitter(0);
                Assert.Equal(1, childPs.particleCount);
                var cb2 = childPsr.localBounds;
                Assert.InRange(cb2.center.x, 49.99f, 50.01f);
            }
            finally
            {
                foreach (var go in created) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void SortingGroupIndexHandlesAttachBeforeEnableRectTransformAndMultipleGroups()
        {
            var mesh = UnitCube();
            var created = new List<GameObject>();
            int baselineIndexed = SortingGroup.IndexedGameObjectCount;
            int prevLayerCount = SortingLayer.s_Layers.Count;
            try
            {
                SortingLayer.s_Layers.Add(("SG_TestLayer", 42, false));
                int expectedLayerVal = SortingLayer.GetLayerValueFromID(42);
                Assert.NotEqual(0, expectedLayerVal);

                // 1. Inactive GameObject with MeshRenderer BEFORE SortingGroup -> SetActive(true)
                // must register renderer with the SortingGroup's sorting layer in RenderWorld!
                var go = new GameObject("SG_AttachOrder");
                created.Add(go);
                go.SetActive(false);
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                var sg = go.AddComponent<SortingGroup>();
                sg.sortingLayerID = 42;
                go.SetActive(true);
                Assert.Same(sg, SortingGroup.Enclosing(mr));
                Assert.Equal(42, FrameBuilder.FilteredLayerId(mr));

                // Verify RenderWorld received the SortingGroup's sorting layer value during MeshRenderer.OnEngineEnable.
                Assert.True(RenderRegistry.Renderers.EnsureNativeSynced());
                var npMatch = new NativeShadowSplitCullParams
                {
                    CameraCullingMask = uint.MaxValue,
                    FilterLayerMask = uint.MaxValue,
                    FilterRenderingLayerMask = uint.MaxValue,
                    AllSortingLayers = 0,
                    SortingLayerMin = (short)expectedLayerVal,
                    SortingLayerMax = (short)expectedLayerVal,
                    FrameCount = Time.frameCount,
                    TransformMeasured = 1,
                    BoundsMeasured = 1,
                };
                var cm = RenderWorldNative.CullShadowSplit(in npMatch, out var vm, out _);
                bool foundInMatch = false;
                for (int i = 0; i < cm.VisibleCount; i++)
                    if (ReferenceEquals(RenderRegistry.Renderers.SlotAt((int)vm[i]), mr)) { foundInMatch = true; break; }
                Assert.True(foundInMatch, "MeshRenderer must be indexed under SortingGroup's sorting layer in RenderWorld on activation");

                var npDefault = npMatch;
                npDefault.SortingLayerMin = 0;
                npDefault.SortingLayerMax = 0;
                var cd = RenderWorldNative.CullShadowSplit(in npDefault, out var vd, out _);
                bool foundInDefault = false;
                for (int i = 0; i < cd.VisibleCount; i++)
                    if (ReferenceEquals(RenderRegistry.Renderers.SlotAt((int)vd[i]), mr)) { foundInDefault = true; break; }
                Assert.False(foundInDefault, "MeshRenderer must not remain on Default sorting layer in RenderWorld");

                // 2. Transform -> RectTransform replacement keeps finding the SortingGroup and leaves zero leak on destroy.
                var child = new GameObject("SG_Child");
                created.Add(child);
                child.transform.SetParent(go.transform, false);
                var rt = go.AddComponent<RectTransform>();
                Assert.Same(rt, go.transform);
                Assert.Same(sg, SortingGroup.NearestFrom(go.transform));
                Assert.Same(sg, SortingGroup.NearestFrom(child.transform));

                // 3. Multiple SortingGroups on one GameObject (allowed on unmeasured releases / deserialized data)
                // match GetComponent<SortingGroup>() first-component order and promote the second on destroy.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var sg2 = go.AddComponent<SortingGroup>();
                    Assert.NotNull(sg2);
                    Assert.Same(sg, SortingGroup.NearestFrom(go.transform));
                    sg.enabled = false;
                    Assert.Null(SortingGroup.NearestFrom(go.transform));
                    sg.enabled = true;
                    Assert.Same(sg, SortingGroup.NearestFrom(go.transform));
                    Object.DestroyImmediate(sg);
                    Assert.Same(sg2, SortingGroup.NearestFrom(go.transform));
                }
            }
            finally
            {
                while (SortingLayer.s_Layers.Count > prevLayerCount)
                    SortingLayer.s_Layers.RemoveAt(SortingLayer.s_Layers.Count - 1);
                foreach (var g in created) Object.DestroyImmediate(g);
                Object.DestroyImmediate(mesh);
            }
            Assert.Equal(baselineIndexed, SortingGroup.IndexedGameObjectCount);
        }
    }
}
