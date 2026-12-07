using System;
using Unbound.Runtime;

namespace UnityEngine
{
    // BakeTexture and BakeTrailsTexture: the vertex buffer and the index buffer the renderer
    // builds, written into float textures (6000.0.71f1, tests/projects/particlerender bake/*).
    public sealed partial class ParticleSystemRenderer
    {
        /// <summary>Vertex (or particle) records a vertices texture holds room for come in steps of
        /// this many, at least one step (6000.0.71f1, particlerender bakesize/* and bakecap/*).</summary>
        const int BakedVertexRecordStep = 64;
        /// <summary>Likewise for indices (128 for particles, 256 for trails; 6000.0.71f1,
        /// tests/projects/particlerender bakesize/* and bakecap/*,
        /// tests/projects/particletrailsbake).</summary>
        const int BakedIndexStep = 128, BakedTrailIndexStep = 256;

        static float[] s_BakeVertices = Array.Empty<float>(), s_BakeIndices = Array.Empty<float>();

        /// <summary>
        /// Builds the particles (or trails) as BakeMesh (BakeTrailsMesh) does, with the same
        /// rotation, scale and position options, and writes them into textures. Measured in
        /// 6000.0.71f1 (tests/projects/particlerender bake/*):
        /// <list type="bullet">
        /// <item>The vertices texture is RFloat: each record is a vertex as the vertex buffer holds
        /// it, the active streams packed in order (position, normal, tangent, then the color as
        /// four bytes in one texel, then the other streams' floats), records back to back, row by
        /// row. PerVertex writes every vertex; otherwise one record per particle: its first vertex
        /// (for trails, one per trail point), or for meshes the particle's 3×3 transform (columns:
        /// emitter scale × rotation × size), its centre and its color.</item>
        /// <item>The indices texture holds the triangle list as floats (RFloat). With
        /// IncludeParticleIndices (particles only) it is RGFloat: each particle's own vertex
        /// indices (0 1 2 2 3 0 for a quad) and the particle's index. PerParticle without it holds
        /// one particle's indices.</item>
        /// <item>Sizes: room for the records (vertices or particles; for particle bakes at least as
        /// many as the most particles the system has held) rounded up to a multiple of 64, plus
        /// one, width the smallest whole number of records at least the square root of the floats,
        /// height what that needs; indices likewise in multiples of 128 (256 for trails) single
        /// texels. Mesh particles without custom streams take the mesh's layout (tangents, a
        /// second uv), which widens the records.</item>
        /// <item>A texture passed in is kept: refilled in its format (its texels take the bytes),
        /// reinitialized to the size only when it has fewer bytes. Nothing to bake returns 0 and
        /// leaves the textures as they were. The return value is the number of indices.</item>
        /// </list>
        /// </summary>
        int BakeTextures(ref Texture2D verticesTexture, ref Texture2D indicesTexture, bool withIndices, Camera camera,
            ParticleSystemBakeTextureOptions options, bool trails)
        {
            if (camera == null) throw new ArgumentNullException(nameof(camera), "The camera used for baking is null.");
            var ps = System;
            if (ps == null) return 0;
            var view = View.Of(camera);
            Geometry geometry;
            bool rotationAndScale = (options & ParticleSystemBakeTextureOptions.BakeRotationAndScale) != 0;
            bool position = (options & ParticleSystemBakeTextureOptions.BakePosition) != 0;
            var pose = Matrix4x4.identity;
            if (trails)
            {
                if (!ps.m_Trails.enabled) return 0;
                if (!ps.m_Trails.worldSpace && ps.m_Main.simulationSpace != ParticleSystemSimulationSpace.World && rotationAndScale)
                    pose = BakePose(ps, position);
                geometry = m_TrailGeometry;
                if (!geometry.BuildTrails(ps, view, TrailStreams(ps), pose)) return 0;
            }
            else
            {
                if (ps.m_Main.simulationSpace != ParticleSystemSimulationSpace.World && rotationAndScale)
                    pose = BakePose(ps, position);
                geometry = m_Geometry;
                geometry.Baking = true;
                try
                {
                    if (!geometry.Build(this, ps, view, pose)) return 0;
                }
                finally { geometry.Baking = false; }
            }
            if (geometry.VertexCount == 0) return 0;

            bool perVertex = (options & ParticleSystemBakeTextureOptions.PerVertex) != 0;
            bool mesh = !trails && m_RenderMode == ParticleSystemRenderMode.Mesh;
            int stride = geometry.VertexFloats;
            int records = perVertex ? geometry.VertexCount : trails ? geometry.VertexCount / 2 : geometry.ParticleCount;
            int recordFloats = !perVertex && mesh ? geometry.MeshParticleFloats : stride;
            int floats = records * recordFloats;
            bool measured = Compat.ParticleTrailsAndBakeMeasured;
            int align = !trails && perVertex ? 16 : 4;
            int most = trails
                ? (measured ? ps.m_ParticleBufferCapacity * 2 : 0)
                : (measured ? Math.Max(ps.m_MostParticles, ps.m_ParticleBufferCapacity) : ps.m_MostParticles);
            int width, height;
            bool resizeVertices;
            if (measured)
            {
                int requested = Math.Max(1, Math.Max(records, most));
                int aligned = (requested + align - 1) & ~(align - 1);
                resizeVertices = verticesTexture == null || (verticesTexture.width / stride) * verticesTexture.height < aligned;
                ComputeMeasuredBakeTextureSize(aligned, stride, BakedVertexRecordStep, floats, out width, out height);
            }
            else
            {
                int capacity = RoundUp(Math.Max(1, Math.Max(records, most)), BakedVertexRecordStep) + 1;
                int room = Math.Max(capacity * stride, floats);
                width = RoundUp(CeilSqrt(room), stride);
                height = (room + width - 1) / width;
                resizeVertices = false;
            }
            int texels = Math.Max(floats, width * height);
            if (s_BakeVertices.Length < texels) s_BakeVertices = new float[texels];
            Array.Clear(s_BakeVertices, 0, texels);
            int at = 0;
            if (perVertex)
                for (int v = 0; v < geometry.VertexCount; v++) geometry.PackVertex(v, s_BakeVertices, ref at);
            else if (trails)
                for (int v = 0; v < geometry.VertexCount; v += 2) geometry.PackVertex(v, s_BakeVertices, ref at);
            else if (mesh)
                for (int k = 0; k < geometry.ParticleCount; k++) geometry.PackMeshParticle(k, s_BakeVertices, ref at);
            else
                for (int k = 0; k < geometry.ParticleCount; k++) geometry.PackVertex(geometry.ParticleFirst[k], s_BakeVertices, ref at);
            int writeVertexFloats = measured ? at : width * height;
            WriteFloats(ref verticesTexture, width, height, TextureFormat.RFloat, s_BakeVertices, width * height, writeVertexFloats, measured, resizeVertices);

            if (withIndices)
            {
                bool particleIndices = !trails && (options & ParticleSystemBakeTextureOptions.IncludeParticleIndices) != 0;
                int channels = particleIndices ? 2 : 1;
                int indexMost = trails
                    ? (measured ? ps.m_ParticleBufferCapacity * 3 : 0)
                    : most;
                int indexWidth, indexHeight;
                bool resizeIndices;
                if (measured)
                {
                    int indexRequested = Math.Max(1, Math.Max(geometry.IndexCount, indexMost));
                    int indexAligned = (indexRequested + align - 1) & ~(align - 1);
                    resizeIndices = indicesTexture == null || indicesTexture.width * indicesTexture.height < indexAligned;
                    ComputeMeasuredBakeTextureSize(indexAligned, 1, trails ? BakedTrailIndexStep : BakedIndexStep, indexAligned, out indexWidth, out indexHeight);
                }
                else
                {
                    int indexCapacity = RoundUp(Math.Max(1, Math.Max(geometry.IndexCount, indexMost)), trails ? BakedTrailIndexStep : BakedIndexStep) + 1;
                    indexWidth = CeilSqrt(indexCapacity);
                    indexHeight = (indexCapacity + indexWidth - 1) / indexWidth;
                    resizeIndices = false;
                }
                int indexTexels = indexWidth * indexHeight;
                if (s_BakeIndices.Length < indexTexels * channels) s_BakeIndices = new float[indexTexels * channels];
                Array.Clear(s_BakeIndices, 0, indexTexels * channels);
                int writtenIndices;
                if (particleIndices)
                {
                    geometry.PackParticleIndices(s_BakeIndices, mesh);
                    writtenIndices = geometry.IndexCount * 2;
                }
                else if (mesh && perVertex && !geometry.Index32 && Compat.ParticleMeshBakeTextureReadsIndexPairs)
                {
                    // The Editor fills the texels from the bake's 16-bit index buffer read as
                    // 32-bit words: each texel holds two indices, the first in the low half; the
                    // texels past them hold whatever its buffer held (left 0 here). Each word
                    // becomes the nearest float, as an unsigned value (measured only below 96 for
                    // the second index).
                    int n = geometry.IndexCount;
                    int pairs = (n + 1) / 2;
                    for (int i = 0; 2 * i < n; i++)
                    {
                        uint low = (uint)geometry.Indices[2 * i], high = 2 * i + 1 < n ? (uint)geometry.Indices[2 * i + 1] : 0u;
                        s_BakeIndices[i] = low | high << 16;
                    }
                    writtenIndices = pairs;
                }
                else
                {
                    int n = perVertex || trails ? geometry.IndexCount : geometry.FirstParticleIndexCount;
                    for (int i = 0; i < n; i++) s_BakeIndices[i] = geometry.Indices[i];
                    writtenIndices = n;
                }
                int writeIndexFloats = measured ? writtenIndices : indexTexels * channels;
                WriteFloats(ref indicesTexture, indexWidth, indexHeight, particleIndices ? TextureFormat.RGFloat : TextureFormat.RFloat,
                    s_BakeIndices, indexTexels * channels, writeIndexFloats, measured, resizeIndices);
            }
            return geometry.IndexCount;
        }

