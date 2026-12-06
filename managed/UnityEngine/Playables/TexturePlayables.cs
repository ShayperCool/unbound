using System;
using Unbound.Runtime;
using Unbound.Runtime.Playables;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Playables;
using UnityEngine.Rendering;

namespace UnityEngine.Experimental.Playables
{
    // The experimental texture playables, as graph nodes and an output (measured:
    // tests/projects/texplayables for structure/casts/getters, tests/projects/texplayablesdraw
    // for drawing on Unity 6000.0.71f1 Linux OpenGLCore and macOS Metal Play mode). Unmeasured
    // release families keep the not-implemented notice on evaluation.

    /// <summary>A playable that renders a camera into the texture output it feeds.</summary>
    public partial struct CameraPlayable : IPlayable, IEquatable<CameraPlayable>
    {
        PlayableHandle m_Handle;

        public static CameraPlayable Create(PlayableGraph graph, Camera camera) =>
            new CameraPlayable(TexturePlayableGraph.Node(graph, typeof(CameraPlayable), new CameraPlayableKind { Camera = camera }, 0).ToHandle());

        internal CameraPlayable(PlayableHandle handle)
        {
            if (handle.IsValid() && !handle.IsPlayableOfType<CameraPlayable>())
                throw new InvalidCastException("Can't set handle: the playable is not an CameraPlayable.");
            m_Handle = handle;
        }

        public PlayableHandle GetHandle() => m_Handle;

        public static implicit operator Playable(CameraPlayable playable) => new Playable(playable.GetHandle());

        public static explicit operator CameraPlayable(Playable playable) => new CameraPlayable(playable.GetHandle());

        public bool Equals(CameraPlayable other) => GetHandle() == other.GetHandle();

        CameraPlayableKind Kind => PlayableGraphData.Get(m_Handle)?.Kind as CameraPlayableKind ?? throw new InvalidOperationException("The CameraPlayable is invalid.");

        public Camera GetCamera() => Kind.Camera;

        public void SetCamera(Camera value) => Kind.Camera = value;
    }

    /// <summary>A playable that draws its input textures through a material's pass.</summary>
    public partial struct MaterialEffectPlayable : IPlayable, IEquatable<MaterialEffectPlayable>
    {
        PlayableHandle m_Handle;

        public static MaterialEffectPlayable Create(PlayableGraph graph, Material material, int pass = -1) =>
            new MaterialEffectPlayable(TexturePlayableGraph.Node(graph, typeof(MaterialEffectPlayable), new MaterialEffectKind { Material = material, Pass = pass }, 0).ToHandle());

        internal MaterialEffectPlayable(PlayableHandle handle)
        {
            if (handle.IsValid() && !handle.IsPlayableOfType<MaterialEffectPlayable>())
                throw new InvalidCastException("Can't set handle: the playable is not an MaterialEffectPlayable.");
            m_Handle = handle;
        }

        public PlayableHandle GetHandle() => m_Handle;

        public static implicit operator Playable(MaterialEffectPlayable playable) => new Playable(playable.GetHandle());

        public static explicit operator MaterialEffectPlayable(Playable playable) => new MaterialEffectPlayable(playable.GetHandle());

        public bool Equals(MaterialEffectPlayable other) => GetHandle() == other.GetHandle();

        MaterialEffectKind Kind => PlayableGraphData.Get(m_Handle)?.Kind as MaterialEffectKind ?? throw new InvalidOperationException("The MaterialEffectPlayable is invalid.");

        public Material GetMaterial() => Kind.Material;

        public void SetMaterial(Material value) => Kind.Material = value;

        public int GetPass() => Kind.Pass;

        public void SetPass(int value) => Kind.Pass = value;
    }

    /// <summary>A playable that mixes its input textures; it is made with two inputs.</summary>
    public partial struct TextureMixerPlayable : IPlayable, IEquatable<TextureMixerPlayable>
    {
        PlayableHandle m_Handle;

        public static TextureMixerPlayable Create(PlayableGraph graph) =>
            new TextureMixerPlayable(TexturePlayableGraph.Node(graph, typeof(TextureMixerPlayable), new TextureMixerKind(), 2).ToHandle());

