using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public unsafe class BuiltinShadowCascadeTests
    {
        [Theory]
        [InlineData(0,1)]
        [InlineData(1,1)]
        [InlineData(2,2)]
        [InlineData(4,4)]
        public void OrthographicUsesOneMapAndPerspectiveUsesTheQualityCount(int quality,int perspective)
        {
            string version=ProjectInfo.UnityVersion;int previous=QualitySettings.shadowCascades;
            try
            {
                ProjectInfo.UnityVersion="6000.0.71f1";QualitySettings.shadowCascades=quality;
                Assert.Equal(1,FrameBuilder.BuiltinShadowCascades(true));
                Assert.Equal(perspective,FrameBuilder.BuiltinShadowCascades(false));
                ProjectInfo.UnityVersion="2022.3.1f1";
                Assert.Equal(perspective,FrameBuilder.BuiltinShadowCascades(true));
            }
            finally {QualitySettings.shadowCascades=previous;ProjectInfo.UnityVersion=version;}
        }

        [Theory]
        [InlineData(1, 128)]
        [InlineData(2, 64)]
        [InlineData(4, 128)]
        public void AtlasTilesCoverTheSelectedMap(int cascades, int height)
        {
            string version = ProjectInfo.UnityVersion;
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";
                Assert.Equal(height, FrameBuilder.BuiltinShadowAtlasHeight(128, cascades));
                int tile = cascades == 1 ? 128 : 64;
                for (int i = 0; i < cascades; i++)
                {
                    var transform = FrameBuilder.BuiltinShadowTileTransform(128, height, tile, i);
                    var low = transform.MultiplyPoint3x4(new Vector3(-1, -1, 0));
                    var high = transform.MultiplyPoint3x4(new Vector3(1, 1, 0));
                    Assert.Equal((i % 2) * (float)tile / 128, low.x);
                    Assert.Equal((i / 2) * (float)tile / height, low.y);
                    Assert.Equal((i % 2 + 1) * (float)tile / 128, high.x);
                    Assert.Equal((i / 2 + 1) * (float)tile / height, high.y);
                }
                ProjectInfo.UnityVersion = "2022.3.1f1";
                Assert.Equal(128, FrameBuilder.BuiltinShadowAtlasHeight(128, cascades));
            }
            finally { ProjectInfo.UnityVersion = version; }
        }

        [Fact]
        public void BuiltinPlanesUseExactCameraClipsAndIgnoreTheScriptCullingMatrix()
        {
            var go = new GameObject("builtin shadow camera");
            try
            {
                var camera = go.AddComponent<Camera>();
                camera.nearClipPlane = 0.3f;
                camera.farClipPlane = 30;
                camera.transform.position = new Vector3(0, 0, -6);
                var before = new Plane[6];
                camera.BuiltinCullingPlanes(before);
                Assert.True(camera.TryGetCullingParameters(out var parameters));
                for (int i = 0; i < 6; i++) Assert.Equal(parameters.GetCullingPlane(i), before[i]);
                camera.cullingMatrix = Matrix4x4.Translate(new Vector3(100, 0, 0));
                var after = new Plane[6];
                camera.BuiltinCullingPlanes(after);
                Assert.Equal(before, after);
                Assert.True(camera.TryGetCullingParameters(out parameters));
                Assert.NotEqual(parameters.GetCullingPlane(0), after[0]);
                Assert.Equal(0f, after[4].GetDistanceToPoint(new Vector3(0, 0, -5.7f)), 5);
                Assert.Equal(0f, after[5].GetDistanceToPoint(new Vector3(0, 0, 24)), 5);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void SplitFilteringRetainsMultiBoneDrawsOutsideTheirFallbackBounds()
        {
            string version = ProjectInfo.UnityVersion;
            var body = new GameObject("shadow skin");
            var rig = new GameObject("shadow rig");
            var second = new GameObject("shadow second bone");
            var ordinary = new GameObject("shadow ordinary");
            var mesh = new Mesh();
            var baked = new Mesh();
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";
                body.transform.position = ordinary.transform.position = new Vector3(100, 0, 0);
                second.transform.position = Vector3.right;
                mesh.vertices = new[] { Vector3.zero, Vector3.up, Vector3.right };
                mesh.triangles = new[] { 0, 1, 2 };
                mesh.bindposes = new[] { Matrix4x4.identity, Matrix4x4.identity };
                mesh.boneWeights = new[] { new BoneWeight { weight0 = 1 }, new BoneWeight { weight0 = 1 },
                    new BoneWeight { weight0 = 1, boneIndex0 = 1 } };
                mesh.RecalculateBounds();
                var skin = body.AddComponent<SkinnedMeshRenderer>();
                skin.ReadSerialized(YNode.MakeMap(), null);
                skin.bones = new[] { rig.transform, second.transform };
                skin.rootBone = rig.transform;
                skin.sharedMesh = mesh;
                skin.updateWhenOffscreen = true;
                skin.PrepareCullingBounds();
                Assert.False(skin.HasMeasuredCullingBounds);
                var split = default(UnityEngine.Rendering.ShadowSplitData);
                split.cullingPlaneCount = 1;
                split.SetCullingPlane(0, new Plane(Vector3.left, 10));
                Assert.False(ShadowCasterCulling.InsidePlanes(skin.CullingBounds, split));
                skin.BakeMesh(baked);
                foreach (var vertex in baked.vertices)
                    Assert.True(split.GetCullingPlane(0).GetDistanceToPoint(body.transform.TransformPoint(vertex)) >= 0);
                Assert.True(FrameBuilder.BuiltinSeesShadowSplit(new FrameBuilder.DrawItem { Renderer = skin }, split));
                ordinary.AddComponent<MeshFilter>().sharedMesh = mesh;
                var renderer = ordinary.AddComponent<MeshRenderer>();
                Assert.False(FrameBuilder.BuiltinSeesShadowSplit(new FrameBuilder.DrawItem { Renderer = renderer }, split));
                Assert.False(FrameBuilder.BuiltinSeesShadowSplit(new FrameBuilder.DrawItem { CullBounds = renderer.bounds }, split));
            }
            finally
            {
                Object.DestroyImmediate(body); Object.DestroyImmediate(rig); Object.DestroyImmediate(second);
                Object.DestroyImmediate(ordinary); Object.DestroyImmediate(mesh); Object.DestroyImmediate(baked);
                ProjectInfo.UnityVersion = version;
            }
        }

        [Fact]
        public void ShadowDepthFormatUsesD16OnMeasuredReleaseAndD24S8Unmeasured()
        {
            using (TestRelease.Pin("6000.0.71f1"))
                Assert.Equal(GraphicsFormat.D16_UNorm, FrameBuilder.BuiltinShadowDepthFormat);
            using (TestRelease.Pin(TestRelease.Unmeasured))
                Assert.Equal(GraphicsFormat.D24_UNorm_S8_UInt, FrameBuilder.BuiltinShadowDepthFormat);
        }

        [Fact]
        public void FarPlaneRaysUseExactCameraParametersAndDoublePrecisionFallback()
        {
            var go = new GameObject("far rays camera");
            try
            {
                var camera = go.AddComponent<Camera>();
                camera.aspect = 4f / 3f;
                camera.fieldOfView = 45f;
                camera.nearClipPlane = 0.3f;
                camera.farClipPlane = 1000f;
                var proj = camera.projectionMatrix;
                var rays = new Vector3[4];

                // Perspective: exact analytic far plane without float32 inverse cancellation.
                FrameBuilder.ComputeFarPlaneRays(camera, proj, rays);
                float expectedHalfH = 1000f * MathF.Tan(45f * 0.5f * Mathf.Deg2Rad);
                float expectedHalfW = expectedHalfH * camera.aspect;
                for (int i = 0; i < 4; i++)
                {
                    Assert.Equal(1000f, rays[i].z);
                    Assert.Equal(expectedHalfW, MathF.Abs(rays[i].x), 3);
                    Assert.Equal(expectedHalfH, MathF.Abs(rays[i].y), 3);
                }

                // Control: float32 Matrix4x4.inverseDoublePrecision multiplied in float32 diverges from 1000.
                var invF32 = proj.inverseDoublePrecision;
                var farF32 = invF32 * new Vector4(1f, 1f, 1f, 1f);
                farF32 /= farF32.w;
                Assert.True(MathF.Abs(-farF32.z - 1000f) > 0.05f);

                // Orthographic: uses orthographicSize, aspect, and exact farClipPlane.
                camera.orthographic = true;
                camera.orthographicSize = 5f;
                camera.farClipPlane = 250f;
                FrameBuilder.ComputeFarPlaneRays(camera, camera.projectionMatrix, rays);
                for (int i = 0; i < 4; i++)
                {
                    Assert.Equal(250f, rays[i].z);
                    Assert.Equal(5f * camera.aspect, MathF.Abs(rays[i].x), 4);
                    Assert.Equal(5f, MathF.Abs(rays[i].y), 4);
                }

                // Physical perspective with lens shift: asymmetric X/Y rays at exact farClipPlane.
                camera.orthographic = false;
                camera.usePhysicalProperties = true;
                camera.lensShift = new Vector2(0.15f, -0.1f);
                camera.farClipPlane = 500f;
                var physProj = camera.projectionMatrix;
                FrameBuilder.ComputeFarPlaneRays(camera, physProj, rays);
                Assert.Equal(500f, rays[0].z);
                Assert.Equal(500f, rays[2].z);
                Assert.NotEqual(-rays[0].x, rays[2].x);
                Assert.NotEqual(-rays[0].y, rays[2].y);

                // Custom projection: ignores camera.farClipPlane and unprojects the custom matrix.
                camera.usePhysicalProperties = false;
                camera.farClipPlane = 1000f;
                var custom = Matrix4x4.Perspective(60f, 1.5f, 1f, 100f);
                camera.projectionMatrix = custom;
                FrameBuilder.ComputeFarPlaneRays(camera, custom, rays);
                for (int i = 0; i < 4; i++)
                    Assert.InRange(rays[i].z, 99.9f, 100.1f);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void CameraTryGetExactClipPlanesFollowsCustomProjectionState()
        {
            var go = new GameObject("clip planes camera");
            try
            {
                var camera = go.AddComponent<Camera>();
                camera.nearClipPlane = 0.25f;
                camera.farClipPlane = 2000f;
                Assert.True(camera.TryGetExactClipPlanes(out float near, out float far));
                Assert.Equal(0.25f, near);
                Assert.Equal(2000f, far);

                camera.projectionMatrix = Matrix4x4.Perspective(60f, 1f, 1f, 50f);
                Assert.False(camera.TryGetExactClipPlanes(out _, out _));

                camera.ResetProjectionMatrix();
                Assert.True(camera.TryGetExactClipPlanes(out near, out far));
                Assert.Equal(0.25f, near);
                Assert.Equal(2000f, far);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void CameraCommandEncodesClipPlanesOnlyWhenSupplied()
        {
            var saved = GfxStream.Current;
            try
            {
                int startPlain = GfxStream.RecordedLength;
                GfxStream.Camera(Matrix4x4.identity, Matrix4x4.identity, GfxStream.CameraProperties);
                byte[] plain = GfxStream.CopyForTests(startPlain);
                Assert.Equal(1 + 64 + 64 + 4, plain.Length);
                uint plainFlags = BitConverter.ToUInt32(plain, 1 + 64 + 64);
                Assert.Equal(0u, plainFlags & GfxStream.CameraClipPlanes);

                int startExact = GfxStream.RecordedLength;
                GfxStream.Camera(Matrix4x4.identity, Matrix4x4.identity, GfxStream.CameraProperties,
                    0.3f, 1000f, hasClipPlanes: true);
                byte[] exact = GfxStream.CopyForTests(startExact);
                Assert.Equal(1 + 64 + 64 + 4 + 8, exact.Length);
                uint exactFlags = BitConverter.ToUInt32(exact, 1 + 64 + 64);
                Assert.NotEqual(0u, exactFlags & GfxStream.CameraClipPlanes);
                Assert.Equal(0.3f, BitConverter.ToSingle(exact, 1 + 64 + 64 + 4));
                Assert.Equal(1000f, BitConverter.ToSingle(exact, 1 + 64 + 64 + 8));
            }
            finally { GfxStream.Restore(saved); GfxStream.Flush(); }
        }

        [Fact]
        public void CameraContextSnapshotsClipPlanesAndRaysBeforeOnPreRenderMutations()
        {
            var go = new GameObject("snapshot camera");
            var dirGo = new GameObject("snapshot sun");
            var pointGo = new GameObject("snapshot point");
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            try
            {
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 50f;
                var dirLight = dirGo.AddComponent<Light>();
                dirLight.type = LightType.Directional;
                dirLight.shadows = LightShadows.Hard;
                dirLight.shadowStrength = 1f;
                dirGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);

                var pointLight = pointGo.AddComponent<Light>();
                pointLight.type = LightType.Point;
                pointLight.range = 1f;
                pointGo.transform.position = new Vector3(0f, 0f, 3f);

                var camera = go.AddComponent<Camera>();
                camera.aspect = 4f / 3f;
                camera.fieldOfView = 45f;
                camera.nearClipPlane = 0.3f;
                camera.farClipPlane = 1000f;
                var ctx = FrameBuilder.ContextOf(camera);

                Assert.True(CullingResults.DirectionalShadowSlice(ctx, dirLight.transform.localToWorldMatrix, 0, 1, Vector3.zero, 512, 50f,
                    out var expectedView, out var expectedProj, out var expectedSphere, out float expectedNear));

                // Mutating camera settings later (as OnPreRender may do) must not alter snapshotted
                // clip planes, far-plane rays, shadow rendering/slice decisions, or deferred volume crossings.
                camera.fieldOfView = 90f;
                camera.nearClipPlane = 200f;
                camera.farClipPlane = 250f;

                Assert.True(ctx.HasClipPlanes);
                Assert.Equal(0.3f, ctx.NearClip);
                Assert.Equal(1000f, ctx.FarClip);
                float expectedHalfH = 1000f * MathF.Tan(45f * 0.5f * Mathf.Deg2Rad);
                Vector3[] rays = { ctx.FarRay0, ctx.FarRay1, ctx.FarRay2, ctx.FarRay3 };
                for (int i = 0; i < 4; i++)
                {
                    Assert.Equal(1000f, rays[i].z);
                    Assert.Equal(expectedHalfH, MathF.Abs(rays[i].y), 3);
                }

                Assert.True(FrameBuilder.NeedsShadowDepth(ctx));
                Assert.True(CullingResults.DirectionalShadowSlice(ctx, dirLight.transform.localToWorldMatrix, 0, 1, Vector3.zero, 512, 50f,
                    out var actualView, out var actualProj, out var actualSphere, out float actualNear));
                Assert.Equal(expectedView, actualView);
                Assert.Equal(expectedProj, actualProj);
                Assert.Equal(expectedSphere, actualSphere);
                Assert.Equal(expectedNear, actualNear);

                FrameBuilder.VolumeClipCrossings(pointLight, in ctx, out bool crossesNear, out bool crossesFar);
                Assert.False(crossesNear);
                Assert.False(crossesFar);
            }
            finally
            {
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                Object.DestroyImmediate(pointGo);
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void RestoreCameraAndSetViewMatrixPreserveExactClipPlanes()
        {
            var saved = GfxStream.Current;
            try
            {
                var proj = Matrix4x4.Perspective(45f, 4f / 3f, 0.3f, 1000f);
                GfxStream.Camera(Matrix4x4.identity, proj, GfxStream.CameraProperties, 0.3f, 1000f, hasClipPlanes: true);
                var camState = GfxStream.Current;

                // Simulate a nested immediate blit overriding matrices, then restoring via RestoreCamera.
                GfxStream.Camera(Matrix4x4.identity, Matrix4x4.Ortho(0f, 1f, 0f, 1f, -1f, 1f));
                int startRestore = GfxStream.RecordedLength;
                GfxStream.RestoreCamera(camState);
                byte[] restored = GfxStream.CopyForTests(startRestore);
                Assert.Equal(1 + 64 + 64 + 4 + 8, restored.Length);
                Assert.NotEqual(0u, BitConverter.ToUInt32(restored, 1 + 64 + 64) & GfxStream.CameraClipPlanes);
                Assert.Equal(0.3f, BitConverter.ToSingle(restored, 1 + 64 + 64 + 4));
                Assert.Equal(1000f, BitConverter.ToSingle(restored, 1 + 64 + 64 + 8));

                // CommandBuffer.SetViewMatrix leaves projection unchanged and preserves exact clip planes.
                using var cmd = new CommandBuffer();
                cmd.SetViewMatrix(Matrix4x4.Translate(new Vector3(1f, 2f, 3f)));
                int startView = GfxStream.RecordedLength;
                cmd.ExecuteIn(new CommandBuffer.Context());
                byte[] afterView = GfxStream.CopyForTests(startView);
                Assert.Equal(1 + 64 + 64 + 4 + 8, afterView.Length);
                Assert.NotEqual(0u, BitConverter.ToUInt32(afterView, 1 + 64 + 64) & GfxStream.CameraClipPlanes);
                Assert.Equal(0.3f, BitConverter.ToSingle(afterView, 1 + 64 + 64 + 4));
                Assert.Equal(1000f, BitConverter.ToSingle(afterView, 1 + 64 + 64 + 8));
            }
            finally { GfxStream.Restore(saved); GfxStream.Flush(); }
        }

        [Fact]
        public void ClassifyVertexLitDistinguishesPureAndMixedLitAlwaysPasses()
        {
            static ShaderPassInfo MakeInfo(params (string LightMode, bool Lighting)[] passes)
            {
                var info = new ShaderPassInfo { Found = true };
                foreach (var (mode, lighting) in passes)
                {
                    var tags = new Dictionary<string, string>();
                    if (mode != null) tags["LightMode"] = mode;
                    info.Passes.Add(("", tags));
                    info.Lighting.Add(lighting);
                }
                return info;
            }

            Assert.Equal(FrameBuilder.VertexLitKind.None, FrameBuilder.ClassifyVertexLit(MakeInfo(("ForwardBase", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.None, FrameBuilder.ClassifyVertexLit(MakeInfo(("forwardbase", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.OnlyVertexLit, FrameBuilder.ClassifyVertexLit(MakeInfo(("Vertex", true))));
            Assert.Equal(FrameBuilder.VertexLitKind.OnlyVertexLit, FrameBuilder.ClassifyVertexLit(MakeInfo(("vertex", true))));
            Assert.Equal(FrameBuilder.VertexLitKind.OnlyVertexLit, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true))));
            Assert.Equal(FrameBuilder.VertexLitKind.MixedLitAlways, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true), ("ForwardBase", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.MixedLitAlways, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true), ("forwardbase", false), ("forwardadd", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.MixedLitAlways, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true), ("forwardadd", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.None, FrameBuilder.ClassifyVertexLit(MakeInfo((null, false), ("ForwardBase", false))));
        }

        [Fact]
        public void MixedLitAlwaysLowercaseShaderEmitsVertexLitForwardBaseAndForwardAddDraws()
        {
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var savedStream = GfxStream.Current;
            var camGo = new GameObject("mixed draw cam");
            var dirGo = new GameObject("mixed draw sun");
            var pointGo = new GameObject("mixed draw point");
            var meshGo = new GameObject("mixed draw mesh");
            Shader shader = null;
            Material mat = null;
            try
            {
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{},\"passes\":["
                    + "{\"name\":\"\",\"tags\":{},\"lighting\":true},"
                    + "{\"name\":\"\",\"tags\":{\"LightMode\":\"forwardbase\"},\"lighting\":false},"
                    + "{\"name\":\"\",\"tags\":{\"LightMode\":\"forwardadd\"},\"lighting\":false}"
                    + "]}";

                shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/MixedLowercaseLitAlways\" { SubShader { Pass {} } }");
                mat = new Material(shader);
                var cam = camGo.AddComponent<Camera>();
                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                dir.color = Color.white;
                dir.intensity = 1f;
                var point = pointGo.AddComponent<Light>();
                point.type = LightType.Point;
                point.renderMode = LightRenderMode.ForcePixel;
                point.color = Color.red;
                point.intensity = 2f;
                point.range = 10f;
                pointGo.transform.position = new Vector3(0f, 1f, 0f);
                var renderer = meshGo.AddComponent<MeshRenderer>();

                ForwardLights.BeginCamera(cam);
                _ = ShaderPassInfo.Of(shader);
                _ = mat.Sync(profileDraw: false);
                var item = new FrameBuilder.DrawItem
                {
                    Mesh = 42,
                    Submesh = 0,
                    Material = mat,
                    Renderer = renderer,
                    Model = Matrix4x4.identity,
                    Bounds = new Bounds(Vector3.zero, Vector3.one),
                    Queue = 2000,
                };
                GfxStream.Flush();
                int start = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(item, Matrix4x4.identity);
                byte[] stream = GfxStream.CopyForTests(start);

                var nameTable = new Dictionary<uint, string> { [0] = "" };
                var draws = ParseDraws(stream, nameTable);
                Assert.Equal(3, draws.Count);
                Assert.Equal(0, draws[0].Pass);
                Assert.Contains("unity_LightPosition", draws[0].Props);
                Assert.Contains("unity_LightColor", draws[0].Props);
                Assert.Equal(1, draws[1].Pass);
                Assert.DoesNotContain("unity_LightPosition", draws[1].Props);
                Assert.DoesNotContain("unity_LightColor", draws[1].Props);
                Assert.Equal(2, draws[2].Pass);
                Assert.Contains("_LightColor0", draws[2].Props);

                // Sequential draws reuse static Vector4[] buffers in ForwardLights, yet each draw
                // must serialize its own light colors directly into GfxStream without aliasing.
                dir.color = Color.blue;
                ForwardLights.BeginCamera(cam);
                int startSecond = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(item, Matrix4x4.identity);
                byte[] streamSecond = GfxStream.CopyForTests(startSecond);
                var secondDraws = ParseDraws(streamSecond, nameTable);
                Assert.Equal(3, secondDraws.Count);
                Assert.Equal(1f, draws[0].FirstVector4["unity_LightColor"].x, 3);
                Assert.Equal(1f, draws[0].FirstVector4["unity_LightColor"].y, 3);
                Assert.Equal(0f, secondDraws[0].FirstVector4["unity_LightColor"].x, 3);
                Assert.Equal(1f, secondDraws[0].FirstVector4["unity_LightColor"].z, 3);
            }
            finally
            {
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                if (mat != null) Object.DestroyImmediate(mat);
                if (shader != null) Object.DestroyImmediate(shader);
                Object.DestroyImmediate(meshGo);
                Object.DestroyImmediate(pointGo);
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(camGo);
            }
        }

        sealed class CallbackCameraMutator : MonoBehaviour
        {
            internal Camera TargetCamera;
            internal int Mode; // 0 = off, 1 = OnPreCull, 2 = OnWillRenderObject, 3 = OnPreRender
            internal int Calls;

            void Mutate()
            {
                if (TargetCamera == null) return;
                Calls++;
                TargetCamera.fieldOfView = 30f;
                TargetCamera.layerCullDistances[0] = 1f;
                TargetCamera.cullingMask &= ~(1 << 8);
            }

            void OnPreCull() { if (Mode == 1) Mutate(); }
            void OnWillRenderObject() { if (Mode == 2) Mutate(); }
            void OnPreRender() { if (Mode == 3) Mutate(); }
        }

        [Fact]
        public void CameraRenderKeepsDrawsQueuedMeshesAndShadowCastersAlignedAcrossCallbacks()
        {
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            var prevCollectorMode = GraphicsSettings.GetShaderMode(BuiltinShaderType.ScreenSpaceShadows);
            var prevCollectorShader = GraphicsSettings.GetCustomShader(BuiltinShaderType.ScreenSpaceShadows);
            var prevDepthMode = GraphicsSettings.GetShaderMode(BuiltinShaderType.DepthNormals);
            var savedStream = GfxStream.Current;

            var camGo = new GameObject("render cb cam");
            var dirGo = new GameObject("render cb sun");
            var frustumGo = new GameObject("render cb frustum");
            var layerGo = new GameObject("render cb layer8");
            var lodGo = new GameObject("render cb lod");
            var lodChild0 = new GameObject("render cb lod0");
            var lodChild1 = new GameObject("render cb lod1");
            Mesh mesh = null;
            Mesh queuedMesh = null;
            Shader shader = null;
            Material mat = null;
            RenderTexture rt = null;
            try
            {
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":false},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";

                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 50f;

                static Mesh MakeTriMesh()
                {
                    var m = new Mesh();
                    m.vertices = new[] { new Vector3(-0.5f, -0.5f, 0f), new Vector3(0.5f, -0.5f, 0f), new Vector3(0f, 0.5f, 0f) };
                    m.triangles = new[] { 0, 1, 2 };
                    m.RecalculateBounds();
                    return m;
                }

                mesh = MakeTriMesh();
                queuedMesh = MakeTriMesh();
                ulong queuedMeshHandle = queuedMesh.Sync();
                shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/CallbackRenderSnap\" { SubShader { Pass {} } }");
                mat = new Material(shader);
                GraphicsSettings.SetCustomShader(BuiltinShaderType.ScreenSpaceShadows, shader);
                GraphicsSettings.SetShaderMode(BuiltinShaderType.ScreenSpaceShadows, BuiltinShaderMode.UseCustom);

                MeshRenderer AddCaster(GameObject target, Vector3 pos)
                {
                    target.transform.position = pos;
                    target.AddComponent<MeshFilter>().sharedMesh = mesh;
                    var r = target.AddComponent<MeshRenderer>();
                    r.sharedMaterial = mat;
                    r.shadowCastingMode = ShadowCastingMode.On;
                    return r;
                }

                // At (4, 0, 5), angle from +Z is ~38.7°: inside 90° FOV, outside 30° FOV and beyond distance 1.
                var frustumCaster = AddCaster(frustumGo, new Vector3(4f, 0f, 5f));

                // Layer 8 mesh centered at (0, 0, 5), carrying the OnWillRenderObject mutator.
                layerGo.layer = 8;
                var layerCaster = AddCaster(layerGo, new Vector3(0f, 0f, 5f));
                var willMutator = layerGo.AddComponent<CallbackCameraMutator>();

                // LOD group at z = 5, size = 1: at 90° FOV -> LOD1; at 30° FOV -> LOD0.
                lodGo.transform.position = new Vector3(0f, 0f, 5f);
                lodChild0.transform.SetParent(lodGo.transform, false);
                lodChild1.transform.SetParent(lodGo.transform, false);
                var lod0Renderer = AddCaster(lodChild0, new Vector3(0f, 0f, 5f));
                var lod1Renderer = AddCaster(lodChild1, new Vector3(0f, 0f, 5f));
                var lodGroup = lodGo.AddComponent<LODGroup>();
                lodGroup.size = 1f;
                lodGroup.SetLODs(new[]
                {
                    new LOD(0.25f, new Renderer[] { lod0Renderer }),
                    new LOD(0.05f, new Renderer[] { lod1Renderer }),
                });

                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                dir.shadows = LightShadows.Hard;
                dir.shadowStrength = 1f;
                dirGo.transform.rotation = Quaternion.Euler(45f, 180f, 0f);

                rt = new RenderTexture(32, 32, 24, RenderTextureFormat.ARGB32);
                rt.Create();
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rt;
                cam.aspect = 1f;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                camGo.transform.position = Vector3.zero;
                camGo.transform.rotation = Quaternion.identity;
                var camMutator = camGo.AddComponent<CallbackCameraMutator>();
                camMutator.TargetCamera = cam;
                willMutator.TargetCamera = cam;

                void ResetCamera()
                {
                    cam.fieldOfView = 90f;
                    cam.cullingMask = ~0;
                    cam.layerCullDistances[0] = 0f;
                    camMutator.Mode = 0;
                    camMutator.Calls = 0;
                    willMutator.Mode = 0;
                    willMutator.Calls = 0;
                    Graphics.DrawMesh(queuedMesh, Matrix4x4.Translate(new Vector3(0f, -1f, 5f)), mat, 8, cam);
                }

                // Case 1: OnWillRenderObject narrows FOV 90°->30°, edits layerCullDistances[0]=1f
                // in-place, and clears layer 8. Camera.Render() must keep the pre-cull 90° state for
                // registered draws, queued Graphics.DrawMesh draws, LOD selection, and shadow casters.
                ResetCamera();
                willMutator.Mode = 2;
                cam.Render();
                Assert.True(willMutator.Calls > 0);
                Assert.Equal(30f, cam.fieldOfView);
                Assert.Equal(1f, cam.layerCullDistances[0]);
                Assert.Equal(0, cam.cullingMask & (1 << 8));

                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => d.Mesh == queuedMeshHandle);
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, lod1Renderer));
                Assert.DoesNotContain(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, lod0Renderer));

                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => d.Mesh == queuedMeshHandle);
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, lod1Renderer));
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, lod0Renderer));

                // Case 2: OnPreRender applies the same mutations — Camera.Render() still keeps the
                // pre-cull 90° state across draws, queued meshes, and shadow casters.
                ResetCamera();
                camMutator.Mode = 3;
                cam.Render();
                Assert.True(camMutator.Calls > 0);
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.Contains(FrameBuilder.CollectedItemsForTests, d => d.Mesh == queuedMeshHandle);
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => d.Mesh == queuedMeshHandle);

                // Control (OnPreCull): applying the same mutations in OnPreCull takes effect on the
                // current Camera.Render(), dropping layer 8 (registered + queued) and the edge caster.
                ResetCamera();
                camMutator.Mode = 1;
                cam.Render();
                Assert.True(camMutator.Calls > 0);
                Assert.DoesNotContain(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.DoesNotContain(FrameBuilder.CollectedItemsForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.DoesNotContain(FrameBuilder.CollectedItemsForTests, d => d.Mesh == queuedMeshHandle);
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, frustumCaster));
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, layerCaster));
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => d.Mesh == queuedMeshHandle);
            }
            finally
            {
                FrameBuilder.CollectedItemsForTests.Clear();
                FrameBuilder.CollectedCastersForTests.Clear();
                GraphicsSettings.SetShaderMode(BuiltinShaderType.ScreenSpaceShadows, prevCollectorMode);
                GraphicsSettings.SetCustomShader(BuiltinShaderType.ScreenSpaceShadows, prevCollectorShader);
                GraphicsSettings.SetShaderMode(BuiltinShaderType.DepthNormals, prevDepthMode);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                if (rt != null) Object.DestroyImmediate(rt);
                if (mat != null) Object.DestroyImmediate(mat);
                if (shader != null) Object.DestroyImmediate(shader);
                if (queuedMesh != null) Object.DestroyImmediate(queuedMesh);
                if (mesh != null) Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(lodChild1);
                Object.DestroyImmediate(lodChild0);
                Object.DestroyImmediate(lodGo);
                Object.DestroyImmediate(layerGo);
                Object.DestroyImmediate(frustumGo);
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void EmptyVector4ArraySerializesAtExactBufferBoundaryWithoutThrowing()
        {
            var savedStream = GfxStream.Current;
            try
            {
                int propId = Shader.PropertyToID("_EmptyVec4Control");
                var props = new Dictionary<int, object> { [propId] = Array.Empty<Vector4>() };

                // Measure the exact wire size of a single Draw carrying one empty Vector4[] property.
                GfxStream.Flush();
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                int drawBytes = GfxStream.RecordedLength;

                // Pad the stream so the empty Vector4[] header ends at exact BufferCapacityForTests.
                GfxStream.Flush();
                int capacity = GfxStream.BufferCapacityForTests;
                int targetPad = capacity - drawBytes;
                Assert.True(targetPad >= 24);
                int padSeq = 0;
                while (GfxStream.RecordedLength < targetPad)
                {
                    int remaining = targetPad - GfxStream.RecordedLength;
                    // Fresh keyword writes DefineStringOp (9 + kwLen) + KeywordOp (6) = kwLen + 15 bytes.
                    int kwLen = remaining > 96 ? 60 : remaining - 15;
                    if (remaining > 96 && remaining - (kwLen + 15) < 24) kwLen = remaining - 39;
                    string prefix = $"p{padSeq++}_";
                    if (kwLen < prefix.Length) throw new InvalidOperationException($"Unexpected pad remainder {remaining}");
                    GfxStream.Keyword(prefix + new string('k', kwLen - prefix.Length), true);
                }
                Assert.Equal(targetPad, GfxStream.RecordedLength);

                int drawStart = GfxStream.RecordedLength;
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                Assert.Equal(capacity, GfxStream.RecordedLength);
                Assert.Equal(capacity, GfxStream.BufferCapacityForTests);

                byte[] stream = GfxStream.CopyForTests(drawStart);
                var draws = ParseDraws(stream);
                Assert.Single(draws);
                Assert.Contains("_EmptyVec4Control", draws[0].Props);
            }
            finally
            {
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
            }
        }

        static List<(int Pass, HashSet<string> Props, Dictionary<string, Vector4> FirstVector4)> ParseDraws(
            byte[] stream, Dictionary<uint, string> nameTable = null)
        {
            nameTable ??= new Dictionary<uint, string> { [0] = "" };
            var result = new List<(int, HashSet<string>, Dictionary<string, Vector4>)>();
            int pos = 0;
            while (pos < stream.Length)
            {
                byte op = stream[pos++];
                if (op == 44) // DefineStringOp: u32 id + u32 len + utf8
                {
                    uint id = BitConverter.ToUInt32(stream, pos);
                    int len = BitConverter.ToInt32(stream, pos + 4);
                    pos += 8;
                    nameTable[id] = System.Text.Encoding.UTF8.GetString(stream, pos, len);
                    pos += len;
                    continue;
                }
                if (op == 8) // KeywordOp: u32 id + u8 on
                {
                    pos += 5;
                    continue;
                }
                if (op == 9) // DrawOp
                {
                    pos += 8 + 4 + 8; // mesh, submesh, material
                    int pass = BitConverter.ToInt32(stream, pos);
                    pos += 4;
                    pos += 64 + 16 + 8 + 1 + 16; // model, color, mainTex, flags, clip
                    uint count = BitConverter.ToUInt32(stream, pos);
                    pos += 4;
                    var props = new HashSet<string>();
                    var firstVec4 = new Dictionary<string, Vector4>();
                    for (uint p = 0; p < count; p++)
                    {
                        uint nameId = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        string name = nameTable[nameId];
                        props.Add(name);
                        byte kind = stream[pos++];
                        switch (kind)
                        {
                            case GfxStream.FloatKind: pos += 4; break;
                            case GfxStream.VectorKind: pos += 16; break;
                            case GfxStream.TextureKind: pos += 8 + 16; break;
                            case GfxStream.IntKind: pos += 4; break;
                            case GfxStream.MatrixKind: pos += 64; break;
                            case GfxStream.BufferKind: pos += 8; break;
                            case GfxStream.ArrayKind:
                                int comps = BitConverter.ToInt32(stream, pos);
                                pos += 4;
                                int floats = BitConverter.ToInt32(stream, pos);
                                pos += 4;
                                if (comps == 4 && floats >= 4)
                                    firstVec4[name] = new Vector4(
                                        BitConverter.ToSingle(stream, pos),
                                        BitConverter.ToSingle(stream, pos + 4),
                                        BitConverter.ToSingle(stream, pos + 8),
                                        BitConverter.ToSingle(stream, pos + 12));
                                pos += floats * 4;
                                break;
                            case GfxStream.SharedArrayKind:
                                pos += 8; // id + components
                                int sfloats = BitConverter.ToInt32(stream, pos);
                                pos += 4 + sfloats * 4;
                                break;
                            case GfxStream.ArrayRefKind: pos += 4; break;
                            default:
                                throw new InvalidOperationException($"Unexpected property kind {kind}");
                        }
                    }
                    result.Add((pass, props, firstVec4));
                    continue;
                }
                throw new InvalidOperationException($"Unexpected GfxStream op {op} at {pos - 1}");
            }
            return result;
        }

        [Fact]
        public void NoScreenspaceShadowsForcesSingleCascadeAndSkipsShadowDepth()
        {
            var definesField = typeof(GraphicsSettings).GetField("s_PlatformDefines", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
            var savedDefines = definesField.GetValue(null);
            int savedCascades = QualitySettings.shadowCascades;
            var savedShadows = QualitySettings.shadows;
            float savedDistance = QualitySettings.shadowDistance;
            var camGo = new GameObject("no-sss-cam");
            var lightGo = new GameObject("no-sss-sun");
            try
            {
                QualitySettings.shadowCascades = 4;
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 60f;
                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Soft;
                var ctx = FrameBuilder.ContextOf(cam);

                // Control: with screen-space shadows enabled, perspective uses 4 cascades and needs CameraDepth.
                GraphicsSettings.SetPlatformShaderDefines(Array.Empty<string>());
                Assert.True(GraphicsSettings.UsesScreenSpaceShadows);
                Assert.Equal(4, FrameBuilder.BuiltinShadowCascades(false));
                Assert.True(FrameBuilder.NeedsShadowDepth(ctx));

                // With UNITY_NO_SCREENSPACE_SHADOWS, cascades clamp to 1 and forward shadows skip CameraDepth.
                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                Assert.False(GraphicsSettings.UsesScreenSpaceShadows);
                Assert.Equal(1, FrameBuilder.BuiltinShadowCascades(false));
                Assert.Equal(1, FrameBuilder.BuiltinShadowCascades(true));
                Assert.False(FrameBuilder.NeedsShadowDepth(ctx));
            }
            finally
            {
                definesField.SetValue(null, savedDefines);
                QualitySettings.shadowCascades = savedCascades;
                QualitySettings.shadows = savedShadows;
                QualitySettings.shadowDistance = savedDistance;
                Object.DestroyImmediate(lightGo);
                Object.DestroyImmediate(camGo);
            }
        }

        static Dictionary<string, (Vector4 Vec, float[] Array, ulong Tex)> ParseShadowGlobals(byte[] stream)
        {
            var names = new Dictionary<uint, string> { [0] = "" };
            var globals = new Dictionary<string, (Vector4 Vec, float[] Array, ulong Tex)>();
            int pos = 0;
            while (pos < stream.Length)
            {
                byte op = stream[pos++];
                switch (op)
                {
                    case 3: pos += 24; break; // SetTargetOp
                    case 4: pos += 25; break; // ClearOp
                    case 5: pos += 16; break; // ViewportOp
                    case 6: // CameraOp
                    {
                        uint flags = BitConverter.ToUInt32(stream, pos + 128);
                        pos += 132 + ((flags & GfxStream.CameraClipPlanes) != 0 ? 8 : 0);
                        break;
                    }
                    case 7: // GlobalOp
                    {
                        uint nameId = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        string name = names.TryGetValue(nameId, out var s) ? s : "";
                        byte kind = stream[pos++];
                        switch (kind)
                        {
                            case GfxStream.FloatKind:
                            case GfxStream.IntKind:
                            case GfxStream.ArrayRefKind:
                                pos += 4;
                                break;
                            case GfxStream.VectorKind:
                            {
                                var v = new Vector4(
                                    BitConverter.ToSingle(stream, pos),
                                    BitConverter.ToSingle(stream, pos + 4),
                                    BitConverter.ToSingle(stream, pos + 8),
                                    BitConverter.ToSingle(stream, pos + 12));
                                globals[name] = (v, null, 0);
                                pos += 16;
                                break;
                            }
                            case GfxStream.MatrixKind:
                                pos += 64;
                                break;
                            case GfxStream.TextureKind:
                            {
                                ulong h = BitConverter.ToUInt64(stream, pos);
                                globals[name] = (default, null, h);
                                pos += 24;
                                break;
                            }
                            case GfxStream.ImageKind:
                                pos += 12;
                                break;
                            case GfxStream.BufferKind:
                                pos += 8;
                                break;
                            case GfxStream.ArrayKind:
                            {
                                pos += 4; // components
                                int floats = BitConverter.ToInt32(stream, pos);
                                pos += 4;
                                var arr = new float[floats];
                                for (int i = 0; i < floats; i++) arr[i] = BitConverter.ToSingle(stream, pos + i * 4);
                                globals[name] = (default, arr, 0);
                                pos += floats * 4;
                                break;
                            }
                            case GfxStream.SharedArrayKind:
                            {
                                int floats = BitConverter.ToInt32(stream, pos + 8);
                                pos += 12 + floats * 4;
                                break;
                            }
                            default:
                                throw new InvalidOperationException($"Unexpected global kind {kind}");
                        }
                        break;
                    }
                    case 8: pos += 5; break; // KeywordOp
                    case 9: // DrawOp
                    {
                        pos += 8 + 4 + 8 + 4 + 64 + 16 + 8 + 1 + 16;
                        uint count = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        for (uint p = 0; p < count; p++)
                        {
                            pos += 4; // nameId
                            byte kind = stream[pos++];
                            switch (kind)
                            {
                                case GfxStream.FloatKind:
                                case GfxStream.IntKind:
                                case GfxStream.ArrayRefKind: pos += 4; break;
                                case GfxStream.VectorKind: pos += 16; break;
                                case GfxStream.TextureKind: pos += 24; break;
                                case GfxStream.MatrixKind: pos += 64; break;
                                case GfxStream.BufferKind: pos += 8; break;
                                case GfxStream.ImageKind: pos += 12; break;
                                case GfxStream.ArrayKind:
                                {
                                    int floats = BitConverter.ToInt32(stream, pos + 4);
                                    pos += 8 + floats * 4;
                                    break;
                                }
                                case GfxStream.SharedArrayKind:
                                {
                                    int floats = BitConverter.ToInt32(stream, pos + 8);
                                    pos += 12 + floats * 4;
                                    break;
                                }
                                default:
                                    throw new InvalidOperationException($"Unexpected draw property kind {kind}");
                            }
                        }
                        break;
                    }
                    case 17: pos += 8; break; // DepthBiasOp
                    case 44: // DefineStringOp
                    {
                        uint id = BitConverter.ToUInt32(stream, pos);
                        int len = BitConverter.ToInt32(stream, pos + 4);
                        pos += 8;
                        names[id] = System.Text.Encoding.UTF8.GetString(stream, pos, len);
                        pos += len;
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unexpected GfxStream op {op} at {pos - 1}");
                }
            }
            return globals;
        }

        static readonly List<byte[]> s_FlushedChunks = new List<byte[]>();

        [UnmanagedCallersOnly]
        static void CaptureFlushedCommands(byte* commands, long length)
        {
            if (length <= 0) return;
            var chunk = new byte[length];
            Marshal.Copy((IntPtr)commands, chunk, 0, (int)length);
            s_FlushedChunks.Add(chunk);
        }

        static Dictionary<string, (Vector4 Vec, float[] Array, ulong Tex)> CaptureShadowGlobals(Action render)
        {
            const BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;
            var apiField = typeof(Native).GetField("s_Api", PrivateStatic);
            var readyField = typeof(Native).GetField("s_Ready", PrivateStatic);
            var prevApi = apiField.GetValue(null);
            var prevReady = readyField.GetValue(null);
            try
            {
                GfxStream.Flush();
                s_FlushedChunks.Clear();
                var api = new NativeApi { Version = NativeApi.CurrentVersion, SubmitCommands = &CaptureFlushedCommands };
                Native.Initialize(&api);
                render();
                var merged = new Dictionary<string, (Vector4 Vec, float[] Array, ulong Tex)>();
                foreach (var chunk in s_FlushedChunks)
                    foreach (var kv in ParseShadowGlobals(chunk))
                        merged[kv.Key] = kv.Value;
                foreach (var kv in ParseShadowGlobals(GfxStream.CopyForTests(0)))
                    merged[kv.Key] = kv.Value;
                return merged;
            }
            finally
            {
                s_FlushedChunks.Clear();
                readyField.SetValue(null, prevReady);
                apiField.SetValue(null, prevApi);
            }
        }

        [Fact]
        public void DirectDirectionalShadowBindsDepthMapDirectlyAndSkipsCollector()
        {
            var definesField = typeof(GraphicsSettings).GetField("s_PlatformDefines", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
            var savedDefines = definesField.GetValue(null);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            int savedCascades = QualitySettings.shadowCascades;
            var savedShadows = QualitySettings.shadows;
            float savedDistance = QualitySettings.shadowDistance;
            var savedStream = GfxStream.Current;

            var camGo = new GameObject("direct-shadow-cam");
            var mainGo = new GameObject("direct-shadow-main");
            var extraGo = new GameObject("direct-shadow-extra");
            var spotGo = new GameObject("direct-shadow-spot");
            var beforeShadowCb = new CommandBuffer { name = "before-shadow" };
            var afterShadowCb = new CommandBuffer { name = "after-shadow" };
            var beforeMaskCb = new CommandBuffer { name = "before-mask" };
            var afterMaskCb = new CommandBuffer { name = "after-mask" };
            try
            {
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":false},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";

                QualitySettings.shadowCascades = 4;
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 60f;

                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                cam.aspect = 1f;
                camGo.transform.position = new Vector3(0f, 5f, -10f);
                camGo.transform.LookAt(Vector3.zero);
                var ctx = FrameBuilder.ContextOf(cam);

                var main = mainGo.AddComponent<Light>();
                main.type = LightType.Directional;
                main.shadows = LightShadows.Soft;
                main.shadowStrength = 0.5f;
                main.shadowNormalBias = 0.4f;
                main.intensity = 1f;
                mainGo.transform.rotation = Quaternion.Euler(50f, -130f, 0f);

                // Track which LightEvents run by setting distinct global floats from each CommandBuffer.
                int beforeShadowId = Shader.PropertyToID("_ProbeBeforeShadow");
                int afterShadowId = Shader.PropertyToID("_ProbeAfterShadow");
                int beforeMaskId = Shader.PropertyToID("_ProbeBeforeMask");
                int afterMaskId = Shader.PropertyToID("_ProbeAfterMask");
                beforeShadowCb.SetGlobalFloat(beforeShadowId, 1f);
                afterShadowCb.SetGlobalFloat(afterShadowId, 1f);
                beforeMaskCb.SetGlobalFloat(beforeMaskId, 1f);
                afterMaskCb.SetGlobalFloat(afterMaskId, 1f);
                main.AddCommandBuffer(LightEvent.BeforeShadowMap, beforeShadowCb);
                main.AddCommandBuffer(LightEvent.AfterShadowMap, afterShadowCb);
                main.AddCommandBuffer(LightEvent.BeforeScreenspaceMask, beforeMaskCb);
                main.AddCommandBuffer(LightEvent.AfterScreenspaceMask, afterMaskCb);

                var extra = extraGo.AddComponent<Light>();
                extra.type = LightType.Directional;
                extra.shadows = LightShadows.Hard;
                extra.shadowStrength = 0.7f;
                extra.intensity = 0.5f;
                extraGo.transform.rotation = Quaternion.Euler(35f, 45f, 0f);

                var spot = spotGo.AddComponent<Light>();
                spot.type = LightType.Spot;
                spot.shadows = LightShadows.Soft;
                spot.shadowStrength = 0.8f;
                spot.range = 10f;
                spot.spotAngle = 45f;
                spot.shadowCustomResolution = 256;
                spotGo.transform.position = new Vector3(0f, 3f, -2f);
                spotGo.transform.LookAt(Vector3.zero);
                spot.enabled = false;

                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });

                // 1. Soft directional shadow in forward rendering binds depth map directly (Bilinear, Clamp, CompareDepths)
                //    with 1x normalBias, emits direct shadow globals, and skips the screen-space collector.
                ForwardLights.BeginCamera(cam);
                var softDirectGlobals = CaptureShadowGlobals(() => FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false));
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                var softDirect = FrameBuilder.ScreenShadowMaskForTests;
                Assert.NotNull(softDirect);
                Assert.Equal(GraphicsFormat.None, softDirect.graphicsFormat);
                Assert.Equal(ShadowSamplingMode.CompareDepths, softDirect.descriptor.shadowSamplingMode);
                Assert.Equal(FilterMode.Bilinear, softDirect.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, softDirect.wrapMode);
                Assert.Equal(1f, Shader.GetGlobalFloat(beforeShadowId));
                Assert.Equal(1f, Shader.GetGlobalFloat(afterShadowId));
                Assert.Equal(0f, Shader.GetGlobalFloat(beforeMaskId));
                Assert.Equal(0f, Shader.GetGlobalFloat(afterMaskId));
                Assert.True(softDirectGlobals.ContainsKey("unity_WorldToShadow"));
                Assert.Equal(64, softDirectGlobals["unity_WorldToShadow"].Array.Length);
                Assert.True(softDirectGlobals.ContainsKey("_LightShadowData"));
                Assert.Equal(0.5f, softDirectGlobals["_LightShadowData"].Vec.x, 4);
                Assert.True(softDirectGlobals.ContainsKey("unity_ShadowFadeCenterAndType"));
                Assert.True(softDirectGlobals.ContainsKey("_ShadowOffsets"));
                Assert.Equal(16, softDirectGlobals["_ShadowOffsets"].Array.Length);
                Assert.True(softDirectGlobals.ContainsKey("unity_LightShadowBias"));
                float directSoftNormalBias = softDirectGlobals["unity_LightShadowBias"].Vec.z;
                Assert.True(directSoftNormalBias > 0f);

                // Additional directional light receives depth map + unity_WorldToShadow in ForwardAdd properties.
                var addProps = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(extra, true, addProps, out var addKw, out var addSoftKw);
                Assert.Equal("SHADOWS_SCREEN", addKw);
                Assert.Null(addSoftKw);
                var extraMap = Assert.IsType<RenderTexture>(addProps[Shader.PropertyToID("_ShadowMapTexture")]);
                Assert.Equal(GraphicsFormat.None, extraMap.graphicsFormat);
                Assert.Equal(ShadowSamplingMode.CompareDepths, extraMap.descriptor.shadowSamplingMode);
                Assert.Equal(FilterMode.Point, extraMap.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, extraMap.wrapMode);
                var extraMats = Assert.IsType<Matrix4x4[]>(addProps[Shader.PropertyToID("unity_WorldToShadow")]);
                Assert.Equal(4, extraMats.Length);
                Assert.NotEqual(Matrix4x4.identity, extraMats[0]);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 2. Hard directional shadow control in direct mode uses PointShadow pool bucket (Point, Clamp)
                //    with the same 1x normalBias as direct soft shadows, and never contaminates a same-size Bilinear spot map.
                main.shadows = LightShadows.Hard;
                main.shadowCustomResolution = 256;
                extra.enabled = false;
                ForwardLights.BeginCamera(cam);
                var hardDirectGlobals = CaptureShadowGlobals(() => FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false));
                var hardDirect = FrameBuilder.ScreenShadowMaskForTests;
                Assert.NotNull(hardDirect);
                Assert.Equal(GraphicsFormat.None, hardDirect.graphicsFormat);
                Assert.Equal(FilterMode.Point, hardDirect.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, hardDirect.wrapMode);
                Assert.True(hardDirectGlobals.ContainsKey("unity_LightShadowBias"));
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // Pool contamination control: a 256x256 soft spot shadow map allocated right after releasing the
                // 256x256 Point hard directional shadow map must remain Bilinear (separate TemporaryUse.PointShadow bucket).
                main.shadows = LightShadows.None;
                spot.enabled = true;
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                var spotProps = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(spot, true, spotProps, out var spotKw, out var spotSoftKw);
                Assert.Equal("SHADOWS_DEPTH", spotKw);
                Assert.Equal("SHADOWS_SOFT", spotSoftKw);
                var spotMap = Assert.IsType<RenderTexture>(spotProps[Shader.PropertyToID("_ShadowMapTexture")]);
                Assert.NotSame(hardDirect, spotMap);
                Assert.Equal(FilterMode.Bilinear, spotMap.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, spotMap.wrapMode);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 3. Deferred control: even with UNITY_NO_SCREENSPACE_SHADOWS, deferred collects an ARGB32 screen-space mask,
                //    fires BeforeScreenspaceMask/AfterScreenspaceMask, and uses the 3.65x soft PCF normalBias.
                //    Use 1 cascade so the frustum texel matches direct mode for the 3.65x ratio check.
                //    Resolve the built-in collector shader before CaptureShadowGlobals toggles mock Native.IsReady.
                Assert.NotNull(Shader.Find("Hidden/Internal-ScreenSpaceShadows"));
                spot.enabled = false;
                QualitySettings.shadowCascades = 1;
                main.shadowCustomResolution = -1;
                main.shadows = LightShadows.Soft;
                Shader.SetGlobalFloat(beforeMaskId, 0f);
                Shader.SetGlobalFloat(afterMaskId, 0f);
                ForwardLights.BeginCamera(cam);
                var deferredGlobals = CaptureShadowGlobals(() => FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: true));
                var deferredMask = FrameBuilder.ScreenShadowMaskForTests;
                Assert.NotNull(deferredMask);
                Assert.NotEqual(GraphicsFormat.None, deferredMask.graphicsFormat);
                Assert.Equal(1f, Shader.GetGlobalFloat(beforeMaskId));
                Assert.Equal(1f, Shader.GetGlobalFloat(afterMaskId));
                float deferredSoftNormalBias = deferredGlobals["unity_LightShadowBias"].Vec.z;
                Assert.Equal(directSoftNormalBias * 3.65f, deferredSoftNormalBias, 4);
                FrameBuilder.ReleaseShadowTemporariesForTests();
            }
            finally
            {
                FrameBuilder.ReleaseShadowTemporariesForTests();
                definesField.SetValue(null, savedDefines);
                ShaderPassInfo.s_CallForTests = prevPassCall;
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                QualitySettings.shadowCascades = savedCascades;
                QualitySettings.shadows = savedShadows;
                QualitySettings.shadowDistance = savedDistance;
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                beforeShadowCb.Dispose();
                afterShadowCb.Dispose();
                beforeMaskCb.Dispose();
                afterMaskCb.Dispose();
                Object.DestroyImmediate(spotGo);
                Object.DestroyImmediate(extraGo);
                Object.DestroyImmediate(mainGo);
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void CloseFitDirectionalShadowSliceMatchesMeasuredUnity6000()
        {
            using var releasePin = TestRelease.Pin("6000.0.71f1");
            var camGo = new GameObject("closefit-slice-cam");
            var lightGo = new GameObject("closefit-slice-light");
            try
            {
                var cam = camGo.AddComponent<Camera>();
                cam.fieldOfView = 10f;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 1000f;
                cam.aspect = 540f / 960f;
                camGo.transform.position = new Vector3(0f, 15f, -3f);
                camGo.transform.LookAt(Vector3.zero);

                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                lightGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
                var lightToWorld = light.LocalToWorldNoScale;

                // Board (0,0,0) scale (2,0.1,2) + Rod (0,0.6,0) rot (0,35,0) scale (0.06,0.06,1.2)
                var boardBounds = new Bounds(Vector3.zero, new Vector3(2f, 0.1f, 2f));
                boardBounds.Encapsulate(new Vector3(-0.3688f, 0.57f, -0.5087f));
                boardBounds.Encapsulate(new Vector3(0.3688f, 0.63f, 0.5087f));

                // 1. Narrow FOV portrait single cascade: tight fit to receiver AABB vs StableFit control (~42x wider).
                var ctx = FrameBuilder.ContextOf(cam);
                Assert.True(CullingResults.DirectionalShadowSliceCloseFit(ctx, lightToWorld, 0, 1, new Vector3(1f, 0f, 0f),
                    1024, 100f, in boardBounds, out var closeView, out var closeProj, out float closeNear, 3f));
                Assert.Equal(0.3f, closeNear, 5);
                var closeW2s = FrameBuilder.BuiltinShadowTileTransform(1024, 1024, 1024, 0) * closeProj * closeView;

                // Measured Unity 6000.0.71f1 narrow_close_hard_540x960 w2s[0] (within 1e-4 across all 16 entries).
                AssertMatrixClose(new Matrix4x4(
                    new Vector4(0.373462081f, -0.162572473f, -0.009935151f, 0f),
                    new Vector4(-2.968e-8f, 0.272828907f, -0.023680504f, 0f),
                    new Vector4(0.215618417f, 0.281583756f, 0.017208181f, 0f),
                    new Vector4(0.497070313f, 0.422851563f, 0.970293164f, 1f)), closeW2s, 2e-4f);

                // Control: StableFit on the exact same narrow-FOV camera covers ~42x wider ortho span.
                Assert.True(CullingResults.DirectionalShadowSlice(ctx, lightToWorld, 0, 1, new Vector3(1f, 0f, 0f),
                    1024, 100f, out _, out var stableProj, out _, out _, nearPlaneOffset: 3f));
                float closeHalf = Mathf.Max(1f / closeProj.m00, 1f / closeProj.m11);
                float stableHalf = 1f / stableProj.m00;
                Assert.InRange(closeHalf, 1.15f, 1.25f);
                Assert.True(stableHalf > closeHalf * 35f, $"Expected StableFit half ({stableHalf}) >> CloseFit half ({closeHalf})");

                // 2. Non-square receiver AABB (1.5 x 0.1 x 0.3 board + rod): asymmetric ortho m00 != m11.
                var rectBounds = new Bounds(Vector3.zero, new Vector3(1.5f, 0.1f, 0.3f));
                rectBounds.Encapsulate(new Vector3(-0.3688f, 0.57f, -0.5087f));
                rectBounds.Encapsulate(new Vector3(0.3688f, 0.63f, 0.5087f));
                Assert.True(CullingResults.DirectionalShadowSliceCloseFit(ctx, lightToWorld, 0, 1, new Vector3(1f, 0f, 0f),
                    1024, 100f, in rectBounds, out var rectView, out var rectProj, out _, 3f));
                Assert.NotEqual(rectProj.m00, rectProj.m11);
                var rectW2s = FrameBuilder.BuiltinShadowTileTransform(1024, 1024, 1024, 0) * rectProj * rectView;
                AssertMatrixClose(new Matrix4x4(
                    new Vector4(0.474015534f, -0.224760324f, -0.010123524f, 0f),
                    new Vector4(-3.767e-8f, 0.377192497f, -0.024129491f, 0f),
                    new Vector4(0.273672998f, 0.389296263f, 0.017534452f, 0f),
                    new Vector4(0.498046905f, 0.393554717f, 0.979261637f, 1f)), rectW2s, 2e-4f);

                // 3. Multi-cascade CloseFit: empty near cascade returns false; populated cascade matches Unity 6000.0.71f1.
                cam.fieldOfView = 45f;
                cam.aspect = 1f;
                var wideCtx = FrameBuilder.ContextOf(cam);
                var wideBoard = new Bounds(Vector3.zero, new Vector3(30f, 0.1f, 30f));
                wideBoard.Encapsulate(new Vector3(-0.3688f, 0.57f, -0.5087f));
                wideBoard.Encapsulate(new Vector3(0.3688f, 0.63f, 0.5087f));
                var split2 = new Vector3(0.33333334f, 0f, 0f);
                Assert.False(CullingResults.DirectionalShadowSliceCloseFit(wideCtx, lightToWorld, 0, 2, split2,
                    256, 30f, in wideBoard, out _, out _, out _, 3f));
                Assert.True(CullingResults.DirectionalShadowSliceCloseFit(wideCtx, lightToWorld, 1, 2, split2,
                    256, 30f, in wideBoard, out var c2View, out var c2Proj, out float c2Near, 3f));
                Assert.Equal(10.2f, c2Near, 3);
                var c2W2s = FrameBuilder.BuiltinShadowTileTransform(512, 256, 256, 1) * c2Proj * c2View;
                AssertMatrixClose(new Matrix4x4(
                    new Vector4(0.023641592f, -0.027124990f, -0.007382527f, 0f),
                    new Vector4(-1.879e-9f, 0.045521122f, -0.017596306f, 0f),
                    new Vector4(0.013649479f, 0.046981856f, 0.012786907f, 0f),
                    new Vector4(0.73046875f, 0.46484378f, 0.843003392f, 1f)), c2W2s, 2e-4f);
            }
            finally
            {
                Object.DestroyImmediate(lightGo);
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void CloseFitBuiltinGlobalsAndReceiverControlsMatchMeasuredUnity6000()
        {
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            int savedCascades = QualitySettings.shadowCascades;
            var savedShadows = QualitySettings.shadows;
            var savedProjection = QualitySettings.shadowProjection;
            var savedRes = QualitySettings.shadowResolution;
            float savedDistance = QualitySettings.shadowDistance;
            float savedNearOffset = QualitySettings.shadowNearPlaneOffset;
            var savedStream = GfxStream.Current;

            var camGo = new GameObject("closefit-globals-cam");
            var lightGo = new GameObject("closefit-globals-light");
            var boardGo = new GameObject("closefit-board");
            var extraGo = new GameObject("closefit-extra");
            var cubeMesh = new Mesh();
            cubeMesh.vertices = new[]
            {
                new Vector3(-0.5f, -0.5f, -0.5f), new Vector3(0.5f, -0.5f, -0.5f),
                new Vector3(0.5f, 0.5f, -0.5f), new Vector3(-0.5f, 0.5f, -0.5f),
                new Vector3(-0.5f, -0.5f, 0.5f), new Vector3(0.5f, -0.5f, 0.5f),
                new Vector3(0.5f, 0.5f, 0.5f), new Vector3(-0.5f, 0.5f, 0.5f),
            };
            cubeMesh.triangles = new[] { 0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7 };
            cubeMesh.RecalculateBounds();
            var opaqueShader = UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestCloseFitOpaque\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }");
            var opaqueMat = new Material(opaqueShader) { renderQueue = 2000 };
            var transparentMat = new Material(opaqueShader) { renderQueue = 3000 };
            try
            {
                using var releasePin = TestRelease.Pin("6000.0.71f1");
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":false},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";
                Assert.NotNull(Shader.Find("Hidden/Internal-ScreenSpaceShadows"));

                var cam = camGo.AddComponent<Camera>();
                cam.fieldOfView = 10f;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 1000f;
                cam.aspect = 540f / 960f;
                camGo.transform.position = new Vector3(0f, 15f, -3f);
                camGo.transform.LookAt(Vector3.zero);

                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Hard;
                light.shadowBias = 0.05f;
                light.shadowNormalBias = 0.4f;
                light.shadowStrength = 1f;
                light.shadowResolution = LightShadowResolution.Medium;
                lightGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);

                boardGo.transform.position = Vector3.zero;
                boardGo.transform.localScale = new Vector3(2f, 0.1f, 2f);
                boardGo.AddComponent<MeshFilter>().sharedMesh = cubeMesh;
                var boardMr = boardGo.AddComponent<MeshRenderer>();
                boardMr.sharedMaterial = opaqueMat;
                boardMr.receiveShadows = true;

                extraGo.transform.position = new Vector3(1.2f, 0f, 0f);
                extraGo.transform.localScale = Vector3.one;
                extraGo.AddComponent<MeshFilter>().sharedMesh = cubeMesh;
                var extraMr = extraGo.AddComponent<MeshRenderer>();
                extraMr.sharedMaterial = opaqueMat;
                extraMr.receiveShadows = true;
                extraGo.SetActive(false);

                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowProjection = ShadowProjection.CloseFit;
                QualitySettings.shadowCascades = 1;
                QualitySettings.shadowDistance = 100f;
                QualitySettings.shadowNearPlaneOffset = 3f;
                QualitySettings.shadowResolution = ShadowResolution.Medium;

                (Dictionary<string, (Vector4 Vec, float[] Array, ulong Tex)> Globals, bool HasScreenShadows) RenderAndCapture(bool deferred = false)
                {
                    var ctx = FrameBuilder.ContextOf(cam);
                    FrameBuilder.CollectCameraItems(ctx);
                    ForwardLights.BeginCamera(cam);
                    bool hasScreenShadows = false;
                    var globals = CaptureShadowGlobals(() =>
                    {
                        FrameBuilder.RenderShadowsForTests(cam, ctx, 540, 960, deferred);
                        hasScreenShadows = FrameBuilder.HasScreenShadowsForTests;
                    });
                    FrameBuilder.ReleaseShadowTemporariesForTests();
                    return (globals, hasScreenShadows);
                }

                // 1. Baseline CloseFit globals: linear Z fade (0,0,0,0), data.w = -4, split sphere w = 1e18,
                //    unused splits padded by 1.01x, and tight normalBias (~0.00091).
                var (baseGlobals, baseHasShadows) = RenderAndCapture();
                Assert.True(baseHasShadows);
                Assert.Equal(Vector4.zero, baseGlobals["unity_ShadowFadeCenterAndType"].Vec);
                Assert.Equal(-4f, baseGlobals["_LightShadowData"].Vec.w, 4);
                Assert.Equal(1e18f, baseGlobals["unity_ShadowSplitSqRadii"].Vec.x);
                Assert.Equal(new Vector4(0.3f, 100f, 101f, 102.01f), baseGlobals["_LightSplitsNear"].Vec);
                Assert.Equal(new Vector4(100f, 101f, 102.01f, 103.0301f), baseGlobals["_LightSplitsFar"].Vec);
                float hardNormalBias = baseGlobals["unity_LightShadowBias"].Vec.z;
                Assert.InRange(hardNormalBias, 0.00085f, 0.00100f);

                // Soft screen-space shadows multiply normalBias by 3.65x.
                light.shadows = LightShadows.Soft;
                var (softGlobals, softHasShadows) = RenderAndCapture();
                Assert.True(softHasShadows);
                Assert.Equal(hardNormalBias * 3.65f, softGlobals["unity_LightShadowBias"].Vec.z, 5);
                light.shadows = LightShadows.Hard;

                // 2. Receiver controls: enabling an extra opaque receiver widens the fit; disabling
                //    receiveShadows, making it transparent (queue 3000), or moving it offscreen
                //    all restore the exact baseline normalBias & worldToShadow matrix.
                extraGo.SetActive(true);
                var (extraOnGlobals, _) = RenderAndCapture();
                Assert.True(extraOnGlobals["unity_LightShadowBias"].Vec.z > hardNormalBias * 1.05f,
                    "Visible opaque receiver must widen CloseFit bounds");

                extraMr.receiveShadows = false;
                var (extraNoRecv, _) = RenderAndCapture();
                Assert.Equal(hardNormalBias, extraNoRecv["unity_LightShadowBias"].Vec.z, 6);

                extraMr.receiveShadows = true;
                extraMr.shadowCastingMode = ShadowCastingMode.ShadowsOnly;
                var (extraShadowsOnly, _) = RenderAndCapture();
                Assert.Equal(hardNormalBias, extraShadowsOnly["unity_LightShadowBias"].Vec.z, 6);
                extraMr.shadowCastingMode = ShadowCastingMode.On;

                extraMr.sharedMaterial = transparentMat;
                var (extraTransp, _) = RenderAndCapture();
                Assert.Equal(hardNormalBias, extraTransp["unity_LightShadowBias"].Vec.z, 6);

                extraMr.sharedMaterial = opaqueMat;
                extraGo.transform.position = new Vector3(50f, 0f, 0f);
                var (extraOffscreen, _) = RenderAndCapture();
                Assert.Equal(hardNormalBias, extraOffscreen["unity_LightShadowBias"].Vec.z, 6);
                extraGo.SetActive(false);

                // 3. No opaque receivers at all: CloseFit skips shadows cleanly.
                boardMr.receiveShadows = false;
                var (_, noReceiversHasShadows) = RenderAndCapture();
                Assert.False(noReceiversHasShadows);
                boardMr.receiveShadows = true;

                // 4. Multi-cascade CloseFit with empty cascade 0 leaves w2s[0] row3=(0,0,0,1) and rows 0..2 zero.
                cam.fieldOfView = 45f;
                cam.aspect = 1f;
                boardGo.transform.localScale = new Vector3(30f, 0.1f, 30f);
                QualitySettings.shadowCascades = 2;
                QualitySettings.shadowDistance = 30f;
                var (c2Globals, c2HasShadows) = RenderAndCapture();
                Assert.True(c2HasShadows);
                var w2s = c2Globals["unity_WorldToShadow"].Array;
                for (int k = 0; k < 15; k++) Assert.Equal(0f, w2s[k]);
                Assert.Equal(1f, w2s[15]);
                Assert.NotEqual(0f, w2s[16]); // cascade 1 populated

                // 5. Controls: StableFit AND unmeasured release keep radial fade (w = 1) and data.w = -2.5.
                QualitySettings.shadowCascades = 1;
                QualitySettings.shadowProjection = ShadowProjection.StableFit;
                var (stableGlobals, stableHasShadows) = RenderAndCapture();
                Assert.True(stableHasShadows);
                Assert.Equal(1f, stableGlobals["unity_ShadowFadeCenterAndType"].Vec.w);
                Assert.Equal(-2.5f, stableGlobals["_LightShadowData"].Vec.w, 4);

                QualitySettings.shadowProjection = ShadowProjection.CloseFit;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var (unmeasuredGlobals, unmeasuredHasShadows) = RenderAndCapture();
                    Assert.True(unmeasuredHasShadows);
                    Assert.Equal(1f, unmeasuredGlobals["unity_ShadowFadeCenterAndType"].Vec.w);
                    Assert.Equal(-2.5f, unmeasuredGlobals["_LightShadowData"].Vec.w, 4);
                }

                // 6. Deferred fast path safety: stale BuiltinVisibleLayoutEpoch and queued Graphics.DrawMesh
                //    receivers fall back to materialized items instead of using stale slots.
                cam.fieldOfView = 10f;
                cam.aspect = 540f / 960f;
                boardGo.transform.localScale = new Vector3(2f, 0.1f, 2f);
                QualitySettings.shadowProjection = ShadowProjection.CloseFit;
                QualitySettings.shadowCascades = 1;
                QualitySettings.shadowDistance = 100f;
                extraGo.transform.position = new Vector3(1.2f, 0f, 0f);
                extraGo.SetActive(true);
                extraMr.enabled = false;
                uint[] fakeSlots = new uint[RenderRegistry.Renderers.Count];
                int fakeCount = 0;
                for (int s = 0; s < fakeSlots.Length; s++)
                {
                    if (RenderRegistry.Renderers.SlotAt(s) != null)
                        fakeSlots[fakeCount++] = (uint)s;
                }

                // Stale layout epoch forces materialization and still skips the disabled extraMr.
                var staleCtx = FrameBuilder.ContextOf(cam);
                ForwardLights.BeginCamera(cam);
                bool staleMaterialized = false;
                bool staleHasShadows = false;
                var staleGlobals = CaptureShadowGlobals(() =>
                {
                    FrameBuilder.RenderCloseFitDeferredForTests(cam, staleCtx, 540, 960, fakeSlots, fakeCount, staleEpoch: true, out staleMaterialized);
                    staleHasShadows = FrameBuilder.HasScreenShadowsForTests;
                });
                FrameBuilder.ReleaseShadowTemporariesForTests();
                Assert.True(staleMaterialized);
                Assert.True(staleHasShadows);
                Assert.Equal(hardNormalBias, staleGlobals["unity_LightShadowBias"].Vec.z, 6);

                // Queued Graphics.DrawMesh receiver while deferred forces materialization and widens CloseFit bounds.
                var queuedCtx = FrameBuilder.ContextOf(cam);
                ForwardLights.BeginCamera(cam);
                Graphics.DrawMesh(cubeMesh, Matrix4x4.TRS(new Vector3(1.2f, 0f, 0f), Quaternion.identity, Vector3.one), opaqueMat, 0);
                bool queuedMaterialized = false;
                bool queuedHasShadows = false;
                var queuedGlobals = CaptureShadowGlobals(() =>
                {
                    FrameBuilder.RenderCloseFitDeferredForTests(cam, queuedCtx, 540, 960, fakeSlots, fakeCount, staleEpoch: false, out queuedMaterialized);
                    queuedHasShadows = FrameBuilder.HasScreenShadowsForTests;
                });
                FrameBuilder.ReleaseShadowTemporariesForTests();
                Assert.True(queuedMaterialized);
                Assert.True(queuedHasShadows);
                Assert.True(queuedGlobals["unity_LightShadowBias"].Vec.z > hardNormalBias * 1.05f,
                    "Queued opaque DrawMesh receiver must force materialization and widen CloseFit bounds");
                extraMr.enabled = true;
                extraGo.SetActive(false);
            }
            finally
            {
                FrameBuilder.ReleaseShadowTemporariesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                QualitySettings.shadowCascades = savedCascades;
                QualitySettings.shadows = savedShadows;
                QualitySettings.shadowProjection = savedProjection;
                QualitySettings.shadowResolution = savedRes;
                QualitySettings.shadowDistance = savedDistance;
                QualitySettings.shadowNearPlaneOffset = savedNearOffset;
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                Object.DestroyImmediate(transparentMat);
                Object.DestroyImmediate(opaqueMat);
                Object.DestroyImmediate(opaqueShader);
                Object.DestroyImmediate(cubeMesh);
                Object.DestroyImmediate(extraGo);
                Object.DestroyImmediate(boardGo);
                Object.DestroyImmediate(lightGo);
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void CloseFitDirectionalShadowSliceRejectsDegenerateAndNaNInputs()
        {
            var proj = Matrix4x4.Perspective(45f, 1f, 0.3f, 100f);
            var camToWorld = Matrix4x4.TRS(new Vector3(0f, 5f, -5f), Quaternion.LookRotation(new Vector3(0f, -5f, 5f).normalized, Vector3.up), new Vector3(1f, 1f, -1f));
            var lightToWorld = Matrix4x4.TRS(Vector3.zero, Quaternion.Euler(50f, -30f, 0f), Vector3.one);
            var bounds = new Bounds(Vector3.zero, new Vector3(4f, 1f, 4f));

            // Degenerate cascade split ratios (zero-width or inverted).
            Assert.False(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 0, 2, new Vector3(0f, 0f, 0f), 1024, 50f, in bounds,
                out _, out _, out _));
            Assert.False(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 1, 2, new Vector3(1f, 0f, 0f), 1024, 50f, in bounds,
                out _, out _, out _));
            Assert.False(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 1, 4, new Vector3(0.5f, 0.3f, 0.8f), 1024, 50f, in bounds,
                out _, out _, out _));

            // NaN inputs and bounds fail cleanly without producing NaN matrices.
            Assert.False(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 0, 1, Vector3.zero, 1024, float.NaN, in bounds,
                out _, out _, out _));
            var nanBounds = new Bounds(new Vector3(float.NaN, 0f, 0f), Vector3.one);
            Assert.False(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 0, 1, Vector3.zero, 1024, 50f, in nanBounds,
                out _, out _, out _));

            // NaN nearPlaneOffset clamps safely to 0 and succeeds with finite matrices.
            Assert.True(CullingResults.DirectionalShadowSliceCloseFit(
                in proj, in camToWorld, 0.3f, 100f, lightToWorld, 0, 1, Vector3.zero, 1024, 50f, in bounds,
                out var view, out var p, out _, nearPlaneOffset: float.NaN));
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++)
                {
                    Assert.True(float.IsFinite(view[r, c]));
                    Assert.True(float.IsFinite(p[r, c]));
                }
        }

        static void AssertMatrixClose(in Matrix4x4 expected, in Matrix4x4 actual, float tolerance)
        {
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++)
                    Assert.True(Mathf.Abs(expected[r, c] - actual[r, c]) <= tolerance,
                        $"Matrix[{r},{c}] expected {expected[r, c]:G9}, got {actual[r, c]:G9} (diff {Mathf.Abs(expected[r, c] - actual[r, c]):G9})");
        }
    }
}
