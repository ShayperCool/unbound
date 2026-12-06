using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class BuiltinShadowCascadeTests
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
            finally { GfxStream.Restore(saved); }
        }

        [Fact]
        public void CameraContextSnapshotsClipPlanesAndRaysBeforeOnPreRenderMutations()
        {
            var go = new GameObject("snapshot camera");
            try
            {
                var camera = go.AddComponent<Camera>();
                camera.aspect = 4f / 3f;
                camera.fieldOfView = 45f;
                camera.nearClipPlane = 0.3f;
                camera.farClipPlane = 1000f;
                var ctx = FrameBuilder.ContextOf(camera);

                // Mutating camera settings later (as OnPreRender may do) must not alter snapshotted
                // clip planes or far-plane rays used with ctx.Projection.
                camera.fieldOfView = 90f;
                camera.nearClipPlane = 2f;
                camera.farClipPlane = 500f;

                Assert.True(ctx.HasClipPlanes);
                Assert.Equal(0.3f, ctx.NearClip);
                Assert.Equal(1000f, ctx.FarClip);
                float expectedHalfH = 1000f * MathF.Tan(45f * 0.5f * Mathf.Deg2Rad);
                for (int i = 0; i < 4; i++)
                {
                    Assert.Equal(1000f, ctx.FarPlaneRays[i].z);
                    Assert.Equal(expectedHalfH, MathF.Abs(ctx.FarPlaneRays[i].y), 3);
                }
            }
            finally { Object.DestroyImmediate(go); }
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
            finally { GfxStream.Restore(saved); }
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
            Assert.Equal(FrameBuilder.VertexLitKind.OnlyVertexLit, FrameBuilder.ClassifyVertexLit(MakeInfo(("Vertex", true))));
            Assert.Equal(FrameBuilder.VertexLitKind.OnlyVertexLit, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true))));
            Assert.Equal(FrameBuilder.VertexLitKind.MixedLitAlways, FrameBuilder.ClassifyVertexLit(MakeInfo((null, true), ("ForwardBase", false))));
            Assert.Equal(FrameBuilder.VertexLitKind.None, FrameBuilder.ClassifyVertexLit(MakeInfo((null, false), ("ForwardBase", false))));
        }
    }
}
