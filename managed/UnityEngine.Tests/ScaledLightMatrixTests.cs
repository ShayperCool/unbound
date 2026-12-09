using System;
using System.Collections.Generic;
using Unity.Collections;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Scale-free rigid light transform matrices across <see cref="VisibleLight"/>,
    /// <see cref="BatchCullingContext"/>, and <see cref="ForwardLights"/>
    /// (tests/projects/scaledlightmatrix).</summary>
    public sealed class ScaledLightMatrixTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Object> m_Assets = new List<Object>();
        readonly Camera m_Camera;

        public ScaledLightMatrixTests()
        {
            var camGo = Track(new GameObject("scaled light camera"));
            camGo.transform.SetPositionAndRotation(new Vector3(0f, 5f, 0f), Quaternion.Euler(90f, 0f, 0f));
            m_Camera = camGo.AddComponent<Camera>();
            m_Camera.nearClipPlane = 0.1f;
            m_Camera.farClipPlane = 50f;
        }

        public void Dispose()
        {
            ForwardLights.ClearDomainState();
            Culling.EndFrame();
            foreach (var o in m_Objects) Object.DestroyImmediate(o);
            foreach (var a in m_Assets) Object.DestroyImmediate(a);
        }

        GameObject Track(GameObject go) { m_Objects.Add(go); return go; }
        T TrackAsset<T>(T asset) where T : Object { m_Assets.Add(asset); return asset; }

        static void AssertMatrixNear(Matrix4x4 expected, Matrix4x4 actual, float eps = 1e-4f)
        {
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++)
                    Assert.True(Mathf.Abs(expected[r, c] - actual[r, c]) <= eps,
                        $"m[{r},{c}] expected {expected[r, c]} got {actual[r, c]}");
        }

        static void AssertOrthonormalBasis(Matrix4x4 m, float eps = 1e-4f)
        {
            var x = (Vector3)m.GetColumn(0);
            var y = (Vector3)m.GetColumn(1);
            var z = (Vector3)m.GetColumn(2);
            Assert.True(Mathf.Abs(x.magnitude - 1f) <= eps, $"|col0| = {x.magnitude}");
            Assert.True(Mathf.Abs(y.magnitude - 1f) <= eps, $"|col1| = {y.magnitude}");
            Assert.True(Mathf.Abs(z.magnitude - 1f) <= eps, $"|col2| = {z.magnitude}");
            Assert.True(Mathf.Abs(Vector3.Dot(x, y)) <= eps);
            Assert.True(Mathf.Abs(Vector3.Dot(y, z)) <= eps);
            Assert.True(Mathf.Abs(Vector3.Dot(z, x)) <= eps);
            Assert.Equal(new Vector4(0f, 0f, 0f, 1f), m.GetRow(3));
        }

        VisibleLight CullSingle(Light light)
        {
            Assert.True(m_Camera.TryGetCullingParameters(out var parameters));
            var cull = Culling.Get(Culling.Cull(ref parameters));
            for (int i = 0; i < cull.Lights.Length; i++)
                if (cull.Lights[i].light == light)
                    return cull.Lights[i];
            throw new Xunit.Sdk.XunitException($"Light {light.name} not found in visibleLights");
        }

        [Theory]
        [InlineData(LightType.Spot, 0.47f, 0.47f, 0.47f, 1f, 1f, 1f)]
        [InlineData(LightType.Spot, 1f, 1f, 1f, 2.5f, 2.5f, 2.5f)]
        [InlineData(LightType.Spot, 0.5f, 2f, 0.5f, 1.5f, 0.8f, 2f)]
        [InlineData(LightType.Spot, 1f, 1f, 1f, -1f, 1f, 1f)]
        [InlineData(LightType.Spot, -1f, 2f, 1f, 1f, 1f, 1f)]
        [InlineData(LightType.Spot, 1f, 1f, 1f, 0f, 0f, 0f)]
        [InlineData(LightType.Directional, 0.4f, 2f, 3f, 0.5f, 0.5f, 0.5f)]
        [InlineData(LightType.Point, 1.07f, 1.07f, 1.07f, 1f, 1f, 1f)]
        public void VisibleLightLocalToWorldMatrixIgnoresHierarchyAndSelfScale(
            LightType type, float px, float py, float pz, float sx, float sy, float sz)
        {
            var parent = Track(new GameObject("scaled parent"));
            parent.transform.localPosition = new Vector3(0f, 2f, 0f);
            parent.transform.localRotation = Quaternion.Euler(35f, 20f, 15f);
            parent.transform.localScale = new Vector3(px, py, pz);

            var child = Track(new GameObject("scaled light"));
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(0.2f, -0.1f, 0.3f);
            child.transform.localRotation = Quaternion.Euler(75f, 15f, -10f);
            child.transform.localScale = new Vector3(sx, sy, sz);

            var light = child.AddComponent<Light>();
            light.type = type;
            light.intensity = 2f;
            light.range = 8f;
            light.spotAngle = 95f;

            // Control: verify Transform.localToWorldMatrix actually differs from the rigid TRS.
            var expected = Matrix4x4.TRS(child.transform.position, child.transform.rotation, Vector3.one);
            Assert.NotEqual(expected, child.transform.localToWorldMatrix);

            var vl = CullSingle(light);
            AssertOrthonormalBasis(vl.localToWorldMatrix);
            AssertMatrixNear(expected, vl.localToWorldMatrix);
        }

        [Fact]
        public void ScaledAndUnscaledLightsAtSameWorldPoseHaveIdenticalVisibleLightMatrix()
        {
            var worldPos = new Vector3(0.5f, 2f, -0.25f);
            var worldRot = Quaternion.Euler(90f, 25f, 0f);

            var controlGo = Track(new GameObject("unscaled spot"));
            controlGo.transform.SetPositionAndRotation(worldPos, worldRot);
            var control = controlGo.AddComponent<Light>();
            control.type = LightType.Spot;
            control.intensity = 3f;
            control.range = 6f;
            control.spotAngle = 95.5f;

            var scaledParent = Track(new GameObject("sconce parent"));
            scaledParent.transform.SetPositionAndRotation(new Vector3(0f, 1f, 0f), Quaternion.Euler(20f, 45f, 10f));
            scaledParent.transform.localScale = new Vector3(0.47f, 0.47f, 0.47f);
            var scaledGo = Track(new GameObject("scaled spot"));
            scaledGo.transform.SetParent(scaledParent.transform, false);
            scaledGo.transform.SetPositionAndRotation(worldPos, worldRot);
            var scaled = scaledGo.AddComponent<Light>();
            scaled.type = LightType.Spot;
            scaled.intensity = 3f;
            scaled.range = 6f;
            scaled.spotAngle = 95.5f;

            // Verify unmeasured release family matches as well.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var vlControl = CullSingle(control);
                var vlScaled = CullSingle(scaled);
                AssertMatrixNear(vlControl.localToWorldMatrix, vlScaled.localToWorldMatrix);
            }
        }

        [Fact]
        public void BatchCullingLightContextUsesScaleFreeMatrix()
        {
            var parent = Track(new GameObject("brg scaled parent"));
            parent.transform.SetPositionAndRotation(new Vector3(0f, 2f, 0f), Quaternion.Euler(15f, 20f, 0f));
            parent.transform.localScale = new Vector3(0.47f, 2f, 0.5f);

            var child = Track(new GameObject("brg scaled light"));
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(0.1f, 0f, 0f);
            child.transform.localRotation = Quaternion.Euler(75f, 10f, 0f);
            child.transform.localScale = new Vector3(3f, 3f, 3f);

            var light = child.AddComponent<Light>();
            light.type = LightType.Directional;
            light.intensity = 2f;
            light.shadows = LightShadows.Hard;

            Matrix4x4? received = null;
            using var group = new BatchRendererGroup((_, ctx, _, _) =>
            {
                if (ctx.viewType == BatchCullingViewType.Light && ctx.viewID.GetInstanceID() == light.GetInstanceID())
                    received = ctx.localToWorldMatrix;
                return default;
            }, IntPtr.Zero);

            Assert.True(m_Camera.TryGetCullingParameters(out var parameters));
            var cullPtr = Culling.Cull(ref parameters);
            var cullData = Culling.Get(cullPtr);
            int lightIdx = -1;
            for (int i = 0; i < cullData.Lights.Length; i++)
                if (cullData.Lights[i].light == light) { lightIdx = i; break; }
            Assert.True(lightIdx >= 0);

            var splits = new NativeArray<ShadowSplitData>(1, Allocator.Temp);
            var infos = new NativeArray<LightShadowCasterCullingInfo>(cullData.Lights.Length, Allocator.Temp);
            try
            {
                splits[0] = new ShadowSplitData { cullingPlaneCount = 0 };
                infos[lightIdx] = new LightShadowCasterCullingInfo
                {
                    splitRange = new RangeInt(0, 1),
                    projectionType = BatchCullingProjectionType.Orthographic,
                };

                new ScriptableRenderContext().CullShadowCasters(
                    new CullingResults { ptr = cullPtr },
                    new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = infos });
            }
            finally
            {
                splits.Dispose();
                infos.Dispose();
            }

            Assert.True(received.HasValue);
            var expected = Matrix4x4.TRS(child.transform.position, child.transform.rotation, Vector3.one);
            Assert.NotEqual(expected, child.transform.localToWorldMatrix);
            AssertOrthonormalBasis(received.Value);
            AssertMatrixNear(expected, received.Value);
        }

        [Fact]
        public void ForwardAddPassWorldToLightIgnoresScale()
        {
            var parent = Track(new GameObject("dir parent"));
            parent.transform.SetPositionAndRotation(new Vector3(1f, 2f, 3f), Quaternion.Euler(30f, 45f, 0f));
            parent.transform.localScale = new Vector3(0.47f, 2f, 0.5f);

            var child = Track(new GameObject("dir light"));
            child.transform.SetParent(parent.transform, false);
            child.transform.localRotation = Quaternion.Euler(20f, -15f, 5f);
            child.transform.localScale = new Vector3(2f, 2f, 2f);

            var light = child.AddComponent<Light>();
            light.type = LightType.Directional;
            light.intensity = 1.5f;

            var props = new Dictionary<int, object>();
            string keyword = ForwardLights.AddPassProperties(light, 1f, props);
            Assert.Equal("DIRECTIONAL", keyword);

            int worldToLightId = Shader.PropertyToID("unity_WorldToLight");
            var actual = Assert.IsType<Matrix4x4>(props[worldToLightId]);
            var expected = Matrix4x4.TRS(child.transform.position, child.transform.rotation, Vector3.one).inverseDoublePrecision;
            Assert.NotEqual(expected, child.transform.worldToLocalMatrix);
            AssertMatrixNear(expected, actual);

            // With cookie: scaled by 1/cookieSize around rigid worldToLocal, not transform.worldToLocalMatrix.
            var cookie = TrackAsset(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            light.cookie = cookie;
            light.cookieSize = 4f;
            props.Clear();
            Assert.Equal("DIRECTIONAL_COOKIE", ForwardLights.AddPassProperties(light, 1f, props));
            var actualCookie = Assert.IsType<Matrix4x4>(props[worldToLightId]);
            var expectedCookie = Matrix4x4.TRS(new Vector3(0.5f, 0.5f, 0f), Quaternion.identity, new Vector3(0.25f, 0.25f, 1f)) * expected;
            AssertMatrixNear(expectedCookie, actualCookie);
        }

        [Fact]
        public void BuiltinForwardSpotReachesUsesScaleFreeBasisUnderShearedParent()
        {
            // Sheared parent whose transform.localToWorldMatrix columns are skewed,
            // while child's world rotation points straight down at (0, 0, 0).
            var parent = Track(new GameObject("sheared parent"));
            parent.transform.SetPositionAndRotation(new Vector3(0f, 1f, 0f), Quaternion.Euler(45f, 0f, 0f));
            parent.transform.localScale = new Vector3(1f, 5f, 0.2f);

            var child = Track(new GameObject("sheared spot"));
            child.transform.SetParent(parent.transform, false);
            child.transform.SetPositionAndRotation(new Vector3(0f, 2f, 0f), Quaternion.Euler(90f, 0f, 0f));
            var light = child.AddComponent<Light>();
            light.type = LightType.Spot;
            light.intensity = 2f;
            light.range = 5f;
            light.spotAngle = 20f;

            var target = new Bounds(Vector3.zero, new Vector3(0.2f, 0.2f, 0.2f));
            // Control: sheared transform.localToWorldMatrix has skewed Z column that misses the narrow cone.
            Assert.False(LightImportance.SpotReaches(child.transform.localToWorldMatrix, light.range, light.spotAngle, target));
            // ForwardLights.Classify uses the rigid scale-free basis and classifies the spot as a pixel light.
            ForwardLights.BeginCamera(m_Camera);
            var objLights = new ForwardLights.ObjectLights();
            ForwardLights.Classify(target, 0, objLights);
            Assert.Contains(light, objLights.Pixel);
        }
    }
}
