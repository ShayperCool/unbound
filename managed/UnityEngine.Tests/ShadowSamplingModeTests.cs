using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class ShadowSamplingModeTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        RenderTexture MakeDepthRt(ShadowSamplingMode mode, bool create = true, FilterMode filter = FilterMode.Bilinear)
        {
            var rt = new RenderTexture(new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
            {
                shadowSamplingMode = mode,
            });
            rt.filterMode = filter;
            if (create) rt.Create();
            m_Objects.Add(rt);
            return rt;
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void DirectRenderTextureSetShadowSamplingModeHonoursCreatedNoneGuard()
        {
            var uncreated = MakeDepthRt(ShadowSamplingMode.None, create: false);
            uncreated.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);
            Assert.Equal(RenderTexture.ShadowSamplingMeasured ? ShadowSamplingMode.RawDepth : ShadowSamplingMode.None, uncreated.descriptor.shadowSamplingMode);

            uncreated.Create();
            uncreated.SetShadowSamplingMode(ShadowSamplingMode.CompareDepths);
            Assert.Equal(RenderTexture.ShadowSamplingMeasured ? ShadowSamplingMode.CompareDepths : ShadowSamplingMode.None, uncreated.descriptor.shadowSamplingMode);

            var createdNone = MakeDepthRt(ShadowSamplingMode.None, create: true);
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                if (RenderTexture.ShadowSamplingMeasured)
                {
                    createdNone.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);
                    createdNone.SetShadowSamplingMode(ShadowSamplingMode.CompareDepths);
                }
            }
            finally { logger.logHandler = prev; }

            Assert.Equal(ShadowSamplingMode.None, createdNone.descriptor.shadowSamplingMode);
            if (RenderTexture.ShadowSamplingMeasured)
            {
                Assert.Equal(2, capture.Entries.Count);
                foreach (var entry in capture.Entries)
                {
                    Assert.Equal(LogType.Warning, entry.Type);
                    Assert.Contains("previously created using kShadowSamplingNone", entry.Message);
                }
            }
        }

        [Fact]
        public void CommandBufferRestoresAfterGraphicsExecutePersistsInSrpAndDoesNotDirtyAssets()
        {
            var rt = MakeDepthRt(ShadowSamplingMode.CompareDepths, create: true, filter: FilterMode.Bilinear);
            // Simulate a persistent native asset (.renderTexture) and verify SetShadowSamplingMode does not mark it dirty
            rt.m_InNativeFile = true;
            UnityEditor.EditorUtility.ClearDirty(rt);

            // Graphics.ExecuteCommandBuffer restores CompareDepths + Bilinear when finished
            var cmd = new CommandBuffer();
            cmd.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
            Graphics.ExecuteCommandBuffer(cmd);
            cmd.Release();
            Assert.Equal(ShadowSamplingMode.CompareDepths, rt.descriptor.shadowSamplingMode);
            Assert.Equal(FilterMode.Bilinear, rt.filterMode);
            Assert.False(UnityEditor.EditorUtility.IsDirty(rt));

            // CompareDepths -> RawDepth -> CompareDepths in one buffer leaves Point filterMode without dirtying
            var toggle = new CommandBuffer();
            toggle.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
            toggle.SetShadowSamplingMode(rt, ShadowSamplingMode.CompareDepths);
            Graphics.ExecuteCommandBuffer(toggle);
            toggle.Release();
            Assert.Equal(ShadowSamplingMode.CompareDepths, rt.descriptor.shadowSamplingMode);
            Assert.Equal(RenderTexture.ShadowSamplingMeasured ? FilterMode.Point : FilterMode.Bilinear, rt.filterMode);
            Assert.False(UnityEditor.EditorUtility.IsDirty(rt));

            // SRP KeepShadowSamplingMode = true leaves RawDepth + Point active after execution
            rt.SetFilterModeInStream(FilterMode.Bilinear);
            var srpCmd = new CommandBuffer();
            srpCmd.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
            srpCmd.ExecuteIn(new CommandBuffer.Context { KeepShadowSamplingMode = true });
            srpCmd.Release();
            Assert.Equal(RenderTexture.ShadowSamplingMeasured ? ShadowSamplingMode.RawDepth : ShadowSamplingMode.CompareDepths, rt.descriptor.shadowSamplingMode);
            Assert.Equal(RenderTexture.ShadowSamplingMeasured ? FilterMode.Point : FilterMode.Bilinear, rt.filterMode);
            Assert.False(UnityEditor.EditorUtility.IsDirty(rt));
        }

        [Fact]
        public void CommandBufferDiagnosticsAndUnmeasuredReleaseStub()
        {
            var colorRt = new RenderTexture(4, 4, 24, RenderTextureFormat.ARGB32);
            colorRt.Create();
            m_Objects.Add(colorRt);
            var tex2d = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            m_Objects.Add(tex2d);
            var shadow = MakeDepthRt(ShadowSamplingMode.CompareDepths);

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                if (RenderTexture.ShadowSamplingMeasured)
                {
                    var cmd = new CommandBuffer();
                    cmd.SetShadowSamplingMode(colorRt, ShadowSamplingMode.RawDepth);
                    cmd.SetShadowSamplingMode(tex2d, ShadowSamplingMode.RawDepth);
                    Graphics.ExecuteCommandBuffer(cmd);
                    cmd.Release();

                    Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message == "CommandBuffer.SetShadowSamplingMode should be used on a depth-only texture.");
                    Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "PPtr cast failed when dereferencing! Casting from Texture2D to RenderTexture!");
                }

                // Clear prior logs before asserting unmeasured-release stubs so the assertion cannot pass vacuously
                capture.Entries.Clear();
                using var _ = TestRelease.Pin(TestRelease.Unmeasured);
                Stubs.Forget("CommandBuffer.SetShadowSamplingMode");
                Stubs.Forget("UnityEngine.RenderTexture.SetShadowSamplingMode");
                var unmeasuredCmd = new CommandBuffer();
                unmeasuredCmd.SetShadowSamplingMode(shadow, ShadowSamplingMode.RawDepth);
                Graphics.ExecuteCommandBuffer(unmeasuredCmd);
                unmeasuredCmd.Release();
                shadow.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("CommandBuffer.SetShadowSamplingMode") && e.Message.Contains("is not honoured yet"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.RenderTexture.SetShadowSamplingMode"));
            Assert.Equal(ShadowSamplingMode.CompareDepths, shadow.descriptor.shadowSamplingMode);
            Assert.Equal(FilterMode.Bilinear, shadow.filterMode);
        }
    }
}
