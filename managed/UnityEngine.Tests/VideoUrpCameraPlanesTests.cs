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

        [Fact]
        public void ComputeCameraPlaneModelUsesPixelDimensionsForNoScalingAndMatchesOffsets()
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

                // Far plane: z = 100.5 - 100 * 0.01 = 99.5
                vp.aspectRatio = VideoAspectRatio.Stretch;
                vp.ComputeCameraPlaneModel(cam, near: false, out var farCenter, out var farSize);
                Assert.InRange(farCenter.z, 99.499f, 99.501f);
                float farViewH = 2f * 99.5f * Mathf.Tan(30f * Mathf.Deg2Rad);
                Assert.InRange(farSize.y, farViewH - 1e-3f, farViewH + 1e-3f);

                // Orthographic camera: viewHeight = 2 * orthographicSize
                cam.orthographic = true;
                cam.orthographicSize = 3f;
                vp.ComputeCameraPlaneModel(cam, near: false, out _, out var orthoSize);
                Assert.InRange(orthoSize.y, 5.999f, 6.001f);
            }
            finally
            {
                Object.DestroyImmediate(vpGo);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void CollectSrpCameraPlanesRespectsReleaseGateCullingLayerQueueAndCanvasCopies()
        {
            var camGo = new GameObject("Cam");
            var vpGo = new GameObject("VP") { layer = 5 };
            var rt = new RenderTexture(64, 48, 0, RenderTextureFormat.ARGB32);
            var mat = new Material(Shader.Find("Hidden/VideoComposite") ?? Shader.Find("Unlit/Color")) { renderQueue = 3000 };
            var prevSrp = FrameBuilder.SrpCameraPlanes;
            try
            {
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rt;
                cam.cullingMask = -1;

                var vp = vpGo.AddComponent<VideoPlayer>();
                vp.renderMode = VideoRenderMode.CameraFarPlane;
                vp.targetCamera = cam;
                SetPrivateField(vp, "m_Frame", 5L);
                SetPrivateField(vp, "m_Texture", rt);
                SetPrivateField(vp, "m_Width", 64u);
                SetPrivateField(vp, "m_Height", 48u);
                SetPrivateField(vp, "m_Composite", mat);
                typeof(VideoPlayer).GetMethod("Track", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null)!.Invoke(vp, null);
                var collect = typeof(VideoPlayer).GetMethod("CollectSrpCameraPlanes", BindingFlags.Static | BindingFlags.NonPublic)!;

                var ctx = new FrameBuilder.CameraContext { Camera = cam, CanvasCopies = 1 };
                var transparentFilter = new FilteringSettings(RenderQueueRange.transparent, -1);
                var opaqueFilter = new FilteringSettings(RenderQueueRange.opaque, -1);
                var items = new List<FrameBuilder.DrawItem>();

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Transparent list picks it up.
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Single(items);
                    Assert.Equal(5, items[0].Layer);
                    Assert.Equal(3000, items[0].Queue);

                    // Opaque list skips it.
                    items.Clear();
                    collect.Invoke(null, new object[] { ctx, opaqueFilter, items });
                    Assert.Empty(items);

                    // Camera cullingMask excluding layer 5 skips it.
                    cam.cullingMask = ~(1 << 5);
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Empty(items);
                    cam.cullingMask = -1;

                    // FilteringSettings.layerMask excluding layer 5 skips it.
                    var layerFilter = new FilteringSettings(RenderQueueRange.transparent, ~(1 << 5));
                    collect.Invoke(null, new object[] { ctx, layerFilter, items });
                    Assert.Empty(items);

                    // CanvasCopies == 0 skips it; CanvasCopies == 2 emits 2 copies.
                    ctx.CanvasCopies = 0;
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Empty(items);
                    ctx.CanvasCopies = 2;
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Equal(2, items.Count);
                    ctx.CanvasCopies = 1;

                    // Runtime renderMode change defers camera-plane attachment until next UpdatePlayback (measured: videourp modeSwitch.*).
                    items.Clear();
                    SetPrivateField(vp, "m_Prepared", true);
                    vp.renderMode = VideoRenderMode.CameraNearPlane;
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Empty(items);
                    typeof(VideoPlayer).GetMethod("UpdatePlayback", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(vp, null);
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Single(items);
                }

                // Unmeasured release family skips SRP collection.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    items.Clear();
                    collect.Invoke(null, new object[] { ctx, transparentFilter, items });
                    Assert.Empty(items);
                }
            }
            finally
            {
                FrameBuilder.SrpCameraPlanes = prevSrp;
                Object.DestroyImmediate(vpGo);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(rt);
            }
        }
    }
}
