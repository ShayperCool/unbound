using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Video;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for VideoPlayer CameraFarPlane/CameraNearPlane SRP collection,
    /// camera-plane geometry (including NoScaling pixel dimensions and ortho), layer/queue/copy
    /// filtering, and unmeasured release-family warning gating.</summary>
    [Collection("UnityEngine")]
    public class VideoUrpCameraPlanesTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(logType + ":" + string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Lines.Add("Exception:" + exception.Message);
        }

        static void SetPrivateField(object target, string name, object value)
        {
            var f = target.GetType().GetField(name, BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.NotNull(f);
            f.SetValue(target, value);
        }

        sealed class DummyPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => null;
        }

        [Fact]
        public void ComputeCameraPlaneModelUsesPixelRectForSubRectAndNoScalingAndMatchesOffsets()
        {
            var camGo = new GameObject("Cam");
            var vpGo = new GameObject("VP");
            var rt = new RenderTexture(160, 90, 24, RenderTextureFormat.ARGB32);
            try
            {
                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.5f;
                cam.farClipPlane = 100.5f; // range = 100
                cam.fieldOfView = 60f;
                cam.targetTexture = rt;

                var vp = vpGo.AddComponent<VideoPlayer>();
                SetPrivateField(vp, "m_Width", 64u);
                SetPrivateField(vp, "m_Height", 48u);
                vp.aspectRatio = VideoAspectRatio.NoScaling;

                // Near plane: z = 0.5 + 100 * 0.00005 = 0.505
                vp.ComputeCameraPlaneModel(cam, near: true, out var nearCenter, out var nearSize);
                Assert.InRange(nearCenter.z, 0.5049f, 0.5051f);
                float nearViewH = 2f * 0.505f * Mathf.Tan(30f * Mathf.Deg2Rad);
                float nearViewW = nearViewH * (160f / 90f);
                Assert.InRange(nearSize.x, nearViewW * (64f / 160f) - 1e-4f, nearViewW * (64f / 160f) + 1e-4f);
                Assert.InRange(nearSize.y, nearViewH * (48f / 90f) - 1e-4f, nearViewH * (48f / 90f) + 1e-4f);

                // Split-screen sub-rect on targetTexture: pixelRect = 80x90 (aspect 8/9), FitHorizontally keeps 4:3 (80x60 -> quadH = viewH * 2/3).
                cam.rect = new Rect(0f, 0f, 0.5f, 1f);
                vp.aspectRatio = VideoAspectRatio.FitHorizontally;
                vp.ComputeCameraPlaneModel(cam, near: true, out _, out var subSize);
                float expectedSubW = nearViewH * (80f / 90f);
                float expectedSubH = nearViewH * (48f / 64f) * (80f / 90f);
                Assert.InRange(subSize.x, expectedSubW - 1e-4f, expectedSubW + 1e-4f);
                Assert.InRange(subSize.y, expectedSubH - 1e-4f, expectedSubH + 1e-4f);
                // NoScaling on 80x90 sub-rect covers 64/80 width and 48/90 height of viewport.
                vp.aspectRatio = VideoAspectRatio.NoScaling;
                vp.ComputeCameraPlaneModel(cam, near: true, out _, out var subNoScale);
                Assert.InRange(subNoScale.x, expectedSubW * (64f / 80f) - 1e-4f, expectedSubW * (64f / 80f) + 1e-4f);
                Assert.InRange(subNoScale.y, nearViewH * (48f / 90f) - 1e-4f, nearViewH * (48f / 90f) + 1e-4f);
                cam.rect = new Rect(0f, 0f, 1f, 1f);

                // Orthographic camera: viewHeight = 2 * orthographicSize
                vp.aspectRatio = VideoAspectRatio.Stretch;
                cam.orthographic = true;
                cam.orthographicSize = 3f;
                vp.ComputeCameraPlaneModel(cam, near: false, out var farCenter, out var orthoSize);
                Assert.InRange(farCenter.z, 99.499f, 99.501f);
                Assert.InRange(orthoSize.y, 5.999f, 6.001f);

                // Rotated camera (90 deg Y): worldSize swaps X and Z extents into world-space AABB.
                cam.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                vp.ComputeCameraPlaneModel(cam, near: false, out _, out var rotSize);
                Assert.InRange(rotSize.x, 0.009f, 0.011f);
                Assert.InRange(rotSize.z, orthoSize.x - 1e-3f, orthoSize.x + 1e-3f);
            }
            finally
            {
                Object.DestroyImmediate(vpGo);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void CollectSrpCameraPlanesAndPresentRespectReleaseGateMasksQueueAndNotices()
        {
            var camGo = new GameObject("Cam");
            var vpGo = new GameObject("VP") { layer = 5 };
            var rt = new RenderTexture(64, 48, 0, RenderTextureFormat.ARGB32);
            var mat = new Material(Shader.Find("Hidden/VideoComposite") ?? Shader.Find("Unlit/Color")) { renderQueue = 3000 };
            var dummyRp = ScriptableObject.CreateInstance<DummyPipelineAsset>();
            var prevSrp = FrameBuilder.SrpCameraPlanes;
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Stubs.Forget("VideoPlayer.targetCamera3DLayout");
            Stubs.Forget("VideoPlayer.SrpCameraType");
            Stubs.Forget("VideoPlayer.SrpCustomSortAxis");
            try
            {
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rt;
                cam.cullingMask = -1;

                var vp = vpGo.AddComponent<VideoPlayer>();
                vp.renderMode = VideoRenderMode.CameraFarPlane;
                vp.targetCamera = cam;
                SetPrivateField(vp, "m_Frame", 5L);
                SetPrivateField(vp, "m_FrameCount", 20UL);
                SetPrivateField(vp, "m_Texture", rt);
                SetPrivateField(vp, "m_Width", 64u);
                SetPrivateField(vp, "m_Height", 48u);
                SetPrivateField(vp, "m_Composite", mat);
                typeof(VideoPlayer).GetMethod("Track", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null)!.Invoke(vp, null);
                var collect = typeof(VideoPlayer).GetMethod("CollectSrpCameraPlanes", BindingFlags.Static | BindingFlags.NonPublic)!;
                var drawBuiltin = typeof(VideoPlayer).GetMethod("DrawCameraPlanes", BindingFlags.Static | BindingFlags.NonPublic)!;
                var present = typeof(VideoPlayer).GetMethod("Present", BindingFlags.Instance | BindingFlags.NonPublic)!;

                var ctx = new FrameBuilder.CameraContext { Camera = cam, CanvasCopies = 0 };
                var transparentFilter = new FilteringSettings(RenderQueueRange.transparent, -1);
                var opaqueFilter = new FilteringSettings(RenderQueueRange.opaque, -1);
                var items = new List<FrameBuilder.DrawItem>();

                GraphicsSettings.defaultRenderPipeline = dummyRp;
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Present() registers FrameBuilder.SrpCameraPlanes with no unsupported warning on measured release.
                    FrameBuilder.SrpCameraPlanes = null;
                    capture.Lines.Clear();
                    present.Invoke(vp, null);
                    Assert.NotNull(FrameBuilder.SrpCameraPlanes);
                    Assert.Empty(capture.Lines);

                    // Transparent list picks it up once regardless of CanvasCopies (0 or 2).
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Single(items);
                    Assert.Equal(5, items[0].Layer);
                    Assert.Equal(3000, items[0].Queue);
                    ctx.CanvasCopies = 2;
                    items.Clear();
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Single(items);

                    // Opaque list skips it.
                    items.Clear();
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, opaqueFilter, items });
                    Assert.Empty(items);

                    // Culling mask excluding layer 5 skips it.
                    collect.Invoke(null, new object[] { ctx, ~(1u << 5), transparentFilter, items });
                    Assert.Empty(items);

                    // FilteringSettings.layerMask excluding layer 5 skips it.
                    var layerFilter = new FilteringSettings(RenderQueueRange.transparent, ~(1 << 5));
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, layerFilter, items });
                    Assert.Empty(items);

                    // FilteringSettings.renderingLayerMask excluding default layer 1u skips it.
                    var renderLayerFilter = new FilteringSettings(RenderQueueRange.transparent, -1, 1u << 2);
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, renderLayerFilter, items });
                    Assert.Empty(items);

                    // Stereoscopic targetCamera3DLayout != No3D emits Stubs.Ignored notice.
                    capture.Lines.Clear();
                    vp.targetCamera3DLayout = Video3DLayout.SideBySide3D;
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Contains(capture.Lines, l => l.Contains("VideoPlayer.targetCamera3DLayout"));
                    vp.targetCamera3DLayout = Video3DLayout.No3D;

                    // Unmeasured CameraType.Preview and CustomAxis emit loud Stubs.Ignored notices.
                    capture.Lines.Clear();
                    cam.cameraType = CameraType.Preview;
                    var customCtx = new FrameBuilder.CameraContext { Camera = cam, Metric = UnityEngine.Rendering.DistanceMetric.CustomAxis };
                    collect.Invoke(null, new object[] { customCtx, uint.MaxValue, transparentFilter, items });
                    Assert.Contains(capture.Lines, l => l.Contains("VideoPlayer.SrpCameraType"));
                    Assert.Contains(capture.Lines, l => l.Contains("VideoPlayer.SrpCustomSortAxis"));
                    cam.cameraType = CameraType.Game;

                    // Runtime renderMode change defers both SRP CollectSrpCameraPlanes and Built-in RP DrawCameraPlanes,
                    // and StepForward() preserves m_RenderModePending until UpdatePlayback().
                    items.Clear();
                    capture.Lines.Clear();
                    Stubs.Forget("VideoPlayer.targetCamera3DLayout");
                    SetPrivateField(vp, "m_Prepared", true);
                    vp.renderMode = VideoRenderMode.CameraNearPlane;
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Empty(items);

                    // Built-in RP DrawCameraPlanes skips DrawOn while m_RenderModePending == true (no targetCamera3DLayout notice).
                    vp.targetCamera3DLayout = Video3DLayout.SideBySide3D;
                    drawBuiltin.Invoke(null, new object[] { cam, true });
                    Assert.DoesNotContain(capture.Lines, l => l.Contains("VideoPlayer.targetCamera3DLayout"));
                    vp.targetCamera3DLayout = Video3DLayout.No3D;

                    // StepForward() and Present() leave m_RenderModePending == true until UpdatePlayback().
                    vp.StepForward();
                    present.Invoke(vp, null);
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Empty(items);

                    typeof(VideoPlayer).GetMethod("UpdatePlayback", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(vp, null);
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Single(items);
                }

                // Unmeasured release family skips SRP collection and emits unsupported-RP warning in Present().
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    items.Clear();
                    collect.Invoke(null, new object[] { ctx, uint.MaxValue, transparentFilter, items });
                    Assert.Empty(items);

                    FrameBuilder.SrpCameraPlanes = null;
                    ((HashSet<string>)typeof(VideoPlayer).GetField("s_Warned", BindingFlags.Static | BindingFlags.NonPublic)!.GetValue(null)!).Clear();
                    capture.Lines.Clear();
                    present.Invoke(vp, null);
                    Assert.Null(FrameBuilder.SrpCameraPlanes);
                    Assert.Contains(capture.Lines, l => l.Contains("not supported under a render pipeline asset"));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("VideoPlayer.targetCamera3DLayout");
                Stubs.Forget("VideoPlayer.SrpCameraType");
                Stubs.Forget("VideoPlayer.SrpCustomSortAxis");
                GraphicsSettings.defaultRenderPipeline = prevRp;
                FrameBuilder.SrpCameraPlanes = prevSrp;
                Object.DestroyImmediate(dummyRp);
                Object.DestroyImmediate(vpGo);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(rt);
            }
        }
    }
}
