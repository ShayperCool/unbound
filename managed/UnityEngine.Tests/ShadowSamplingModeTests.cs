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
            rt.IsPersistentAsset = true;
            rt.m_InNativeFile = true;
            try
            {
                Assert.True(rt.IsNativeAsset);
                // Control: a normal filterMode setter write DOES mark the persistent native asset dirty
                UnityEditor.EditorUtility.ClearDirty(rt);
                rt.filterMode = FilterMode.Point;
                if (Compat.AssetEditsMeasured)
                    Assert.True(UnityEditor.EditorUtility.IsDirty(rt));
                rt.filterMode = FilterMode.Bilinear;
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
            finally
            {
                rt.IsPersistentAsset = false;
                rt.m_InNativeFile = false;
            }
        }

        [Fact]
        public void TemporaryShadowMapPoolBucketsMidBufferReleaseAndStreamFilterClamp()
        {
            var compareDesc = new RenderTextureDescriptor(17, 19, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
            {
                shadowSamplingMode = ShadowSamplingMode.CompareDepths,
            };
            var rawDesc = compareDesc;
            rawDesc.shadowSamplingMode = ShadowSamplingMode.RawDepth;
            var noneDesc = compareDesc;
            noneDesc.shadowSamplingMode = ShadowSamplingMode.None;

            int id1 = Shader.PropertyToID("_ShadowPoolTest1");
            int id2 = Shader.PropertyToID("_ShadowPoolTest2");

            try
            {
                // (a) Pool keys keep shadowSamplingMode buckets separate so a RawDepth/Point temporary
                // left behind by SRP does not leak FilterMode.Point into a CompareDepths GetTemporary request.
                var srpGet = new CommandBuffer();
                srpGet.GetTemporaryRT(id1, compareDesc, FilterMode.Bilinear);
                srpGet.SetShadowSamplingMode(id1, ShadowSamplingMode.RawDepth);
                srpGet.ExecuteIn(new CommandBuffer.Context { KeepShadowSamplingMode = true });
                srpGet.Release();
                Assert.True(CommandBuffer.NamedTemporaries.TryGetValue(id1, out var first));
                first.Create();
                Assert.Equal(RenderTexture.ShadowSamplingMeasured ? ShadowSamplingMode.RawDepth : ShadowSamplingMode.CompareDepths, first.descriptor.shadowSamplingMode);

                var srpRel = new CommandBuffer();
                srpRel.ReleaseTemporaryRT(id1);
                srpRel.ExecuteIn(new CommandBuffer.Context { KeepShadowSamplingMode = true });
                srpRel.Release();

                var freshCompare = RenderTexture.GetTemporary(compareDesc);
                try
                {
                    if (RenderTexture.ShadowSamplingMeasured)
                        Assert.NotSame(first, freshCompare);
                    Assert.Equal(ShadowSamplingMode.CompareDepths, freshCompare.descriptor.shadowSamplingMode);
                    Assert.Equal(FilterMode.Bilinear, freshCompare.filterMode);
                }
                finally { RenderTexture.ReleaseTemporary(freshCompare); }

                if (RenderTexture.ShadowSamplingMeasured)
                {
                    var reusedRaw = RenderTexture.GetTemporary(rawDesc);
                    try
                    {
                        Assert.Same(first, reusedRaw);
                        Assert.Equal(ShadowSamplingMode.RawDepth, reusedRaw.descriptor.shadowSamplingMode);
                    }
                    finally { RenderTexture.ReleaseTemporary(reusedRaw); }
                }

                // ShadowSamplingMode.None never reuses a CompareDepths or RawDepth temporary.
                var noneRt = RenderTexture.GetTemporary(noneDesc);
                try
                {
                    Assert.NotSame(first, noneRt);
                    Assert.NotSame(freshCompare, noneRt);
                    Assert.Equal(ShadowSamplingMode.None, noneRt.descriptor.shadowSamplingMode);
                }
                finally { RenderTexture.ReleaseTemporary(noneRt); }

                // (b) Releasing a shadow-modified temporary RT mid-buffer restores it to CompareDepths
                // and clears ModifiedShadowMap on release so a reused temporary keeps its own filterMode.
                var midRel = new CommandBuffer();
                midRel.GetTemporaryRT(id1, compareDesc, FilterMode.Bilinear);
                midRel.SetShadowSamplingMode(id1, ShadowSamplingMode.RawDepth);
                midRel.ReleaseTemporaryRT(id1);
                midRel.GetTemporaryRT(id2, compareDesc, FilterMode.Point);
                midRel.ExecuteIn(new CommandBuffer.Context());
                midRel.Release();
                Assert.True(CommandBuffer.NamedTemporaries.TryGetValue(id2, out var second));
                Assert.Same(freshCompare, second);
                Assert.Equal(ShadowSamplingMode.CompareDepths, second.descriptor.shadowSamplingMode);
                Assert.Equal(FilterMode.Point, second.filterMode);
                CommandBuffer.ReleaseNamedTemporaries();

                // Overwriting the same nameID mid-buffer also restores and clears ModifiedShadowMap before reuse.
                var overwrite = new CommandBuffer();
                overwrite.GetTemporaryRT(id1, compareDesc, FilterMode.Bilinear);
                overwrite.SetShadowSamplingMode(id1, ShadowSamplingMode.RawDepth);
                overwrite.GetTemporaryRT(id1, compareDesc, FilterMode.Point);
                overwrite.ExecuteIn(new CommandBuffer.Context());
                overwrite.Release();
                Assert.True(CommandBuffer.NamedTemporaries.TryGetValue(id1, out var third));
                Assert.Same(freshCompare, third);
                Assert.Equal(ShadowSamplingMode.CompareDepths, third.descriptor.shadowSamplingMode);
                Assert.Equal(FilterMode.Point, third.filterMode);
                CommandBuffer.ReleaseNamedTemporaries();

                // (c) Out-of-range FilterMode values are clamped to [0, 2] when encoded into GfxStream.
                AssertStreamFilterClamp((FilterMode)5, expectedClampedByte: 2);
                AssertStreamFilterClamp((FilterMode)(-3), expectedClampedByte: 0);
            }
            finally
            {
                CommandBuffer.ReleaseNamedTemporaries();
            }
        }

        void AssertStreamFilterClamp(FilterMode initialFilter, byte expectedClampedByte)
        {
            var rt = MakeDepthRt(ShadowSamplingMode.CompareDepths, create: true, filter: initialFilter);
            var cmd = new CommandBuffer();
            cmd.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
            GfxStream.Flush();
            cmd.ExecuteIn(new CommandBuffer.Context());
            cmd.Release();

            Assert.Equal(ShadowSamplingMode.CompareDepths, rt.descriptor.shadowSamplingMode);
            Assert.Equal(initialFilter, rt.filterMode);
            if (RenderTexture.ShadowSamplingMeasured)
            {
                var recorded = GfxStream.Recorded;
                // Two 11-byte ShadowSamplingModeOp (40) records: RawDepth+Point, then CompareDepths+clamped initialFilter.
                Assert.Equal(22, recorded.Length);
                Assert.Equal((byte)40, recorded[0]);
                Assert.Equal((byte)0, recorded[9]);
                Assert.Equal((byte)0, recorded[10]);
                Assert.Equal((byte)40, recorded[11]);
                Assert.Equal((byte)1, recorded[20]);
                Assert.Equal(expectedClampedByte, recorded[21]);
            }
            else
            {
                Assert.Equal(0, GfxStream.Recorded.Length);
            }
            GfxStream.Flush();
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

        [Fact]
        public void MultipleShadowMapsInNonSrpBufferWarnLoudlyAndMetalFollowsCompatProfile()
        {
            var shadowA = MakeDepthRt(ShadowSamplingMode.CompareDepths);
            var shadowB = MakeDepthRt(ShadowSamplingMode.CompareDepths);

            var logger = Debug.unityLogger;
            var prevHandler = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                if (RenderTexture.ShadowSamplingMeasured)
                {
                    // Non-SRP buffer modifying two distinct shadow maps reports a loud Stubs.Ignored notice.
                    Stubs.Forget("CommandBuffer.SetShadowSamplingMode (multiple shadow maps)");
                    var nonSrp = new CommandBuffer();
                    nonSrp.SetShadowSamplingMode(shadowA, ShadowSamplingMode.RawDepth);
                    nonSrp.SetShadowSamplingMode(shadowB, ShadowSamplingMode.RawDepth);
                    Graphics.ExecuteCommandBuffer(nonSrp);
                    nonSrp.Release();

                    Assert.Contains(capture.Entries, e => e.Message.Contains("CommandBuffer.SetShadowSamplingMode (multiple shadow maps)"));
                    Assert.Equal(ShadowSamplingMode.CompareDepths, shadowB.descriptor.shadowSamplingMode);

                    // Control: SRP buffer (KeepShadowSamplingMode = true) leaves both active with no notice.
                    shadowA.SetShadowSamplingMode(ShadowSamplingMode.CompareDepths);
                    shadowB.SetShadowSamplingMode(ShadowSamplingMode.CompareDepths);
                    capture.Entries.Clear();
                    Stubs.Forget("CommandBuffer.SetShadowSamplingMode (multiple shadow maps)");
                    var srp = new CommandBuffer();
                    srp.SetShadowSamplingMode(shadowA, ShadowSamplingMode.RawDepth);
                    srp.SetShadowSamplingMode(shadowB, ShadowSamplingMode.RawDepth);
                    srp.ExecuteIn(new CommandBuffer.Context { KeepShadowSamplingMode = true });
                    srp.Release();

                    Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("multiple shadow maps"));
                    Assert.Equal(ShadowSamplingMode.RawDepth, shadowA.descriptor.shadowSamplingMode);
                    Assert.Equal(ShadowSamplingMode.RawDepth, shadowB.descriptor.shadowSamplingMode);
                }

                // Metal is measured on Unity 6000.0 and retains unmeasured stubs on non-6000.0 releases.
                var metalTarget = MakeDepthRt(ShadowSamplingMode.CompareDepths);
                capture.Entries.Clear();
                var previousProfile = GraphicsDeviceProfile.Current;
                try
                {
                    GraphicsDeviceProfile.Select("Metal");
                    Assert.Equal(Compat.RenderingMeasured, RenderTexture.ShadowSamplingMeasured);
                    Stubs.Forget("CommandBuffer.SetShadowSamplingMode");
                    Stubs.Forget("UnityEngine.RenderTexture.SetShadowSamplingMode");
                    GfxStream.Flush();

                    var metalCmd = new CommandBuffer();
                    metalCmd.SetShadowSamplingMode(metalTarget, ShadowSamplingMode.RawDepth);
                    metalCmd.ExecuteIn(new CommandBuffer.Context());
                    metalCmd.Release();

                    if (Compat.RenderingMeasured)
                    {
                        // Two 11-byte ShadowSamplingModeOp records: RawDepth+Point, then restored CompareDepths+Bilinear.
                        Assert.Equal(22, GfxStream.Recorded.Length);
                        Assert.Equal((byte)40, GfxStream.Recorded[0]);
                        Assert.Equal((byte)0, GfxStream.Recorded[9]);
                        Assert.Equal((byte)0, GfxStream.Recorded[10]);
                        Assert.Equal((byte)40, GfxStream.Recorded[11]);
                        Assert.Equal((byte)1, GfxStream.Recorded[20]);
                        Assert.Equal((byte)1, GfxStream.Recorded[21]);
                        Assert.Equal(ShadowSamplingMode.CompareDepths, metalTarget.descriptor.shadowSamplingMode);
                        Assert.Equal(FilterMode.Bilinear, metalTarget.filterMode);
                        Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("CommandBuffer.SetShadowSamplingMode"));

                        GfxStream.Flush();
                        metalTarget.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);
                        Assert.Equal(11, GfxStream.Recorded.Length);
                        Assert.Equal(ShadowSamplingMode.RawDepth, metalTarget.descriptor.shadowSamplingMode);
                        Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("UnityEngine.RenderTexture.SetShadowSamplingMode"));

                        // Non-6000.0 release on Metal retains unmeasured stubs.
                        capture.Entries.Clear();
                        metalTarget.SetShadowSamplingMode(ShadowSamplingMode.CompareDepths);
                        using var unmeasured = TestRelease.Pin(TestRelease.Unmeasured);
                        Assert.False(RenderTexture.ShadowSamplingMeasured);
                        Stubs.Forget("CommandBuffer.SetShadowSamplingMode");
                        Stubs.Forget("UnityEngine.RenderTexture.SetShadowSamplingMode");
                        GfxStream.Flush();

                        var unmeasuredCmd = new CommandBuffer();
                        unmeasuredCmd.SetShadowSamplingMode(metalTarget, ShadowSamplingMode.RawDepth);
                        unmeasuredCmd.ExecuteIn(new CommandBuffer.Context());
                        unmeasuredCmd.Release();
                        metalTarget.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);

                        Assert.Equal(0, GfxStream.Recorded.Length);
                        Assert.Equal(ShadowSamplingMode.CompareDepths, metalTarget.descriptor.shadowSamplingMode);
                        Assert.Equal(FilterMode.Bilinear, metalTarget.filterMode);
                        Assert.Contains(capture.Entries, e => e.Message.Contains("CommandBuffer.SetShadowSamplingMode") && e.Message.Contains("is not honoured yet"));
                        Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.RenderTexture.SetShadowSamplingMode"));
                    }
                    else
                    {
                        metalTarget.SetShadowSamplingMode(ShadowSamplingMode.RawDepth);
                        Assert.Equal(0, GfxStream.Recorded.Length);
                        Assert.Equal(ShadowSamplingMode.CompareDepths, metalTarget.descriptor.shadowSamplingMode);
                        Assert.Equal(FilterMode.Bilinear, metalTarget.filterMode);
                        Assert.Contains(capture.Entries, e => e.Message.Contains("CommandBuffer.SetShadowSamplingMode") && e.Message.Contains("is not honoured yet"));
                        Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.RenderTexture.SetShadowSamplingMode"));
                    }
                }
                finally
                {
                    GfxStream.Flush();
                    GraphicsDeviceProfile.Select(previousProfile.Type.ToString());
                }
            }
            finally
            {
                logger.logHandler = prevHandler;
            }
        }
    }
}
