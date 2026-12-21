using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>In standalone players, a forward LDR screen camera with MSAA renders directly to a
    /// multisampled screen-ordered backbuffer stand-in rather than a flipped offscreen RT:
    /// <c>_ProjectionParams.x</c> stays <c>+1</c>, <c>RenderTexture.active</c> and
    /// <c>Camera.activeTexture</c> stay <c>null</c>, and the resolve blit into the top-down screen
    /// cancels the row inversion on top-down devices (Metal/Vulkan). Editor mode keeps the regular
    /// intermediate RT (measured in <c>tests/projects/cameramsaa</c>).</summary>
    [Collection("Frames")]
    public unsafe class StandaloneMsaaBackbufferTests : IDisposable
    {
        const BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;
        static readonly FieldInfo Api = typeof(Native).GetField("s_Api", PrivateStatic);
        static readonly FieldInfo Ready = typeof(Native).GetField("s_Ready", PrivateStatic);
        static readonly Dictionary<ulong, int> s_Flags = new();
        static readonly List<byte> s_Submitted = new();

        readonly object m_PreviousApi = Api.GetValue(null), m_PreviousReady = Ready.GetValue(null);
        readonly GraphicsDeviceProfile m_PreviousDevice = GraphicsDeviceProfile.Current;
        readonly bool m_PreviousDesktopPlayer = ProjectInfo.IsDesktopPlayer;
        readonly int m_PreviousAA = QualitySettings.antiAliasing;
        readonly RenderTexture m_PreviousActive = RenderTexture.active;
        readonly RenderTexture m_PreviousStandIn = RenderTexture.ScreenStandIn;
        readonly List<Object> m_Made = new();

        public StandaloneMsaaBackbufferTests()
        {
            // Ensure Hidden/BlitCopy is resolved via the standalone fallback before installing the
            // mock NativeApi (which marks Native.IsReady = true without a builtin shader table).
            _ = Immediate.BlitCopy;
            s_Flags.Clear();
            s_Submitted.Clear();
            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion,
                SubmitCommands = &Submit,
                ReleaseMaterial = &Release,
                ReleaseTexture = &Release,
                ReleaseMesh = &Release,
                UploadTexture = &Upload,
            };
            Native.Initialize(&api);
            FrameBuilder.EndScreenStack();
        }

        public void Dispose()
        {
            FrameBuilder.EndScreenStack();
            RenderTexture.ScreenStandIn = m_PreviousStandIn;
            RenderTexture.active = m_PreviousActive;
            QualitySettings.antiAliasing = m_PreviousAA;
            ProjectInfo.IsDesktopPlayer = m_PreviousDesktopPlayer;
            GraphicsDeviceProfile.Select(m_PreviousDevice.Type.ToString());
            foreach (var o in m_Made) Object.DestroyImmediate(o);
            GfxStream.Flush();
            Ready.SetValue(null, m_PreviousReady);
            Api.SetValue(null, m_PreviousApi);
        }

        [UnmanagedCallersOnly]
        static void Submit(byte* commands, long length)
        {
            if (commands == null || length <= 0) return;
            for (long i = 0; i < length; i++) s_Submitted.Add(commands[i]);
        }

        [UnmanagedCallersOnly]
        static void Release(ulong handle) { }

        [UnmanagedCallersOnly]
        static void Upload(ulong handle, TexturePacket* packet) => s_Flags[handle] = packet->RenderTarget;

        T Keep<T>(T o) where T : Object { m_Made.Add(o); return o; }

        static bool ContainsFlipYMainTexSt(List<byte> bytes)
        {
            // Encoded Vector4(1, -1, 0, 1) in little-endian IEEE 754 floats inside GfxStream draw properties.
            byte[] pattern = new byte[16];
            Buffer.BlockCopy(BitConverter.GetBytes(1f), 0, pattern, 0, 4);
            Buffer.BlockCopy(BitConverter.GetBytes(-1f), 0, pattern, 4, 4);
            Buffer.BlockCopy(BitConverter.GetBytes(0f), 0, pattern, 8, 4);
            Buffer.BlockCopy(BitConverter.GetBytes(1f), 0, pattern, 12, 4);
            for (int i = 0; i <= bytes.Count - pattern.Length; i++)
            {
                bool match = true;
                for (int j = 0; j < pattern.Length; j++)
                {
                    if (bytes[i + j] != pattern[j]) { match = false; break; }
                }
                if (match) return true;
            }
            return false;
        }

        [Fact]
        public void StandaloneLdrMsaaScreenCamera_UsesScreenOrderedStandInAndTopDownResolve_WithEditorControl()
        {
            GraphicsDeviceProfile.Select("Metal");
            QualitySettings.antiAliasing = 2;
            var go = Keep(new GameObject("StandaloneMsaaCam"));
            var cam = go.AddComponent<Camera>();
            cam.targetTexture = null;
            cam.allowHDR = false;
            cam.allowMSAA = true;
            cam.forceIntoRenderTexture = false;
            cam.clearFlags = CameraClearFlags.SolidColor;

            // 1. Standalone player on Metal (ScreenTopDown == true): uses multisampled screen-ordered stand-in.
            ProjectInfo.IsDesktopPlayer = true;
            RenderTexture seenActive = null;
            RenderTexture seenCameraActive = null;
            RenderTexture seenStandIn = null;
            GfxStream.Flush();
            s_Submitted.Clear();
            Camera.CameraCallback capture = c =>
            {
                if (c != cam) return;
                seenActive = RenderTexture.active;
                seenCameraActive = cam.activeTexture;
                seenStandIn = RenderTexture.ScreenStandIn;
            };
            Camera.onPostRender += capture;
            try { cam.Render(); }
            finally { Camera.onPostRender -= capture; }
            GfxStream.Flush();

            Assert.Null(seenActive);
            Assert.Null(seenCameraActive);
            Assert.NotNull(seenStandIn);
            Assert.True(seenStandIn.IsScreenOrder);
            Assert.Equal(2, seenStandIn.antiAliasing);
            ulong standInHandle = TextureHandles.Of(seenStandIn);
            Assert.Equal(TexturePacket.ScreenOrder, s_Flags[standInHandle] & TexturePacket.ScreenOrder);
            Assert.Equal(2, (s_Flags[standInHandle] >> 8) & 0xff);
            Assert.True(ContainsFlipYMainTexSt(s_Submitted), "Metal resolve blit from screen-ordered stand-in must carry FlipY _MainTex_ST");
            Assert.Null(RenderTexture.ScreenStandIn);
            Assert.Null(RenderTexture.active);

            // 2. OpenGL control (ScreenTopDown == false): still screen-ordered stand-in, no FlipY _MainTex_ST needed.
            GraphicsDeviceProfile.Select("OpenGLCore");
            seenStandIn = null;
            GfxStream.Flush();
            s_Submitted.Clear();
            Camera.onPostRender += capture;
            try { cam.Render(); }
            finally { Camera.onPostRender -= capture; }
            GfxStream.Flush();

            Assert.NotNull(seenStandIn);
            Assert.True(seenStandIn.IsScreenOrder);
            Assert.False(ContainsFlipYMainTexSt(s_Submitted), "OpenGLCore resolve blit must not invert Y");

            // 3. Editor control (IsDesktopPlayer == false): regular non-screen-ordered MSAA intermediate RT.
            GraphicsDeviceProfile.Select("Metal");
            ProjectInfo.IsDesktopPlayer = false;
            seenActive = null;
            seenCameraActive = null;
            seenStandIn = null;
            GfxStream.Flush();
            s_Submitted.Clear();
            Camera.onPostRender += capture;
            try { cam.Render(); }
            finally { Camera.onPostRender -= capture; }
            GfxStream.Flush();

            Assert.NotNull(seenActive);
            Assert.Same(seenActive, seenCameraActive);
            Assert.False(seenActive.IsScreenOrder);
            Assert.Equal(2, seenActive.antiAliasing);
            Assert.Null(seenStandIn);
            Assert.False(ContainsFlipYMainTexSt(s_Submitted), "Editor regular MSAA intermediate resolves without FlipY");
        }

        [Fact]
        public void StandaloneMsaaScreenCamera_Controls_HdrForceIntoRtCommandBufferPartialAndStack()
        {
            GraphicsDeviceProfile.Select("Metal");
            ProjectInfo.IsDesktopPlayer = true;
            QualitySettings.antiAliasing = 2;

            var go = Keep(new GameObject("StandaloneMsaaControls"));
            var cam = go.AddComponent<Camera>();
            cam.targetTexture = null;
            cam.allowMSAA = true;
            cam.clearFlags = CameraClearFlags.SolidColor;

            RenderTexture seenActive = null;
            RenderTexture seenCameraActive = null;
            RenderTexture seenStandIn = null;
            Camera.CameraCallback capture = c =>
            {
                if (c != cam) return;
                seenActive = RenderTexture.active;
                seenCameraActive = cam.activeTexture;
                seenStandIn = RenderTexture.ScreenStandIn;
            };

            // Control A: forceIntoRenderTexture=true bypasses screen backbuffer stand-in.
            cam.allowHDR = false;
            cam.forceIntoRenderTexture = true;
            Camera.onPostRender += capture;
            try { cam.Render(); }
            finally { Camera.onPostRender -= capture; }
            Assert.NotNull(seenActive);
            Assert.False(seenActive.IsScreenOrder);
            Assert.Null(seenStandIn);

            // Control B: HDR camera uses an HDR intermediate, not an 8-bit screen stand-in.
            cam.forceIntoRenderTexture = false;
            cam.allowHDR = true;
            if (GraphicsSettings.ActiveTierUseHDR)
            {
                seenActive = null;
                seenStandIn = null;
                Camera.onPostRender += capture;
                try { cam.Render(); }
                finally { Camera.onPostRender -= capture; }
                Assert.NotNull(seenActive);
                Assert.False(seenActive.IsScreenOrder);
                Assert.Null(seenStandIn);
            }

            // Control C: CommandBuffer on a standalone LDR MSAA screen camera carries MSAA on screenStandIn.
            cam.allowHDR = false;
            using (var cb = new CommandBuffer { name = "StandaloneMsaaCb" })
            {
                cam.AddCommandBuffer(CameraEvent.BeforeForwardOpaque, cb);
                seenActive = null;
                seenCameraActive = null;
                seenStandIn = null;
                Camera.onPostRender += capture;
                try { cam.Render(); }
                finally
                {
                    Camera.onPostRender -= capture;
                    cam.RemoveCommandBuffer(CameraEvent.BeforeForwardOpaque, cb);
                }
            }
            Assert.Null(seenActive);
            Assert.Null(seenCameraActive);
            Assert.NotNull(seenStandIn);
            Assert.True(seenStandIn.IsScreenOrder);
            Assert.Equal(2, seenStandIn.antiAliasing);

            // Control D: Partial-rect standalone LDR MSAA screen camera stays on a regular
            // intermediate RT so RenderTexture.ScreenStandIn always preserves its full-screen invariant.
            cam.rect = new Rect(0.25f, 0.25f, 0.5f, 0.5f);
            seenActive = null;
            seenStandIn = null;
            GfxStream.Flush();
            s_Submitted.Clear();
            Camera.onPostRender += capture;
            try { cam.Render(); }
            finally { Camera.onPostRender -= capture; }
            GfxStream.Flush();
            Assert.NotNull(seenActive);
            Assert.False(seenActive.IsScreenOrder);
            Assert.Equal(2, seenActive.antiAliasing);
            Assert.Null(seenStandIn);
            Assert.False(ContainsFlipYMainTexSt(s_Submitted), "Partial-rect regular MSAA intermediate must not invert Y");

            // Control E: Full-screen camera whose rect becomes partial in OnPostRender still resolves
            // its full-screen stand-in via BlitInto with FlipY on Metal.
            cam.rect = new Rect(0f, 0f, 1f, 1f);
            seenStandIn = null;
            GfxStream.Flush();
            s_Submitted.Clear();
            Camera.CameraCallback shrinkInPost = c =>
            {
                if (c != cam) return;
                seenStandIn = RenderTexture.ScreenStandIn;
                cam.rect = new Rect(0.25f, 0.25f, 0.5f, 0.5f);
            };
            Camera.onPostRender += shrinkInPost;
            try { cam.Render(); }
            finally
            {
                Camera.onPostRender -= shrinkInPost;
                cam.rect = new Rect(0f, 0f, 1f, 1f);
            }
            GfxStream.Flush();
            Assert.NotNull(seenStandIn);
            Assert.True(seenStandIn.IsScreenOrder);
            Assert.True(ContainsFlipYMainTexSt(s_Submitted), "OnPostRender partial-rect resolve BlitInto from screen stand-in must carry FlipY _MainTex_ST");

            // Control F: Stacked full-screen LDR MSAA cameras share the screen-ordered MSAA stack.
            cam.rect = new Rect(0f, 0f, 1f, 1f);
            var go2 = Keep(new GameObject("StandaloneMsaaOverlay"));
            var cam2 = go2.AddComponent<Camera>();
            cam2.targetTexture = null;
            cam2.allowHDR = false;
            cam2.allowMSAA = true;
            cam2.clearFlags = CameraClearFlags.Depth;
            cam2.depth = cam.depth + 1f;

            RenderTexture cam1StandIn = null;
            RenderTexture cam2StandIn = null;
            RenderTexture cam2Active = null;
            Camera.CameraCallback captureStack = c =>
            {
                if (c == cam) cam1StandIn = RenderTexture.ScreenStandIn;
                else if (c == cam2)
                {
                    cam2StandIn = RenderTexture.ScreenStandIn;
                    cam2Active = RenderTexture.active;
                }
            };
            var stackList = new List<Camera> { cam, cam2 };
            FrameBuilder.PlanScreenStacks(stackList);
            Camera.onPostRender += captureStack;
            try
            {
                FrameBuilder.RenderCamera(cam, automatic: true);
                FrameBuilder.RenderCamera(cam2, automatic: true);
            }
            finally
            {
                Camera.onPostRender -= captureStack;
                FrameBuilder.EndScreenStack();
            }
            Assert.NotNull(cam1StandIn);
            Assert.Same(cam1StandIn, cam2StandIn);
            Assert.True(cam2StandIn.IsScreenOrder);
            Assert.Equal(2, cam2StandIn.antiAliasing);
            Assert.Null(cam2Active);
            Assert.Null(RenderTexture.ScreenStandIn);

            // Control G: Stacked overlay camera with forceIntoRenderTexture=true (planned) keeps
            // the stack on a regular non-screenOrder RT rather than exposing ScreenStandIn.
            cam2.forceIntoRenderTexture = true;
            cam1StandIn = null;
            cam2StandIn = null;
            cam2Active = null;
            FrameBuilder.PlanScreenStacks(stackList);
            Camera.onPostRender += captureStack;
            try
            {
                FrameBuilder.RenderCamera(cam, automatic: true);
                FrameBuilder.RenderCamera(cam2, automatic: true);
            }
            finally
            {
                Camera.onPostRender -= captureStack;
                FrameBuilder.EndScreenStack();
            }
            Assert.Null(cam1StandIn);
            Assert.Null(cam2StandIn);
            Assert.NotNull(cam2Active);
            Assert.False(cam2Active.IsScreenOrder);
            Assert.Equal(2, cam2Active.antiAliasing);

            // Control H: Dynamic post-plan toggle of forceIntoRenderTexture=true on the overlay
            // upgrades the screen-ordered stack into a regular LDR MSAA RT before rendering cam2.
            cam2.forceIntoRenderTexture = false;
            cam1StandIn = null;
            cam2StandIn = null;
            cam2Active = null;
            FrameBuilder.PlanScreenStacks(stackList);
            Camera.onPostRender += captureStack;
            try
            {
                FrameBuilder.RenderCamera(cam, automatic: true);
                cam2.forceIntoRenderTexture = true;
                FrameBuilder.RenderCamera(cam2, automatic: true);
            }
            finally
            {
                Camera.onPostRender -= captureStack;
                FrameBuilder.EndScreenStack();
                cam2.forceIntoRenderTexture = false;
            }
            Assert.NotNull(cam1StandIn);
            Assert.True(cam1StandIn.IsScreenOrder);
            Assert.Null(cam2StandIn);
            Assert.NotNull(cam2Active);
            Assert.False(cam2Active.IsScreenOrder);
            Assert.Equal(2, cam2Active.antiAliasing);
            Assert.Null(RenderTexture.ScreenStandIn);
        }
    }
}
