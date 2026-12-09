using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary><c>CommandBuffer.CopyTexture</c> never copies the screen: an end naming it (the
    /// camera target outside cameras or of a screen camera, the texture standing for the screen)
    /// logs the Editor's error and records no copy (tests/projects/nativegfx metal.jsonl and
    /// metal-windowed.jsonl screencopy.*, screencamera.*); copies between render textures are
    /// recorded.</summary>
    public class CommandBufferScreenCopyTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Errors = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Error) Errors.Add(string.Format(format, args));
            }
            public void LogException(Exception exception, Object context) => Errors.Add(exception.Message);
        }

        const byte SetTargetOp = 3, ViewportOp = 5, CameraOp = 6, CopyTextureOp = 10,
            SetTargetsOp = 21, ScreenStandInOp = 35, DefaultRenderingLayerOp = 41, DefineStringOp = 44;
        const int CopyTextureBytes = 1 + 8 + 4 * 6 + 8 + 4 * 4;

        /// <summary>Parses <paramref name="recorded"/> at real <see cref="GfxStream"/> opcode
        /// boundaries and returns every recorded <c>CopyTexture</c>'s <c>(Source, Destination)</c>
        /// handles, avoiding false matches against handle bytes that happen to contain <c>0x0a</c>.</summary>
        static List<(ulong Source, ulong Destination)> CopyTextures(byte[] recorded)
        {
            var copies = new List<(ulong, ulong)>();
            int at = 0;
            while (at < recorded.Length)
            {
                byte op = recorded[at];
                switch (op)
                {
                    case SetTargetOp:
                        Assert.True(at + 25 <= recorded.Length, $"truncated SetTargetOp at {at}");
                        at += 25;
                        break;
                    case ViewportOp:
                        Assert.True(at + 17 <= recorded.Length, $"truncated ViewportOp at {at}");
                        at += 17;
                        break;
                    case CameraOp:
                    {
                        Assert.True(at + 133 <= recorded.Length, $"truncated CameraOp at {at}");
                        uint flags = BitConverter.ToUInt32(recorded, at + 129);
                        int size = (flags & GfxStream.CameraClipPlanes) != 0 ? 141 : 133;
                        Assert.True(at + size <= recorded.Length, $"truncated CameraOp clip planes at {at}");
                        at += size;
                        break;
                    }
                    case CopyTextureOp:
                        Assert.True(at + CopyTextureBytes <= recorded.Length, $"truncated CopyTextureOp at {at}");
                        copies.Add((BitConverter.ToUInt64(recorded, at + 1), BitConverter.ToUInt64(recorded, at + 33)));
                        at += CopyTextureBytes;
                        break;
                    case SetTargetsOp:
                    {
                        Assert.True(at + 5 <= recorded.Length, $"truncated SetTargetsOp header at {at}");
                        int count = checked((int)BitConverter.ToUInt32(recorded, at + 1));
                        int size = 5 + 8 * count + 16;
                        Assert.True(at + size <= recorded.Length, $"truncated SetTargetsOp at {at}");
                        at += size;
                        break;
                    }
                    case ScreenStandInOp:
                        Assert.True(at + 9 <= recorded.Length, $"truncated ScreenStandInOp at {at}");
                        at += 9;
                        break;
                    case DefaultRenderingLayerOp:
                        Assert.True(at + 5 <= recorded.Length, $"truncated DefaultRenderingLayerOp at {at}");
                        at += 5;
                        break;
                    case DefineStringOp:
                    {
                        Assert.True(at + 9 <= recorded.Length, $"truncated DefineStringOp header at {at}");
                        int utf8Len = checked((int)BitConverter.ToUInt32(recorded, at + 5));
                        int size = 9 + utf8Len;
                        Assert.True(at + size <= recorded.Length, $"truncated DefineStringOp at {at}");
                        at += size;
                        break;
                    }
                    default:
                        throw new Xunit.Sdk.XunitException($"unexpected GfxStream opcode {op} at {at}");
                }
            }
            Assert.Equal(recorded.Length, at);
            return copies;
        }

        static (List<string> errors, byte[] recorded) Execute(CommandBuffer cmd)
        {
            var logger = Debug.unityLogger;
            var previous = logger.logHandler;
            var capture = new Capture();
            logger.logHandler = capture;
            try
            {
                GfxStream.Flush();
                Graphics.ExecuteCommandBuffer(cmd);
                var recorded = GfxStream.Recorded.ToArray();
                GfxStream.Flush();
                return (capture.Errors, recorded);
            }
            finally
            {
                logger.logHandler = previous;
            }
        }

        [Fact]
        public void TheScreenIsNoTextureToCopy()
        {
            var a = new RenderTexture(8, 8, 0);
            var b = new RenderTexture(8, 8, 0);
            var standIn = new RenderTexture(8, 8, 0);
            var active = RenderTexture.ActiveTarget;
            try
            {
                ulong ha = a.EnsureCreated(), hb = b.EnsureCreated();
                using (var cmd = new CommandBuffer())
                {
                    cmd.CopyTexture(BuiltinRenderTextureType.CameraTarget, 0, 0, 0, 0, 8, 8, a, 0, 0, 0, 0);
                    cmd.CopyTexture(b, 0, 0, 0, 0, 4, 4, BuiltinRenderTextureType.CameraTarget, 0, 0, 2, 2);
                    // A control: render textures are copied.
                    cmd.CopyTexture(b, a);
                    var (errors, recorded) = Execute(cmd);
                    Assert.Equal(new[]
                    {
                        "Graphics.CopyTexture called with null source texture",
                        "Graphics.CopyTexture called with null destination texture",
                    }, errors);
                    Assert.Equal(new[] { (hb, ha) }, CopyTextures(recorded));
                }
                // The texture standing for the screen, the active target: no texture either.
                RenderTexture.ScreenStandIn = standIn;
                RenderTexture.SetActiveQuietly(standIn);
                standIn.EnsureCreated();
                using (var cmd = new CommandBuffer())
                {
                    cmd.CopyTexture(BuiltinRenderTextureType.CurrentActive, a);
                    cmd.CopyTexture(a, BuiltinRenderTextureType.CurrentActive);
                    var (errors, recorded) = Execute(cmd);
                    Assert.Equal(new[]
                    {
                        "Graphics.CopyTexture called with null source texture",
                        "Graphics.CopyTexture called with null destination texture",
                    }, errors);
                    Assert.Empty(CopyTextures(recorded));
                }
            }
            finally
            {
                RenderTexture.SetActiveQuietly(active);
                RenderTexture.ScreenStandIn = null;
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
                Object.DestroyImmediate(standIn);
            }
        }

        /// <summary>Regression: handles in <c>0x0a00..0x0aff</c> contain byte <c>0x0a</c> (the
        /// <c>CopyTexture</c> opcode) followed by zero high bytes and <c>slice = 0</c>, which used
        /// to false-match an unaligned raw byte scan for <c>[0x0a, 0..0]</c>.</summary>
        [Fact]
        public void HandlesInCopyOpcodeByteRangeDoNotFalseMatchScreenCopy()
        {
            var a = new RenderTexture(8, 8, 0);
            var b = new RenderTexture(8, 8, 0);
            ulong origA = 0, origB = 0;
            try
            {
                origA = a.EnsureCreated();
                origB = b.EnsureCreated();
                const ulong ha = 0x0a01UL;
                const ulong hb = 0x0a42UL;
                a.m_NativeHandle = ha;
                b.m_NativeHandle = hb;
                using (var cmd = new CommandBuffer())
                {
                    cmd.CopyTexture(BuiltinRenderTextureType.CameraTarget, 0, 0, 0, 0, 8, 8, a, 0, 0, 0, 0);
                    cmd.CopyTexture(b, 0, 0, 0, 0, 4, 4, BuiltinRenderTextureType.CameraTarget, 0, 0, 2, 2);
                    cmd.CopyTexture(b, a);
                    var (errors, recorded) = Execute(cmd);
                    Assert.Equal(new[]
                    {
                        "Graphics.CopyTexture called with null source texture",
                        "Graphics.CopyTexture called with null destination texture",
                    }, errors);
                    // Verify the raw byte pattern [CopyTextureOp, U64(0)] actually exists inside
                    // the valid CopyTexture payload, while structured opcode parsing finds only (hb, ha).
                    byte[] misleadingPattern = { CopyTextureOp, 0, 0, 0, 0, 0, 0, 0, 0 };
                    int rawMatches = 0;
                    for (int i = 0; i + misleadingPattern.Length <= recorded.Length; i++)
                        if (recorded.AsSpan(i, misleadingPattern.Length).SequenceEqual(misleadingPattern)) rawMatches++;
                    Assert.Equal(2, rawMatches);
                    Assert.Equal(new[] { (hb, ha) }, CopyTextures(recorded));
                }
            }
            finally
            {
                if (origA != 0) a.m_NativeHandle = origA;
                if (origB != 0) b.m_NativeHandle = origB;
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
            }
        }
    }
}
