using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine.Rendering
{
    [Flags]
    public enum GraphicsTextureDescriptorFlags
    {
        None = 0,
        RenderTarget = 1,
        RandomWriteTarget = 2,
    }

    public enum GraphicsTextureState
    {
        Constructed = 0,
        Initializing = 1,
        InitializedOnRenderThread = 2,
        DestroyQueued = 3,
        Destroyed = 4,
    }

    /// <summary>Descriptor for creating a standalone <see cref="GraphicsTexture"/>
    /// (matches the Unity 6000.0.71f1 Editor, tests/projects/graphicstexture).</summary>
    [Serializable]
    public unsafe partial struct GraphicsTextureDescriptor
    {
        public int width;
        public int height;
        public int depth;
        public int arrayLength;
        public GraphicsFormat format;
        public TextureDimension dimension;
        public int mipCount;
        public int numSamples;
        public GraphicsTextureDescriptorFlags flags;

        public GraphicsTextureDescriptor()
        {
            width = 0;
            height = 0;
            depth = 1;
            arrayLength = 0;
            format = GraphicsFormat.None;
            dimension = TextureDimension.None;
            mipCount = 0;
            numSamples = 1;
            flags = GraphicsTextureDescriptorFlags.None;
        }

        internal GraphicsTextureDescriptor(int width, int height, int depth, int arrayLength, GraphicsFormat format,
            TextureDimension dimension, int mipCount = 0, int numSamples = 1,
            GraphicsTextureDescriptorFlags flags = GraphicsTextureDescriptorFlags.None)
        {
            this.width = width;
            this.height = height;
            this.depth = depth;
            this.arrayLength = arrayLength;
            this.format = format;
            this.dimension = dimension;
            this.mipCount = mipCount;
            this.numSamples = numSamples;
            this.flags = flags;
        }
    }

    /// <summary>Low-level GPU texture wrapper exposed by <see cref="Texture.graphicsTexture"/> and
    /// standalone <see cref="GraphicsTexture(GraphicsTextureDescriptor)"/> allocation (matches the
    /// Unity 6000.0.71f1 Editor, tests/projects/graphicstexture).</summary>
    public unsafe partial class GraphicsTexture : IDisposable
    {
        internal IntPtr m_Ptr;
        readonly Texture m_Owner;
        ulong m_StandaloneHandle;
        GraphicsTextureDescriptor m_Descriptor;

        static long s_NextToken = 1;
        static readonly Dictionary<IntPtr, WeakReference<GraphicsTexture>> s_Instances = new Dictionary<IntPtr, WeakReference<GraphicsTexture>>();
        static GraphicsTexture s_ActiveStandalone;

        internal static GraphicsTexture ActiveStandalone => s_ActiveStandalone;

        internal static void ClearActiveStandalone() => s_ActiveStandalone = null;

        internal static void SetActiveStandaloneQuietly(GraphicsTexture gt) => s_ActiveStandalone = gt;

        internal Texture Owner => m_Owner;

        GraphicsTexture(Texture owner)
        {
            m_Owner = owner;
            RegisterToken();
        }

        public GraphicsTexture(GraphicsTextureDescriptor desc)
        {
            if (!ValidateDescriptor(desc))
                throw new ArgumentException("GraphicsTexture: Failed to initialize with provided descriptor");
            m_Descriptor = desc;
            m_StandaloneHandle = AllocateStandalone(desc);
            RegisterToken();
        }

        void RegisterToken()
        {
            lock (s_Instances)
            {
                m_Ptr = new IntPtr(s_NextToken++);
                s_Instances[m_Ptr] = new WeakReference<GraphicsTexture>(this);
            }
        }

        internal static GraphicsTexture Wrap(Texture owner) => new GraphicsTexture(owner);

        static bool ValidateDescriptor(in GraphicsTextureDescriptor d)
        {
            if (d.width <= 0 || d.height <= 0 || d.depth <= 0 || d.numSamples <= 0 || d.mipCount < 0)
                return false;
            if (d.format == GraphicsFormat.None)
                return false;
            switch (d.dimension)
            {
                case TextureDimension.Tex2D:
                case TextureDimension.Cube:
                    if (d.depth != 1 || d.arrayLength != 0) return false;
                    break;
                case TextureDimension.Tex3D:
                    if (d.arrayLength != 0) return false;
                    break;
                case TextureDimension.Tex2DArray:
                case TextureDimension.CubeArray:
                    if (d.depth != 1 || d.arrayLength <= 0) return false;
                    break;
                default:
                    return false;
            }
            bool isRt = (d.flags & GraphicsTextureDescriptorFlags.RenderTarget) != 0;
            bool isRw = (d.flags & GraphicsTextureDescriptorFlags.RandomWriteTarget) != 0;
            if (isRw && d.numSamples > 1) return false;
            if (isRt)
            {
                bool isDepth = GraphicsFormatUtility.IsDepthFormat(d.format) || GraphicsFormatUtility.IsStencilFormat(d.format);
                if (d.dimension == TextureDimension.Tex3D && isDepth) return false;
                if (!isDepth && !SystemInfo.IsFormatSupported(d.format, GraphicsFormatUsage.Render)) return false;
            }
            if (isRw && !SystemInfo.IsFormatSupported(d.format, GraphicsFormatUsage.LoadStore)) return false;
            return true;
        }

        static int FullMipCount(in GraphicsTextureDescriptor d)
        {
            int maxDim = d.dimension == TextureDimension.Tex3D ? Math.Max(Math.Max(d.width, d.height), d.depth) : Math.Max(d.width, d.height);
            return 32 - System.Numerics.BitOperations.LeadingZeroCount((uint)Math.Max(1, maxDim));
        }

        static TexturePacket BuildStandalonePacket(in GraphicsTextureDescriptor d)
        {
            int layers = LayersFor(d);
            int fullMips = FullMipCount(d);
            int mipCount = d.mipCount == 0 ? fullMips : Math.Min(d.mipCount, fullMips);
            bool isRt = (d.flags & GraphicsTextureDescriptorFlags.RenderTarget) != 0;
            bool isRw = (d.flags & GraphicsTextureDescriptorFlags.RandomWriteTarget) != 0;
            bool isDepth = GraphicsFormatUtility.IsDepthFormat(d.format) || GraphicsFormatUtility.IsStencilFormat(d.format);
            GraphicsFormat colorFmt = isDepth ? GraphicsFormat.None : d.format;
            GraphicsFormat depthFmt = isDepth ? d.format : GraphicsFormat.None;
            if (!isDepth && GraphicsFormatUtility.IsCompressedFormat(colorFmt))
                Stubs.Ignored("GraphicsTexture standalone compressed format",
                    $"standalone GraphicsTexture with compressed format {colorFmt} is not supported yet; allocating an RGBA8 placeholder");
            int rtFlags = (isRt ? 1 : 0) | (isRw ? 2 : 0) | (Math.Clamp(d.numSamples, 1, 8) << 8)
                | (isRt && Compat.RenderingMeasured ? (RenderTexture.DeferredMipUpdates | RenderTexture.RetainedMsaaResolve | RenderTexture.DepthSamplerState) : 0)
                | RenderTexture.PackedChannelBitsOf(colorFmt);
            if ((rtFlags & TexturePacket.ScreenOrder) == 0 && TexturePacket.IsBlueFirst(colorFmt))
                rtFlags |= TexturePacket.BlueFirst;
            return new TexturePacket
            {
                Width = d.width,
                Height = d.height,
                Format = RenderTexture.PacketFormatOf(colorFmt, depthFmt, "GraphicsTexture"),
                MipCount = mipCount,
                FilterMode = (int)FilterMode.Bilinear,
                WrapU = (int)TextureWrapMode.Clamp,
                WrapV = (int)TextureWrapMode.Clamp,
                WrapW = (int)TextureWrapMode.Clamp,
                AnisoLevel = 1,
                RenderTarget = rtFlags,
                DepthBits = isDepth ? RenderTexture.StoredDepthBitsOf(depthFmt) : 0,
                Layers = layers,
                Dimension = d.dimension != TextureDimension.Tex2D || layers > 1 ? (int)d.dimension : 0,
            };
        }

        static ulong AllocateStandalone(in GraphicsTextureDescriptor d)
        {
            ulong handle = RenderHandles.Next();
            var packet = BuildStandalonePacket(d);
            if (Native.IsReady) Native.UploadTexture(handle, &packet);
            return handle;
        }

        static int LayersFor(in GraphicsTextureDescriptor d) => d.dimension switch
        {
            TextureDimension.Cube => 6,
            TextureDimension.Tex2DArray => Math.Max(1, d.arrayLength),
            TextureDimension.CubeArray => Math.Max(1, d.arrayLength) * 6,
            TextureDimension.Tex3D => Math.Max(1, d.depth),
            _ => 1,
        };

        void ThrowIfDisposed()
        {
            if (m_Ptr == IntPtr.Zero) throw new NullReferenceException();
        }

        public GraphicsTextureState state
        {
            get
            {
                ThrowIfDisposed();
                if (m_Owner is null) return GraphicsTextureState.InitializedOnRenderThread;
                if (m_Owner == null) return GraphicsTextureState.Destroyed;
                if (m_Owner is RenderTexture rt)
                    return rt.IsCreated() ? GraphicsTextureState.InitializedOnRenderThread : GraphicsTextureState.Constructed;
                if (m_Owner is WebCamTexture)
                    return GraphicsTextureState.Constructed;
                return GraphicsTextureState.InitializedOnRenderThread;
            }
        }

        public GraphicsTextureDescriptor descriptor
        {
            get
            {
                ThrowIfDisposed();
                if (state == GraphicsTextureState.Constructed || state == GraphicsTextureState.Destroyed)
                    throw new InvalidOperationException("GraphicsTexture is not initialized.");
                return m_Owner is not null ? DescriptorOf(m_Owner) : m_Descriptor;
            }
        }

        internal static GraphicsTextureDescriptor DescriptorOf(Texture tex)
        {
            if (tex is RenderTexture rt)
            {
                var rd = rt.descriptor;
                var flags = GraphicsTextureDescriptorFlags.RenderTarget;
                if (rd.enableRandomWrite) flags |= GraphicsTextureDescriptorFlags.RandomWriteTarget;
                var dim = rd.dimension;
                int depth = dim == TextureDimension.Tex3D ? Math.Max(1, rd.volumeDepth) : 1;
                int arrLen = dim == TextureDimension.Tex2DArray ? Math.Max(1, rd.volumeDepth)
                    : dim == TextureDimension.CubeArray ? Math.Max(1, rd.volumeDepth / 6) : 0;
                var fmt = rd.graphicsFormat != GraphicsFormat.None ? rd.graphicsFormat : rd.depthStencilFormat;
                return new GraphicsTextureDescriptor(rd.width, rd.height, depth, arrLen, fmt, dim, rt.mipmapCount, Math.Max(1, rd.msaaSamples), flags);
            }
            var tDim = tex.dimension;
            int tDepth = tex is Texture3D t3d ? t3d.depth : 1;
            int tArr = tex is Texture2DArray t2da ? t2da.depth
                : tex is CubemapArray ca ? ca.cubemapCount : 0;
            return new GraphicsTextureDescriptor(tex.width, tex.height, tDepth, tArr, tex.graphicsFormat, tDim, tex.mipmapCount, 1, GraphicsTextureDescriptorFlags.None);
        }

        internal bool IsValidRenderTarget
        {
            get
            {
                if (m_Ptr == IntPtr.Zero) return false;
                if (m_Owner is not null)
                    return m_Owner is RenderTexture rt && rt != null && rt.IsCreated();
                return (m_Descriptor.flags & GraphicsTextureDescriptorFlags.RenderTarget) != 0 && m_StandaloneHandle != 0;
            }
        }

        internal ulong Handle
        {
            get
            {
                if (m_Ptr == IntPtr.Zero) return 0;
                if (m_Owner is not null) return m_Owner != null ? TextureHandles.Of(m_Owner) : 0;
                return m_StandaloneHandle;
            }
        }

        internal int Width => m_Owner is not null ? (m_Owner != null ? m_Owner.width : 0) : m_Descriptor.width;
        internal int Height => m_Owner is not null ? (m_Owner != null ? m_Owner.height : 0) : m_Descriptor.height;
        internal GraphicsFormat Format
        {
            get
            {
                if (m_Owner is null) return m_Descriptor.format;
                if (m_Owner == null) return GraphicsFormat.None;
                if (m_Owner is RenderTexture rt)
                {
                    var rd = rt.descriptor;
                    return rd.graphicsFormat != GraphicsFormat.None ? rd.graphicsFormat : rd.depthStencilFormat;
                }
                return m_Owner.graphicsFormat;
            }
        }
        internal TextureDimension Dimension => m_Owner is not null ? (m_Owner != null ? m_Owner.dimension : TextureDimension.None) : m_Descriptor.dimension;
        internal int MipCount
        {
            get
            {
                if (m_Owner is not null) return m_Owner != null ? m_Owner.mipmapCount : 0;
                int fullMips = FullMipCount(m_Descriptor);
                return m_Descriptor.mipCount > 0 ? Math.Min(m_Descriptor.mipCount, fullMips) : fullMips;
            }
        }
        internal int GpuLayers => m_Owner is not null ? (m_Owner != null ? Immediate.GpuLayers(m_Owner) : 0) : LayersFor(m_Descriptor);
        internal int NumSamples => m_Owner is not null ? (m_Owner is RenderTexture rt && rt != null ? Math.Max(1, rt.antiAliasing) : 1) : m_Descriptor.numSamples;
        internal bool IsRenderTarget => m_Owner is not null ? m_Owner is RenderTexture : (m_Descriptor.flags & GraphicsTextureDescriptorFlags.RenderTarget) != 0;

        public static GraphicsTexture active
        {
            get
            {
                if (s_ActiveStandalone != null) return s_ActiveStandalone;
                var rt = RenderTexture.active;
                return rt != null ? rt.graphicsTexture : null;
            }
            set
            {
                if (value == null)
                {
                    s_ActiveStandalone = null;
                    RenderTexture.active = null;
                    return;
                }
                if (!value.IsValidRenderTarget)
                {
                    Debug.LogWarning("Failed to set the active render target, ensure that it is a valid render target.");
                    s_ActiveStandalone = null;
                    RenderTexture.active = null;
                    return;
                }
                if (value.m_Owner is RenderTexture ownerRt)
                {
                    s_ActiveStandalone = null;
                    RenderTexture.active = ownerRt;
                    return;
                }
                RenderTexture.SetActiveQuietly(null);
                s_ActiveStandalone = value;
                GfxStream.SetTarget(value.m_StandaloneHandle, 0, 0, 0, value.GpuLayers);
            }
        }

        public void Dispose()
        {
            ThrowIfDisposed();
            GC.SuppressFinalize(this);
            ReleaseInternal(fromFinalizer: false);
        }

        ~GraphicsTexture()
        {
            if (m_Ptr != IntPtr.Zero) ReleaseInternal(fromFinalizer: true);
        }

        void ReleaseInternal(bool fromFinalizer)
        {
            var ptr = m_Ptr;
            m_Ptr = IntPtr.Zero;
            if (ptr != IntPtr.Zero)
                lock (s_Instances) s_Instances.Remove(ptr);
            // Finalizers run on the GC thread where UnityEngine.Object operators and native calls
            // must not run; post standalone GPU texture release to the main thread.
            if (fromFinalizer)
            {
                if (m_Owner is null && m_StandaloneHandle != 0)
                {
                    ulong handle = m_StandaloneHandle;
                    m_StandaloneHandle = 0;
                    MainThreadContext.Instance.Post(static state =>
                    {
                        if (Native.IsReady) Native.ReleaseTexture((ulong)state);
                    }, handle);
                }
                return;
            }
            if (m_Owner is null)
            {
                if (ReferenceEquals(s_ActiveStandalone, this))
                {
                    Debug.LogWarning("Destroying graphics texture that is set to be GraphicsTexture.active!");
                    s_ActiveStandalone = null;
                    RenderTexture.active = null;
                }
                if (m_StandaloneHandle != 0)
                {
                    if (Native.IsReady) Native.ReleaseTexture(m_StandaloneHandle);
                    m_StandaloneHandle = 0;
                }
            }
        }

        internal void UploadData(IntPtr data, int size)
        {
            if (m_Ptr == IntPtr.Zero) throw new ObjectDisposedException(nameof(GraphicsTexture));
            if (data == IntPtr.Zero || size <= 0)
            {
                Debug.LogError("No texture data provided to GraphicsTexture.UploadData");
                return;
            }
            if (m_Owner is not null)
            {
                Stubs.Ignored("GraphicsTexture.UploadData wrapped Texture",
                    "uploading raw bytes through a Texture.graphicsTexture wrapper is not supported yet");
                return;
            }
            if (IsRenderTarget)
            {
                Debug.LogError("GraphicsTexture: Cannot upload data to graphics texture initialized as a render target.");
                return;
            }
            var bytes = new byte[size];
            Marshal.Copy(data, bytes, 0, size);
            UploadData(bytes);
        }

        internal void UploadData(byte[] data)
        {
            if (m_Ptr == IntPtr.Zero) throw new ObjectDisposedException(nameof(GraphicsTexture));
            if (data == null || data.Length == 0)
            {
                Debug.LogError("No texture data provided to GraphicsTexture.UploadData");
                return;
            }
            if (m_Owner is not null)
            {
                Stubs.Ignored("GraphicsTexture.UploadData wrapped Texture",
                    "uploading raw bytes through a Texture.graphicsTexture wrapper is not supported yet");
                return;
            }
            if (IsRenderTarget)
            {
                Debug.LogError("GraphicsTexture: Cannot upload data to graphics texture initialized as a render target.");
                return;
            }
            if (GpuLayers > 1 || MipCount > 1)
            {
                Stubs.Ignored("GraphicsTexture.UploadData multi-mip or multi-layer",
                    "uploading data to multi-mip, 3D, cube, or array standalone GraphicsTexture is not supported yet");
                return;
            }
            if (!IsByteExactUploadFormat(m_Descriptor.format))
            {
                Stubs.Ignored("GraphicsTexture.UploadData non-byte-exact format",
                    $"uploading raw bytes to standalone GraphicsTexture format {m_Descriptor.format} is not supported yet");
                return;
            }
            uint expected = GraphicsFormatUtility.ComputeMipmapSize(m_Descriptor.width, m_Descriptor.height, m_Descriptor.format);
            if (data.Length < expected)
            {
                Debug.LogError($"GraphicsTexture: Insufficient data size {data.Length} to upload to graphics texture with total size {expected}");
                return;
            }
            if (m_StandaloneHandle == 0 || !Native.IsReady) return;
            fixed (byte* p = data)
            {
                var packet = BuildStandalonePacket(m_Descriptor);
                packet.Data = p;
                packet.DataLength = data.Length;
                Native.UploadTexture(m_StandaloneHandle, &packet);
            }
        }

        /// <summary>Formats whose raw caller byte layout matches the native texture uploader
        /// without float4/RGBA8 conversion or channel swizzling.</summary>
        static bool IsByteExactUploadFormat(GraphicsFormat f) => f switch
        {
            GraphicsFormat.R8_UNorm or GraphicsFormat.R8G8_UNorm
                or GraphicsFormat.R8G8B8A8_UNorm or GraphicsFormat.R8G8B8A8_SRGB
                or GraphicsFormat.R32G32B32A32_SFloat => true,
            _ => false,
        };

        internal unsafe static partial class BindingsMarshaller
        {
            public static IntPtr ConvertToNative(GraphicsTexture graphicsTexture) =>
                graphicsTexture != null ? graphicsTexture.m_Ptr : IntPtr.Zero;

            public static GraphicsTexture ConvertToManaged(IntPtr ptr)
            {
                if (ptr == IntPtr.Zero) return null;
                lock (s_Instances)
                    return s_Instances.TryGetValue(ptr, out var wr) && wr.TryGetTarget(out var gt) ? gt : null;
            }
        }
    }
}