        internal TextureMixerPlayable(PlayableHandle handle)
        {
            if (handle.IsValid() && !handle.IsPlayableOfType<TextureMixerPlayable>())
                throw new InvalidCastException("Can't set handle: the playable is not an TextureMixerPlayable.");
            m_Handle = handle;
        }

        public PlayableHandle GetHandle() => m_Handle;

        public static implicit operator Playable(TextureMixerPlayable playable) => new Playable(playable.GetHandle());

        public static explicit operator TextureMixerPlayable(Playable playable) => new TextureMixerPlayable(playable.GetHandle());

        public bool Equals(TextureMixerPlayable other) => GetHandle() == other.GetHandle();
    }

    public static partial class TexturePlayableBinding
    {
        public static PlayableBinding Create(string name, Object key) =>
            PlayableBinding.CreateInternal(name, key, typeof(RenderTexture), CreateTextureOutput);

        static PlayableOutput CreateTextureOutput(PlayableGraph graph, string name) => TexturePlayableOutput.Create(graph, name, null);
    }

    internal static partial class TexturePlayableGraphExtensions
    {
        internal static bool InternalCreateTextureOutput(ref PlayableGraph graph, string name, out PlayableOutputHandle handle)
        {
            var o = TexturePlayableGraph.Of(graph).CreateOutput(typeof(TexturePlayableOutput), name);
            o.Engine = new TextureOutputState();
            TextureOutputs.EnsureRegistered();
            handle = o.ToHandle();
            return true;
        }
    }

    /// <summary>An output drawing its source into a render texture (measured on Unity 6000.0.71f1:
    /// tests/projects/texplayablesdraw; unmeasured release families report not implemented).</summary>
    public partial struct TexturePlayableOutput : IPlayableOutput
    {
        PlayableOutputHandle m_Handle;

        public static TexturePlayableOutput Null => new TexturePlayableOutput(PlayableOutputHandle.Null);

        public static TexturePlayableOutput Create(PlayableGraph graph, string name, RenderTexture target)
        {
            if (!TexturePlayableGraphExtensions.InternalCreateTextureOutput(ref graph, name, out var handle)) return Null;
            var output = new TexturePlayableOutput(handle);
            output.SetTarget(target);
            return output;
        }

        internal TexturePlayableOutput(PlayableOutputHandle handle)
        {
            if (handle.IsValid() && !handle.IsPlayableOutputOfType<TexturePlayableOutput>())
                throw new InvalidCastException("Can't set handle: the playable is not an TexturePlayableOutput.");
            m_Handle = handle;
        }

        public PlayableOutputHandle GetHandle() => m_Handle;

        public static implicit operator PlayableOutput(TexturePlayableOutput output) => new PlayableOutput(output.GetHandle());

        public static explicit operator TexturePlayableOutput(PlayableOutput output) => new TexturePlayableOutput(output.GetHandle());

        TextureOutputState State
        {
            get
            {
                var o = PlayableGraphData.Get(m_Handle) ?? throw new InvalidOperationException("The PlayableOutput is invalid.");
                return o.Engine as TextureOutputState ?? (TextureOutputState)(o.Engine = new TextureOutputState());
            }
        }

        public RenderTexture GetTarget() => State.Target;

        public void SetTarget(RenderTexture value) => State.Target = value;
    }
}

namespace Unbound.Runtime.Playables
{
    using UnityEngine;
    using UnityEngine.Experimental.Playables;
    using UnityEngine.Experimental.Rendering;
    using UnityEngine.Playables;
    using UnityEngine.Rendering;

    /// <summary>Shared output render-texture cache for texture playables (CameraPlayable,
    /// MaterialEffectPlayable, TextureMixerPlayable). Each node keeps a temporary LDR render texture
    /// matching its last valid dimensions and retains it when a later evaluation returns early
    /// (measured: tests/projects/texplayablesdraw).</summary>
    internal abstract class TexturePlayableKind : PlayableKind, IDisposable
    {
        RenderTexture m_OutputTexture;

        internal RenderTexture GetTexture() => m_OutputTexture != null ? m_OutputTexture : null;

