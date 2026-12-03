using System;
using System.Collections.Generic;
using Unbound.Runtime;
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

            // Spherical mode uses bounds.center distance (not subtracting extents.magnitude).
            d[10] = 14.5f;
            dir.layerShadowCullDistances = d;
            Assert.False(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 10, boundsD, camPos, camForward));

            d[10] = 16.5f;
            dir.layerShadowCullDistances = d;
            Assert.True(ShadowCasterCulling.WithinLayerDistance(null, true, dir, 10, boundsD, camPos, camForward));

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

        [Fact]
        public void UnmeasuredReleaseLogsNotImplementedAndKeepsDefaultBehavior()
        {
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Stubs.Forget("UnityEngine.Light.layerShadowCullDistances");
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                var dir = MakeLight("UnmDir", LightType.Directional);
                Assert.Empty(dir.layerShadowCullDistances);
                Assert.Contains(logs, m => m.Contains("UnityEngine.Light.layerShadowCullDistances", StringComparison.Ordinal));
                logs.Clear();
                Stubs.Forget("UnityEngine.Light.layerShadowCullDistances");
                dir.layerShadowCullDistances = new float[32];
                Assert.Contains(logs, m => m.Contains("UnityEngine.Light.layerShadowCullDistances", StringComparison.Ordinal));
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
