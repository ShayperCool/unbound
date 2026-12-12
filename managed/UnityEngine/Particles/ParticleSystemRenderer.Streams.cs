using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class ParticleSystemRenderer
    {
        internal sealed partial class Geometry
        {
            List<ParticleSystemVertexStream> m_Streams;
            bool m_StreamNormals = true, m_StreamColors = true, m_StreamTangents;
            int m_StreamFloats;
            readonly Vector4[][] m_PackedUvs = new Vector4[8][];
            /// <summary>The floats each texture coordinate channel holds (streams pack four to a
            /// channel; the mesh layout keeps its own channels).</summary>
            readonly int[] m_ChannelDimensions = new int[8];
            /// <summary>Mesh particles with the default streams copy the meshes' second uv
            /// channel into TexCoord1.</summary>
            bool m_MeshUv1;

            void ConfigureStreams(List<ParticleSystemVertexStream> streams)
            {
                m_Streams = streams; m_StreamNormals = m_StreamColors = m_StreamTangents = false; m_StreamFloats = 0;
                foreach (var stream in streams)
                {
                    if (stream == ParticleSystemVertexStream.Normal) m_StreamNormals = true;
                    else if (stream == ParticleSystemVertexStream.Tangent) m_StreamTangents = true;
                    else if (stream == ParticleSystemVertexStream.Color) m_StreamColors = true;
                    else m_StreamFloats += Width(stream);
                }
                if (m_StreamFloats > 32) throw new NotSupportedException("Unbound: particle vertex streams exceed eight float4 texture coordinates.");
                m_MeshUv1 = false;
                for (int channel = 0; channel < m_ChannelDimensions.Length; channel++)
                    m_ChannelDimensions[channel] = Mathf.Clamp(m_StreamFloats - channel * 4, 0, 4);
            }

            /// <summary>Mesh particles without custom vertex streams take the meshes' own layout
            /// (6000.0.71f1, tests/projects/particlerender meshattr/* and bakesize/*): position,
            /// normal, the mesh tangents when a mesh has them, color, uv (TexCoord0, two floats) and
            /// the mesh's second uv channel as TexCoord1 (four floats) when a mesh has one. Only the
            /// built-in cube (uv and uv2) and quad (uv) were measured; further mesh uv channels are
            /// not copied, and a mesh without tangents beside one with them gets the default
            /// tangent (unmeasured).</summary>
            void ConfigureMeshLayout(List<Mesh> meshes)
            {
                foreach (var mesh in meshes)
                {
                    if (mesh == null) continue;
                    if (mesh.vertexCount > 0 && mesh.HasVertexAttribute(Rendering.VertexAttribute.Tangent)) m_StreamTangents = true;
                    if (mesh.vertexCount > 0 && mesh.HasVertexAttribute(Rendering.VertexAttribute.TexCoord1)) m_MeshUv1 = true;
                }
                if (!m_MeshUv1) return;
                // The default streams leave the uv alone in TexCoord0.
                m_ChannelDimensions[0] = m_StreamFloats;
                m_ChannelDimensions[1] = 4;
                m_StreamFloats += 4;
            }

            static int Width(ParticleSystemVertexStream stream)
            {
                switch (stream)
                {
                    case ParticleSystemVertexStream.Position:
                    case ParticleSystemVertexStream.Normal:
                    case ParticleSystemVertexStream.Tangent:
                    case ParticleSystemVertexStream.Color: return 0;
                    case ParticleSystemVertexStream.UV:
                    case ParticleSystemVertexStream.UV2:
                    case ParticleSystemVertexStream.UV3:
                    case ParticleSystemVertexStream.UV4:
                    case ParticleSystemVertexStream.SizeXY:
                    case ParticleSystemVertexStream.StableRandomXY:
                    case ParticleSystemVertexStream.VaryingRandomXY:
                    case ParticleSystemVertexStream.Custom1XY:
                    case ParticleSystemVertexStream.Custom2XY:
                    case ParticleSystemVertexStream.NoiseSumXY:
                    case ParticleSystemVertexStream.NoiseImpulseXY:
                    case ParticleSystemVertexStream.ColorPackedAsTwoFloats: return 2;
                    case ParticleSystemVertexStream.Center:
                    case ParticleSystemVertexStream.SizeXYZ:
                    case ParticleSystemVertexStream.Rotation3D:
                    case ParticleSystemVertexStream.RotationSpeed3D:
                    case ParticleSystemVertexStream.Velocity:
                    case ParticleSystemVertexStream.StableRandomXYZ:
                    case ParticleSystemVertexStream.VaryingRandomXYZ:
                    case ParticleSystemVertexStream.Custom1XYZ:
                    case ParticleSystemVertexStream.Custom2XYZ:
                    case ParticleSystemVertexStream.NoiseSumXYZ:
                    case ParticleSystemVertexStream.NoiseImpulseXYZ:
                    case ParticleSystemVertexStream.MeshAxisOfRotation:
                    case ParticleSystemVertexStream.NextTrailCenter:
                    case ParticleSystemVertexStream.PreviousTrailCenter: return 3;
                    case ParticleSystemVertexStream.StableRandomXYZW:
                    case ParticleSystemVertexStream.VaryingRandomXYZW:
                    case ParticleSystemVertexStream.Custom1XYZW:
                    case ParticleSystemVertexStream.Custom2XYZW: return 4;
                    default: return 1;
                }
            }

            void WriteStreamAttributes(Mesh mesh, Matrix4x4 transform, bool identity, int length, bool streaming)
            {
                int count = VertexCount;
                if (m_StreamTangents && (count > 0 || streaming))
                {
                    var tangents = mesh.m_Tangents != null && mesh.m_Tangents.Length == length ? mesh.m_Tangents : new Vector4[length];
                    if (identity) Array.Copy(Tangents, tangents, count);
                    else for (int i = 0; i < count; i++)
                    {
                        var t = Tangents[i];
                        var direction = transform.MultiplyVector(new Vector3(t.x, t.y, t.z)).normalized;
                        tangents[i] = new Vector4(direction.x, direction.y, direction.z, t.w);
                    }
                    mesh.m_Tangents = tangents;
                }
                else mesh.m_Tangents = null;
                for (int channel = 0; channel < 8; channel++)
                {
                    int dimension = m_Streams == null ? (channel == 0 ? 2 : 0) : m_ChannelDimensions[channel];
                    if (dimension == 0 || count == 0 && !streaming) { mesh.m_UVs[channel] = null; mesh.m_UVDimensions[channel] = 0; continue; }
                    var values = mesh.m_UVs[channel] != null && mesh.m_UVs[channel].Length == length ? mesh.m_UVs[channel] : new Vector4[length];
                    Array.Copy(m_Streams == null ? Uvs : m_PackedUvs[channel], values, count);
                    mesh.m_UVs[channel] = values; mesh.m_UVDimensions[channel] = dimension;
                }
            }

            internal void WriteEmptyStreamLayout(Mesh mesh)
            {
                var attributes = new List<UnityEngine.Rendering.VertexAttributeDescriptor>
                {
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Position)
                };
                if (m_StreamNormals) attributes.Add(new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Normal));
                if (m_StreamTangents) attributes.Add(new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Tangent, UnityEngine.Rendering.VertexAttributeFormat.Float32, 4));
                if (m_StreamColors) attributes.Add(new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Color, UnityEngine.Rendering.VertexAttributeFormat.UNorm8, 4));
                for (int channel = 0; channel < m_ChannelDimensions.Length && m_ChannelDimensions[channel] > 0; channel++)
                    attributes.Add(new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.TexCoord0 + channel,
                        UnityEngine.Rendering.VertexAttributeFormat.Float32, m_ChannelDimensions[channel]));
                mesh.SetVertexBufferParams(0, attributes.ToArray());
            }
        }
    }
}