        internal RenderTexture GetOutputTexture(int width, int height)
        {
            if (width <= 0 || height <= 0) return null;
            if (m_OutputTexture != null && m_OutputTexture.width == width && m_OutputTexture.height == height)
                return m_OutputTexture;
            ReleaseTexture();
            var format = SystemInfo.GetGraphicsFormat(DefaultFormat.LDR);
            m_OutputTexture = RenderTexture.GetTemporary(width, height, 0, format);
            return m_OutputTexture;
        }

        internal void ReleaseTexture()
        {
            if (m_OutputTexture == null) return;
            RenderTexture.ReleaseTemporary(m_OutputTexture);
            m_OutputTexture = null;
        }

        internal override void Destroyed(PlayableNode node) => ReleaseTexture();

        public void Dispose() => ReleaseTexture();

        internal abstract void Process(PlayableNode node);
    }

    internal sealed class CameraPlayableKind : TexturePlayableKind
    {
        public Camera Camera;

        static bool IsMeasuredCameraFormat(GraphicsFormat src, GraphicsFormat dst) =>
            src == dst
            || (SystemInfo.graphicsDeviceType == GraphicsDeviceType.Metal
                && ((dst == GraphicsFormat.B8G8R8A8_SRGB && src == GraphicsFormat.R8G8B8A8_SRGB)
                    || (dst == GraphicsFormat.B8G8R8A8_UNorm && src == GraphicsFormat.R8G8B8A8_UNorm)));

        internal override void Process(PlayableNode node)
        {
            var cam = Camera;
            if (cam == null) return;
            var src = cam.targetTexture;
            if (src == null) return;
            var dst = GetOutputTexture(src.width, src.height);
            if (dst == null) return;
            if (!IsMeasuredCameraFormat(src.graphicsFormat, dst.graphicsFormat))
                Stubs.Ignored("CameraPlayable non-LDR targetTexture format",
                    "CameraPlayable.Process copies into a DefaultFormat.LDR temporary render texture; non-ARGB32 camera targets are unmeasured");
            Graphics.CopyTexture(src, dst);
        }
    }

    internal sealed class MaterialEffectKind : TexturePlayableKind
    {
        static readonly int s_MainTex = Shader.PropertyToID("_MainTex");
        public Material Material;
        public int Pass;

        internal override void Process(PlayableNode node)
        {
            var mat = Material;
            if (mat == null) return;
            var shader = mat.shader;
            if (shader == null) return;

            int texPropCount = 0;
            int firstTexPropId = 0;
            var props = shader.m_Properties;
            for (int i = 0; i < props.Count; i++)
            {
                if (props[i].Type != ShaderPropertyType.Texture) continue;
                if (texPropCount == 0) firstTexPropId = Shader.PropertyToID(props[i].Name);
                texPropCount++;
            }
            if (texPropCount == 0 || node.Inputs.Count == 0) return;

            int maxW = 0, maxH = 0;
            RenderTexture firstTex = null;
            RenderTexture lastTex = null;
            int bound = 0;
            for (int i = 0; i < node.Inputs.Count && bound < texPropCount; i++)
            {
                var input = node.Inputs[i].Node;
                if (input == null || input.Kind is not TexturePlayableKind texKind) continue;
                var tex = texKind.GetTexture();
                if (tex != null)
                {
                    if (tex.width > maxW) maxW = tex.width;
                    if (tex.height > maxH) maxH = tex.height;
                    if (firstTex == null) firstTex = tex;
                    lastTex = tex;
                }
                bound++;
            }
            if (maxW <= 0 || maxH <= 0 || firstTex == null) return;

            var dst = GetOutputTexture(maxW, maxH);
            if (dst == null) return;

            if (firstTexPropId != s_MainTex)
            {
                Stubs.Ignored("MaterialEffectPlayable non-_MainTex first texture property",
                    "MaterialEffectPlayable with a shader whose first texture property is not _MainTex is unmeasured");
                mat.SetTexture(firstTexPropId, lastTex);
            }

            var prevActive = RenderTexture.SaveActive();
            var saved = GfxStream.Current;
            try
            {
                GfxStream.Scissor(null);
                GfxStream.SetTarget(dst.EnsureCreated());
                GfxStream.Clear(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil, Color.black, 1f);
                Immediate.Blit(firstTex, dst, mat, Pass, Vector2.one, Vector2.zero);
            }
            finally
            {
                GfxStream.Restore(saved);
                RenderTexture.RestoreActive(prevActive);
            }
        }
    }

