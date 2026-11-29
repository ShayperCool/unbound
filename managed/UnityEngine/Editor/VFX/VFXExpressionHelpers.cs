using System;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Experimental.Rendering;

namespace UnityEditor.VFX
{
    /// <summary>
    /// Editor VFX Graph mesh expression query helpers delegating to <see cref="VFXMeshFunctions"/>
    /// (measured: tests/projects/vfxprof, vfx.expr.mesh.*).
    /// </summary>
    internal partial class VFXExpressionMesh
    {
        public VFXExpressionMesh() { }

        internal static uint GetVertexCount(Mesh mesh) => VFXMeshFunctions.VertexCount(mesh);

        internal static uint GetVertexStride(Mesh mesh, uint channelIndex) => VFXMeshFunctions.VertexStride(mesh, channelIndex);

        internal static uint GetChannelOffset(Mesh mesh, uint channelIndex) => VFXMeshFunctions.ChannelOffset(mesh, channelIndex);

        internal static uint GetChannelInfos(Mesh mesh, uint channelIndex) => VFXMeshFunctions.ChannelInfos(mesh, channelIndex);

        internal static float GetFloat(Mesh mesh, uint vertexOffset, uint channelInfos)
        {
            Span<float> v = stackalloc float[1];
            VFXMeshFunctions.Sample(mesh, vertexOffset, channelInfos, v);
            return v[0];
        }

        internal static Vector2 GetFloat2(Mesh mesh, uint vertexOffset, uint channelInfos)
        {
            Span<float> v = stackalloc float[2];
            VFXMeshFunctions.Sample(mesh, vertexOffset, channelInfos, v);
            return new Vector2(v[0], v[1]);
        }

        internal static Vector3 GetFloat3(Mesh mesh, uint vertexOffset, uint channelInfos)
        {
            Span<float> v = stackalloc float[3];
            VFXMeshFunctions.Sample(mesh, vertexOffset, channelInfos, v);
            return new Vector3(v[0], v[1], v[2]);
        }

        internal static Vector4 GetFloat4(Mesh mesh, uint vertexOffset, uint channelInfos)
        {
            Span<float> v = stackalloc float[4];
            VFXMeshFunctions.Sample(mesh, vertexOffset, channelInfos, v);
            return new Vector4(v[0], v[1], v[2], v[3]);
        }

        internal static Vector4 GetColor(Mesh mesh, uint vertexOffset, uint channelInfos)
        {
            Span<float> v = stackalloc float[4];
            VFXMeshFunctions.SampleColor(mesh, vertexOffset, channelInfos, v);
            return new Vector4(v[0], v[1], v[2], v[3]);
        }

        internal static uint GetIndexFormat(Mesh mesh) => VFXMeshFunctions.IndexFormat(mesh);

        internal static uint GetIndexCount(Mesh mesh) => VFXMeshFunctions.IndexCount(mesh);

        internal static uint GetIndex(Mesh mesh, uint index, uint indexFormat) => VFXMeshFunctions.Index(mesh, index, indexFormat);
    }

    /// <summary>
    /// Editor VFX Graph texture expression helpers (measured: tests/projects/vfxprof, vfx.expr.tex.*).
    /// </summary>
    internal partial class VFXExpressionTexture
    {
        public VFXExpressionTexture() { }

        internal static uint GetTextureFormat(Texture texture)
        {
            if (texture == null) return uint.MaxValue;
            if (texture is Texture2D t2d) return (uint)t2d.format;
            if (texture is Texture3D t3d) return (uint)t3d.format;
            if (texture is Cubemap cm) return (uint)cm.format;
            if (texture is Texture2DArray t2da) return (uint)t2da.format;
            if (texture is CubemapArray cma) return (uint)cma.format;
            // RenderTexture (UNorm/SNorm/Depth) and other non-TextureFormat textures return uint.MaxValue
            // in Unity 6000.0 (measured: tests/projects/vfxprof vfx.expr.tex.extra).
            return uint.MaxValue;
        }
    }

    internal static partial class VisualEffectUtility
    {
        static bool s_RenderBounds;

        public static bool renderBounds
        {
            get => s_RenderBounds;
            set => s_RenderBounds = value;
        }
    }
}
