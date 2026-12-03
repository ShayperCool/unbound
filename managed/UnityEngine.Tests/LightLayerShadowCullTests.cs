using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class LightLayerShadowCullTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        Light MakeLight(string name, LightType type)
        {
            var go = new GameObject(name);
            m_Objects.Add(go);
            var light = go.AddComponent<Light>();
            light.type = type;
            return light;
        }

        [Fact]
        public void ApiRoundTripValidationCopyIsolationNullEmptyInstantiateAndDestroyed()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var light = MakeLight("Dir", LightType.Directional);

            var def = light.layerShadowCullDistances;
            Assert.Equal(32, def.Length);
            Assert.All(def, d => Assert.Equal(0f, d));
            def[8] = 77f;
            Assert.Equal(0f, light.layerShadowCullDistances[8]);

            var set = new float[32];
            set[0] = 1.5f;
            set[8] = 12.25f;
            set[9] = -3.5f;
            set[31] = 42f;
            light.layerShadowCullDistances = set;
            set[8] = 999f;

            var read = light.layerShadowCullDistances;
            Assert.Equal(1.5f, read[0]);
            Assert.Equal(12.25f, read[8]);
            Assert.Equal(-3.5f, read[9]);
            Assert.Equal(0f, read[10]);
            Assert.Equal(42f, read[31]);

            foreach (int badLen in new[] { 1, 31, 33 })
            {
                var ex = Assert.Throws<ArgumentException>(() => light.layerShadowCullDistances = new float[badLen]);
                Assert.Equal("Array needs to contain exactly 32 floats for layerShadowCullDistances (or 0/null to clear all distances).", ex.Message);
            }
            Assert.Equal(12.25f, light.layerShadowCullDistances[8]);

            // Unity 6000.0.71f1 (lightlayershadowcull api.instantiate): Instantiate does not copy layerShadowCullDistances.
            var cloneGo = Object.Instantiate(light.gameObject);
            m_Objects.Add(cloneGo);
            var clone = cloneGo.GetComponent<Light>();
            Assert.Equal(0f, clone.layerShadowCullDistances[0]);
            Assert.Equal(0f, clone.layerShadowCullDistances[8]);
            Assert.Equal(0f, clone.layerShadowCullDistances[9]);

            // Null and empty array clear all distances back to 0.
            light.layerShadowCullDistances = null;
            Assert.Equal(0f, light.layerShadowCullDistances[8]);
            var set2 = new float[32];
            set2[8] = 9f;
            light.layerShadowCullDistances = set2;
            Assert.Equal(9f, light.layerShadowCullDistances[8]);
            light.layerShadowCullDistances = Array.Empty<float>();
            Assert.Equal(0f, light.layerShadowCullDistances[8]);

            // Destroyed light throws MissingReferenceException on both getter and setter.
            var doomed = MakeLight("Doomed", LightType.Directional);
            Object.DestroyImmediate(doomed.gameObject);
            Assert.Throws<MissingReferenceException>(() => _ = doomed.layerShadowCullDistances);
            Assert.Throws<MissingReferenceException>(() => doomed.layerShadowCullDistances = new float[32]);
        }

        [Fact]
        public void EffectiveLayerDistanceCombinesCameraAndDirectionalLightAndIgnoresLocalLights()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var dir = MakeLight("Dir", LightType.Directional);
            var spot = MakeLight("Spot", LightType.Spot);
            var point = MakeLight("Point", LightType.Point);

            var camDist = new float[32];
            var lightDist = new float[32];
            camDist[8] = 12f;
            lightDist[8] = 25f;
            camDist[9] = 25f;
            lightDist[9] = 12f;
            camDist[10] = 0f;
            lightDist[10] = 14f;
            camDist[11] = 14f;
            lightDist[11] = 0f;
            lightDist[12] = -5f;

            dir.layerShadowCullDistances = lightDist;
            spot.layerShadowCullDistances = lightDist;
            point.layerShadowCullDistances = lightDist;

            Assert.Equal(12f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 8));
            Assert.Equal(12f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 9));
            Assert.Equal(14f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 10));
            Assert.Equal(14f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 11));
            Assert.Equal(-5f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 12));
            Assert.Equal(0f, ShadowCasterCulling.EffectiveLayerDistance(camDist, dir, 13));

            // Spot and point lights ignore Light.layerShadowCullDistances and use only Camera.layerCullDistances.
            Assert.Equal(12f, ShadowCasterCulling.EffectiveLayerDistance(camDist, spot, 8));
            Assert.Equal(25f, ShadowCasterCulling.EffectiveLayerDistance(camDist, spot, 9));
            Assert.Equal(0f, ShadowCasterCulling.EffectiveLayerDistance(camDist, spot, 10));
            Assert.Equal(14f, ShadowCasterCulling.EffectiveLayerDistance(camDist, spot, 11));
            Assert.Equal(0f, ShadowCasterCulling.EffectiveLayerDistance(camDist, point, 10));
            Assert.Equal(14f, ShadowCasterCulling.EffectiveLayerDistance(camDist, point, 11));
        }

        [Fact]
        public void WithinLayerDistanceMatchesPlanarExtentAndSphericalCenterRules()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var dir = MakeLight("Dir", LightType.Directional);
            var camPos = new Vector3(0f, 2f, 0f);
            var camForward = Vector3.forward;
            // Caster D from lightlayershadowcull: planar z in [11..17], spherical center dist = 15.660,
            // center - extents.magnitude = 12.488.
            var boundsD = new Bounds(new Vector3(7f, 1.5f, 14f), new Vector3(2f, 0.5f, 6f));
            var boundsA = new Bounds(new Vector3(-2f, 1.5f, 8f), new Vector3(2f, 0.5f, 2f));
            var boundsB = new Bounds(new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f));

            var d = new float[32];
            d[10] = 12f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 10, boundsD, camPos, camForward));

            d[10] = 10.5f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 10, boundsD, camPos, camForward));

            // 10.9 separates AABB extent projection (11.0 > 10.9 -> culled) from bounding-sphere radius (10.828).
            d[10] = 10.9f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 10, boundsD, camPos, camForward));

            // Spherical mode uses bounds.center distance (not subtracting extents.magnitude).
            d[10] = 14.5f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 10, boundsD, camPos, camForward));

            d[10] = 16.5f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 10, boundsD, camPos, camForward));

            // Mixed-sign spherical: camD=12, lightD=-20 -> effective=-20 -> (-20)^2=400 keeps Caster D (dist 15.66).
            var camD = new float[32];
            camD[10] = 12f;
            d[10] = -20f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(camD, true, dir, 10, boundsD, camPos, camForward));

            // NaN behavior measured on Unity 6000.0.71f1 (nanLightDist keeps, nanCamDist culls).
            var camNan = new float[32];
            camNan[8] = 12f;
            d[8] = float.NaN;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(camNan, false, dir, 8, boundsB, camPos, camForward));
            camNan[8] = float.NaN;
            d[8] = 12f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(camNan, false, dir, 8, boundsB, camPos, camForward));

            // Negative planar culls casters in front of camera; negative spherical compares sqrMagnitude <= d*d.
            d[8] = -5f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 8, boundsA, camPos, camForward));
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 8, boundsB, camPos, camForward));

            d[8] = -12f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 8, boundsA, camPos, camForward));
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 8, boundsB, camPos, camForward));

            // Non-axis-aligned camera forward control (outside the probe's +Z setup).
            var diagForward = new Vector3(1f, 0f, 1f).normalized;
            var diagBounds = new Bounds(new Vector3(10f, 2f, 10f), new Vector3(2f, 2f, 2f));
            // Dot((10,0,10), (1,0,1)/sqrt(2)) = 10*sqrt(2) ~= 14.142; extent projection = 2/sqrt(2) ~= 1.414 -> near = 12.728.
            d[8] = 13f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 8, diagBounds, camPos, diagForward));
            d[8] = 12.5f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, false, dir, 8, diagBounds, camPos, diagForward));
        }

        Camera MakeCamera(string name)
        {
            var go = new GameObject(name);
            m_Objects.Add(go);
            go.transform.position = new Vector3(0f, 2f, 0f);
            go.transform.rotation = Quaternion.identity;
            var cam = go.AddComponent<Camera>();
            cam.fieldOfView = 75f;
            cam.nearClipPlane = 0.5f;
            cam.farClipPlane = 100f;
            cam.pixelRect = new Rect(0, 0, 256, 256);
            return cam;
        }

        MeshRenderer MakeBoxRenderer(string name, int layer, Vector3 pos, Vector3 scale)
        {
            var go = new GameObject(name);
            m_Objects.Add(go);
            go.layer = layer;
            go.transform.position = pos;
            go.transform.localScale = scale;
            var mesh = new Mesh();
            m_Objects.Add(mesh);
            mesh.vertices = new[]
            {
                new Vector3(-0.5f, -0.5f, -0.5f), new Vector3(0.5f, -0.5f, -0.5f),
                new Vector3(0.5f, 0.5f, -0.5f), new Vector3(-0.5f, 0.5f, -0.5f),
                new Vector3(-0.5f, -0.5f, 0.5f), new Vector3(0.5f, -0.5f, 0.5f),
                new Vector3(0.5f, 0.5f, 0.5f), new Vector3(-0.5f, 0.5f, 0.5f),
            };
            mesh.triangles = new[] { 0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7 };
            mesh.RecalculateBounds();
            go.AddComponent<MeshFilter>().sharedMesh = mesh;
            var mr = go.AddComponent<MeshRenderer>();
            mr.shadowCastingMode = ShadowCastingMode.On;
            return mr;
        }

        [Fact]
        public void CameraTryGetCullingParametersAndBuiltinCullerMatchMeasuredSphericalAndNegativeRules()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera("VisCam");
            var dir = MakeLight("VisDir", LightType.Directional);
            dir.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
            dir.shadows = LightShadows.Hard;

            var mrA = MakeBoxRenderer("A", 8, new Vector3(-2f, 1.5f, 8f), new Vector3(2f, 0.5f, 2f));
            var mrB = MakeBoxRenderer("B", 8, new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f));
            var mrD = MakeBoxRenderer("D", 10, new Vector3(7f, 1.5f, 14f), new Vector3(2f, 0.5f, 6f));

            // TryGetCullingParameters maps 0 -> farClipPlane and passes positive, negative, and NaN through.
            var cd = new float[32];
            cd[8] = 12f;
            cd[9] = -5f;
            cd[10] = float.NaN;
            cam.layerCullDistances = cd;
            Assert.True(cam.TryGetCullingParameters(out var p));
            Assert.Equal(100f, p.GetLayerCullingDistance(0));
            Assert.Equal(12f, p.GetLayerCullingDistance(8));
            Assert.Equal(-5f, p.GetLayerCullingDistance(9));
            Assert.True(float.IsNaN(p.GetLayerCullingDistance(10)));

            // Planar AABB vs sphere at 10.9f culls D in both Sees and SeesCaster.
            cd = new float[32];
            cd[10] = 10.9f;
            cam.layerCullSpherical = false;
            cam.layerCullDistances = cd;
            var culler = FrameBuilder.Culler.ForCamera(cam, cam.transform.position, cam.transform.forward);
            Assert.False(culler.Sees(mrD));
            Assert.False(culler.SeesCaster(mrD, dir));

            // Spherical center-only at 14.5f culls D in both Sees and SeesCaster; 16.5f keeps D.
            cam.layerCullSpherical = true;
            cd[10] = 14.5f;
            cam.layerCullDistances = cd;
            culler = FrameBuilder.Culler.ForCamera(cam, cam.transform.position, cam.transform.forward);
            Assert.False(culler.Sees(mrD));
            Assert.False(culler.SeesCaster(mrD, dir));

            cd[10] = 16.5f;
            cam.layerCullDistances = cd;
            culler = FrameBuilder.Culler.ForCamera(cam, cam.transform.position, cam.transform.forward);
            Assert.True(culler.Sees(mrD));
            Assert.True(culler.SeesCaster(mrD, dir));

            // Negative planar culls both A and B in both Sees and SeesCaster.
            cam.layerCullSpherical = false;
            cd = new float[32];
            cd[8] = -5f;
            cam.layerCullDistances = cd;
            culler = FrameBuilder.Culler.ForCamera(cam, cam.transform.position, cam.transform.forward);
            Assert.False(culler.Sees(mrA));
            Assert.False(culler.Sees(mrB));
            Assert.False(culler.SeesCaster(mrA, dir));
            Assert.False(culler.SeesCaster(mrB, dir));

            // Negative spherical (-12f): regular camera visibility leaves both A and B unculled,
            // while shadow caster culling compares sqrMagnitude <= (-12)^2 (keeps A, culls B).
            cam.layerCullSpherical = true;
            cd[8] = -12f;
            cam.layerCullDistances = cd;
            culler = FrameBuilder.Culler.ForCamera(cam, cam.transform.position, cam.transform.forward);
            Assert.True(culler.Sees(mrA));
            Assert.True(culler.Sees(mrB));
            Assert.True(culler.SeesCaster(mrA, dir));
            Assert.False(culler.SeesCaster(mrB, dir));
        }

        [Fact]
        public void SrpCasterBoundsAndSeesSplitSnapshotCameraDistancesAndCullQueuedDraws()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera("SrpCam");
            var dir = MakeLight("SrpDir", LightType.Directional);
            dir.transform.position = new Vector3(0f, 20f, 10f);
            dir.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
            dir.shadows = LightShadows.Hard;
            dir.cullingMask = ~0;

            var mrA = MakeBoxRenderer("SrpA", 8, new Vector3(-2f, 1.5f, 8f), new Vector3(2f, 0.5f, 2f));
            var mrB = MakeBoxRenderer("SrpB", 8, new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f));

            var camDist = new float[32];
            camDist[8] = 12f;
            cam.layerCullDistances = camDist;
            Assert.True(cam.TryGetCullingParameters(out var p));
            p.shadowDistance = 50f;

            IntPtr ptr = Culling.Cull(ref p);
            try
            {
                // Mutating Camera.layerCullDistances after Cull must NOT alter CasterBounds or SeesSplit.
                cam.layerCullDistances = new float[32];

                var data = Culling.Get(ptr);
                Assert.NotNull(data);
                int dirIdx = -1;
                for (int i = 0; i < data.Lights.Length; i++)
                    if (data.Lights[i].light == dir) { dirIdx = i; break; }
                Assert.True(dirIdx >= 0);

                // CasterBounds culls mrB (z=18) and keeps only mrA (z=8).
                Assert.True(ShadowCasterCulling.CasterBounds(data, data.Lights[dirIdx], out var bounds));
                Assert.InRange(bounds.center.z, 7.99f, 8.01f);
                Assert.InRange(bounds.size.z, 1.99f, 2.01f);

                // SeesSplit with checkLayerDistance:true culls mrB and a queued DrawMesh at z=18,
                // while keeping mrA and a queued DrawMesh at z=8.
                var fallback = default(ShadowSplitData);
                Assert.True(ShadowCasterCulling.SeesSplit(data, dirIdx, 0, mrA.bounds, fallback, 8, checkLayerDistance: true));
                Assert.False(ShadowCasterCulling.SeesSplit(data, dirIdx, 0, mrB.bounds, fallback, 8, checkLayerDistance: true));

                var queuedNear = new Bounds(new Vector3(-2f, 1.5f, 8f), new Vector3(2f, 0.5f, 2f));
                var queuedFar = new Bounds(new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f));
                Assert.True(ShadowCasterCulling.SeesSplit(data, dirIdx, 0, queuedNear, fallback, 8, checkLayerDistance: true));
                Assert.False(ShadowCasterCulling.SeesSplit(data, dirIdx, 0, queuedFar, fallback, 8, checkLayerDistance: true));
            }
            finally
            {
                Culling.EndFrame();
            }
        }

        [Fact]
        public void BatchCullingCullShadowsLogsIgnoredOnceWhenLayerShadowCullDistancesIsSet()
        {
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string key = "Light.layerShadowCullDistances (BatchRendererGroup)";
            Stubs.Forget(key);
            BatchRendererGroup brg = null;
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                brg = new BatchRendererGroup((BatchRendererGroup rendererGroup, BatchCullingContext cullingContext, BatchCullingOutput cullingOutput, IntPtr userContext) => default(JobHandle), IntPtr.Zero);
                brg.SetEnabledViewTypes(new[] { BatchCullingViewType.Light });

                var cam = MakeCamera("BrgCam");
                var dir = MakeLight("BrgDir", LightType.Directional);
                dir.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
                dir.shadows = LightShadows.Hard;
                // All-zero array must not emit the unmeasured-BRG warning.
                dir.layerShadowCullDistances = new float[32];

                Assert.True(cam.TryGetCullingParameters(out var p));
                p.shadowDistance = 50f;
                IntPtr ptr = Culling.Cull(ref p);
                var splits = new NativeArray<ShadowSplitData>(1, Allocator.Temp);
                var perLight = new NativeArray<LightShadowCasterCullingInfo>(1, Allocator.Temp);
                try
                {
                    var data = Culling.Get(ptr);
                    int dirIdx = -1;
                    for (int i = 0; i < data.Lights.Length; i++)
                        if (data.Lights[i].light == dir) { dirIdx = i; break; }
                    Assert.True(dirIdx >= 0);

                    perLight.Dispose();
                    perLight = new NativeArray<LightShadowCasterCullingInfo>(data.Lights.Length, Allocator.Temp);
                    perLight[dirIdx] = new LightShadowCasterCullingInfo
                    {
                        splitRange = new RangeInt(0, 1),
                        projectionType = BatchCullingProjectionType.Orthographic,
                    };
                    var infos = new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = perLight };
                    BatchCulling.CullShadows(data, infos);
                    Assert.DoesNotContain(logs, m => m.Contains(key, StringComparison.Ordinal));

                    // Nonzero entry emits the unmeasured-BRG warning once.
                    var d = new float[32];
                    d[8] = 12f;
                    dir.layerShadowCullDistances = d;
                    BatchCulling.CullShadows(data, infos);
                }
                finally
                {
                    splits.Dispose();
                    perLight.Dispose();
                    Culling.EndFrame();
                }

                Assert.Contains(logs, m => m.Contains(key, StringComparison.Ordinal));
            }
            finally
            {
                brg?.Dispose();
                Debug.unityLogger.logHandler = prev;
                Stubs.Forget(key);
            }
        }

        [Fact]
        public void UnmeasuredReleaseLogsNotImplementedAndKeepsDefaultBehavior()
        {
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            Stubs.Forget("UnityEngine.Light.layerShadowCullDistances");
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                var dir = MakeLight("UnmDir", LightType.Directional);
                dir.transform.position = new Vector3(0f, 20f, 10f);
                dir.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
                dir.shadows = LightShadows.Hard;
                Assert.Empty(dir.layerShadowCullDistances);
                Assert.Contains(logs, m => m.Contains("UnityEngine.Light.layerShadowCullDistances", StringComparison.Ordinal));
                logs.Clear();
                Stubs.Forget("UnityEngine.Light.layerShadowCullDistances");
                dir.layerShadowCullDistances = new float[32];
                Assert.Contains(logs, m => m.Contains("UnityEngine.Light.layerShadowCullDistances", StringComparison.Ordinal));

                // Unmeasured release keeps pre-change TryGetCullingParameters (negative -> farClipPlane)
                // and does not apply measured per-layer shadow culling in SeesSplit / CasterBounds.
                var cam = MakeCamera("UnmCam");
                var cd = new float[32];
                cd[8] = -5f;
                cam.layerCullDistances = cd;
                Assert.True(cam.TryGetCullingParameters(out var p));
                Assert.Equal(100f, p.GetLayerCullingDistance(8));

                var mrB = MakeBoxRenderer("UnmB", 8, new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f));
                p.shadowDistance = 50f;
                IntPtr ptr = Culling.Cull(ref p);
                try
                {
                    var data = Culling.Get(ptr);
                    int dirIdx = -1;
                    for (int i = 0; i < data.Lights.Length; i++)
                        if (data.Lights[i].light == dir) { dirIdx = i; break; }
                    Assert.True(dirIdx >= 0);
                    Assert.True(ShadowCasterCulling.SeesSplit(data, dirIdx, 0, mrB.bounds, default, 8, checkLayerDistance: true));
                    Assert.True(ShadowCasterCulling.CasterBounds(data, data.Lights[dirIdx], out _));
                }
                finally
                {
                    Culling.EndFrame();
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                Stubs.Forget("UnityEngine.Light.layerShadowCullDistances");
            }
        }

        sealed class CaptureHandler : ILogHandler
        {
            readonly List<string> m_Logs;
            public CaptureHandler(List<string> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => m_Logs.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) => m_Logs.Add(exception.ToString());
        }
    }
}