    internal sealed class TextureMixerKind : TexturePlayableKind
    {
        static readonly int s_MainTex = Shader.PropertyToID("_MainTex");
        static readonly int s_SecondTex = Shader.PropertyToID("_SecondTex");
        static readonly int s_AlphaParam = Shader.PropertyToID("_AlphaParam");
        static readonly int s_SecondAlphaParam = Shader.PropertyToID("_SecondAlphaParam");
        static Material s_MixMaterial;
        static bool s_ReportedMissingShader;

        static Material GetMixMaterial()
        {
            if (s_MixMaterial != null) return s_MixMaterial;
            var shader = Shader.Find("Hidden/Compositing");
            if (shader == null)
            {
                if (!s_ReportedMissingShader)
                {
                    s_ReportedMissingShader = true;
                    Debug.LogError("TextureMixerPlayable: Hidden/Compositing shader is missing.");
                }
                return null;
            }
            using (ObjectRegistry.AsAssets())
                s_MixMaterial = new Material(shader) { hideFlags = HideFlags.HideAndDontSave };
            return s_MixMaterial;
        }

        internal override void Process(PlayableNode node)
        {
            RenderTexture tex0 = null, tex1 = null;
            float w0 = 0f, w1 = 1f;
            int activeCount = 0;
            int maxW = 0, maxH = 0;

            for (int i = 0; i < node.Inputs.Count && activeCount < 2; i++)
            {
                var port = node.Inputs[i];
                var input = port.Node;
                if (input == null || input.Kind is not TexturePlayableKind texKind) continue;
                if (!(port.Weight > 0f)) continue;
                if (input.State != PlayState.Playing) continue;
                var tex = texKind.GetTexture();
                if (tex == null) continue;
                if (activeCount == 0) { tex0 = tex; w0 = port.Weight; }
                else { tex1 = tex; w1 = port.Weight; }
                activeCount++;
                if (tex.width > maxW) maxW = tex.width;
                if (tex.height > maxH) maxH = tex.height;
            }

            var dst = GetOutputTexture(maxW, maxH);
            if (dst == null || tex0 == null) return;

            var mat = GetMixMaterial();
            if (mat == null) return;

            var prevActive = RenderTexture.SaveActive();
            var saved = GfxStream.Current;
            try
            {
                GfxStream.Scissor(null);
                GfxStream.SetTarget(dst.EnsureCreated());
                GfxStream.Clear(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil, Color.black, 1f);
                mat.SetTexture(s_MainTex, tex0);
                mat.SetTexture(s_SecondTex, tex1);
                mat.SetFloat(s_AlphaParam, w0);
                mat.SetFloat(s_SecondAlphaParam, activeCount >= 2 ? w1 : 1f);
                Immediate.Blit(tex0, dst, mat, 0, Vector2.one, Vector2.zero);
            }
            finally
            {
                mat.SetTexture(s_MainTex, null);
                mat.SetTexture(s_SecondTex, null);
                GfxStream.Restore(saved);
                RenderTexture.RestoreActive(prevActive);
            }
        }
    }

    internal sealed class TextureOutputState
    {
        public RenderTexture Target;
    }

    internal static class TexturePlayableGraph
    {
        /// <summary>The graph's data; an invalid graph fails as the Editor's (measured for the
        /// output and each playable).</summary>
        internal static PlayableGraphData Of(PlayableGraph graph) =>
            PlayableGraphData.Get(graph) ?? throw new NullReferenceException("The PlayableGraph is null.");

        internal static PlayableNode Node(PlayableGraph graph, Type type, PlayableKind kind, int inputs)
        {
            var g = Of(graph);
            var n = g.CreateNode(type);
            n.Kind = kind;
            if (inputs > 0) g.SetInputCount(n, inputs);
            return n;
        }
    }