        static Matrix4x4 BakePose(ParticleSystem ps, bool position)
        {
            var pose = ps.SimulationToWorld();
            if (!position) pose.m03 = pose.m13 = pose.m23 = 0f;
            return pose;
        }

        static void ComputeMeasuredBakeTextureSize(int alignedRecords, int strideTexels, int step, int minTexels, out int width, out int height)
        {
            int rounded = RoundUp(Math.Max(1, alignedRecords), step);
            int totalTexels = Math.Max(rounded * strideTexels, minTexels);
            int rawWidth = (int)(MathF.Sqrt(totalTexels) + 1f);
            width = RoundUp(rawWidth, strideTexels);
            float fh = (float)totalTexels / width;
            height = (int)(fh + BitConverter.Int32BitsToSingle(0x3f7fffff));
        }

        /// <summary>Writes the floats' bytes into the texture: created at the size, or
        /// reinitialized (keeping its format) when it has insufficient capacity;
        /// a larger texture keeps its size and only its first <paramref name="writeCount"/> floats change.</summary>
        static void WriteFloats(ref Texture2D texture, int width, int height, TextureFormat format, float[] data,
            int requiredCount, int writeCount, bool useExplicitResize, bool explicitResize)
        {
            int requiredBytes = requiredCount * sizeof(float);
            int writeBytes = writeCount * sizeof(float);
            bool allocated = texture == null;
            if (allocated) texture = new Texture2D(width, height, format, false);
            var raw = texture.GetRawTextureData<byte>();
            bool needsResize = !allocated && (useExplicitResize ? explicitResize : raw.Length < requiredBytes);
            if (needsResize)
            {
                texture.ReinitializeForEngine(width, height, texture.format, false);
                raw = texture.GetRawTextureData<byte>();
                allocated = true;
            }
            int size = raw.Length;
            if (s_BakeBytes.Length < size) s_BakeBytes = new byte[size];
            if (allocated) Array.Clear(s_BakeBytes, 0, size);
            else for (int i = 0; i < size; i++) s_BakeBytes[i] = raw[i];
            var source = global::System.Runtime.InteropServices.MemoryMarshal.AsBytes(data.AsSpan(0, writeCount));
            source.Slice(0, Math.Min(writeBytes, size)).CopyTo(s_BakeBytes);
            texture.SetPixelData(s_BakeBytes, 0);
            texture.Apply(false);
        }

