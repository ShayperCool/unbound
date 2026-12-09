using System;
using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime.Profiling
{
    /// <summary>
    /// The render counters scripts read through ProfilerRecorder ("Draw Calls Count",
    /// "Batches Count", "SetPass Calls Count", "Triangles Count", "Vertices Count"): what
    /// Unbound's renderer drew in the last frame, counted as its draw commands are written. A draw
    /// command is one draw call and one batch (Unbound does not batch draws; a run of one instancing
    /// call's instances with the same material, pass and light is one, Unbound's choice,
    /// unmeasured), and a SetPass call whenever its material or pass differs from the draw before it
    /// in the frame; a command for several passes of a shader (the forward passes, a renderer list's
    /// tagged passes, every pass) counts a draw call, a batch, a SetPass call, and its triangles and
    /// vertices per pass. Each direct draw adds its primitives (for <c>Triangles Count</c>) and
    /// <c>min(vertexCount * instances, triangles * 3)</c> (for <c>Vertices Count</c>), matching the
    /// Unity 6000.0.71f1 Editor (tests/projects/renderstats); GPU-driven indirect draws add none.
    /// The engine's own draws (environment captures, probe convolution) count too.
    /// </summary>
    static class RenderStats
    {
        static long s_Draws, s_SetPasses, s_Triangles, s_Vertices;
        /// <summary>The next draw is instance <see cref="s_NextInstance"/> of instancing call
        /// <see cref="s_NextCall"/>, lit by the light <see cref="s_NextLight"/> (0: no
        /// light's own pass).</summary>
        static bool s_NextIsInstance;
        static uint s_NextInstance, s_NextCall;
        static int s_NextLight;
        /// <summary>The frame's runs of instancing calls' instances: by camera render, call,
        /// material, pass and light, the highest instance drawn in each (a lower one begins a new
        /// run). Every run is kept until the frame ends, however many lights reach a call; the
        /// table keeps its capacity from frame to frame.</summary>
        static readonly Dictionary<(int Render, uint Call, ulong Material, int Pass, int Light), uint> s_Runs =
            new Dictionary<(int, uint, ulong, int, int), uint>();
        static uint s_Calls;
        /// <summary>The camera render the draws belong to (<see cref="BeginRender"/>).</summary>
        static int s_Render;
        /// <summary>How many passes the next draw command draws.</summary>
        static int s_NextPasses = 1;
        /// <summary>Per-pass triangle and vertex counts for the next draw command.</summary>
        static long s_NextTriangles, s_NextVertices;
        /// <summary>The "pass" after a command for several passes: the next draw is a pass change.</summary>
        const int SeveralPasses = int.MinValue + 1;
        static ulong s_LastMaterial;
        static int s_LastPass = int.MinValue;
        static ulong s_LastSrpKey;
        static ulong s_NextSrpKey;

        /// <summary>The last frame's counts.</summary>
        internal static long LastDraws, LastSetPasses, LastTriangles, LastVertices;

        /// <summary>Sets the SRP Batcher shader-variant key for the next draw (0 when SRP Batcher
        /// is disabled or the draw is not SRP-batchable). Consecutive draws sharing the same
        /// non-zero key and pass share a single SetPass call even across different materials.</summary>
        internal static void NextDrawSrpKey(ulong srpKey) => s_NextSrpKey = srpKey;

        /// <summary>Ends the active SRP Batcher SetPass run (called on render-state, target,
        /// keyword, or pass-tag changes).</summary>
        internal static void BreakSrpBatch() => s_LastSrpKey = 0;

        /// <summary>Direct fast path for non-instanced draws that already hold their pass count,
        /// geometry counts, and optional SRP SetPass key without staging static fields.</summary>
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        internal static void DrawFast(ulong material, int pass, int passes, long triangles, long vertices, ulong srpKey)
        {
            if (s_NextIsInstance)
            {
                s_NextPasses = Math.Max(passes, 0);
                s_NextTriangles = triangles > 0 ? triangles : 0;
                s_NextVertices = vertices > 0 ? vertices : 0;
                s_NextSrpKey = srpKey;
                Draw(material, pass);
                return;
            }
            s_NextPasses = 1;
            s_NextSrpKey = 0;
            s_NextTriangles = 0;
            s_NextVertices = 0;
            s_NextLight = 0;
            if (passes <= 0) return;
            if (triangles > 0) s_Triangles += triangles * passes;
            if (vertices > 0) s_Vertices += vertices * passes;
            if (passes > 1)
            {
                s_Draws += passes;
                s_SetPasses += passes;
                s_LastMaterial = material;
                s_LastPass = SeveralPasses;
                s_LastSrpKey = 0;
                return;
            }
            s_Draws++;
            if (material == s_LastMaterial && pass == s_LastPass && (srpKey == 0 || srpKey == s_LastSrpKey)) return;
            if (srpKey != 0 && srpKey == s_LastSrpKey && pass == s_LastPass)
            {
                s_LastMaterial = material;
                return;
            }
            s_SetPasses++;
            s_LastMaterial = material;
            s_LastPass = pass;
            s_LastSrpKey = srpKey;
        }

        /// <summary>Applies the pre-aggregated counters and boundary SetPass state of a contiguous
        /// native-emitted tagged-pass draw segment.</summary>
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        internal static void ApplyNativeSegment(long draws, long internalSetPasses, long triangles, long vertices,
            ulong firstMaterial, int firstPassCount, ulong firstSrpKey,
            ulong lastMaterial, int lastPassCount, ulong lastSrpKey)
        {
            s_NextPasses = 1;
            s_NextSrpKey = 0;
            s_NextTriangles = 0;
            s_NextVertices = 0;
            s_NextIsInstance = false;
            s_NextLight = 0;
            if (firstPassCount <= 0) return;
            s_Draws += draws;
            s_Triangles += triangles;
            s_Vertices += vertices;
            if (firstPassCount > 1)
            {
                s_SetPasses += firstPassCount;
            }
            else
            {
                bool sameMat = firstMaterial == s_LastMaterial && GfxStream.TaggedPasses == s_LastPass
                    && (firstSrpKey == 0UL || firstSrpKey == s_LastSrpKey);
                bool sameSrp = firstSrpKey != 0UL && firstSrpKey == s_LastSrpKey && GfxStream.TaggedPasses == s_LastPass;
                if (!sameMat && !sameSrp) s_SetPasses++;
            }
            s_SetPasses += internalSetPasses;
            s_LastMaterial = lastMaterial;
            s_LastPass = lastPassCount > 1 ? SeveralPasses : GfxStream.TaggedPasses;
            s_LastSrpKey = lastSrpKey;
        }

        /// <summary>A draw command of <paramref name="material"/>'s <paramref name="pass"/>.</summary>
        internal static void Draw(ulong material, int pass)
        {
            int passes = s_NextPasses;
            s_NextPasses = 1;
            ulong srpKey = s_NextSrpKey;
            s_NextSrpKey = 0;
            long triangles = s_NextTriangles;
            long vertices = s_NextVertices;
            s_NextTriangles = 0;
            s_NextVertices = 0;
            bool instance = s_NextIsInstance;
            int light = s_NextLight;
            s_NextIsInstance = false;
            s_NextLight = 0;
            if (passes > 0)
            {
                s_Triangles += triangles * passes;
                s_Vertices += vertices * passes;
            }
            if (instance && FurtherInstance(material, pass, light)) return;
            if (passes == 0) return;
            if (passes > 1)
            {
                s_Draws += passes;
                s_SetPasses += passes;
                s_LastMaterial = material;
                s_LastPass = SeveralPasses;
                s_LastSrpKey = 0;
                return;
            }
            s_Draws++;
            if (material == s_LastMaterial && pass == s_LastPass && (srpKey == 0 || srpKey == s_LastSrpKey)) return;
            if (srpKey != 0 && srpKey == s_LastSrpKey && pass == s_LastPass)
            {
                s_LastMaterial = material;
                return;
            }
            s_SetPasses++;
            s_LastMaterial = material;
            s_LastPass = pass;
            s_LastSrpKey = srpKey;
        }

        /// <summary>Primitive count for <paramref name="count"/> indices or vertices of
        /// <paramref name="topology"/> (quads count as two triangles each).</summary>
        internal static long PrimitiveCount(MeshTopology topology, long count)
        {
            if (count <= 0) return 0;
            return topology switch
            {
                MeshTopology.Triangles => count / 3,
                MeshTopology.Quads => (count / 4) * 2,
                MeshTopology.Lines => count / 2,
                MeshTopology.LineStrip => count >= 1 ? count - 1 : 0,
                MeshTopology.Points => count,
                _ => 0,
            };
        }

        /// <summary>Computes per-pass triangle and vertex counts for a direct draw of
        /// <paramref name="topology"/>, clamping vertices to <c>triangles * 3</c>.</summary>
        internal static void MeasurePrimitives(MeshTopology topology, long indexCount, long vertexCount, long instances, out long triangles, out long vertices)
        {
            if (indexCount <= 0 || instances <= 0)
            {
                triangles = 0;
                vertices = 0;
                return;
            }
            long prims = PrimitiveCount(topology, indexCount);
            triangles = prims * instances;
            long rawVerts = vertexCount > 0 ? vertexCount * instances : 0;
            long maxVerts = triangles * 3;
            vertices = rawVerts < maxVerts ? rawVerts : maxVerts;
        }

        /// <summary>Computes per-pass triangle and vertex counts for <paramref name="instances"/>
        /// instances of <paramref name="mesh"/>'s <paramref name="submesh"/>.</summary>
        internal static void MeasureMesh(Mesh mesh, int submesh, long instances, out long triangles, out long vertices)
        {
            if (mesh == null || instances <= 0 || mesh.m_SubMeshes.Count == 0)
            {
                triangles = 0;
                vertices = 0;
                return;
            }
            int clamped = submesh < 0 ? 0 : (submesh >= mesh.m_SubMeshes.Count ? mesh.m_SubMeshes.Count - 1 : submesh);
            var sub = mesh.m_SubMeshes[clamped];
            long indexCount;
            long vertexCount;
            if (clamped == 0 && mesh.m_StreamIndexCount >= 0)
            {
                indexCount = mesh.m_StreamIndexCount;
                vertexCount = mesh.m_StreamVertexCount >= 0 ? mesh.m_StreamVertexCount : mesh.vertexCount;
            }
            else
            {
                indexCount = sub.IndexCount;
                vertexCount = sub.VertexCount > 0 ? sub.VertexCount : mesh.vertexCount;
            }
            MeasurePrimitives(sub.Topology, indexCount, vertexCount, instances, out triangles, out vertices);
        }

        /// <summary>Computes per-pass triangle and vertex counts for a mesh draw configured by
        /// <paramref name="setup"/>: indirect draws report 0, indexed procedural draws use the
        /// setup's index count, and direct mesh draws scale by the instance count.</summary>
        internal static void MeasureMesh(Mesh mesh, int submesh, in DrawSetup? setup, out long triangles, out long vertices)
        {
            if (setup is DrawSetup s)
            {
                if (s.Args != 0)
                {
                    triangles = 0;
                    vertices = 0;
                    return;
                }
                if (s.Indices != 0)
                {
                    MeshTopology topology = MeshTopology.Triangles;
                    if (mesh != null && mesh.m_SubMeshes.Count > 0)
                    {
                        int clamped = submesh < 0 ? 0 : (submesh >= mesh.m_SubMeshes.Count ? mesh.m_SubMeshes.Count - 1 : submesh);
                        topology = mesh.m_SubMeshes[clamped].Topology;
                    }
                    MeasurePrimitives(topology, s.IndexCount, s.IndexCount, s.Instances, out triangles, out vertices);
                    return;
                }
                MeasureMesh(mesh, submesh, s.Instances, out triangles, out vertices);
                return;
            }
            MeasureMesh(mesh, submesh, 1, out triangles, out vertices);
        }

        /// <summary>Sets per-pass triangle and vertex counts for the next draw command.</summary>
        internal static void NextDrawGeometry(long triangles, long vertices)
        {
            s_NextTriangles = triangles > 0 ? triangles : 0;
            s_NextVertices = vertices > 0 ? vertices : 0;
        }

        /// <summary>Sets per-pass triangle and vertex counts for the next draw command from a unit quad (2 triangles, 4 vertices).</summary>
        internal static void NextDrawQuad()
        {
            s_NextTriangles = 2;
            s_NextVertices = 4;
        }

        /// <summary>Sets per-pass triangle and vertex counts for the next draw command from <paramref name="mesh"/>.</summary>
        internal static void NextDrawMesh(Mesh mesh, int submesh, long instances = 1)
        {
            MeasureMesh(mesh, submesh, instances, out s_NextTriangles, out s_NextVertices);
        }

        /// <summary>Sets per-pass triangle and vertex counts for the next draw command from <paramref name="mesh"/> and <paramref name="setup"/>.</summary>
        internal static void NextDrawMesh(Mesh mesh, int submesh, in DrawSetup? setup)
        {
            MeasureMesh(mesh, submesh, setup, out s_NextTriangles, out s_NextVertices);
        }

        /// <summary>Sets per-pass triangle and vertex counts for the next procedural draw command.</summary>
        internal static void NextDrawPrimitives(MeshTopology topology, long indexCount, long vertexCount, long instances = 1)
        {
            MeasurePrimitives(topology, indexCount, vertexCount, instances, out s_NextTriangles, out s_NextVertices);
        }

        /// <summary>The next draw command draws <paramref name="passes"/> passes (0: none, nothing
        /// counts).</summary>
        internal static void NextDrawPasses(int passes) => s_NextPasses = Math.Max(passes, 0);

        /// <summary>The next draw command draws every pass of <paramref name="material"/>'s shader,
        /// as the renderer lists them (one when it does not know the shader).</summary>
        internal static void NextDrawAllPasses(UnityEngine.Material material) =>
            NextDrawPasses(material != null && material.shader is { } shader && shader.PassInfo is { Found: true } info ? info.Passes.Count : 1);

        /// <summary>A new instancing call's id for <see cref="MeshInstance"/> (never 0).</summary>
        internal static uint NewInstancingCall() => ++s_Calls == 0 ? ++s_Calls : s_Calls;

        /// <summary>The next draw is instance <paramref name="index"/> of instancing call
        /// <paramref name="call"/> (<see cref="NewInstancingCall"/>; 0: a call of its own): a run of
        /// the call's instances with one material, pass and light counts once.</summary>
        internal static void MeshInstance(uint index, uint call)
        {
            s_NextIsInstance = call != 0;
            s_NextInstance = index;
            s_NextCall = call;
        }

        /// <summary>The next draw is a pass of its own for <paramref name="light"/> (a forward-add
        /// draw): instances of a call lit by different lights are different runs.</summary>
        internal static void NextDrawLight(UnityEngine.Light light) => s_NextLight = light != null ? light.GetInstanceID() : 0;

        /// <summary>A camera render begins: an instancing call it draws again starts new runs.</summary>
        internal static void BeginRender() => s_Render++;

        /// <summary>Whether the next instance continues a run counted before, which it extends.</summary>
        static bool FurtherInstance(ulong material, int pass, int light)
        {
            var key = (s_Render, s_NextCall, material, pass, light);
            bool further = s_Runs.TryGetValue(key, out uint highest) && s_NextInstance > highest;
            s_Runs[key] = s_NextInstance;
            return further;
        }

        /// <summary>The frame ended: its counts become the last frame's.</summary>
        internal static void EndFrame()
        {
            LastDraws = s_Draws;
            LastSetPasses = s_SetPasses;
            LastTriangles = s_Triangles;
            LastVertices = s_Vertices;
            s_Draws = s_SetPasses = s_Triangles = s_Vertices = 0;
            s_LastMaterial = 0;
            s_LastPass = int.MinValue;
            s_LastSrpKey = 0;
            s_NextSrpKey = 0;
            s_NextIsInstance = false;
            s_NextLight = 0;
            s_Runs.Clear();
            s_NextPasses = 1;
            s_NextTriangles = s_NextVertices = 0;
        }
    }
}