    /// <summary>The texture outputs' processing: on measured releases (Unity 6000.0.71f1,
    /// tests/projects/texplayablesdraw), evaluates the source subtree post-order and copies or
    /// blits the root texture into the output's target render texture (or clears to transparent
    /// black when null). Unmeasured release families report not implemented.</summary>
    internal sealed class TextureOutputs : OutputSystems.IProcessor
    {
        internal const string DrawingKey = "UnityEngine.Experimental.Playables.TexturePlayableOutput: drawing a graph into its render texture";
        static readonly TextureOutputs s_Instance = new TextureOutputs();
        static bool s_Registered;
        const int MaxDepth = 256;

        internal static void EnsureRegistered()
        {
            if (s_Registered) return;
            s_Registered = true;
            OutputSystems.Register(typeof(TexturePlayableOutput), s_Instance);
        }

        static void ProcessSubtree(PlayableNode node, int viaPort, bool parentPlaying, double parentDelay, int depth)
        {
            if (node == null || node.Destroyed || depth > MaxDepth) return;
            if (node.Delay != 0.0)
                Stubs.Ignored("TexturePlayableOutput node delay",
                    "non-zero Playable.SetDelay on a texture playable graph is unmeasured");
            double effectiveDelay = parentDelay + Math.Max(0.0, node.Delay);
            bool playing = parentPlaying && node.State == PlayState.Playing;
            if (playing)
            {
                if (node.Traversal == PlayableTraversalMode.Passthrough)
                {
                    if (viaPort >= 0 && viaPort < node.Inputs.Count)
                    {
                        var i = node.Inputs[viaPort];
                        if (i.Node != null) ProcessSubtree(i.Node, i.SourcePort, true, effectiveDelay, depth + 1);
                    }
                }
                else
                {
                    for (int k = 0; k < node.Inputs.Count; k++)
                    {
                        var i = node.Inputs[k];
                        if (i.Node != null) ProcessSubtree(i.Node, i.SourcePort, true, effectiveDelay, depth + 1);
                    }
                }
                if (effectiveDelay <= 0.0 && node.Kind is TexturePlayableKind kind)
                    kind.Process(node);
            }
        }

        static void ClearTarget(RenderTexture target)
        {
            var prevActive = RenderTexture.SaveActive();
            var saved = GfxStream.Current;
            try
            {
                GfxStream.Scissor(null);
                GfxStream.SetTarget(target.EnsureCreated());
                GfxStream.Clear(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil, Color.clear, 1f);
            }
            finally
            {
                GfxStream.Restore(saved);
                RenderTexture.RestoreActive(prevActive);
            }
        }

        public void Process(PlayableOutputData output, double dt, bool seek)
        {
            if (!Compat.RenderingMeasured)
            {
                if (output.Source != null)
                    Stubs.NotImplemented(DrawingKey);
                output.Graph.DeliverNotifications(output);
                return;
            }
            if (output.Source != null
                && SystemInfo.graphicsDeviceType != GraphicsDeviceType.OpenGLCore
                && SystemInfo.graphicsDeviceType != GraphicsDeviceType.Metal)
                Stubs.Ignored("TexturePlayableOutput unmeasured device",
                    "TexturePlayableOutput drawing was measured on Linux OpenGLCore and macOS Metal; other graphics backends use the same portable path");

            var target = (output.Engine as TextureOutputState)?.Target;
            if (target != null && output.Source != null)
            {
                ProcessSubtree(output.Source, output.SourcePort, true, 0.0, 0);
                var srcTex = (output.Source.Kind as TexturePlayableKind)?.GetTexture();
                if (srcTex == null)
                    ClearTarget(target);
                else if (srcTex.width == target.width && srcTex.height == target.height)
                    Graphics.CopyTexture(srcTex, target);
                else
                {
                    var prevScissor = GfxStream.Current.Scissor;
                    GfxStream.Scissor(null);
                    try { Graphics.Blit(srcTex, target); }
                    finally { GfxStream.Scissor(prevScissor); }
                }
            }
            output.Graph.DeliverNotifications(output);
        }

        public void Stopped(PlayableGraphData graph) { }

        public void Flush() { }
    }
}