        static byte[] s_BakeBytes = Array.Empty<byte>();

        static int CeilSqrt(int n)
        {
            int r = (int)Math.Ceiling(Math.Sqrt(n));
            while (r > 1 && (r - 1) * (r - 1) >= n) r--;
            while (r * r < n) r++;
            return r;
        }

        static int RoundUp(int n, int multiple) => multiple <= 0 ? n : (n + multiple - 1) / multiple * multiple;

        internal sealed partial class Geometry
        {
            /// <summary>The particles of the last build, in draw order: their first vertex, centre
            /// and (mesh particles) transform.</summary>
            internal int ParticleCount;
            internal int[] ParticleFirst = new int[16];
            int[] m_ParticleFirstIndex = new int[16];
            Vector3[] m_ParticleCentres = new Vector3[16];
            Matrix4x4[] m_ParticleTransforms = new Matrix4x4[16];

            void NoteParticle(int firstVertex, Vector3 centre)
            {
                if (ParticleCount == ParticleFirst.Length)
                {
                    Array.Resize(ref ParticleFirst, ParticleCount * 2);
                    Array.Resize(ref m_ParticleFirstIndex, ParticleCount * 2);
                    Array.Resize(ref m_ParticleCentres, ParticleCount * 2);
                    Array.Resize(ref m_ParticleTransforms, ParticleCount * 2);
                }
                ParticleFirst[ParticleCount] = firstVertex;
                m_ParticleFirstIndex[ParticleCount] = IndexCount;
                m_ParticleCentres[ParticleCount] = centre;
                ParticleCount++;
            }

