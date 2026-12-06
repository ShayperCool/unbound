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
            MainThreadContext.Instance.RunPending();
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
            MainThreadContext.Instance.RunPending();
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

            // Uncreated RenderTexture's GraphicsTexture is rejected by Blit, BlitMultiTap,
            // ConvertTexture, and mismatched CopyTexture without eagerly creating rt.
            var uncreatedGt = rt.graphicsTexture;
            Assert.Throws<ArgumentException>(() => Graphics.Blit(t2d, uncreatedGt));
            Assert.Throws<ArgumentException>(() => Graphics.BlitMultiTap(t2d, uncreatedGt, mat, Vector2.zero));
            Assert.False(Graphics.ConvertTexture(t2d.graphicsTexture, uncreatedGt));
            Graphics.CopyTexture(t2d.graphicsTexture, 0, 0, uncreatedGt, 0, 0);
            Assert.False(rt.IsCreated());

            // Two consecutive BlitMultiTap calls in one frame must allocate distinct quad meshes so
            // immediate Mesh.Sync() uploads do not overwrite the first call's UVs before Flush().
            var rt1 = new RenderTexture(8, 8, 0, GraphicsFormat.R32G32B32A32_SFloat);
            var rt2 = new RenderTexture(8, 8, 0, GraphicsFormat.R32G32B32A32_SFloat);
            rt1.Create();
            rt2.Create();
            m_Objects.Add(rt1);
            m_Objects.Add(rt2);
            Graphics.BlitMultiTap(t2d, rt1, mat, new Vector2(-1f, -1f));
            var mesh1 = Unbound.Runtime.Immediate.LastMultiTapQuadForTests;
            Graphics.BlitMultiTap(t2d, rt2, mat, new Vector2(2f, 2f));
            var mesh2 = Unbound.Runtime.Immediate.LastMultiTapQuadForTests;
            Assert.NotNull(mesh1);
            Assert.NotNull(mesh2);
            Assert.NotSame(mesh1, mesh2);
            Assert.Equal(new Vector2(-0.25f, -0.25f), mesh1.uv[0]);
            Assert.Equal(new Vector2(0.5f, 0.5f), mesh2.uv[0]);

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

            // UploadData throws ObjectDisposedException on disposed instance, logs error on empty/null
            // data, warns via Stubs.Ignored on non-byte-exact formats, and accepts byte-exact formats.
            var nonRtDesc = standDesc;
            nonRtDesc.mipCount = 1;
            nonRtDesc.flags = GraphicsTextureDescriptorFlags.None;
            var gtTex = new GraphicsTexture(nonRtDesc);
            m_Textures.Add(gtTex);
            var halfDesc = nonRtDesc;
            halfDesc.format = GraphicsFormat.R16G16B16A16_SFloat;
            var gtHalf = new GraphicsTexture(halfDesc);
            m_Textures.Add(gtHalf);
            var bgraDesc = nonRtDesc;
            bgraDesc.format = GraphicsFormat.B8G8R8A8_UNorm;
            var gtBgra = new GraphicsTexture(bgraDesc);
            m_Textures.Add(gtBgra);
            var logs = new List<string>();
            var prev = Debug.unityLogger.logHandler;
            Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData non-byte-exact format");
            Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData wrapped Texture");
            Unbound.Runtime.Stubs.Forget("GraphicsTexture.descriptor mipmap limit");
            Unbound.Runtime.Stubs.Forget("Graphics.CopyTexture of a texture under the texture mipmap limit");
            Unbound.Runtime.Stubs.Forget("Graphics.ConvertTexture of a texture under the texture mipmap limit");
            Unbound.Runtime.Stubs.Forget("Graphics.ConvertTexture standalone resize filtering");
            Unbound.Runtime.Stubs.Forget("CommandBuffer BuiltinRenderTextureType.CurrentActive with standalone GraphicsTexture");
            Unbound.Runtime.Stubs.Forget("ScreenCapture.CaptureScreenshotIntoRenderTexture standalone GraphicsTexture");
            Unbound.Runtime.Stubs.Forget("ScreenCapture.ReadScreen standalone GraphicsTexture");
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                gtTex.UploadData((byte[])null);
                Assert.Contains(logs, m => m.Contains("No texture data provided to GraphicsTexture.UploadData", StringComparison.Ordinal));
                logs.Clear();
                gtTex.UploadData(new byte[8 * 8 * 16]);
                Assert.Empty(logs);
                gtHalf.UploadData(new byte[8 * 8 * 8]);
                Assert.Contains(logs, m => m.Contains("GraphicsTexture.UploadData non-byte-exact format", StringComparison.Ordinal));
                logs.Clear();
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData non-byte-exact format");
                gtBgra.UploadData(new byte[8 * 8 * 4]);
                Assert.Contains(logs, m => m.Contains("GraphicsTexture.UploadData non-byte-exact format", StringComparison.Ordinal));
                gtTex.Dispose();
                Assert.Throws<ObjectDisposedException>(() => gtTex.UploadData(new byte[4]));

                // Wrapped Texture2D.graphicsTexture UploadData reports wrapped Texture notice (not "format None").
                var t2d = new Texture2D(4, 4);
                var mat = new Material(Shader.Find("Hidden/BlitCopy"));
                m_Objects.Add(t2d);
                m_Objects.Add(mat);
                logs.Clear();
                t2d.graphicsTexture.UploadData(new byte[4 * 4 * 4]);
                Assert.Contains(logs, m => m.Contains("GraphicsTexture.UploadData wrapped Texture", StringComparison.Ordinal));
                Assert.DoesNotContain(logs, m => m.Contains("format None", StringComparison.Ordinal));

                // Blit(src, mat) and Blit(src, mat, pass) preserve standalone GraphicsTexture.active.
                GraphicsTexture.active = gtRt;
                Graphics.Blit(t2d, mat);
                Assert.Same(gtRt, GraphicsTexture.active);
                Graphics.Blit(t2d, mat, 0);
                Assert.Same(gtRt, GraphicsTexture.active);

                // Camera.Render() preserves standalone GraphicsTexture.active.
                var camGo = new GameObject("GtActiveCam");
                m_Objects.Add(camGo);
                var cam = camGo.AddComponent<Camera>();
                GraphicsTexture.active = gtRt;
                cam.Render();
                Assert.Same(gtRt, GraphicsTexture.active);

                // ConvertTexture and material-only Blit preserve GfxStream.Current slice on an active array GraphicsTexture;
                // BlitMultiTap forwards destination layer count.
                var arrDesc = new GraphicsTextureDescriptor
                {
                    width = 8, height = 8, depth = 1, arrayLength = 3,
                    format = GraphicsFormat.R32G32B32A32_SFloat, dimension = TextureDimension.Tex2DArray,
                    mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.RenderTarget,
                };
                var gtArr = new GraphicsTexture(arrDesc);
                m_Textures.Add(gtArr);
                Graphics.SetRenderTarget(gtArr, 0, CubemapFace.Unknown, 2);
                Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                Graphics.Blit(t2d, mat, 0);
                Assert.Same(gtArr, GraphicsTexture.active);
                Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                var dstT2d = new Texture2D(4, 4, TextureFormat.RGBA32, false);
                m_Objects.Add(dstT2d);
                Graphics.ConvertTexture(t2d, dstT2d);
                Assert.Same(gtArr, GraphicsTexture.active);
                Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                Graphics.BlitMultiTap(t2d, gtArr, mat, -1, Vector2.zero);
                Assert.Same(gtArr, GraphicsTexture.active);
                Assert.Equal(3, Unbound.Runtime.GfxStream.Current.Layers);

                // CommandBuffer.SetGlobalTexture(..., CurrentActive) warns during screen camera when standalone active.
                logs.Clear();
                GraphicsTexture.active = gtRt;
                using (var cb = new CommandBuffer { name = "StandaloneCurrentActive" })
                {
                    cb.SetGlobalTexture("_ProbeStandalone", BuiltinRenderTextureType.CurrentActive);
                    cb.Execute(new CommandBuffer.Context { Screen = true });
                }
                Assert.Contains(logs, m => m.Contains("BuiltinRenderTextureType.CurrentActive with standalone GraphicsTexture", StringComparison.Ordinal));

                // CommandBuffer.Blit into a layered RenderTexture forwards target layers to GfxStream.SetTarget.
                var arrRt = new RenderTexture(new RenderTextureDescriptor(4, 4, GraphicsFormat.R8G8B8A8_UNorm, 0)
                {
                    dimension = TextureDimension.Tex2DArray,
                    volumeDepth = 3,
                });
                arrRt.Create();
                m_Objects.Add(arrRt);
                using (var cb = new CommandBuffer { name = "BlitArrayLayers" })
                {
                    cb.Blit(t2d, arrRt, mat, 0, -1);
                    cb.Execute(new CommandBuffer.Context());
                }
                Assert.Equal(3, Unbound.Runtime.GfxStream.Current.Layers);

                // UploadData(IntPtr, int) checks wrapped Texture and unsupported formats before Marshal.Copy.
                logs.Clear();
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData wrapped Texture");
                depthRt.graphicsTexture.UploadData(new IntPtr(1), 16);
                Assert.Contains(logs, m => m.Contains("GraphicsTexture.UploadData wrapped Texture", StringComparison.Ordinal));
                Assert.DoesNotContain(logs, m => m.Contains("initialized as a render target", StringComparison.Ordinal));
                logs.Clear();
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData non-byte-exact format");
                gtHalf.UploadData(new IntPtr(1), 8 * 8 * 8);
                Assert.Contains(logs, m => m.Contains("GraphicsTexture.UploadData non-byte-exact format", StringComparison.Ordinal));

                // UploadData(IntPtr, int) happy path on a valid byte-exact standalone GraphicsTexture reaches UploadRaw cleanly.
                var uploadTex = new GraphicsTexture(new GraphicsTextureDescriptor
                {
                    width = 4, height = 4, depth = 1, arrayLength = 0,
                    format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
                    mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.None,
                });
                m_Textures.Add(uploadTex);
                var rawBytes = new byte[4 * 4 * 4];
                var pin = System.Runtime.InteropServices.GCHandle.Alloc(rawBytes, System.Runtime.InteropServices.GCHandleType.Pinned);
                try
                {
                    logs.Clear();
                    uploadTex.UploadData(pin.AddrOfPinnedObject(), rawBytes.Length);
                    Assert.Empty(logs);
                }
                finally
                {
                    pin.Free();
                }

                // CustomRenderTexture initialization & update preserve a standalone active GraphicsTexture slice & layers,
                // and Immediate.EnsureActiveTarget forwards standalone GpuLayers when rebinding.
                var crt = new CustomRenderTexture(4, 4, RenderTextureFormat.ARGB32)
                {
                    initializationSource = CustomRenderTextureInitializationSource.TextureAndColor,
                    initializationColor = Color.red,
                    material = mat,
                };
                m_Objects.Add(crt);
                Graphics.SetRenderTarget(gtArr, 0, CubemapFace.Unknown, 2);
                crt.RunInitialization();
                Assert.Same(gtArr, GraphicsTexture.active);
                Assert.Equal(gtArr.Handle, Unbound.Runtime.GfxStream.Current.Color);
                Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                Assert.Equal(3, Unbound.Runtime.GfxStream.Current.Layers);
                crt.RunUpdates(1);
                Assert.Same(gtArr, GraphicsTexture.active);
                Assert.Equal(gtArr.Handle, Unbound.Runtime.GfxStream.Current.Color);
                Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                Assert.Equal(3, Unbound.Runtime.GfxStream.Current.Layers);
                Unbound.Runtime.GfxStream.SetTarget(0);
                Unbound.Runtime.Immediate.EnsureActiveTarget();
                Assert.Equal(gtArr.Handle, Unbound.Runtime.GfxStream.Current.Color);
                Assert.Equal(3, Unbound.Runtime.GfxStream.Current.Layers);

                // RestoreActive and RestoreActiveAndBind clear active cleanly without warning if saved standalone was disposed.
                var dispGt = new GraphicsTexture(standDesc);
                m_Textures.Add(dispGt);
                GraphicsTexture.active = dispGt;
                var savedDisp = RenderTexture.SaveActive();
                dispGt.Dispose();
                logs.Clear();
                RenderTexture.RestoreActive(savedDisp);
                Assert.Null(GraphicsTexture.active);
                Assert.Empty(logs);
                RenderTexture.RestoreActiveAndBind(savedDisp);
                Assert.Null(GraphicsTexture.active);
                Assert.Empty(logs);

                // Mipmap limit: Texture.graphicsTexture.descriptor and mixed GraphicsTexture CopyTexture/ConvertTexture emit Stubs.Ignored.
                int prevMipLimit = QualitySettings.globalTextureMipmapLimit;
                try
                {
                    QualitySettings.globalTextureMipmapLimit = 1;
                    var mipTex = new Texture2D(16, 16, TextureFormat.RGBA32, true);
                    mipTex.ignoreMipmapLimit = false;
                    mipTex.Apply(true, false);
                    m_Objects.Add(mipTex);
                    Assert.True(mipTex.UnderMipmapLimit);
                    logs.Clear();
                    _ = mipTex.graphicsTexture.descriptor;
                    Assert.Contains(logs, m => m.Contains("GraphicsTexture.descriptor mipmap limit", StringComparison.Ordinal));

                    var dstMipGt = new GraphicsTexture(new GraphicsTextureDescriptor
                    {
                        width = 16, height = 16, depth = 1, arrayLength = 0,
                        format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
                        mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.None,
                    });
                    m_Textures.Add(dstMipGt);
                    logs.Clear();
                    Graphics.CopyTexture(mipTex.graphicsTexture, dstMipGt);
                    Assert.Contains(logs, m => m.Contains("Graphics.CopyTexture of a texture under the texture mipmap limit", StringComparison.Ordinal));
                    logs.Clear();
                    Graphics.ConvertTexture(mipTex.graphicsTexture, dstMipGt);
                    Assert.Contains(logs, m => m.Contains("Graphics.ConvertTexture of a texture under the texture mipmap limit", StringComparison.Ordinal));
                }
                finally
                {
                    QualitySettings.globalTextureMipmapLimit = prevMipLimit;
                }

                // Standalone ConvertTexture resets recycled temporary RT filterMode to Bilinear.
                var convSrcDesc = new GraphicsTextureDescriptor
                {
                    width = 12, height = 12, depth = 1, arrayLength = 0,
                    format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
                    mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.RenderTarget,
                };
                var convDstDesc = new GraphicsTextureDescriptor
                {
                    width = 6, height = 6, depth = 1, arrayLength = 0,
                    format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
                    mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.None,
                };
                var convSrc = new GraphicsTexture(convSrcDesc);
                var convDst = new GraphicsTexture(convDstDesc);
                m_Textures.Add(convSrc);
                m_Textures.Add(convDst);
                var pooledRt = RenderTexture.GetTemporary(new RenderTextureDescriptor(12, 12, GraphicsFormat.R8G8B8A8_UNorm, 0));
                pooledRt.filterMode = FilterMode.Point;
                RenderTexture.ReleaseTemporary(pooledRt);
                logs.Clear();
                Assert.True(Graphics.ConvertTexture(convSrc, convDst));
                Assert.Contains(logs, m => m.Contains("Graphics.ConvertTexture standalone resize filtering", StringComparison.Ordinal));
                var recycledRt = RenderTexture.GetTemporary(new RenderTextureDescriptor(12, 12, GraphicsFormat.R8G8B8A8_UNorm, 0));
                try
                {
                    Assert.Equal(FilterMode.Bilinear, recycledRt.filterMode);
                }
                finally
                {
                    RenderTexture.ReleaseTemporary(recycledRt);
                }

                // ScreenCapture reading a standalone active GraphicsTexture warns via Stubs.Ignored on measured GL.
                if (Unbound.Runtime.Compat.RenderingMeasured && Unbound.Runtime.GraphicsDeviceProfile.Current.ScreenCaptureUsesActiveRenderState)
                {
                    var captureDst = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32);
                    captureDst.Create();
                    m_Objects.Add(captureDst);
                    GraphicsTexture.active = gtRt;
                    logs.Clear();
                    ScreenCapture.CaptureScreenshotIntoRenderTexture(captureDst);
                    Assert.Contains(logs, m => m.Contains("ScreenCapture.CaptureScreenshotIntoRenderTexture standalone GraphicsTexture", StringComparison.Ordinal));
                    Assert.Same(gtRt, GraphicsTexture.active);
                    logs.Clear();
                    var capTex = ScreenCapture.CaptureScreenshotAsTexture();
                    if (capTex != null) m_Objects.Add(capTex);
                    Assert.Contains(logs, m => m.Contains("ScreenCapture.ReadScreen standalone GraphicsTexture", StringComparison.Ordinal));
                    Assert.Same(gtRt, GraphicsTexture.active);
                }

                // GuiRender.DrawsIntoGuiPass is false when a standalone GraphicsTexture is active.
                bool prevPainting = Unbound.Runtime.GuiRender.Painting;
                var prevPassTarget = Unbound.Runtime.GuiRender.PassTarget;
                var prevProj = Unbound.Runtime.GuiRender.PassProjection;
                var prevMv = Unbound.Runtime.GuiRender.PassModelView;
                try
                {
                    Unbound.Runtime.GuiRender.Painting = true;
                    Unbound.Runtime.GuiRender.PassTarget = null;
                    Unbound.Runtime.GuiRender.PassProjection = Unbound.Runtime.Immediate.Projection;
                    Unbound.Runtime.GuiRender.PassModelView = Unbound.Runtime.Immediate.ModelView;
                    GraphicsTexture.active = null;
                    Assert.True(Unbound.Runtime.GuiRender.DrawsIntoGuiPass);
                    GraphicsTexture.active = gtRt;
                    Assert.False(Unbound.Runtime.GuiRender.DrawsIntoGuiPass);
                }
                finally
                {
                    Unbound.Runtime.GuiRender.Painting = prevPainting;
                    Unbound.Runtime.GuiRender.PassTarget = prevPassTarget;
                    Unbound.Runtime.GuiRender.PassProjection = prevProj;
                    Unbound.Runtime.GuiRender.PassModelView = prevMv;
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData non-byte-exact format");
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.UploadData wrapped Texture");
                Unbound.Runtime.Stubs.Forget("GraphicsTexture.descriptor mipmap limit");
                Unbound.Runtime.Stubs.Forget("Graphics.CopyTexture of a texture under the texture mipmap limit");
                Unbound.Runtime.Stubs.Forget("Graphics.ConvertTexture of a texture under the texture mipmap limit");
                Unbound.Runtime.Stubs.Forget("Graphics.ConvertTexture standalone resize filtering");
                Unbound.Runtime.Stubs.Forget("CommandBuffer BuiltinRenderTextureType.CurrentActive with standalone GraphicsTexture");
                Unbound.Runtime.Stubs.Forget("ScreenCapture.CaptureScreenshotIntoRenderTexture standalone GraphicsTexture");
                Unbound.Runtime.Stubs.Forget("ScreenCapture.ReadScreen standalone GraphicsTexture");
                GraphicsTexture.active = null;
            }
        }

        [Fact]
        public void RenderTexturePacketFormat_DestroyedWrapper_DoesNotThrow()
        {
            var rt = new RenderTexture(16, 16, GraphicsFormat.R8G8B8A8_UNorm, GraphicsFormat.None)
            {
                name = "DestroyedPacketFormatProbe",
            };
            int liveFormat = rt.PacketFormat();
            Object.DestroyImmediate(rt);
            Assert.Throws<MissingReferenceException>(() => _ = rt.name);
            Assert.Equal(liveFormat, rt.PacketFormat());
            Assert.NotEqual(0UL, rt.EnsureCreated());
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
