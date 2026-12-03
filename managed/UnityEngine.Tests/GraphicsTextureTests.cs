using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class GraphicsTextureTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();
        readonly List<GraphicsTexture> m_Textures = new List<GraphicsTexture>();

        public void Dispose()
        {
            RenderTexture.active = null;
            GraphicsTexture.active = null;
            foreach (var gt in m_Textures)
            {
                try { gt?.Dispose(); } catch { }
            }
            m_Textures.Clear();
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        [Fact]
        public void DescriptorDefaultConstructorMatchesUnity6000()
        {
            var d = new GraphicsTextureDescriptor();
            Assert.Equal(0, d.width);
            Assert.Equal(0, d.height);
            Assert.Equal(1, d.depth);
            Assert.Equal(0, d.arrayLength);
            Assert.Equal(GraphicsFormat.None, d.format);
            Assert.Equal(TextureDimension.None, d.dimension);
            Assert.Equal(0, d.mipCount);
            Assert.Equal(1, d.numSamples);
            Assert.Equal(GraphicsTextureDescriptorFlags.None, d.flags);
        }

        [Fact]
        public void StandaloneGraphicsTextureValidationLifecycleAndDispose()
        {
            var rtDesc = new GraphicsTextureDescriptor
            {
                width = 16,
                height = 16,
                depth = 1,
                arrayLength = 0,
                format = GraphicsFormat.R32G32B32A32_SFloat,
                dimension = TextureDimension.Tex2D,
                mipCount = 1,
                numSamples = 1,
                flags = GraphicsTextureDescriptorFlags.RenderTarget,
            };

            // Non-array Tex2D with arrayLength != 0 throws ArgumentException.
            var badArr = rtDesc;
            badArr.arrayLength = 1;
            Assert.Throws<ArgumentException>(() => new GraphicsTexture(badArr));

            // Zero descriptor and RandomWriteTarget+MSAA throw ArgumentException.
            Assert.Throws<ArgumentException>(() => new GraphicsTexture(default));
            var badRwMsaa = rtDesc;
            badRwMsaa.numSamples = 4;
            badRwMsaa.flags = GraphicsTextureDescriptorFlags.RenderTarget | GraphicsTextureDescriptorFlags.RandomWriteTarget;
            Assert.Throws<ArgumentException>(() => new GraphicsTexture(badRwMsaa));

            // Valid standalone RT GraphicsTexture.
            var gt = new GraphicsTexture(rtDesc);
            Assert.Equal(GraphicsTextureState.InitializedOnRenderThread, gt.state);
            Assert.Equal(16, gt.descriptor.width);
            Assert.Equal(GraphicsTextureDescriptorFlags.RenderTarget, gt.descriptor.flags);

            // BindingsMarshaller round-trip.
            var ptr = GraphicsTexture.BindingsMarshaller.ConvertToNative(gt);
            Assert.NotEqual(IntPtr.Zero, ptr);
            Assert.Same(gt, GraphicsTexture.BindingsMarshaller.ConvertToManaged(ptr));

            // Dispose invalidates state, descriptor, and double Dispose throws NullReferenceException.
            gt.Dispose();
            Assert.Throws<NullReferenceException>(() => _ = gt.state);
            Assert.Throws<NullReferenceException>(() => _ = gt.descriptor);
            Assert.Throws<NullReferenceException>(() => gt.Dispose());
            Assert.Null(GraphicsTexture.BindingsMarshaller.ConvertToManaged(ptr));
        }

        [Fact]
        public void TextureGraphicsTextureWrapsRenderTextureAndTexture2D()
        {
            var t2d = new Texture2D(8, 8, TextureFormat.RGBA32, true, true);
            m_Objects.Add(t2d);
            var gt1 = t2d.graphicsTexture;
            var gt2 = t2d.graphicsTexture;
            Assert.NotNull(gt1);
            Assert.NotSame(gt1, gt2);
            Assert.Equal(GraphicsTextureState.InitializedOnRenderThread, gt1.state);
            Assert.Equal(8, gt1.descriptor.width);
            Assert.Equal(4, gt1.descriptor.mipCount);
            Assert.Equal(0, gt1.descriptor.arrayLength);

            var rt = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat);
            m_Objects.Add(rt);
            var uncreated = rt.graphicsTexture;
            Assert.Equal(GraphicsTextureState.Constructed, uncreated.state);
            Assert.Throws<InvalidOperationException>(() => _ = uncreated.descriptor);

            rt.Create();
            var created = rt.graphicsTexture;
            Assert.Equal(GraphicsTextureState.InitializedOnRenderThread, created.state);
            Assert.Equal(16, created.descriptor.width);
            Assert.Equal(GraphicsTextureDescriptorFlags.RenderTarget, created.descriptor.flags);

            rt.Release();
            Assert.Equal(GraphicsTextureState.Constructed, rt.graphicsTexture.state);
        }

        [Fact]
        public void ActiveTargetSyncAndErrorDiagnostics()
        {
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);

                var rt = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat);
                rt.Create();
                m_Objects.Add(rt);

                RenderTexture.active = rt;
                Assert.NotNull(GraphicsTexture.active);
                Assert.Equal(16, GraphicsTexture.active.descriptor.width);

                var standDesc = new GraphicsTextureDescriptor
                {
                    width = 8, height = 8, depth = 1, arrayLength = 0,
                    format = GraphicsFormat.R32G32B32A32_SFloat, dimension = TextureDimension.Tex2D,
                    mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.RenderTarget,
                };
                var gtRt = new GraphicsTexture(standDesc);
                m_Textures.Add(gtRt);

                GraphicsTexture.active = gtRt;
                Assert.Null(RenderTexture.active);
                Assert.Same(gtRt, GraphicsTexture.active);

                // Setting active to a RenderTexture's GraphicsTexture updates RenderTexture.active too.
                GraphicsTexture.active = rt.graphicsTexture;
                Assert.Same(rt, RenderTexture.active);

                // Setting non-RT GraphicsTexture as active warns and clears active.
                var nonRtDesc = standDesc;
                nonRtDesc.flags = GraphicsTextureDescriptorFlags.None;
                var gtNonRt = new GraphicsTexture(nonRtDesc);
                m_Textures.Add(gtNonRt);

                logs.Clear();
                GraphicsTexture.active = gtNonRt;
                Assert.Null(GraphicsTexture.active);
                Assert.Contains(logs, m => m.Contains("Failed to set the active render target", StringComparison.Ordinal));

                // Graphics.SetRenderTarget on non-RT GraphicsTexture throws ArgumentException.
                Assert.Throws<ArgumentException>(() => Graphics.SetRenderTarget(gtNonRt, 0, CubemapFace.Unknown, 0));

                // Disposing active standalone GraphicsTexture warns and clears active.
                logs.Clear();
                GraphicsTexture.active = gtRt;
                gtRt.Dispose();
                Assert.Null(GraphicsTexture.active);
                Assert.Contains(logs, m => m.Contains("Destroying graphics texture that is set to be GraphicsTexture.active!", StringComparison.Ordinal));

                // CopyTexture null logs error (does not throw).
                logs.Clear();
                Graphics.CopyTexture((GraphicsTexture)null, rt.graphicsTexture);
                Assert.Contains(logs, m => m.Contains("Graphics.CopyTexture called with null source texture", StringComparison.Ordinal));

                // ConvertTexture into RT destination returns false and logs error.
                logs.Clear();
                Assert.False(Graphics.ConvertTexture(gtNonRt, rt.graphicsTexture));
                Assert.Contains(logs, m => m.Contains("render target destination", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }
        }

        [Fact]
        public void FinalizerDoesNotTouchUnityObjectOperatorsOnGcThread()
        {
            var t2d = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
            m_Objects.Add(t2d);
            IntPtr wrappedPtr = AllocateUnreferencedWrapper(t2d);
            IntPtr standalonePtr = AllocateUnreferencedStandalone();

            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();

            Assert.Null(GraphicsTexture.BindingsMarshaller.ConvertToManaged(wrappedPtr));
            Assert.Null(GraphicsTexture.BindingsMarshaller.ConvertToManaged(standalonePtr));
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static IntPtr AllocateUnreferencedWrapper(Texture2D tex) =>
            GraphicsTexture.BindingsMarshaller.ConvertToNative(tex.graphicsTexture);

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static IntPtr AllocateUnreferencedStandalone()
        {
            var d = new GraphicsTextureDescriptor
            {
                width = 4, height = 4, depth = 1, arrayLength = 0,
                format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
                mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.None,
            };
            var gt = new GraphicsTexture(d);
            return GraphicsTexture.BindingsMarshaller.ConvertToNative(gt);
        }

        [Fact]
        public void BlitMultiTapValidatesOffsetsAndDisposedOrUncreatedTargets()
        {
            var t2d = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
            m_Objects.Add(t2d);
            var rt = new RenderTexture(8, 8, 0, GraphicsFormat.R32G32B32A32_SFloat);
            m_Objects.Add(rt);
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/GfxTexMt\" { SubShader { Pass {} } }");
            m_Objects.Add(shader);
            var mat = new Material(shader);
            m_Objects.Add(mat);

            // Empty offsets throws ArgumentException("empty offsets list passed.", "offsets"); null throws NullReferenceException.
            var exRt = Assert.Throws<ArgumentException>(() => Graphics.BlitMultiTap(t2d, rt, mat));
            Assert.Equal("offsets", exRt.ParamName);
            Assert.Contains("empty offsets list passed.", exRt.Message, StringComparison.Ordinal);
            Assert.Throws<NullReferenceException>(() => Graphics.BlitMultiTap(t2d, rt, mat, (Vector2[])null));

            var exGt = Assert.Throws<ArgumentException>(() => Graphics.BlitMultiTap(t2d, rt.graphicsTexture, mat));
            Assert.Equal("offsets", exGt.ParamName);
            Assert.Throws<NullReferenceException>(() => Graphics.BlitMultiTap(t2d, rt.graphicsTexture, mat, (Vector2[])null));

            // Uncreated RenderTexture's GraphicsTexture is rejected by Blit and BlitMultiTap without creating rt.
            var uncreatedGt = rt.graphicsTexture;
            Assert.Throws<ArgumentException>(() => Graphics.Blit(t2d, uncreatedGt));
            Assert.Throws<ArgumentException>(() => Graphics.BlitMultiTap(t2d, uncreatedGt, mat, Vector2.zero));
            Assert.False(rt.IsCreated());

            // Disposed wrapped RenderTexture.graphicsTexture is rejected by Blit and BlitMultiTap.
            rt.Create();
            var disposedGt = rt.graphicsTexture;
            disposedGt.Dispose();
            Assert.Throws<ArgumentException>(() => Graphics.Blit(t2d, disposedGt));
            Assert.Throws<ArgumentException>(() => Graphics.BlitMultiTap(t2d, disposedGt, mat, Vector2.zero));
            Assert.False(Graphics.ConvertTexture(disposedGt, t2d.graphicsTexture));
        }

        [Fact]
        public void ActiveTargetSyncAndMetadataHelpersMatchEdgeCases()
        {
            var standDesc = new GraphicsTextureDescriptor
            {
                width = 8, height = 8, depth = 1, arrayLength = 0,
                format = GraphicsFormat.R32G32B32A32_SFloat, dimension = TextureDimension.Tex2D,
                mipCount = 10, numSamples = 1, flags = GraphicsTextureDescriptorFlags.RenderTarget,
            };
            var gtRt = new GraphicsTexture(standDesc);
            m_Textures.Add(gtRt);

            // MipCount is clamped to full mip chain (8x8 -> 4 mips) matching AllocateStandalone.
            Assert.Equal(4, gtRt.MipCount);

            // Depth-only RenderTexture.graphicsTexture resolves depthStencilFormat in Format.
            var depthRt = new RenderTexture(new RenderTextureDescriptor(8, 8, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt));
            depthRt.Create();
            m_Objects.Add(depthRt);
            Assert.Equal(GraphicsFormat.D24_UNorm_S8_UInt, depthRt.graphicsTexture.Format);

            // SetActiveQuietly(null) clears standalone active; SaveActive/RestoreActive preserves standalone active.
            GraphicsTexture.active = gtRt;
            Assert.Equal(new Rect(0, 0, 8, 8), Unbound.Runtime.GfxStream.EffectiveViewport());
            var saved = RenderTexture.SaveActive();
            RenderTexture.SetActiveQuietly(null);
            Assert.Null(GraphicsTexture.active);
            RenderTexture.RestoreActive(saved);
            Assert.Same(gtRt, GraphicsTexture.active);

            // UploadData throws ObjectDisposedException on disposed instance and logs error on empty/null data.
            var nonRtDesc = standDesc;
            nonRtDesc.mipCount = 1;
            nonRtDesc.flags = GraphicsTextureDescriptorFlags.None;
            var gtTex = new GraphicsTexture(nonRtDesc);
            m_Textures.Add(gtTex);
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                gtTex.UploadData((byte[])null);
                Assert.Contains(logs, m => m.Contains("No texture data provided to GraphicsTexture.UploadData", StringComparison.Ordinal));
                gtTex.Dispose();
                Assert.Throws<ObjectDisposedException>(() => gtTex.UploadData(new byte[4]));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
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
