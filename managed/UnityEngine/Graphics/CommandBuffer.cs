using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine.Rendering
{
    /// <summary>A render target named by a texture, a built-in target or a shader property (a
    /// command buffer's temporary): resolved when the command executes.</summary>
    public partial struct RenderTargetIdentifier : IEquatable<RenderTargetIdentifier>
    {
        public const int AllDepthSlices = -1;

        BuiltinRenderTextureType m_Type;
        int m_NameID;
        int m_InstanceID;
        IntPtr m_BufferPointer;
        int m_MipLevel;
        CubemapFace m_CubeFace;
        int m_DepthSlice;

        public RenderTargetIdentifier(BuiltinRenderTextureType type)
        {
            m_Type = type;
            m_NameID = -1;
            m_InstanceID = 0;
            m_BufferPointer = IntPtr.Zero;
            m_MipLevel = 0;
            m_CubeFace = CubemapFace.Unknown;
            m_DepthSlice = 0;
        }

        public RenderTargetIdentifier(BuiltinRenderTextureType type, [Internal.DefaultValue("0")] int mipLevel = 0, [Internal.DefaultValue("CubemapFace.Unknown")] CubemapFace cubeFace = (global::UnityEngine.CubemapFace)(-1), [Internal.DefaultValue("0")] int depthSlice = 0)
            : this(type)
        {
            m_MipLevel = mipLevel;
            m_CubeFace = cubeFace;
            m_DepthSlice = depthSlice;
        }

        public RenderTargetIdentifier(string name) : this(Shader.PropertyToID(name)) { }

        public RenderTargetIdentifier(string name, [Internal.DefaultValue("0")] int mipLevel = 0, [Internal.DefaultValue("CubemapFace.Unknown")] CubemapFace cubeFace = (global::UnityEngine.CubemapFace)(-1), [Internal.DefaultValue("0")] int depthSlice = 0)
            : this(Shader.PropertyToID(name), mipLevel, cubeFace, depthSlice) { }

        public RenderTargetIdentifier(int nameID) : this(BuiltinRenderTextureType.PropertyName) => m_NameID = nameID;

        public RenderTargetIdentifier(int nameID, [Internal.DefaultValue("0")] int mipLevel = 0, [Internal.DefaultValue("CubemapFace.Unknown")] CubemapFace cubeFace = (global::UnityEngine.CubemapFace)(-1), [Internal.DefaultValue("0")] int depthSlice = 0)
            : this(nameID)
        {
            m_MipLevel = mipLevel;
            m_CubeFace = cubeFace;
            m_DepthSlice = depthSlice;
        }

        public RenderTargetIdentifier(RenderTargetIdentifier renderTargetIdentifier, int mipLevel, [Internal.DefaultValue("CubemapFace.Unknown")] CubemapFace cubeFace = (global::UnityEngine.CubemapFace)(-1), [Internal.DefaultValue("0")] int depthSlice = 0)
        {
            this = renderTargetIdentifier;
            m_MipLevel = mipLevel;
            m_CubeFace = cubeFace;
            m_DepthSlice = depthSlice;
        }

        public RenderTargetIdentifier(Texture tex)
            : this(tex == null ? BuiltinRenderTextureType.None : tex is RenderTexture ? BuiltinRenderTextureType.RenderTexture : BuiltinRenderTextureType.BindableTexture)
        {
            m_InstanceID = tex != null ? tex.GetInstanceID() : 0;
        }

        public RenderTargetIdentifier(Texture tex, [Internal.DefaultValue("0")] int mipLevel = 0, [Internal.DefaultValue("CubemapFace.Unknown")] CubemapFace cubeFace = (global::UnityEngine.CubemapFace)(-1), [Internal.DefaultValue("0")] int depthSlice = 0)
            : this(tex)
        {
            m_MipLevel = mipLevel;
            m_CubeFace = cubeFace;
            m_DepthSlice = depthSlice;
        }

        public static implicit operator RenderTargetIdentifier(BuiltinRenderTextureType type) => new RenderTargetIdentifier(type);
        public static implicit operator RenderTargetIdentifier(string name) => new RenderTargetIdentifier(name);
        public static implicit operator RenderTargetIdentifier(int nameID) => new RenderTargetIdentifier(nameID);
        public static implicit operator RenderTargetIdentifier(Texture tex) => new RenderTargetIdentifier(tex);

        internal BuiltinRenderTextureType Type => m_Type;
        internal int NameID => m_NameID;
        internal int InstanceID => m_InstanceID;
        internal int MipLevel => m_MipLevel;
        internal int Slice => m_CubeFace != CubemapFace.Unknown ? (int)m_CubeFace : Math.Max(0, m_DepthSlice);
        internal CubemapFace CubeFace => m_CubeFace;
        internal int DepthSlice => m_DepthSlice;

        public override string ToString() =>
            $"Type {m_Type} NameID {m_NameID} InstanceID {m_InstanceID} BufferPointer {m_BufferPointer} MipLevel {m_MipLevel} CubeFace {m_CubeFace} DepthSlice {m_DepthSlice}";

        public override int GetHashCode() => HashCode.Combine(m_Type, m_NameID, m_InstanceID, m_BufferPointer, m_MipLevel, m_CubeFace, m_DepthSlice);

        public bool Equals(RenderTargetIdentifier rhs) =>
            m_Type == rhs.m_Type && m_NameID == rhs.m_NameID && m_InstanceID == rhs.m_InstanceID && m_BufferPointer == rhs.m_BufferPointer
            && m_MipLevel == rhs.m_MipLevel && m_CubeFace == rhs.m_CubeFace && m_DepthSlice == rhs.m_DepthSlice;

        public override bool Equals(object obj) => obj is RenderTargetIdentifier other && Equals(other);

        public static bool operator ==(RenderTargetIdentifier lhs, RenderTargetIdentifier rhs) => lhs.Equals(rhs);
        public static bool operator !=(RenderTargetIdentifier lhs, RenderTargetIdentifier rhs) => !lhs.Equals(rhs);
    }

    /// <summary>
    /// A list of rendering commands, recorded and executed later (Graphics.ExecuteCommandBuffer, a
    /// camera event, a light event). Each command runs on the stream when executed, with targets
    /// resolved then.
    /// </summary>
    public partial class CommandBuffer : IDisposable
    {
        /// <summary>What a command needs when it runs.</summary>
        internal sealed class Context
        {
            /// <summary>The camera rendering (null for Graphics.ExecuteCommandBuffer).</summary>
            internal Camera Camera;
            /// <summary>The camera's target: its render texture, the texture that stands for the
            /// screen while the camera draws, or null for the screen.</summary>
            internal RenderTexture CameraTarget;
            /// <summary>The camera draws to the screen (CameraTarget, if any, stands for it).</summary>
            internal bool Screen;
            /// <summary>An executed command set the render targets, even if it selected the same images.</summary>
            internal bool BoundTargets;
            internal bool MeasureImmediateMaterialDraws;
            /// <summary>ScriptableRenderContext.ExecuteCommandBuffer leaves SetShadowSamplingMode
            /// changes active after the buffer finishes; Graphics.ExecuteCommandBuffer and built-in
            /// camera/light events restore CompareDepths and the saved filterMode (tests/projects/shadowsampling).
            /// Only a single modified shadow map is tracked per buffer (changing multiple distinct
            /// shadow maps in one command buffer is unmeasured).</summary>
            internal bool KeepShadowSamplingMode;
            internal RenderTexture ModifiedShadowMap;
            internal FilterMode SavedShadowFilterMode;

            internal void ObserveMaterialDraw(Material material)
            {
                if (MeasureImmediateMaterialDraws) material.RealizeProfilerPropertyStorage();
                else material.MarkProfilerDrawEmitted();
            }
        }

        /// <summary>Temporaries made by GetTemporaryRT, by property id, until released or the end
        /// of the camera's rendering (or of Graphics.ExecuteCommandBuffer).</summary>
        internal static readonly Dictionary<int, RenderTexture> NamedTemporaries = new Dictionary<int, RenderTexture>();

        readonly List<Action<Context>> m_Commands = new List<Action<Context>>();
        /// <summary>The name a new buffer has in Unity 6000.0.71f1 (tests/projects/defaultcontrols
        /// cmd.*; other releases unmeasured, empty).</summary>
        const string DefaultName = "Unnamed command buffer";
        string m_Name = Compat.DefaultConstructorStateMeasured ? DefaultName : "";
        CommandBufferExecutionFlags m_ExecutionFlags;
        bool m_Disposed;
        // What a camera's halos depend on (Unbound.Runtime.Halos): the color-only and other
        // ClearRenderTarget commands and the SetGlobalFloat commands recorded.
        int m_ColorClears, m_OtherClears, m_GlobalFloats;

        internal int CommandCount => m_Commands.Count;
        internal int ColorClears => m_ColorClears;
        internal int OtherClears => m_OtherClears;
        internal int GlobalFloats => m_GlobalFloats;
        internal CommandBufferExecutionFlags ExecutionFlags => m_ExecutionFlags;
        internal bool IsDisposed => m_Disposed;

        public CommandBuffer() { }

        public string name { get => m_Name; set => m_Name = value ?? ""; }

        // The commands' encoded size: each command starts on a 4-byte boundary and takes the size
        // the Editor gives that kind of command; a kind not measured counts 64 bytes (measured:
        // tests/projects/runtimeapis size.*).
        int m_Size;
        const int UnmeasuredCommandSize = 64;
        /// <summary>A compute parameter's size before its values, 4 bytes each component (measured:
        /// size.compute_float, compute_vector, compute_matrix, compute_floats2 and 4,
        /// compute_vector_array2, compute_matrix_array2).</summary>
        const int ComputeParamSize = 20;
        /// <summary>SetBufferData's size before its data (measured: size.set_buffer_data4 and 16).</summary>
        const int BufferDataSize = 32;
        /// <summary>A SetRenderTarget with a depth target or several colors, whatever their count
        /// and level (measured: tests/projects/cmdbuffers bind.size.*; runtimeapis
        /// size.set_render_targets2 and 3).</summary>
        const int TargetsCommandSize = 152;
        // Measured by tests/projects/textureformats rt.commandResolve.*.
        const int ResolveSurfaceCommandSize = 12;

        public int sizeInBytes => m_Size;

        void Grow(int size) => m_Size = ((m_Size + 3) & ~3) + size;

        public void Clear()
        {
            m_Commands.Clear();
            m_Size = 0;
            m_ColorClears = m_OtherClears = m_GlobalFloats = 0;
            ReleaseOwnedArrays();
        }

        public void Dispose()
        {
            Clear();
            m_Disposed = true;
        }

        public void Release() => Dispose();

        internal void EnsureNotDisposed()
        {
            if (m_Disposed) throw new NullReferenceException();
        }

        void Add(Action<Context> command, int size = UnmeasuredCommandSize)
        {
            m_Commands.Add(command);
            Grow(size);
        }

        /// <summary>Records a command that does nothing on this device (it still takes space in the
        /// buffer).</summary>
        internal void AddWithoutEffect(int size) => Add(s_WithoutEffect, size);
        static readonly Action<Context> s_WithoutEffect = _ => { };

        /// <summary>Runs the commands now (Graphics.ExecuteCommandBuffer): temporaries it does not
        /// release are released after.</summary>
        internal void Execute(Context context)
        {
            ExecuteIn(context);
            ReleaseNamedTemporaries();
        }

        /// <summary>Runs the commands now within a camera's rendering.</summary>
        internal void ExecuteIn(Context context)
        {
            context.ModifiedShadowMap = null;
            try
            {
                foreach (var command in m_Commands)
                {
                    try { command(context); }
                    catch (InvalidOperationException) when (GraphicsFences.IsDeadlockException) { throw; }
                    catch (Exception e) { Debug.LogException(e); }
                }
            }
            finally
            {
                if (!context.KeepShadowSamplingMode && context.ModifiedShadowMap != null)
                {
                    var shadowMap = context.ModifiedShadowMap;
                    var savedFilter = context.SavedShadowFilterMode;
                    context.ModifiedShadowMap = null;
                    shadowMap.ApplyShadowSamplingState(ShadowSamplingMode.CompareDepths, savedFilter);
                }
                else
                {
                    context.ModifiedShadowMap = null;
                }
            }
        }

        internal static void ReleaseNamedTemporaries()
        {
            foreach (var t in NamedTemporaries.Values) RenderTexture.ReleaseTemporary(t);
            NamedTemporaries.Clear();
        }

        /// <summary>The texture an identifier names when the command runs (null: the screen).</summary>
        internal static Texture Resolve(in RenderTargetIdentifier id, Context context)
        {
            switch (id.Type)
            {
                case BuiltinRenderTextureType.CameraTarget:
                // The camera target's depth buffer: as a target it is the camera target's own.
                case BuiltinRenderTextureType.Depth:
                    return context.CameraTarget;
                case BuiltinRenderTextureType.CurrentActive:
                    if (RenderTexture.ActiveTarget == null && GraphicsTexture.ActiveStandalone != null)
                        Stubs.Ignored("CommandBuffer BuiltinRenderTextureType.CurrentActive with standalone GraphicsTexture",
                            "resolving CurrentActive to a standalone GraphicsTexture is not supported yet");
                    return RenderTexture.ActiveTarget;
                case BuiltinRenderTextureType.PropertyName:
                    if (NamedTemporaries.TryGetValue(id.NameID, out var temporary)) return temporary;
                    return Shader.GetGlobalTexture(id.NameID);
                case BuiltinRenderTextureType.RenderTexture:
                case BuiltinRenderTextureType.BindableTexture:
                    return ObjectRegistry.FindById(id.InstanceID) as Texture;
                case BuiltinRenderTextureType.None:
                    return null;
                default:
                    Debug.LogWarning($"Unbound: the built-in render target {id.Type} is not supported yet; the camera target stands in.");
                    return context.CameraTarget;
            }
        }

        static ulong HandleOf(in RenderTargetIdentifier id, Context context) => TextureHandles.Of(Resolve(id, context));

        // ------------------------------------------------------------ targets

        /// <summary>Makes every SetRenderTarget overload but (rt, mipLevel) throw while set; the
        /// render graph sets it around native render passes. The release's declaration and checks;
        /// tests/projects/srpmembers guard.*.</summary>
        public static bool ThrowOnSetRenderTarget;

        static void CheckThrowOnSetRenderTarget()
        {
            if (ThrowOnSetRenderTarget) throw new Exception("Setrendertarget is not allowed in this context");
        }

        // A target set by its identifier alone draws into the identifier's mip, face and slice
        // (measured, tests/projects/droppedparams slice.cmd.clear.identifier.*).
        public void SetRenderTarget(RenderTargetIdentifier rt)
        {
            CheckThrowOnSetRenderTarget();
            SetTarget(rt, rt.MipLevel, rt.CubeFace, rt.DepthSlice);
        }

        // The Editor refuses the Clear load action when the command is recorded (measured,
        // tests/projects/droppedparams load.*); Load, DontCare and the store actions change nothing
        // a later read sees on its GL device.
        public void SetRenderTarget(RenderTargetIdentifier rt, RenderBufferLoadAction loadAction, RenderBufferStoreAction storeAction)
        {
            CheckThrowOnSetRenderTarget();
            RefuseClearLoad(loadAction);
            SetRenderTarget(rt);
        }

        public void SetRenderTarget(RenderTargetIdentifier rt, RenderBufferLoadAction colorLoadAction, RenderBufferStoreAction colorStoreAction,
            RenderBufferLoadAction depthLoadAction, RenderBufferStoreAction depthStoreAction)
        {
            CheckThrowOnSetRenderTarget();
            RefuseClearLoad(colorLoadAction);
            RefuseClearLoad(depthLoadAction);
            SetRenderTarget(rt);
        }

        static void RefuseClearLoad(RenderBufferLoadAction action)
        {
            if (action == RenderBufferLoadAction.Clear) throw new ArgumentException("RenderBufferLoadAction.Clear is not supported");
        }
        /// <summary>The one overload the release does not guard with <see cref="ThrowOnSetRenderTarget"/>.</summary>
        public void SetRenderTarget(RenderTargetIdentifier rt, int mipLevel) => SetTarget(rt, mipLevel, CubemapFace.Unknown, 0);
        public void SetRenderTarget(RenderTargetIdentifier rt, int mipLevel, CubemapFace cubemapFace) => SetRenderTarget(rt, mipLevel, cubemapFace, 0);

        public void SetRenderTarget(RenderTargetIdentifier rt, int mipLevel, CubemapFace cubemapFace, int depthSlice)
        {
            CheckThrowOnSetRenderTarget();
            SetTarget(rt, mipLevel, cubemapFace, depthSlice);
        }

        void SetTarget(RenderTargetIdentifier rt, int mipLevel, CubemapFace cubemapFace, int depthSlice) =>
            Add(c =>
            {
                BindTarget(Resolve(rt, c), mipLevel, cubemapFace != CubemapFace.Unknown ? (int)cubemapFace : depthSlice);
                c.BoundTargets = true;
            }, 36);

        /// <summary>Draws go into <paramref name="color"/> (null: the screen) and its own depth
        /// buffer, which becomes the active render texture.</summary>
        static void BindTarget(Texture color, int mipLevel = 0, int slice = 0)
        {
            RenderTexture.SetActiveQuietly(color as RenderTexture);
            GfxStream.SetTarget(TextureHandles.Of(color), 0, mipLevel, slice, GfxStream.LayersOf(color));
        }

        /// <summary>Binds <paramref name="camera"/>'s target as SetRenderTarget(CameraTarget) does
        /// while the camera renders (ScriptableRenderContext.SetupCameraProperties).</summary>
        internal static void BindCameraTarget(Camera camera) => BindTarget(camera.targetTexture);

        public void SetRenderTarget(RenderTargetIdentifier color, RenderTargetIdentifier depth)
        {
            CheckThrowOnSetRenderTarget();
            SetRenderTarget(color, depth, color.MipLevel, color.CubeFace, color.DepthSlice);
        }
        public void SetRenderTarget(RenderTargetIdentifier color, RenderTargetIdentifier depth, int mipLevel) => SetRenderTarget(color, depth, mipLevel, CubemapFace.Unknown, 0);
        public void SetRenderTarget(RenderTargetIdentifier color, RenderTargetIdentifier depth, int mipLevel, CubemapFace cubemapFace) => SetRenderTarget(color, depth, mipLevel, cubemapFace, 0);

        public void SetRenderTarget(RenderTargetIdentifier color, RenderTargetIdentifier depth, int mipLevel, CubemapFace cubemapFace, int depthSlice)
        {
            CheckThrowOnSetRenderTarget();
            SetTargets(color, depth, mipLevel, cubemapFace, depthSlice);
        }

        void SetTargets(RenderTargetIdentifier color, RenderTargetIdentifier depth, int mipLevel, CubemapFace cubemapFace, int depthSlice) => Add(c =>
        {
            c.BoundTargets = true;
            if (color.Type == BuiltinRenderTextureType.None || depth.Type == BuiltinRenderTextureType.None)
            {
                BindNothing();
                return;
            }
            var colorTexture = Resolve(color, c);
            ulong colorHandle = TextureHandles.Of(colorTexture);
            ulong depthHandle = depth == color ? 0 : TextureHandles.Of(Resolve(depth, c));
            RenderTexture.SetActiveQuietly(colorTexture as RenderTexture);
            GfxStream.SetTarget(colorHandle, depthHandle, mipLevel, cubemapFace != CubemapFace.Unknown ? (int)cubemapFace : depthSlice, GfxStream.LayersOf(colorTexture));
        }, TargetsCommandSize);

        /// <summary>A color or depth target of <see cref="BuiltinRenderTextureType.None"/> given with
        /// the other (a binding, an array, a color with a depth target) binds nothing: later draws
        /// and clears go nowhere, not into the target bound before (measured on the Editor's GL
        /// device: tests/projects/cmdbuffers bind.noneDepth.*, bind.noneColor). A None identifier
        /// alone is unmeasured and still binds the screen.</summary>
        static void BindNothing()
        {
            RenderTexture.SetActiveQuietly(null);
            GfxStream.SetTarget(GfxStream.NoTexture, GfxStream.NoTexture);
        }

        public void SetRenderTarget(RenderTargetIdentifier color, RenderBufferLoadAction colorLoadAction, RenderBufferStoreAction colorStoreAction,
            RenderTargetIdentifier depth, RenderBufferLoadAction depthLoadAction, RenderBufferStoreAction depthStoreAction)
        {
            CheckThrowOnSetRenderTarget();
            RefuseClearLoad(colorLoadAction);
            RefuseClearLoad(depthLoadAction);
            SetRenderTarget(color, depth);
        }

        public void SetRenderTarget(RenderTargetIdentifier[] colors, RenderTargetIdentifier depth)
        {
            CheckThrowOnSetRenderTarget();
            SetRenderTarget(colors, depth, 0, CubemapFace.Unknown, 0);
        }

        /// <summary>Several colors at once (the fragment program's outputs in order) and a depth buffer.</summary>
        public void SetRenderTarget(RenderTargetIdentifier[] colors, RenderTargetIdentifier depth, int mipLevel, CubemapFace cubemapFace, int depthSlice)
        {
            CheckThrowOnSetRenderTarget();
            if (colors == null || colors.Length == 0) throw new ArgumentException("colors must not be empty");
            SetColorTargets((RenderTargetIdentifier[])colors.Clone(), depth, mipLevel, cubemapFace != CubemapFace.Unknown ? (int)cubemapFace : depthSlice);
        }

        /// <summary>Records a binding of <paramref name="colors"/> (the command's own copy) and
        /// <paramref name="depth"/> at one level: a draw writes each fragment output into its
        /// color (measured, tests/projects/cmdbuffers bind.colors.*). A None color or depth binds
        /// nothing (<see cref="BindNothing"/>); a depth identifier that is the first color's is
        /// that color's own depth buffer.</summary>
        void SetColorTargets(RenderTargetIdentifier[] colors, RenderTargetIdentifier depth, int mipLevel, int slice)
        {
            bool none = depth.Type == BuiltinRenderTextureType.None;
            foreach (var color in colors) none |= color.Type == BuiltinRenderTextureType.None;
            var handles = new ulong[colors.Length];
            Add(c =>
            {
                c.BoundTargets = true;
                if (none)
                {
                    BindNothing();
                    return;
                }
                var first = Resolve(colors[0], c);
                for (int i = 0; i < colors.Length; i++) handles[i] = TextureHandles.Of(Resolve(colors[i], c));
                ulong depthHandle = depth == colors[0] ? 0 : TextureHandles.Of(Resolve(depth, c));
                RenderTexture.SetActiveQuietly(first as RenderTexture);
                GfxStream.SetTargets(handles, depthHandle, mipLevel, slice, GfxStream.LayersOf(first));
            }, TargetsCommandSize);
        }

        public void ClearRenderTarget(bool clearDepth, bool clearColor, Color backgroundColor) => ClearRenderTarget(clearDepth, clearColor, backgroundColor, 1f, 0);
        public void ClearRenderTarget(bool clearDepth, bool clearColor, Color backgroundColor, float depth) => ClearRenderTarget(clearDepth, clearColor, backgroundColor, depth, 0);

        public void ClearRenderTarget(bool clearDepth, bool clearColor, Color backgroundColor, [Internal.DefaultValue("1.0f")] float depth = 1f, [Internal.DefaultValue("0")] uint stencil = 0U) =>
            ClearRenderTarget((clearColor ? RTClearFlags.Color : 0) | (clearDepth ? RTClearFlags.DepthStencil : 0), backgroundColor, depth, stencil);

        public void ClearRenderTarget(RTClearFlags clearFlags, Color backgroundColor, [Internal.DefaultValue("1.0f")] float depth = 1f, [Internal.DefaultValue("0")] uint stencil = 0U)
        {
            if (clearFlags == RTClearFlags.Color) m_ColorClears++;
            else if (clearFlags != 0) m_OtherClears++;
            Add(c =>
            {
                byte flags = (byte)(((clearFlags & RTClearFlags.Color) != 0 ? GfxStream.ClearColor : 0)
                    | ((clearFlags & RTClearFlags.Depth) != 0 ? GfxStream.ClearDepth : 0)
                    | ((clearFlags & RTClearFlags.Stencil) != 0 ? GfxStream.ClearStencil : 0));
                if (flags != 0) GfxStream.Clear(flags, backgroundColor, depth, stencil);
            }, 148);
        }

        public void ClearRenderTarget(RTClearFlags clearFlags, Color[] backgroundColors, [Internal.DefaultValue("1.0f")] float depth = 1f, [Internal.DefaultValue("0")] uint stencil = 0U)
        {
            // The Editor dereferences null and accepts one through eight colors at record time.
            if (backgroundColors.Length < 1 || backgroundColors.Length > 8)
                throw new ArgumentException("The number of background colors must be between 1 and 8.", nameof(backgroundColors));
            var colors = (Color[])backgroundColors.Clone();
            if ((clearFlags & RTClearFlags.All) != RTClearFlags.None) m_OtherClears++;
            Add(c =>
            {
                if (colors.Length < (GfxStream.Current.Colors?.Length ?? 1))
                {
                    Debug.LogError("ClearRenderTarget: not enough background colors for the active render targets.");
                    return;
                }
                byte flags = (byte)(((clearFlags & RTClearFlags.Color) != 0 ? GfxStream.ClearColor : 0)
                    | ((clearFlags & RTClearFlags.Depth) != 0 ? GfxStream.ClearDepth : 0)
                    | ((clearFlags & RTClearFlags.Stencil) != 0 ? GfxStream.ClearStencil : 0));
                if (flags != 0) GfxStream.Clear(flags, colors, depth, stencil);
            });
        }

        public void SetViewport(Rect pixelRect) => Add(c => GfxStream.Viewport(pixelRect), 20);

        public void EnableScissorRect(Rect scissor) => Add(c => GfxStream.Scissor(scissor), 20);

        public void DisableScissorRect() => Add(c => GfxStream.Scissor(null), 4);

        static uint CameraMatrixFlags(Context c, in Matrix4x4 view)
        {
            var cam = ScriptableRenderContext.CurrentCamera ?? c.Camera;
            if (cam == null || !cam.m_CubeFaceCamera) return GfxStream.Current.Flags;
            return (GfxStream.Current.Flags & ~GfxStream.CameraInvertCulling)
                | Camera.CubeFaceInvertFlag(cam, view);
        }

        public void SetViewProjectionMatrices(Matrix4x4 view, Matrix4x4 proj) => Add(c => GfxStream.Camera(view, proj, CameraMatrixFlags(c, view)), 136);
        public void SetViewMatrix(Matrix4x4 view) => Add(c => GfxStream.Camera(view, GfxStream.Current.Projection, CameraMatrixFlags(c, view), GfxStream.Current.NearClip, GfxStream.Current.FarClip, GfxStream.Current.HasClipPlanes), 136);
        public void SetProjectionMatrix(Matrix4x4 proj) => Add(c => GfxStream.Camera(GfxStream.Current.View, proj, CameraMatrixFlags(c, GfxStream.Current.View)), 136);

        // ------------------------------------------------------------ temporaries

        static void ReleaseTemporaryForContext(Context c, RenderTexture rt)
        {
            if (c.ModifiedShadowMap == rt)
            {
                var savedFilter = c.SavedShadowFilterMode;
                c.ModifiedShadowMap = null;
                if (!c.KeepShadowSamplingMode)
                    rt.ApplyShadowSamplingState(ShadowSamplingMode.CompareDepths, savedFilter);
            }
            RenderTexture.ReleaseTemporary(rt);
        }

        /// <summary>A negative width or height divides the camera's pixel size.</summary>
        public void GetTemporaryRT(int nameID, RenderTextureDescriptor desc, [Internal.DefaultValue("FilterMode.Point")] FilterMode filter) => Add(c =>
        {
            var d = desc;
            if (d.width < 0) d.width = Math.Max(1, (c.Camera != null ? c.Camera.pixelWidth : Screen.width) / -d.width);
            if (d.height < 0) d.height = Math.Max(1, (c.Camera != null ? c.Camera.pixelHeight : Screen.height) / -d.height);
            if (NamedTemporaries.TryGetValue(nameID, out var previous)) ReleaseTemporaryForContext(c, previous);
            var rt = RenderTexture.GetTemporary(d);
            rt.filterMode = filter;
            NamedTemporaries[nameID] = rt;
            Shader.SetGlobalTexture(nameID, rt);
        }, 68);

        public void GetTemporaryRT(int nameID, RenderTextureDescriptor desc) => GetTemporaryRT(nameID, desc, FilterMode.Point);

        public void GetTemporaryRT(int nameID, int width, int height, [Internal.DefaultValue("0")] int depthBuffer, [Internal.DefaultValue("FilterMode.Point")] FilterMode filter,
            [Internal.DefaultValue("RenderTextureFormat.Default")] RenderTextureFormat format, [Internal.DefaultValue("RenderTextureReadWrite.Default")] RenderTextureReadWrite readWrite,
            [Internal.DefaultValue("1")] int antiAliasing, [Internal.DefaultValue("false")] bool enableRandomWrite, [Internal.DefaultValue("RenderTextureMemoryless.None")] RenderTextureMemoryless memorylessMode,
            [Internal.DefaultValue("false")] bool useDynamicScale)
        {
            var desc = new RenderTextureDescriptor(width, height, format, depthBuffer, 1, readWrite)
            {
                msaaSamples = Math.Max(1, antiAliasing),
                enableRandomWrite = enableRandomWrite,
                memoryless = memorylessMode,
                useDynamicScale = useDynamicScale,
            };
            // A legacy format the device cannot render falls back as RenderTexture.GetTemporary's
            // does (unmeasured for the command buffer, taken alike).
            var supported = RenderTexture.SupportedOrFallback(desc.graphicsFormat);
            if (supported != desc.graphicsFormat) desc.graphicsFormat = supported;
            GetTemporaryRT(nameID, desc, filter);
        }

        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite, int antiAliasing, bool enableRandomWrite, RenderTextureMemoryless memorylessMode) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, readWrite, antiAliasing, enableRandomWrite, memorylessMode, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite, int antiAliasing, bool enableRandomWrite) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, readWrite, antiAliasing, enableRandomWrite, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite, int antiAliasing) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, readWrite, antiAliasing, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, readWrite, 1, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, RenderTextureFormat format) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, RenderTextureReadWrite.Default, 1, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, RenderTextureFormat.Default, RenderTextureReadWrite.Default, 1, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, FilterMode.Point, RenderTextureFormat.Default, RenderTextureReadWrite.Default, 1, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height) =>
            GetTemporaryRT(nameID, width, height, 0, FilterMode.Point, RenderTextureFormat.Default, RenderTextureReadWrite.Default, 1, false, RenderTextureMemoryless.None, false);

        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing, bool enableRandomWrite, RenderTextureMemoryless memorylessMode, bool useDynamicScale)
        {
            var desc = new RenderTextureDescriptor(width, height, format, depthBuffer)
            {
                msaaSamples = Math.Max(1, antiAliasing),
                enableRandomWrite = enableRandomWrite,
                memoryless = memorylessMode,
                useDynamicScale = useDynamicScale,
            };
            GetTemporaryRT(nameID, desc, filter);
        }

        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing, bool enableRandomWrite, RenderTextureMemoryless memorylessMode) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, antiAliasing, enableRandomWrite, memorylessMode, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing, bool enableRandomWrite) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, antiAliasing, enableRandomWrite, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, antiAliasing, false, RenderTextureMemoryless.None, false);
        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer, FilterMode filter, GraphicsFormat format) =>
            GetTemporaryRT(nameID, width, height, depthBuffer, filter, format, 1, false, RenderTextureMemoryless.None, false);

        /// <summary>A temporary 2D array of <paramref name="slices"/> slices (at least one), sized
        /// and kept as GetTemporaryRT's (measured, tests/projects/cmdbuffers tarray.*).</summary>
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, GraphicsFormat format,
            int antiAliasing, bool enableRandomWrite, bool useDynamicScale) =>
            GetTemporaryRT(nameID, new RenderTextureDescriptor(width, height, format, depthBuffer)
            {
                dimension = TextureDimension.Tex2DArray,
                volumeDepth = Math.Max(1, slices),
                msaaSamples = Math.Max(1, antiAliasing),
                enableRandomWrite = enableRandomWrite,
                useDynamicScale = useDynamicScale,
            }, filter);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing, bool enableRandomWrite) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, antiAliasing, enableRandomWrite, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, GraphicsFormat format, int antiAliasing) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, antiAliasing, false, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, GraphicsFormat format) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, 1, false, false);

        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, RenderTextureFormat format,
            RenderTextureReadWrite readWrite, int antiAliasing, bool enableRandomWrite)
        {
            var desc = new RenderTextureDescriptor(width, height, format, depthBuffer, 1, readWrite)
            {
                dimension = TextureDimension.Tex2DArray,
                volumeDepth = Math.Max(1, slices),
                msaaSamples = Math.Max(1, antiAliasing),
                enableRandomWrite = enableRandomWrite,
            };
            GetTemporaryRT(nameID, desc, filter);
        }
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite, int antiAliasing) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, readWrite, antiAliasing, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, RenderTextureFormat format, RenderTextureReadWrite readWrite) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, readWrite, 1, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter, RenderTextureFormat format) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, format, RenderTextureReadWrite.Default, 1, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer, FilterMode filter) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, filter, RenderTextureFormat.Default, RenderTextureReadWrite.Default, 1, false);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices, int depthBuffer) =>
            GetTemporaryRTArray(nameID, width, height, slices, depthBuffer, FilterMode.Point);
        public void GetTemporaryRTArray(int nameID, int width, int height, int slices) => GetTemporaryRTArray(nameID, width, height, slices, 0, FilterMode.Point);

        public void ReleaseTemporaryRT(int nameID) => Add(c =>
        {
            if (NamedTemporaries.TryGetValue(nameID, out var rt))
            {
                ReleaseTemporaryForContext(c, rt);
                NamedTemporaries.Remove(nameID);
            }
        }, 8);

        // ------------------------------------------------------------ drawing

        public void DrawMesh(Mesh mesh, Matrix4x4 matrix, Material material, int submeshIndex, int shaderPass, MaterialPropertyBlock properties) =>
            DrawMeshCommand(mesh, matrix, material, submeshIndex, shaderPass, properties, 84);

        void DrawMeshCommand(Mesh mesh, Matrix4x4 matrix, Material material, int submeshIndex, int shaderPass, MaterialPropertyBlock properties, int size)
        {
            if (mesh == null) throw new ArgumentNullException(nameof(mesh));
            if (material == null) throw new ArgumentNullException(nameof(material));
            var values = properties != null && !properties.isEmpty ? new Dictionary<int, object>(properties.m_Values) : null;
            Add(c =>
            {
                ulong meshHandle = mesh.Sync();
                ulong materialHandle = material.Sync(profileDraw: false);
                c.ObserveMaterialDraw(material);
                if (shaderPass < 0) Unbound.Runtime.Profiling.RenderStats.NextDrawAllPasses(material);
                Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(mesh, submeshIndex);
                GfxStream.Draw(meshHandle, submeshIndex, materialHandle, shaderPass < 0 ? GfxStream.AllPasses : shaderPass, matrix, Color.white, properties: values, rawWinding: Unbound.Runtime.Compat.ImmediateMeshKeepsWinding);
            }, size);
        }

        /// <summary>The first <paramref name="count"/> meshes, each with its matrix and submesh, in one
        /// material (the 2D renderer's light batches): as many draws.</summary>
        public void DrawMultipleMeshes(Matrix4x4[] matrices, Mesh[] meshes, int[] subsetIndices, int count, Material material, int shaderPass, MaterialPropertyBlock properties)
        {
            if (matrices == null) throw new ArgumentNullException(nameof(matrices));
            if (meshes == null) throw new ArgumentNullException(nameof(meshes));
            if (subsetIndices == null) throw new ArgumentNullException(nameof(subsetIndices));
            if (material == null) throw new ArgumentNullException(nameof(material));
            if (count < 0 || count > matrices.Length || count > meshes.Length || count > subsetIndices.Length)
                throw new ArgumentOutOfRangeException(nameof(count), "count exceeds the arrays' lengths.");
            // One command: 16 bytes and 72 for each mesh (measured: tests/projects/runtimeapis size.draw_multiple*).
            for (int i = 0; i < count; i++)
                if (meshes[i] != null) DrawMeshCommand(meshes[i], matrices[i], material, subsetIndices[i], shaderPass, properties, 0);
            Grow(16 + 72 * count);
        }

        public void GenerateMips(RenderTargetIdentifier rt) => Add(c =>
        {
            if (Resolve(rt, c) is RenderTexture texture) texture.GenerateMips();
            else Debug.LogError("CommandBuffer.GenerateMips: the target is not a render texture.");
        }, 16);

        public void GenerateMips(RenderTexture rt)
        {
            if (rt == null) throw new ArgumentNullException(nameof(rt));
            GenerateMips(new RenderTargetIdentifier(rt));
        }

        public void DrawMesh(Mesh mesh, Matrix4x4 matrix, Material material, int submeshIndex, int shaderPass) => DrawMesh(mesh, matrix, material, submeshIndex, shaderPass, null);
        public void DrawMesh(Mesh mesh, Matrix4x4 matrix, Material material, int submeshIndex) => DrawMesh(mesh, matrix, material, submeshIndex, -1, null);
        public void DrawMesh(Mesh mesh, Matrix4x4 matrix, Material material) => DrawMesh(mesh, matrix, material, 0, -1, null);

        public void DrawRenderer(Renderer renderer, Material material, [Internal.DefaultValue("0")] int submeshIndex, [Internal.DefaultValue("-1")] int shaderPass)
        {
            if (renderer == null) throw new ArgumentNullException(nameof(renderer));
            if (material == null) throw new ArgumentNullException(nameof(material));
            Add(c =>
            {
                // The draw's properties are copied into the stream at once: pooled copies serve.
                using var pooled = Unbound.Runtime.DrawPropertyPool.Begin();
                int pass = shaderPass < 0 ? GfxStream.AllPasses : shaderPass;
                bool srp = GraphicsSettings.currentRenderPipeline != null;
                var mesh = renderer.DrawGeometry(out var model);
                if (mesh != null)
                {
                    ulong meshHandle = mesh.Sync();
                    ulong materialHandle = material.Sync(profileDraw: false);
                    c.ObserveMaterialDraw(material);
                    if (shaderPass < 0) Unbound.Runtime.Profiling.RenderStats.NextDrawAllPasses(material);
                    Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(mesh, submeshIndex);
                    GfxStream.Draw(meshHandle, submeshIndex, materialHandle, pass, model, Color.white,
                        properties: Unbound.Runtime.FrameBuilder.WithRenderingLayer(renderer.renderingLayerMask, renderer.BlockFor(submeshIndex)?.m_Values, srp), flipWinding: renderer.DrawFlipWinding(model));
                    return;
                }
                // Other renderers (sprites, lines, ...) draw the geometry they draw for a camera,
                // with their texture and color, in the given material (URP's 2D shadows unshadow
                // a caster's sprite so).
                var camera = Camera.current ?? Camera.main;
                if (camera == null) return;
                var items = new List<Unbound.Runtime.FrameBuilder.DrawItem>();
                renderer.CollectDraws(Unbound.Runtime.FrameBuilder.ContextOf(camera), items);
                ulong handle = material.Sync(profileDraw: false);
                for (int i = 0; i < items.Count; i++)
                {
                    var item = items[i];
                    if (items.Count > 1 && i != submeshIndex) continue;
                    material.MarkProfilerDrawEmitted();
                    if (shaderPass < 0) Unbound.Runtime.Profiling.RenderStats.NextDrawAllPasses(material);
                    Unbound.Runtime.Profiling.RenderStats.NextDrawGeometry(item.Triangles, item.Vertices);
                    GfxStream.Draw(item.Mesh, item.Submesh, handle, pass, item.Model, item.Color, item.MainTexture, item.ClipEnabled ? item.Clip : (Rect?)null,
                        Unbound.Runtime.FrameBuilder.WithRenderingLayer(renderer.renderingLayerMask, item.Properties, srp), tint: item.Tint);
                }
            });
        }

        public void DrawRenderer(Renderer renderer, Material material, int submeshIndex) => DrawRenderer(renderer, material, submeshIndex, -1);
        public void DrawRenderer(Renderer renderer, Material material) => DrawRenderer(renderer, material, 0, -1);

        static readonly int s_MainTex = Shader.PropertyToID("_MainTex");
        static readonly int s_MainTexST = Shader.PropertyToID("_MainTex_ST");

        /// <summary>A blit: the destination identifier's texture (its mip, face and slice are not
        /// used), the slices drawn into and read (by the default copy of an array) as the
        /// Editor's (measured, tests/projects/droppedparams slice.cmd.*). A default copy of an array
        /// without slices given reads 0.5 in every channel, alpha too (slice.cmd.copy.array). A
        /// screen camera's target is its stand-in, stored as the screen is: a Blit from it reads
        /// the screen's rows as stored (upside down on Vulkan: tests/projects/rtdepth vulkan
        /// target.screen.*.blit{Cam,Active}.out).</summary>
        void BlitCommand(RenderTargetIdentifier? source, Texture sourceTexture, RenderTargetIdentifier dest, Material mat, int pass, Vector2 scale, Vector2 offset,
            int sourceSlice = -1, int destSlice = 0) => Add(c =>
        {
            var texture = sourceTexture ?? (source.HasValue ? Resolve(source.Value, c) : null);
            var properties = new Dictionary<int, object>();
            if (mat == null && sourceSlice < 0 && Immediate.ArraySlices(texture) > 0) texture = Immediate.HalfGray;
            if (texture != null) properties[s_MainTex] = texture;
            if (scale != Vector2.one || offset != Vector2.zero) properties[s_MainTexST] = new Vector4(scale.x, scale.y, offset.x, offset.y);
            var target = Resolve(dest, c);
            c.BoundTargets = true;
            if (mat == null && Immediate.BlitArraySlice(texture, target, Math.Max(0, sourceSlice), destSlice, scale, offset))
            {
                RenderTexture.SetActiveQuietly(target as RenderTexture);
                return;
            }
            Immediate.BlitWith(TextureHandles.Of(target), mat ?? Immediate.BlitCopy, pass, properties, destSlice, layers: GfxStream.LayersOf(target));
            RenderTexture.SetActiveQuietly(target as RenderTexture);
        }, 60);

        public void Blit(Texture source, RenderTargetIdentifier dest) => BlitCommand(null, source, dest, null, -1, Vector2.one, Vector2.zero);
        public void Blit(Texture source, RenderTargetIdentifier dest, Vector2 scale, Vector2 offset) => BlitCommand(null, source, dest, null, -1, scale, offset);
        public void Blit(Texture source, RenderTargetIdentifier dest, Material mat) => BlitCommand(null, source, dest, mat, -1, Vector2.one, Vector2.zero);
        public void Blit(Texture source, RenderTargetIdentifier dest, Material mat, int pass) => BlitCommand(null, source, dest, mat, pass, Vector2.one, Vector2.zero);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest) => BlitCommand(source, null, dest, null, -1, Vector2.one, Vector2.zero);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, Vector2 scale, Vector2 offset) => BlitCommand(source, null, dest, null, -1, scale, offset);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, Material mat) => BlitCommand(source, null, dest, mat, -1, Vector2.one, Vector2.zero);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, Material mat, int pass) => BlitCommand(source, null, dest, mat, pass, Vector2.one, Vector2.zero);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, int sourceDepthSlice, int destDepthSlice) =>
            BlitCommand(source, null, dest, null, -1, Vector2.one, Vector2.zero, sourceDepthSlice, destDepthSlice);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, Vector2 scale, Vector2 offset, int sourceDepthSlice, int destDepthSlice) =>
            BlitCommand(source, null, dest, null, -1, scale, offset, sourceDepthSlice, destDepthSlice);
        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, Material mat, int pass, int destDepthSlice) =>
            BlitCommand(source, null, dest, mat, pass, Vector2.one, Vector2.zero, 0, destDepthSlice);

        public void ResolveAntiAliasedSurface(RenderTexture rt, RenderTexture target = null)
        {
            if (!Compat.RenderingMeasured || SystemInfo.graphicsDeviceType != GraphicsDeviceType.OpenGLCore)
            {
                Stubs.NotImplemented("UnityEngine.Rendering.CommandBuffer.ResolveAntiAliasedSurface");
                return;
            }
            if (rt == null) throw new ArgumentNullException(nameof(rt));
            Add(context =>
            {
                if (rt != null)
                    rt.WriteCommandResolve(target, context);
            }, ResolveSurfaceCommandSize);
        }

        public void CopyTexture(RenderTargetIdentifier src, RenderTargetIdentifier dst) => CopyTexture(src, 0, 0, -1, -1, -1, -1, dst, 0, 0, 0, 0);
        public void CopyTexture(RenderTargetIdentifier src, int srcElement, RenderTargetIdentifier dst, int dstElement) => CopyTexture(src, srcElement, 0, -1, -1, -1, -1, dst, dstElement, 0, 0, 0);
        public void CopyTexture(RenderTargetIdentifier src, int srcElement, int srcMip, RenderTargetIdentifier dst, int dstElement, int dstMip) =>
            CopyTexture(src, srcElement, srcMip, -1, -1, -1, -1, dst, dstElement, dstMip, 0, 0);

        public void CopyTexture(RenderTargetIdentifier src, int srcElement, int srcMip, int srcX, int srcY, int srcWidth, int srcHeight,
            RenderTargetIdentifier dst, int dstElement, int dstMip, int dstX, int dstY) => Add(c =>
        {
            var sourceTexture = Resolve(src, c);
            var destinationTexture = Resolve(dst, c);
            Texture.WarnCopyUnderMipmapLimit("CommandBuffer.CopyTexture", sourceTexture);
            Texture.WarnCopyUnderMipmapLimit("CommandBuffer.CopyTexture", destinationTexture);
            // The screen is no texture to copy: CameraTarget of a camera drawing to the screen (and
            // outside cameras) names none, nor does the texture standing for it (measured on the
            // macOS Editor's Metal device, in batch mode and windowed in Play mode's Game view:
            // tests/projects/nativegfx metal.jsonl and metal-windowed.jsonl screencopy.*,
            // screencamera.*; the copy is skipped with these errors).
            if (sourceTexture == null || sourceTexture == RenderTexture.ScreenStandIn)
            {
                Debug.LogError("Graphics.CopyTexture called with null source texture");
                return;
            }
            if (destinationTexture == null || destinationTexture == RenderTexture.ScreenStandIn)
            {
                Debug.LogError("Graphics.CopyTexture called with null destination texture");
                return;
            }
            if (sourceTexture is Texture2D source2D && destinationTexture is Texture2D destination2D)
            {
                if (!Texture2D.ValidateBlockCopy(source2D, srcMip, srcX, srcY, srcWidth, srcHeight, destination2D, dstMip, dstX, dstY)) return;
                bool blocks = BlockFormats.BlockBytes(source2D.format) > 0 || BlockFormats.BlockBytes(destination2D.format) > 0;
                if (blocks && srcWidth < 0 && srcElement == 0 && dstElement == 0)
                    Texture2D.CopyBlockData(source2D, srcMip, destination2D, dstMip);
                // Two readable textures copy their CPU data too, a region as well as a whole level
                // (the 6000.0 Scripting API's CommandBuffer.CopyTexture; the macOS Editor,
                // tests/projects/cmdbuffers metal.jsonl `metal.copy.bgra32.rgba32.cpu`).
                else if (!blocks && srcElement == 0 && dstElement == 0 && source2D.isReadable && destination2D.isReadable)
                    Texture2D.CopyRetained(source2D, srcMip, srcX, srcY, srcWidth, srcHeight, destination2D, dstMip, dstX, dstY);
            }
            if (!Graphics.ValidateDepthCopy(sourceTexture, srcMip, srcX, srcY, srcWidth, srcHeight, destinationTexture, dstMip, dstX, dstY))
                return;
            ulong source = TextureHandles.Of(sourceTexture), destination = TextureHandles.Of(destinationTexture);
            GfxStream.CopyTexture(source, srcElement, srcMip, new RectInt(srcX, srcY, srcWidth, srcHeight), destination, dstElement, dstMip, dstX, dstY);
        }, 72);

        public void ConvertTexture(RenderTargetIdentifier src, RenderTargetIdentifier dst) => ConvertTexture(src, 0, dst, 0);
        public void ConvertTexture(RenderTargetIdentifier src, int srcElement, RenderTargetIdentifier dst, int dstElement) =>
            Add(c => Graphics.ConvertTexture(Resolve(src, c), srcElement, Resolve(dst, c), dstElement), 20);

        // ------------------------------------------------------------ random write targets

        public void SetRandomWriteTarget(int index, ComputeBuffer buffer) => SetRandomWriteTarget(index, buffer, false);
        public void SetRandomWriteTarget(int index, ComputeBuffer buffer, bool preserveCounterValue) =>
            RandomWriteTarget(index, buffer, buffer?.Storage, preserveCounterValue);
        public void SetRandomWriteTarget(int index, GraphicsBuffer buffer) => SetRandomWriteTarget(index, buffer, false);
        public void SetRandomWriteTarget(int index, GraphicsBuffer buffer, bool preserveCounterValue) =>
            RandomWriteTarget(index, buffer, buffer?.Storage, preserveCounterValue);

        // Checked when recorded (measured, tests/projects/cmdbuffers cmd.uav.arg.*); set when run,
        // and left set after the buffer as Graphics' are (cmd.uav.left).
        void RandomWriteTarget(int index, object buffer, GpuBufferStorage storage, bool preserveCounterValue)
        {
            RandomWriteTargets.CheckCommandIndex(index);
            if (buffer == null) throw new ArgumentNullException("uav");
            Add(c =>
            {
                if (storage.Released) return;
                if (!preserveCounterValue) GpuBufferOps.SetCounter(storage, 0);
                RandomWriteTargets.Set(index, storage.Handle);
            }, 16);
        }

        /// <summary>Binds a created random-write render texture at <paramref name="index"/> when
        /// the command runs (or clears the slot when null or uncreated).</summary>
        public void SetRandomWriteTarget(int index, RenderTargetIdentifier rt)
        {
            RandomWriteTargets.CheckCommandIndex(index);
            Add(c =>
            {
                if (Resolve(rt, c) is RenderTexture texture)
                {
                    if (!texture.enableRandomWrite)
                        Debug.LogError($"CommandBuffer: RenderTexture '{texture.name}' cannot be used with SetRandomWriteTarget because it does not have random write enabled");
                    else
                        RandomWriteTargets.SetTexture(index, texture.IsCreated() ? texture.m_NativeHandle : 0);
                }
                else RandomWriteTargets.Set(index, 0);
            }, 20);
        }

        public void ClearRandomWriteTargets() => Add(c => RandomWriteTargets.Clear(), 4);

        // ------------------------------------------------------------ compute

        public void SetComputeFloatParam(ComputeShader computeShader, int nameID, float val) => Add(c => computeShader.SetFloat(nameID, val), ComputeParamSize + 4);
        public void SetComputeFloatParam(ComputeShader computeShader, string name, float val) => SetComputeFloatParam(computeShader, Shader.PropertyToID(name), val);
        public void SetComputeIntParam(ComputeShader computeShader, int nameID, int val) => Add(c => computeShader.SetInt(nameID, val), ComputeParamSize + 4);
        public void SetComputeIntParam(ComputeShader computeShader, string name, int val) => SetComputeIntParam(computeShader, Shader.PropertyToID(name), val);
        public void SetComputeVectorParam(ComputeShader computeShader, int nameID, Vector4 val) => Add(c => computeShader.SetVector(nameID, val), ComputeParamSize + 16);
        public void SetComputeVectorParam(ComputeShader computeShader, string name, Vector4 val) => SetComputeVectorParam(computeShader, Shader.PropertyToID(name), val);
        public void SetComputeMatrixParam(ComputeShader computeShader, int nameID, Matrix4x4 val) => Add(c => computeShader.SetMatrix(nameID, val), ComputeParamSize + 64);
        public void SetComputeMatrixParam(ComputeShader computeShader, string name, Matrix4x4 val) => SetComputeMatrixParam(computeShader, Shader.PropertyToID(name), val);
        public void SetComputeFloatParams(ComputeShader computeShader, int nameID, params float[] values)
        {
            var copy = (float[])values.Clone();
            Add(c => computeShader.SetFloats(nameID, copy), ComputeParamSize + 4 * copy.Length);
        }
        public void SetComputeFloatParams(ComputeShader computeShader, string name, params float[] values) => SetComputeFloatParams(computeShader, Shader.PropertyToID(name), values);
        public void SetComputeIntParams(ComputeShader computeShader, int nameID, params int[] values)
        {
            var copy = (int[])values.Clone();
            Add(c => computeShader.SetInts(nameID, copy), ComputeParamSize + 4 * copy.Length);
        }
        public void SetComputeIntParams(ComputeShader computeShader, string name, params int[] values) => SetComputeIntParams(computeShader, Shader.PropertyToID(name), values);
        public void SetComputeVectorArrayParam(ComputeShader computeShader, int nameID, Vector4[] values)
        {
            var copy = (Vector4[])values.Clone();
            Add(c => computeShader.SetVectorArray(nameID, copy), ComputeParamSize + 16 * copy.Length);
        }
        public void SetComputeVectorArrayParam(ComputeShader computeShader, string name, Vector4[] values) => SetComputeVectorArrayParam(computeShader, Shader.PropertyToID(name), values);
        public void SetComputeMatrixArrayParam(ComputeShader computeShader, int nameID, Matrix4x4[] values)
        {
            var copy = (Matrix4x4[])values.Clone();
            Add(c => computeShader.SetMatrixArray(nameID, copy), ComputeParamSize + 64 * copy.Length);
        }
        public void SetComputeMatrixArrayParam(ComputeShader computeShader, string name, Matrix4x4[] values) => SetComputeMatrixArrayParam(computeShader, Shader.PropertyToID(name), values);

        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, int nameID, RenderTargetIdentifier rt, int mipLevel) =>
            Add(c => computeShader.SetTexture(kernelIndex, nameID, Resolve(rt, c), mipLevel), 36);
        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, int nameID, RenderTargetIdentifier rt) => SetComputeTextureParam(computeShader, kernelIndex, nameID, rt, 0);
        // The identifier names a render texture (whose element applies) only when the command runs,
        // so the element reaches ComputeShader.SetTexture then; another texture is bound as itself.
        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, int nameID, RenderTargetIdentifier rt, int mipLevel, RenderTextureSubElement element) =>
            Add(c =>
            {
                var texture = Resolve(rt, c);
                if (texture is RenderTexture target) computeShader.SetTexture(kernelIndex, nameID, target, mipLevel, element);
                else computeShader.SetTexture(kernelIndex, nameID, texture, mipLevel);
            }, 36);
        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, string name, RenderTargetIdentifier rt) =>
            SetComputeTextureParam(computeShader, kernelIndex, Shader.PropertyToID(name), rt, 0);
        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, string name, RenderTargetIdentifier rt, int mipLevel) =>
            SetComputeTextureParam(computeShader, kernelIndex, Shader.PropertyToID(name), rt, mipLevel);
        public void SetComputeTextureParam(ComputeShader computeShader, int kernelIndex, string name, RenderTargetIdentifier rt, int mipLevel, RenderTextureSubElement element) =>
            SetComputeTextureParam(computeShader, kernelIndex, Shader.PropertyToID(name), rt, mipLevel, element);

        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, int nameID, ComputeBuffer buffer) => Add(c => computeShader.SetBuffer(kernelIndex, nameID, buffer), 20);
        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, string name, ComputeBuffer buffer) => SetComputeBufferParam(computeShader, kernelIndex, Shader.PropertyToID(name), buffer);
        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, int nameID, GraphicsBuffer buffer) => Add(c => computeShader.SetBuffer(kernelIndex, nameID, buffer), 20);
        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, string name, GraphicsBuffer buffer) => SetComputeBufferParam(computeShader, kernelIndex, Shader.PropertyToID(name), buffer);
        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, int nameID, GraphicsBufferHandle bufferHandle) => Add(c => computeShader.SetBuffer(kernelIndex, nameID, bufferHandle), 20);
        public void SetComputeBufferParam(ComputeShader computeShader, int kernelIndex, string name, GraphicsBufferHandle bufferHandle) => SetComputeBufferParam(computeShader, kernelIndex, Shader.PropertyToID(name), bufferHandle);
        public void SetComputeConstantBufferParam(ComputeShader computeShader, int nameID, ComputeBuffer buffer, int offset, int size) => Add(c => computeShader.SetConstantBuffer(nameID, buffer, offset, size), 24);
        public void SetComputeConstantBufferParam(ComputeShader computeShader, string name, ComputeBuffer buffer, int offset, int size) => SetComputeConstantBufferParam(computeShader, Shader.PropertyToID(name), buffer, offset, size);
        public void SetComputeConstantBufferParam(ComputeShader computeShader, int nameID, GraphicsBuffer buffer, int offset, int size) => Add(c => computeShader.SetConstantBuffer(nameID, buffer, offset, size), 24);
        public void SetComputeConstantBufferParam(ComputeShader computeShader, string name, GraphicsBuffer buffer, int offset, int size) => SetComputeConstantBufferParam(computeShader, Shader.PropertyToID(name), buffer, offset, size);

        public void DispatchCompute(ComputeShader computeShader, int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ) =>
            Add(c => computeShader.Dispatch(kernelIndex, threadGroupsX, threadGroupsY, threadGroupsZ), 32);

        public void SetGlobalBuffer(int nameID, ComputeBuffer value) => Add(c => Shader.SetGlobalBuffer(nameID, value), 12);
        public void SetGlobalBuffer(string name, ComputeBuffer value) => SetGlobalBuffer(Shader.PropertyToID(name), value);
        public void SetGlobalBuffer(int nameID, GraphicsBuffer value) => Add(c => Shader.SetGlobalBuffer(nameID, value), 12);
        public void SetGlobalBuffer(string name, GraphicsBuffer value) => SetGlobalBuffer(Shader.PropertyToID(name), value);
        public void SetGlobalConstantBuffer(ComputeBuffer buffer, int nameID, int offset, int size) => Add(c => Shader.SetGlobalConstantBuffer(nameID, buffer, offset, size), 20);
        public void SetGlobalConstantBuffer(ComputeBuffer buffer, string name, int offset, int size) => SetGlobalConstantBuffer(buffer, Shader.PropertyToID(name), offset, size);
        public void SetGlobalConstantBuffer(GraphicsBuffer buffer, int nameID, int offset, int size) => Add(c => Shader.SetGlobalConstantBuffer(nameID, buffer, offset, size), 20);
        public void SetGlobalConstantBuffer(GraphicsBuffer buffer, string name, int offset, int size) => SetGlobalConstantBuffer(buffer, Shader.PropertyToID(name), offset, size);

        // The data is checked and copied when recorded, written when the command runs.
        void SetBufferData(GpuBufferStorage buffer, Array data, int start, int bufferStart, int count, GpuBufferStorage.Names names)
        {
            var (offset, bytes) = buffer.Prepare(data, start, bufferStart, count, names);
            Add(c => buffer.Write(offset, bytes), BufferDataSize + bytes.Length);
        }

        unsafe void SetBufferData<T>(GpuBufferStorage buffer, NativeArray<T> data, int start, int bufferStart, int count, GpuBufferStorage.Names names) where T : struct
        {
            var (offset, bytes) = buffer.Prepare(Unity.Collections.LowLevel.Unsafe.NativeArrayUnsafeUtility.GetUnsafeReadOnlyPtr(data), data.Length,
                Unity.Collections.LowLevel.Unsafe.UnsafeUtility.SizeOf<T>(), start, bufferStart, count, names);
            Add(c => buffer.Write(offset, bytes), BufferDataSize + bytes.Length);
        }

        static readonly GpuBufferStorage.Names s_GraphicsNames = GpuBufferStorage.Commands;
        static readonly GpuBufferStorage.Names s_ComputeNames = new GpuBufferStorage.Names("graphicsBufferStartIndex", "ComputeBuffer.SetData()");

        public void SetBufferData(GraphicsBuffer buffer, Array data) => SetBufferData(buffer.Storage, data, 0, 0, data?.Length ?? 0, s_GraphicsNames);
        public void SetBufferData(GraphicsBuffer buffer, Array data, int managedBufferStartIndex, int graphicsBufferStartIndex, int count) =>
            SetBufferData(buffer.Storage, data, managedBufferStartIndex, graphicsBufferStartIndex, count, s_GraphicsNames);
        public void SetBufferData(ComputeBuffer buffer, Array data) => SetBufferData(buffer.Storage, data, 0, 0, data?.Length ?? 0, s_ComputeNames);
        public void SetBufferData(ComputeBuffer buffer, Array data, int managedBufferStartIndex, int graphicsBufferStartIndex, int count) =>
            SetBufferData(buffer.Storage, data, managedBufferStartIndex, graphicsBufferStartIndex, count, s_ComputeNames);
        public void SetBufferData<T>(GraphicsBuffer buffer, List<T> data) where T : struct => SetBufferData(buffer.Storage, data.ToArray(), 0, 0, data.Count, s_GraphicsNames);
        public void SetBufferData<T>(GraphicsBuffer buffer, List<T> data, int managedBufferStartIndex, int graphicsBufferStartIndex, int count) where T : struct =>
            SetBufferData(buffer.Storage, data.ToArray(), managedBufferStartIndex, graphicsBufferStartIndex, count, s_GraphicsNames);
        public void SetBufferData<T>(GraphicsBuffer buffer, NativeArray<T> data) where T : struct => SetBufferData(buffer.Storage, data, 0, 0, data.Length, s_GraphicsNames);
        public void SetBufferData<T>(GraphicsBuffer buffer, NativeArray<T> data, int nativeBufferStartIndex, int graphicsBufferStartIndex, int count) where T : struct =>
            SetBufferData(buffer.Storage, data, nativeBufferStartIndex, graphicsBufferStartIndex, count, s_GraphicsNames);
        public void SetBufferData<T>(ComputeBuffer buffer, List<T> data) where T : struct => SetBufferData(buffer.Storage, data.ToArray(), 0, 0, data.Count, s_ComputeNames);
        public void SetBufferData<T>(ComputeBuffer buffer, List<T> data, int managedBufferStartIndex, int graphicsBufferStartIndex, int count) where T : struct =>
            SetBufferData(buffer.Storage, data.ToArray(), managedBufferStartIndex, graphicsBufferStartIndex, count, s_ComputeNames);
        public void SetBufferData<T>(ComputeBuffer buffer, NativeArray<T> data) where T : struct => SetBufferData(buffer.Storage, data, 0, 0, data.Length, s_ComputeNames);
        public void SetBufferData<T>(ComputeBuffer buffer, NativeArray<T> data, int nativeBufferStartIndex, int graphicsBufferStartIndex, int count) where T : struct =>
            SetBufferData(buffer.Storage, data, nativeBufferStartIndex, graphicsBufferStartIndex, count, s_ComputeNames);

        public void SetBufferCounterValue(ComputeBuffer buffer, uint counterValue) => Add(c => buffer.SetCounterValue(counterValue), 12);
        public void SetBufferCounterValue(GraphicsBuffer buffer, uint counterValue) => Add(c => buffer.SetCounterValue(counterValue), 12);
        public void CopyCounterValue(ComputeBuffer src, ComputeBuffer dst, uint dstOffsetBytes) => CopyCounterValue(src?.Storage, dst?.Storage, dstOffsetBytes);
        public void CopyCounterValue(GraphicsBuffer src, ComputeBuffer dst, uint dstOffsetBytes) => CopyCounterValue(src?.Storage, dst?.Storage, dstOffsetBytes);
        public void CopyCounterValue(ComputeBuffer src, GraphicsBuffer dst, uint dstOffsetBytes) => CopyCounterValue(src?.Storage, dst?.Storage, dstOffsetBytes);
        public void CopyCounterValue(GraphicsBuffer src, GraphicsBuffer dst, uint dstOffsetBytes) => CopyCounterValue(src?.Storage, dst?.Storage, dstOffsetBytes);
        void CopyCounterValue(GpuBufferStorage src, GpuBufferStorage dst, uint offset) => Add(c => GpuBufferOps.CopyCount(src, dst, offset), 16);

        public void CopyBuffer(GraphicsBuffer source, GraphicsBuffer dest)
        {
            GpuBufferOps.ValidateCopy(source, dest);
            var sourceStorage = source.Storage;
            var destStorage = dest.Storage;
            Add(c => GpuBufferOps.CopyChecked(sourceStorage, destStorage), 12);
        }

        public void DispatchCompute(ComputeShader computeShader, int kernelIndex, ComputeBuffer indirectBuffer, uint argsOffset) =>
            DispatchCompute(computeShader, kernelIndex, indirectBuffer?.Storage, argsOffset);
        public void DispatchCompute(ComputeShader computeShader, int kernelIndex, GraphicsBuffer indirectBuffer, uint argsOffset) =>
            DispatchCompute(computeShader, kernelIndex, indirectBuffer?.Storage, argsOffset);

        void DispatchCompute(ComputeShader shader, int kernel, GpuBufferStorage args, uint offset) =>
            Add(c => shader.DispatchIndirect(kernel, args, offset, null), 32);

        // ------------------------------------------------------------ readbacks

        public void WaitAllAsyncReadbackRequests() => Add(c => AsyncGPUReadback.WaitAllRequests(), 4);
        public void RequestAsyncReadback(ComputeBuffer src, Action<AsyncGPUReadbackRequest> callback) => RequestAsyncReadback(src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadback(GraphicsBuffer src, Action<AsyncGPUReadbackRequest> callback) => RequestAsyncReadback(src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadback(ComputeBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) => RequestAsyncReadback(src?.Storage, size, offset, callback);
        public void RequestAsyncReadback(GraphicsBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) => RequestAsyncReadback(src?.Storage, size, offset, callback);
        void RequestAsyncReadback(GpuBufferStorage src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) =>
            Add(c => AsyncReadbacks.Start(AsyncReadbacks.Buffer(src, size, offset, callback)), 64);

        // Command requests share conversion and completion, without direct-request source validation
        // (6000.0.71f1, tests/projects/nativegfx readbackValidation.command.*).
        public void RequestAsyncReadback(Texture src, Action<AsyncGPUReadbackRequest> callback) => Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, 0, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, Action<AsyncGPUReadbackRequest> callback) => Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) => Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) => Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, Action<AsyncGPUReadbackRequest> callback) =>
            Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) =>
            Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadback(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) =>
            Add(c => AsyncReadbacks.Start(AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));

        /// <summary>The native array a command fills: its memory, captured when recorded (Unity
        /// takes the array by reference; the command writes into it when its request completes).</summary>
        unsafe void Into<T>(ref NativeArray<T> output, Func<NativeArray<T>, AsyncGPUReadbackRequest> request) where T : struct
        {
            var array = output;
            Add(c => request(array));
        }

        void RequestBufferIntoNativeArray<T>(ref NativeArray<T> output, GpuBufferStorage src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Buffer(src, size, offset, callback)));

        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, ComputeBuffer src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeArray(ref output, src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, ComputeBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeArray(ref output, src?.Storage, size, offset, callback);
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, GraphicsBuffer src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeArray(ref output, src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, GraphicsBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeArray(ref output, src?.Storage, size, offset, callback);
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, 0, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, AsyncReadbacks.Own(src), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeArray<T>(ref NativeArray<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            Into(ref output, a => AsyncReadbacks.Into(ref a, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));

        /// <summary>The native slice a command fills, captured when recorded as an array's is.</summary>
        void IntoSlice<T>(ref NativeSlice<T> output, Func<NativeSlice<T>, AsyncGPUReadbackRequest> request) where T : struct
        {
            var slice = output;
            Add(c => request(slice));
        }

        void RequestBufferIntoNativeSlice<T>(ref NativeSlice<T> output, GpuBufferStorage src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Buffer(src, size, offset, callback)));

        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, ComputeBuffer src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeSlice(ref output, src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, ComputeBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeSlice(ref output, src?.Storage, size, offset, callback);
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, GraphicsBuffer src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeSlice(ref output, src?.Storage, (int)(src?.Storage?.Size ?? 0), 0, callback);
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, GraphicsBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            RequestBufferIntoNativeSlice(ref output, src?.Storage, size, offset, callback);
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, 0, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, AsyncReadbacks.Own(src), callback, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, AsyncReadbacks.Own(src), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));
        public void RequestAsyncReadbackIntoNativeSlice<T>(ref NativeSlice<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest> callback) where T : struct =>
            IntoSlice(ref output, s => AsyncReadbacks.Into(ref s, AsyncReadbacks.Texture(src, mipIndex, x, width, y, height, z, depth, ReadbackFormat.Of(dstFormat), callback, reportUnsupported: true, validateSource: false)));

        // ------------------------------------------------------------ global state

        public void SetGlobalFloat(int nameID, float value)
        {
            m_GlobalFloats++;
            Add(c => Shader.SetGlobalFloat(nameID, value), 12);
        }
        public void SetGlobalFloat(string name, float value) => SetGlobalFloat(Shader.PropertyToID(name), value);
        public void SetGlobalInt(int nameID, int value) => Add(c => Shader.SetGlobalInt(nameID, value), 12);
        public void SetGlobalInt(string name, int value) => SetGlobalInt(Shader.PropertyToID(name), value);
        public void SetGlobalInteger(int nameID, int value) => Add(c => Shader.SetGlobalInteger(nameID, value), 12);
        public void SetGlobalInteger(string name, int value) => SetGlobalInteger(Shader.PropertyToID(name), value);
        public void SetGlobalVector(int nameID, Vector4 value) => Add(c => Shader.SetGlobalVector(nameID, value), 24);
        public void SetGlobalVector(string name, Vector4 value) => SetGlobalVector(Shader.PropertyToID(name), value);
        public void SetGlobalColor(int nameID, Color value) => Add(c => Shader.SetGlobalColor(nameID, value), 24);
        public void SetGlobalColor(string name, Color value) => SetGlobalColor(Shader.PropertyToID(name), value);
        public void SetGlobalMatrix(int nameID, Matrix4x4 value) => Add(c => Shader.SetGlobalMatrix(nameID, value), 72);
        public void SetGlobalMatrix(string name, Matrix4x4 value) => SetGlobalMatrix(Shader.PropertyToID(name), value);
        public void SetGlobalFloatArray(int nameID, float[] values) => Add(c => Shader.SetGlobalFloatArray(nameID, values), 12 + 4 * (values?.Length ?? 0));
        public void SetGlobalFloatArray(string propertyName, float[] values) => SetGlobalFloatArray(Shader.PropertyToID(propertyName), values);
        public void SetGlobalFloatArray(int nameID, List<float> values) => SetGlobalFloatArray(nameID, values.ToArray());
        public void SetGlobalFloatArray(string propertyName, List<float> values) => SetGlobalFloatArray(Shader.PropertyToID(propertyName), values.ToArray());
        public void SetGlobalVectorArray(int nameID, Vector4[] values) => Add(c => Shader.SetGlobalVectorArray(nameID, values), 12 + 16 * (values?.Length ?? 0));
        public void SetGlobalVectorArray(string propertyName, Vector4[] values) => SetGlobalVectorArray(Shader.PropertyToID(propertyName), values);
        public void SetGlobalVectorArray(int nameID, List<Vector4> values) => SetGlobalVectorArray(nameID, values.ToArray());
        public void SetGlobalVectorArray(string propertyName, List<Vector4> values) => SetGlobalVectorArray(Shader.PropertyToID(propertyName), values.ToArray());
        public void SetGlobalMatrixArray(int nameID, Matrix4x4[] values) => Add(c => Shader.SetGlobalMatrixArray(nameID, values), 12 + 64 * (values?.Length ?? 0));
        public void SetGlobalMatrixArray(string propertyName, Matrix4x4[] values) => SetGlobalMatrixArray(Shader.PropertyToID(propertyName), values);
        public void SetGlobalMatrixArray(int nameID, List<Matrix4x4> values) => SetGlobalMatrixArray(nameID, values.ToArray());
        public void SetGlobalMatrixArray(string propertyName, List<Matrix4x4> values) => SetGlobalMatrixArray(Shader.PropertyToID(propertyName), values.ToArray());

        public void SetGlobalTexture(int nameID, RenderTargetIdentifier value) => SetGlobalTexture(nameID, value, RenderTextureSubElement.Default);
        public void SetGlobalTexture(string name, RenderTargetIdentifier value) => SetGlobalTexture(Shader.PropertyToID(name), value);
        public void SetGlobalTexture(int nameID, RenderTargetIdentifier value, RenderTextureSubElement element) => Add(c => GlobalTexture(nameID, value, element, c), 24);
        public void SetGlobalTexture(string name, RenderTargetIdentifier value, RenderTextureSubElement element) => SetGlobalTexture(Shader.PropertyToID(name), value, element);

        /// <summary>A global texture from a target identifier, as Unity binds it (measured:
        /// tests/projects/rtdepth target.*): a screen camera's target, and the active target
        /// while it is that, cannot be sampled and bind the gray default texture; so does the
        /// built-in Depth; a ResolvedDepth that does not exist warns and leaves the global.</summary>
        void GlobalTexture(int nameID, in RenderTargetIdentifier value, RenderTextureSubElement element, Context c)
        {
            switch (value.Type)
            {
                case BuiltinRenderTextureType.ResolvedDepth:
                {
                    // Logged once per message (measured: the same buffer at eight events warned once).
                    var message = $"CommandBuffer: built-in render texture type {(int)value.Type} not found while executing {m_Name} (SetGlobalTexture)";
                    if (s_NotFoundWarned.Add(message)) Debug.LogWarning(message);
                    return;
                }
                case BuiltinRenderTextureType.Depth:
                    if (c.Camera != null && c.Camera.depthTextureMode != DepthTextureMode.None && s_WarnedDepthMode.Add(c.Camera.GetInstanceID()))
                        Debug.LogWarning("Unbound: the built-in Depth target of a camera with a depth texture mode is unmeasured; the gray default texture is bound.");
                    Shader.SetGlobalTexture(nameID, TextureElements.Gray);
                    return;
                // The screen itself (not an HDR intermediate standing before it).
                case BuiltinRenderTextureType.CameraTarget when c.Screen && (c.CameraTarget == null || c.CameraTarget == RenderTexture.ScreenStandIn):
                    Shader.SetGlobalTexture(nameID, TextureElements.Gray);
                    return;
                case BuiltinRenderTextureType.CurrentActive when c.Screen && GraphicsTexture.ActiveStandalone == null && (RenderTexture.ActiveTarget == null || RenderTexture.ActiveTarget == RenderTexture.ScreenStandIn):
                    Shader.SetGlobalTexture(nameID, TextureElements.Gray);
                    return;
            }
            Shader.SetGlobalTextureElement(nameID, Resolve(value, c), element);
        }

        static readonly HashSet<int> s_WarnedDepthMode = new HashSet<int>();
        static readonly HashSet<string> s_NotFoundWarned = new HashSet<string>();

        public void EnableShaderKeyword(string keyword) => Add(c => Shader.EnableKeyword(keyword), 12);
        public void DisableShaderKeyword(string keyword) => Add(c => Shader.DisableKeyword(keyword), 12);

        public void SetGlobalDepthBias(float bias, float slopeBias) => Add(c => GfxStream.DepthBias(bias, slopeBias), 12);

        public void SetInvertCulling(bool invertCulling) => Add(c => GL.invertCulling = invertCulling, 5);
        public void SetWireframe(bool enable) => Add(c => GL.wireframe = enable, 5);
        [Unbound.EditorFaithful("records CommandBufferExecutionFlags for Graphics.ExecuteCommandBufferAsync validation (measured: tests/projects/graphicsfences)")]
        public void SetExecutionFlags(CommandBufferExecutionFlags flags) => m_ExecutionFlags = flags;
        public void SetInstanceMultiplier(uint multiplier) => Add(c => GfxStream.InstanceMultiplier(multiplier), 8);
        // Profiler samples: nothing a game observes (no profiler is attached) but their size.
        public void BeginSample(string name) => Grow(16);
        public void EndSample(string name) => Grow(16);

        public void IssuePluginEvent(IntPtr callback, int eventID)
        {
            if (callback == IntPtr.Zero) throw new ArgumentException("Null callback specified.");
            Add(c =>
            {
                BindActiveOutsideCamera(c);
                GfxStream.PluginEvent(callback, eventID);
            });
        }

        public void IssuePluginEventAndData(IntPtr callback, int eventID, IntPtr data)
        {
            if (callback == IntPtr.Zero) throw new ArgumentException("Null callback specified.");
            Add(c =>
            {
                BindActiveOutsideCamera(c);
                GfxStream.PluginEventAndData(callback, eventID, data);
            });
        }

        /// <summary>A plugin callback of a buffer executed outside a camera
        /// (Graphics.ExecuteCommandBuffer) finds the active render texture bound, as the device's
        /// target is there (the buffer's SetRenderTarget commands set it).</summary>
        static void BindActiveOutsideCamera(Context c)
        {
            if (c.Camera == null) Immediate.EnsureActiveTarget();
        }

        /// <summary>The flags configure Vulkan's render pass handling around the callback; on the
        /// OpenGL Core device Unbound reports they change nothing.</summary>
        public void IssuePluginEventAndDataWithFlags(IntPtr callback, int eventID, CustomMarkerCallbackFlags flags, IntPtr data) =>
            IssuePluginEventAndData(callback, eventID, data);

        /// <summary>The plugin's blit into <paramref name="dest"/>, bound as the target. A source that
        /// is not a render texture is refused when it runs, as in the Editor: an error, source 0
        /// and the destination not bound (tests/projects/nativegfx blit.*).</summary>
        public void IssuePluginCustomBlit(IntPtr callback, uint command, RenderTargetIdentifier source, RenderTargetIdentifier dest, uint commandParam, uint commandFlags) => Add(c =>
        {
            var sourceTexture = Resolve(source, c);
            var destination = Resolve(dest, c) as RenderTexture;
            var buffer = NativePlugins.RenderBufferPointer(destination, false);
            if (sourceTexture != null && sourceTexture is not RenderTexture)
            {
                BindActiveOutsideCamera(c);
                Debug.LogError($"PPtr cast failed when dereferencing! Casting from {sourceTexture.GetType().Name} to RenderTexture!");
                GfxStream.PluginCustomBlit(callback, command, 0, buffer, commandParam, commandFlags);
                return;
            }
            var previous = GfxStream.Current;
            var previousActive = RenderTexture.SaveActive();
            ulong handle = TextureHandles.Of(destination);
            RenderTexture.SetActiveQuietly(destination);
            GfxStream.SetTarget(handle, 0, 0, 0, GfxStream.LayersOf(destination));
            GfxStream.PluginCustomBlit(callback, command, NativePlugins.TextureId(TextureHandles.Of(sourceTexture)), buffer, commandParam, commandFlags);
            RenderTexture.RestoreActive(previousActive);
            GfxStream.Restore(previous);
        });

#pragma warning disable 618
        [global::System.@ObsoleteAttribute("Use IssuePluginCustomTextureUpdateV2 to register TextureUpdate callbacks instead. Callbacks will be passed event IDs kUnityRenderingExtEventUpdateTextureBeginV2 or kUnityRenderingExtEventUpdateTextureEndV2, and data parameter of type UnityRenderingExtTextureUpdateParamsV2.", false)] public void IssuePluginCustomTextureUpdate(IntPtr callback, Texture targetTexture, uint userData) => TextureUpdate(callback, targetTexture, userData, false);
        [global::System.@ObsoleteAttribute("Use IssuePluginCustomTextureUpdateV2 to register TextureUpdate callbacks instead. Callbacks will be passed event IDs kUnityRenderingExtEventUpdateTextureBeginV2 or kUnityRenderingExtEventUpdateTextureEndV2, and data parameter of type UnityRenderingExtTextureUpdateParamsV2.", false)] public void IssuePluginCustomTextureUpdateV1(IntPtr callback, Texture targetTexture, uint userData) => TextureUpdate(callback, targetTexture, userData, false);
#pragma warning restore 618
        public void IssuePluginCustomTextureUpdateV2(IntPtr callback, Texture targetTexture, uint userData) => TextureUpdate(callback, targetTexture, userData, true);

        /// <summary>The plugin's begin and end events around the upload of the data it gives into
        /// the texture's first level (V1: events 7 and 8, V2: 9 and 10); the CPU copy keeps its
        /// texels (tests/projects/nativegfx update.*).</summary>
        void TextureUpdate(IntPtr callback, Texture targetTexture, uint userData, bool v2)
        {
            if (targetTexture is not Texture2D texture)
                throw new NotSupportedException($"Unbound: plugin texture updates of a {targetTexture?.GetType().Name ?? "null"} texture are not supported (Texture2D only).");
            // Its texels are an sRGB format on the device in a Linear project only.
            bool srgb = texture.isDataSRGB && QualitySettings.activeColorSpace == ColorSpace.Linear;
            if (!NativePlugins.UpdateFormat(texture.format, srgb, out var format, out var bytesPerPixel))
                throw new NotSupportedException($"Unbound: plugin texture updates of a {texture.format} texture are not supported.");
            Add(c =>
            {
                BindActiveOutsideCamera(c);
                GfxStream.PluginTextureUpdate(callback, TextureHandles.Of(texture), userData, v2, format, bytesPerPixel);
            });
        }
    }
}