            /// <summary>A mesh particle's transform (the linear part AddMesh built it with).</summary>
            void NoteMeshParticle(Matrix4x4 transform) => m_ParticleTransforms[ParticleCount - 1] = transform;

            /// <summary>The floats a vertex takes in the vertex buffer: position, the normal,
            /// tangent and color streams (a color is four bytes), then the other streams.</summary>
            internal int VertexFloats => 3 + (m_StreamNormals ? 3 : 0) + (m_StreamTangents ? 4 : 0) + (m_StreamColors ? 1 : 0) + m_StreamFloats;

            /// <summary>A mesh particle's record: its transform's three columns, its centre, its color.</summary>
            internal int MeshParticleFloats => 12 + (m_StreamColors ? 1 : 0);

            /// <summary>Indices of the first particle (PerParticle without particle indices).</summary>
            internal int FirstParticleIndexCount => ParticleCount > 1 ? IndexCount / ParticleCount : IndexCount;

            internal void PackVertex(int v, float[] into, ref int at)
            {
                var p = Positions[v];
                into[at++] = p.x; into[at++] = p.y; into[at++] = p.z;
                if (m_StreamNormals) { var n = Normals[v]; into[at++] = n.x; into[at++] = n.y; into[at++] = n.z; }
                if (m_StreamTangents) { var t = Tangents[v]; into[at++] = t.x; into[at++] = t.y; into[at++] = t.z; into[at++] = t.w; }
                if (m_StreamColors) into[at++] = PackedColor(Colors[v]);
                for (int channel = 0; channel < m_ChannelDimensions.Length && m_ChannelDimensions[channel] > 0; channel++)
                    for (int f = 0; f < m_ChannelDimensions[channel]; f++) into[at++] = m_PackedUvs[channel][v][f];
            }

            internal void PackMeshParticle(int k, float[] into, ref int at)
            {
                var m = m_ParticleTransforms[k];
                for (int column = 0; column < 3; column++)
                    for (int row = 0; row < 3; row++) into[at++] = m[row, column];
                var c = m_ParticleCentres[k];
                into[at++] = c.x; into[at++] = c.y; into[at++] = c.z;
                if (m_StreamColors) into[at++] = PackedColor(Colors[ParticleFirst[k]]);
            }

            /// <summary>Each particle's own vertex indices and its index, as RG pairs: a quad's
            /// two triangles as 0 1 2 2 3 0, a mesh's as the mesh lists them.</summary>
            internal void PackParticleIndices(float[] into, bool mesh)
            {
                int at = 0;
                for (int k = 0; k < ParticleCount; k++)
                {
                    int first = ParticleFirst[k];
                    int next = k + 1 < ParticleCount ? ParticleFirst[k + 1] : VertexCount;
                    if (!(Compat.ParticleTrailsAndBakeMeasured && mesh) && next - first == 4)
                    {
                        foreach (int local in s_QuadParticleIndices) { into[at++] = local; into[at++] = k; }
                        continue;
                    }
                    int end = k + 1 < ParticleCount ? m_ParticleFirstIndex[k + 1] : IndexCount;
                    for (int i = m_ParticleFirstIndex[k]; i < end; i++) { into[at++] = Indices[i] - first; into[at++] = k; }
                }
            }

            static readonly int[] s_QuadParticleIndices = { 0, 1, 2, 2, 3, 0 };

            static float PackedColor(Color32 c) =>
                BitConverter.Int32BitsToSingle(c.r | c.g << 8 | c.b << 16 | c.a << 24);
        }
    }
}
