using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>
    /// Graphics.RenderPrimitives, RenderMeshPrimitives, RenderPrimitivesIndirect and
    /// RenderMeshIndirect (Scripting API 6000.0): the draws they queue for this frame's cameras,
    /// the RenderParams settings carried onto them, the ones warned as not honoured, and the
    /// argument checks. Indirect draws read GraphicsBuffer.IndirectDrawArgs (16 bytes) or
    /// IndirectDrawIndexedArgs (20 bytes) per command, from startCommand, one draw per command.
    /// </summary>
    [Collection("Project release")]
    public class GraphicsRenderPrimitivesTests : IDisposable
    {
        readonly List<GraphicsBuffer> m_Buffers = new List<GraphicsBuffer>();
        static int s_Made;

        sealed class LogCapture : IDisposable, ILogHandler
        {
            readonly ILogger m_Logger = Debug.unityLogger;
            readonly ILogHandler m_PrevHandler;
            readonly bool m_PrevEnabled;
            readonly LogType m_PrevFilter;
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();

            public LogCapture()
            {
                m_PrevHandler = m_Logger.logHandler;
                m_PrevEnabled = m_Logger.logEnabled;
                m_PrevFilter = m_Logger.filterLogType;
                m_Logger.logHandler = this;
                m_Logger.logEnabled = true;
                m_Logger.filterLogType = LogType.Log;
            }

            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
            {
                string message = args == null || args.Length == 0
                    ? format
                    : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args);
                Entries.Add((logType, message));
                m_PrevHandler.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, UnityEngine.Object context) => m_PrevHandler.LogException(exception, context);

            public void Dispose()
            {
                m_Logger.logHandler = m_PrevHandler;
                m_Logger.logEnabled = m_PrevEnabled;
                m_Logger.filterLogType = m_PrevFilter;
            }
        }

        public GraphicsRenderPrimitivesTests() => Immediate.Queued.Clear();

        public void Dispose()
        {
            Immediate.Queued.Clear();
            foreach (var b in m_Buffers) b.Dispose();
        }

        static int Hits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        Material NewMaterial()
        {
            var shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/RenderPrimitives/S" + (++s_Made) + "\" { SubShader { Pass { } } }");
            return new Material(shader);
        }

        Mesh NewMesh(int submeshes = 1)
        {
            var mesh = new Mesh { vertices = new Vector3[6] };
            mesh.subMeshCount = submeshes;
            for (int s = 0; s < submeshes; s++) mesh.SetTriangles(new[] { 0, 1, 2 }, s);
            return mesh;
        }

        GraphicsBuffer NewBuffer(GraphicsBuffer.Target target, int count, int stride)
        {
            var buffer = new GraphicsBuffer(target, count, stride);
            m_Buffers.Add(buffer);
            return buffer;
        }

        static Immediate.QueuedMesh[] TakeQueued()
        {
            var queued = Immediate.Queued.ToArray();
            Immediate.Queued.Clear();
            return queued;
        }

        // ---------------------------------------------------------------- RenderPrimitives

        [Fact]
        public void RenderPrimitivesQueuesAProceduralDrawWithItsVertexAndInstanceCounts()
        {
            var rp = new RenderParams(NewMaterial()) { layer = 3 };
            Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 6, 4);
            var q = Assert.Single(TakeQueued());
            Assert.Same(ProceduralMeshes.Get(MeshTopology.Triangles, 6), q.Mesh);
            Assert.Equal(6, q.Mesh.vertexCount);
            Assert.Same(rp.material, q.Material);
            Assert.Equal(3, q.Layer);
            Assert.Null(q.Camera);
            Assert.Equal(0, q.Submesh);
            Assert.Equal(Matrix4x4.identity, q.Matrix);
            var setup = Assert.IsType<DrawSetup>(q.Setup);
            Assert.Equal(4u, setup.Instances);
            Assert.Equal(0ul, setup.Args);
        }

        [Fact]
        public void RenderPrimitivesOfOneInstanceIsAPlainDrawAndEmptyCountsDrawNothing()
        {
            var rp = new RenderParams(NewMaterial());
            Graphics.RenderPrimitives(rp, MeshTopology.Lines, 4);
            var q = Assert.Single(TakeQueued());
            Assert.Same(ProceduralMeshes.Get(MeshTopology.Lines, 4), q.Mesh);
            Assert.Null(q.Setup);
            Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 0, 3);
            Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3, -1);
            Assert.Empty(TakeQueued());

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            {
                // Unity 6000.0.71f1: OpenGL Core draws 1 unmultiplied instance (Setup.Instances == 0),
                // Metal draws 1 multiplied instance (Setup == null), Vulkan skips.
                var prevDevice = GraphicsDeviceProfile.Current;
                var prevThreading = GraphicsDeviceProfile.CurrentThreadingMode.ToString();
                try
                {
                    GraphicsDeviceProfile.Select("OpenGLCore");
                    Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3, 0);
                    var zeroGl = Assert.Single(TakeQueued());
                    Assert.Same(ProceduralMeshes.Get(MeshTopology.Triangles, 3), zeroGl.Mesh);
                    Assert.Equal(0u, Assert.IsType<DrawSetup>(zeroGl.Setup).Instances);

                    GraphicsDeviceProfile.Select("Metal");
                    Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3, 0);
                    var zeroMetal = Assert.Single(TakeQueued());
                    Assert.Same(ProceduralMeshes.Get(MeshTopology.Triangles, 3), zeroMetal.Mesh);
                    Assert.Null(zeroMetal.Setup);

                    GraphicsDeviceProfile.Select("Vulkan");
                    Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3, 0);
                    Assert.Empty(TakeQueued());
                }
                finally
                {
                    GraphicsDeviceProfile.Select(prevDevice.Type.ToString(), prevThreading);
                }
            }

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3, 0);
                Assert.Empty(TakeQueued());
            }
        }

        // ---------------------------------------------------------------- RenderMeshPrimitives

        [Fact]
        public void RenderMeshPrimitivesQueuesTheSubmeshWithItsInstanceCount()
        {
            var mesh = NewMesh(2);
            var rp = new RenderParams(NewMaterial());
            Graphics.RenderMeshPrimitives(rp, mesh, 1, 7);
            var q = Assert.Single(TakeQueued());
            Assert.Same(mesh, q.Mesh);
            Assert.Equal(1, q.Submesh);
            Assert.Equal(Matrix4x4.identity, q.Matrix);
            var setup = Assert.IsType<DrawSetup>(q.Setup);
            Assert.Equal(7u, setup.Instances);
            Assert.Equal(0ul, setup.Args);

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            {
                // Unity 6000.0.71f1: instanceCount == 0 draws 1 instance; negative or OOB submesh clamps to last.
                Graphics.RenderMeshPrimitives(rp, mesh, 0, 0);
                var zero = Assert.Single(TakeQueued());
                Assert.Equal(0, zero.Submesh);
                Assert.Equal(1u, Assert.IsType<DrawSetup>(zero.Setup).Instances);

                Graphics.RenderMeshPrimitives(rp, mesh, -3, 1);
                Graphics.RenderMeshPrimitives(rp, mesh, 99, 1);
                var clamped = TakeQueued();
                Assert.Equal(2, clamped.Length);
                Assert.Equal(1, clamped[0].Submesh);
                Assert.Equal(1, clamped[1].Submesh);

                // worldBounds.center translates unity_ObjectToWorld; empty mesh draws nothing.
                var shifted = new RenderParams(NewMaterial()) { worldBounds = new Bounds(new Vector3(3f, 5f, 7f), Vector3.one * 2f) };
                Graphics.RenderMeshPrimitives(shifted, mesh, 0, 1);
                var translated = Assert.Single(TakeQueued());
                Assert.Equal(Matrix4x4.Translate(new Vector3(3f, 5f, 7f)), translated.Matrix);
                Assert.True(translated.StrictWorldBounds);

                Graphics.RenderMeshPrimitives(rp, new Mesh(), 0, 1);
                Assert.Empty(TakeQueued());

                // Out-of-range layer logs an assertion and falls back to layer 0.
                using (var logs = new LogCapture())
                {
                    var badLayer = new RenderParams(NewMaterial()) { layer = 35 };
                    Graphics.RenderMeshPrimitives(badLayer, mesh, 0, 1);
                    var qLayer = Assert.Single(TakeQueued());
                    Assert.Equal(0, qLayer.Layer);
                    Assert.Contains(logs.Entries, e => e.Type == LogType.Assert && e.Message == "DrawMesh layer has to be from in [0..31] range!");
                }
            }

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Graphics.RenderMeshPrimitives(rp, mesh, 0, 0);
                Assert.Empty(TakeQueued());
                var shifted = new RenderParams(NewMaterial()) { worldBounds = new Bounds(new Vector3(3f, 5f, 7f), Vector3.one * 2f) };
                Graphics.RenderMeshPrimitives(shifted, mesh, 0, 1);
                var legacy = Assert.Single(TakeQueued());
                Assert.Equal(Matrix4x4.identity, legacy.Matrix);
                Assert.False(legacy.StrictWorldBounds);
            }
        }

        // ---------------------------------------------------------------- indirect

        [Fact]
        public void RenderPrimitivesIndirectDrawsEachCommandFromStartCommand()
        {
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 5, GraphicsBuffer.IndirectDrawArgs.size);
            var rp = new RenderParams(NewMaterial());
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 3, 2);
            var queued = TakeQueued();
            Assert.Equal(3, queued.Length);
            int argsId = Shader.PropertyToID("unity_IndirectDrawArgs"), commandId = Shader.PropertyToID("unity_BaseCommandID");
            for (int i = 0; i < 3; i++)
            {
                var q = queued[i];
                Assert.Same(ProceduralMeshes.Get(MeshTopology.Triangles, ProceduralMeshes.IndirectVertices), q.Mesh);
                var setup = Assert.IsType<DrawSetup>(q.Setup);
                Assert.Equal(args.Handle, setup.Args);
                Assert.Equal((uint)((2 + i) * 16), setup.Offset);
                Assert.False(setup.Indexed);
                Assert.Equal(1u, setup.Instances);
                Assert.Same(args, q.Properties[argsId]);
                Assert.Equal(2 + i, setup.Command);
                Assert.False(q.Properties.ContainsKey(commandId));
                Assert.Same(queued[0].Properties, q.Properties);
            }
        }

        [Fact]
        public void RenderPrimitivesIndirectDefaultsToTheFirstCommandAndZeroCommandsDrawNothing()
        {
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawArgs.size);
            var rp = new RenderParams(NewMaterial());
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Points, args);
            var setup = Assert.IsType<DrawSetup>(Assert.Single(TakeQueued()).Setup);
            Assert.Equal(0u, setup.Offset);
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Points, args, 0);
            Assert.Empty(TakeQueued());
        }

        [Fact]
        public void RenderMeshIndirectDrawsTheMeshIndexedPerCommand()
        {
            var mesh = NewMesh();
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 2, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var rp = new RenderParams(NewMaterial()) { worldBounds = new Bounds(new Vector3(3f, 5f, 7f), Vector3.one * 10f) };
            Graphics.RenderMeshIndirect(rp, mesh, args, 2);
            var queued = TakeQueued();
            Assert.Equal(2, queued.Length);
            for (int i = 0; i < 2; i++)
            {
                Assert.Same(mesh, queued[i].Mesh);
                Assert.Equal(0, queued[i].Submesh);
                var setup = Assert.IsType<DrawSetup>(queued[i].Setup);
                Assert.Equal(args.Handle, setup.Args);
                Assert.Equal((uint)(i * 20), setup.Offset);
                Assert.True(setup.Indexed);
            }
            // Empty matProps reuses the buffer's cached properties dictionary across calls.
            Graphics.RenderMeshIndirect(rp, mesh, args, 1);
            var second = Assert.Single(TakeQueued());
            Assert.Same(queued[0].Properties, second.Properties);

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            {
                Graphics.RenderMeshIndirect(rp, mesh, args, 1);
                var measured = Assert.Single(TakeQueued());
                Assert.Equal(Matrix4x4.Translate(new Vector3(3f, 5f, 7f)), measured.Matrix);
                Assert.True(measured.StrictWorldBounds);
            }
            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Graphics.RenderMeshIndirect(rp, mesh, args, 1);
                var unmeasured = Assert.Single(TakeQueued());
                Assert.Equal(Matrix4x4.identity, unmeasured.Matrix);
                Assert.False(unmeasured.StrictWorldBounds);
            }
        }

        // ---------------------------------------------------------------- RenderParams

        [Fact]
        public void HonouredRenderParamsReachEveryDrawAndTheCallersBlockIsUnchanged()
        {
            var block = new MaterialPropertyBlock();
            block.SetFloat("_Tint", 0.25f);
            var rp = new RenderParams(NewMaterial())
            {
                layer = 5,
                matProps = block,
                shadowCastingMode = ShadowCastingMode.TwoSided,
                receiveShadows = true,
                lightProbeUsage = LightProbeUsage.BlendProbes,
                reflectionProbeUsage = ReflectionProbeUsage.Simple,
            };
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 3);
            Graphics.RenderMeshPrimitives(rp, NewMesh(), 0, 2);
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args);
            Graphics.RenderMeshIndirect(rp, NewMesh(), args);
            var queued = TakeQueued();
            Assert.Equal(4, queued.Length);
            int tint = Shader.PropertyToID("_Tint");
            foreach (var q in queued)
            {
                Assert.Equal(5, q.Layer);
                Assert.Equal(0.25f, q.Properties[tint]);
                Assert.Equal(ShadowCastingMode.TwoSided, q.Lighting.Cast);
                Assert.True(q.Lighting.Receive);
                Assert.Equal(LightProbeUsage.BlendProbes, q.Lighting.Probes);
                Assert.Equal(ReflectionProbeUsage.Simple, q.Lighting.Reflections);
            }
            Assert.Single(block.m_Values);
        }

        [Fact]
        public void UnhonouredRenderParamsAreCountedAndWarnedOncePerSetting()
        {
            const string bounds = "Graphics.RenderPrimitives RenderParams.worldBounds";
            const string mask = "Graphics.Render* RenderParams.renderingLayerMask";
            const string priority = "Graphics.Render* RenderParams.rendererPriority";
            const string motion = "Graphics.Render* RenderParams.motionVectorMode";
            var plain = new RenderParams(NewMaterial()) { worldBounds = new Bounds(Vector3.zero, Vector3.one * 10f) };
            var set = new RenderParams(NewMaterial())
            {
                renderingLayerMask = 4u,
                rendererPriority = 2,
                motionVectorMode = MotionVectorGenerationMode.Object,
            };
            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            {
                int bm0 = Hits(bounds), mm0 = Hits(mask), pm0 = Hits(priority), vm0 = Hits(motion);
                Graphics.RenderPrimitives(set, MeshTopology.Triangles, 3);
                Assert.Equal(bm0, Hits(bounds));
                Assert.Equal((mm0, pm0, vm0), (Hits(mask), Hits(priority), Hits(motion)));
                Assert.Single(TakeQueued());
            }
            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                int b0 = Hits(bounds), m0 = Hits(mask), p0 = Hits(priority), v0 = Hits(motion);
                Graphics.RenderPrimitives(plain, MeshTopology.Triangles, 3);
                Assert.Equal(b0, Hits(bounds));
                Assert.Equal((m0, p0, v0), (Hits(mask), Hits(priority), Hits(motion)));
                Graphics.RenderPrimitives(set, MeshTopology.Triangles, 3);
                Assert.Equal(b0, Hits(bounds));
                Assert.Equal((m0 + 1, p0 + 1, v0 + 1), (Hits(mask), Hits(priority), Hits(motion)));
                Assert.Equal(2, TakeQueued().Length);
            }
        }

        // ---------------------------------------------------------------- argument checks

        [Fact]
        public void ANullMaterialMeshOrCommandBufferThrows()
        {
            var none = new RenderParams(null);
            var mesh = NewMesh();
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var rp = new RenderParams(NewMaterial());
            Assert.Equal("mesh", Assert.Throws<ArgumentNullException>(() => Graphics.RenderMeshPrimitives(rp, null, 0)).ParamName);
            Assert.Equal("mesh", Assert.Throws<ArgumentNullException>(() => Graphics.RenderMeshIndirect(rp, null, args)).ParamName);
            Assert.Equal("commandBuffer", Assert.Throws<ArgumentNullException>(() => Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, null)).ParamName);
            Assert.Equal("commandBuffer", Assert.Throws<ArgumentNullException>(() => Graphics.RenderMeshIndirect(rp, mesh, null)).ParamName);

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            {
                // Unity 6000.0.71f1: null material silently skips RenderMeshPrimitives and indirect draws.
                Assert.Equal("rparams.material", Assert.Throws<ArgumentNullException>(() => Graphics.RenderPrimitives(none, MeshTopology.Triangles, 3)).ParamName);
                Graphics.RenderMeshPrimitives(none, mesh, 0);
                Graphics.RenderPrimitivesIndirect(none, MeshTopology.Triangles, args);
                Graphics.RenderMeshIndirect(none, mesh, args);
                Assert.Empty(TakeQueued());
            }

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Assert.Equal("rparams.material", Assert.Throws<ArgumentNullException>(() => Graphics.RenderPrimitives(none, MeshTopology.Triangles, 3)).ParamName);
                Assert.Equal("rparams.material", Assert.Throws<ArgumentNullException>(() => Graphics.RenderMeshPrimitives(none, mesh, 0)).ParamName);
                Assert.Equal("rparams.material", Assert.Throws<ArgumentNullException>(() => Graphics.RenderPrimitivesIndirect(none, MeshTopology.Triangles, args)).ParamName);
                Assert.Equal("rparams.material", Assert.Throws<ArgumentNullException>(() => Graphics.RenderMeshIndirect(none, mesh, args)).ParamName);
                Assert.Empty(TakeQueued());
            }
        }

        [Fact]
        public void ACommandBufferWithoutTheIndirectArgumentsTargetIsCheckedPerRelease()
        {
            var structured = NewBuffer(GraphicsBuffer.Target.Structured, 4, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var rp = new RenderParams(NewMaterial());
            var mesh = NewMesh();

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            using (var logs = new LogCapture())
            {
                Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, structured);
                Graphics.RenderMeshIndirect(rp, mesh, structured);
                Assert.Empty(TakeQueued());
                Assert.Contains(logs.Entries, e => e.Type == LogType.Error && e.Message == "RenderPrimitivesIndirect: GraphicsBuffer argument is missing IndirectArguments flag at creation time");
                Assert.Contains(logs.Entries, e => e.Type == LogType.Error && e.Message == "RenderMeshIndirect: GraphicsBuffer argument is missing IndirectArguments flag at creation time");
            }

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Assert.Equal("commandBuffer", Assert.Throws<ArgumentException>(() => Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, structured)).ParamName);
                Assert.Equal("commandBuffer", Assert.Throws<ArgumentException>(() => Graphics.RenderMeshIndirect(rp, mesh, structured)).ParamName);
                Assert.Empty(TakeQueued());
            }
        }

        [Fact]
        public void NegativeOrOutOfBufferCommandRangesAreCheckedPerRelease()
        {
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 3, GraphicsBuffer.IndirectDrawArgs.size);
            var indexedArgs = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 2, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var rp = new RenderParams(NewMaterial());
            var mesh = NewMesh();

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
            using (var logs = new LogCapture())
            {
                Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, -1);
                Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 1, -1);
                Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 2, 2);
                Graphics.RenderMeshIndirect(rp, mesh, indexedArgs, 3);
                Assert.Empty(TakeQueued());
                Assert.Contains(logs.Entries, e => e.Type == LogType.Error && e.Message == "RenderPrimitivesIndirect: GraphicsBuffer argument offset reads out of bound (offset=0x0)");
                Assert.Contains(logs.Entries, e => e.Type == LogType.Error && e.Message == "RenderPrimitivesIndirect: GraphicsBuffer argument offset reads out of bound (offset=0x20)");
                Assert.Contains(logs.Entries, e => e.Type == LogType.Error && e.Message == "RenderMeshIndirect: GraphicsBuffer argument offset reads out of bound (offset=0x0)");
            }

            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                Assert.Equal("commandCount", Assert.Throws<ArgumentOutOfRangeException>(() => Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, -1)).ParamName);
                Assert.Equal("startCommand", Assert.Throws<ArgumentOutOfRangeException>(() => Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 1, -1)).ParamName);
                Assert.Throws<ArgumentOutOfRangeException>(() => Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 2, 2));
                Assert.Throws<ArgumentOutOfRangeException>(() => Graphics.RenderMeshIndirect(rp, mesh, indexedArgs, 3));
                Assert.Empty(TakeQueued());
            }

            // The last commands that fit are drawn on every release.
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, args, 1, 2);
            Graphics.RenderMeshIndirect(rp, mesh, indexedArgs, 1, 1);
            Assert.Equal(new uint[] { 32, 20 }, TakeQueued().Select(q => q.Setup.Value.Offset).ToArray());
        }

        // ---------------------------------------------------------------- argument structs

        const byte BufferDataOp = 12;
        const int BufferDataHeader = 1 + 8 + 8 + 4;

        /// <summary>The one buffer write <paramref name="write"/> records: its buffer, byte offset
        /// and bytes.</summary>
        static (ulong Handle, ulong Offset, byte[] Bytes) OneBufferWrite(Action write)
        {
            GfxStream.Flush();
            write();
            var recorded = GfxStream.Recorded.ToArray();
            GfxStream.Flush();
            Assert.True(recorded.Length >= BufferDataHeader, $"recorded {recorded.Length} bytes");
            Assert.Equal(BufferDataOp, recorded[0]);
            int length = (int)BitConverter.ToUInt32(recorded, 17);
            Assert.Equal(BufferDataHeader + length, recorded.Length);
            return (BitConverter.ToUInt64(recorded, 1), BitConverter.ToUInt64(recorded, 9), recorded.AsSpan(BufferDataHeader).ToArray());
        }

        static uint[] Uints(byte[] bytes, long offset, int count) =>
            Enumerable.Range(0, count).Select(k => BitConverter.ToUInt32(bytes, (int)offset + 4 * k)).ToArray();

        [Fact]
        public void TheArgumentStructsAreTheirDocumentedSizes()
        {
            Assert.Equal(GraphicsBuffer.IndirectDrawArgs.size, Marshal.SizeOf<GraphicsBuffer.IndirectDrawArgs>());
            Assert.Equal(GraphicsBuffer.IndirectDrawIndexedArgs.size, Marshal.SizeOf<GraphicsBuffer.IndirectDrawIndexedArgs>());
            Assert.Equal(16, Marshal.SizeOf<GraphicsBuffer.IndirectDrawArgs>());
            Assert.Equal(20, Marshal.SizeOf<GraphicsBuffer.IndirectDrawIndexedArgs>());
        }

        [Fact]
        public void TheArgumentPropertiesKeepTheirValuesWithoutStubWarnings()
        {
            const string key = "UnityEngine.GraphicsBuffer.IndirectDraw";
            int before = Stubs.HitReport().Where(h => h.Key.StartsWith(key, StringComparison.Ordinal)).Sum(h => h.Value);
            var a = new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = 3, instanceCount = 10, startVertex = 6, startInstance = 1 };
            Assert.Equal(new uint[] { 3, 10, 6, 1 }, new[] { a.vertexCountPerInstance, a.instanceCount, a.startVertex, a.startInstance });
            var b = new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 36, instanceCount = 4, startIndex = 12, baseVertexIndex = 8, startInstance = 2 };
            Assert.Equal(new uint[] { 36, 4, 12, 8, 2 }, new[] { b.indexCountPerInstance, b.instanceCount, b.startIndex, b.baseVertexIndex, b.startInstance });
            Assert.Equal(before, Stubs.HitReport().Where(h => h.Key.StartsWith(key, StringComparison.Ordinal)).Sum(h => h.Value));
        }

        [Fact]
        public void SetDataWritesIndirectDrawArgsInArgumentOrderForRenderPrimitivesIndirect()
        {
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 2, GraphicsBuffer.IndirectDrawArgs.size);
            var commands = new GraphicsBuffer.IndirectDrawArgs[2];
            commands[0].vertexCountPerInstance = 3;
            commands[0].instanceCount = 10;
            commands[0].startVertex = 6;
            commands[0].startInstance = 1;
            commands[1].vertexCountPerInstance = 12;
            commands[1].instanceCount = 2;
            commands[1].startVertex = 0;
            commands[1].startInstance = 7;
            var write = OneBufferWrite(() => args.SetData(commands));
            Assert.Equal(args.Handle, write.Handle);
            Assert.Equal(0ul, write.Offset);
            Assert.Equal(2 * 16, write.Bytes.Length);
            Assert.Equal(new uint[] { 3, 10, 6, 1, 12, 2, 0, 7 }, Uints(write.Bytes, 0, 8));

            // Each command's draw reads its arguments where they were written.
            Graphics.RenderPrimitivesIndirect(new RenderParams(NewMaterial()), MeshTopology.Triangles, args, 2);
            var queued = TakeQueued();
            Assert.Equal(2, queued.Length);
            for (int i = 0; i < 2; i++)
            {
                var setup = Assert.IsType<DrawSetup>(queued[i].Setup);
                Assert.Equal(args.Handle, setup.Args);
                Assert.False(setup.Indexed);
                var c = commands[i];
                Assert.Equal(new[] { c.vertexCountPerInstance, c.instanceCount, c.startVertex, c.startInstance }, Uints(write.Bytes, setup.Offset, 4));
            }
        }

        [Fact]
        public void SetDataWritesIndirectDrawIndexedArgsInArgumentOrderForRenderMeshIndirect()
        {
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 3, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var commands = new GraphicsBuffer.IndirectDrawIndexedArgs[3];
            for (int i = 0; i < 3; i++)
            {
                commands[i].indexCountPerInstance = 3u + (uint)i;
                commands[i].instanceCount = 10u + (uint)i;
                commands[i].startIndex = 20u + (uint)i;
                commands[i].baseVertexIndex = 30u + (uint)i;
                commands[i].startInstance = 40u + (uint)i;
            }
            var write = OneBufferWrite(() => args.SetData(commands));
            Assert.Equal(args.Handle, write.Handle);
            Assert.Equal(0ul, write.Offset);
            Assert.Equal(3 * 20, write.Bytes.Length);
            Assert.Equal(new uint[] { 3, 10, 20, 30, 40, 4, 11, 21, 31, 41, 5, 12, 22, 32, 42 }, Uints(write.Bytes, 0, 15));

            // Element indices count whole commands.
            var one = OneBufferWrite(() => args.SetData(commands, 1, 2, 1));
            Assert.Equal(2ul * 20, one.Offset);
            Assert.Equal(new uint[] { 4, 11, 21, 31, 41 }, Uints(one.Bytes, 0, 5));
            Assert.Equal(20, one.Bytes.Length);

            Graphics.RenderMeshIndirect(new RenderParams(NewMaterial()), NewMesh(), args, 3);
            var queued = TakeQueued();
            Assert.Equal(3, queued.Length);
            for (int i = 0; i < 3; i++)
            {
                var setup = Assert.IsType<DrawSetup>(queued[i].Setup);
                Assert.Equal(args.Handle, setup.Args);
                Assert.True(setup.Indexed);
                var c = commands[i];
                Assert.Equal(new[] { c.indexCountPerInstance, c.instanceCount, c.startIndex, c.baseVertexIndex, c.startInstance }, Uints(write.Bytes, setup.Offset, 5));
            }
        }

        // ---------------------------------------------------------------- guards (green before and after)

        [Fact]
        public void RenderMeshStillQueuesOnePlainDraw()
        {
            var mesh = NewMesh(2);
            var camera = new GameObject("RenderMesh camera").AddComponent<Camera>();
            try
            {
                var block = new MaterialPropertyBlock();
                block.SetFloat("_Tint", 0.5f);
                var rp = new RenderParams(NewMaterial())
                {
                    layer = 2,
                    camera = camera,
                    matProps = block,
                    shadowCastingMode = ShadowCastingMode.TwoSided,
                    receiveShadows = true,
                    lightProbeUsage = LightProbeUsage.BlendProbes,
                    reflectionProbeUsage = ReflectionProbeUsage.Simple,
                };
                var matrix = Matrix4x4.Translate(new Vector3(1f, 2f, 3f));
                Graphics.RenderMesh(rp, mesh, 1, matrix);
                var q = Assert.Single(TakeQueued());
                Assert.Same(mesh, q.Mesh);
                Assert.Equal(matrix, q.Matrix);
                Assert.Equal(2, q.Layer);
                Assert.Null(q.Setup);
                Assert.Same(rp.material, q.Material);
                Assert.Same(camera, q.Camera);
                Assert.Equal(1, q.Submesh);
                Assert.Equal(0.5f, q.Properties[Shader.PropertyToID("_Tint")]);
                Assert.Equal(ShadowCastingMode.TwoSided, q.Lighting.Cast);
                Assert.True(q.Lighting.Receive);
                Assert.Equal(LightProbeUsage.BlendProbes, q.Lighting.Probes);
                Assert.Equal(ReflectionProbeUsage.Simple, q.Lighting.Reflections);
                Assert.Null(q.Lighting.Anchor);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(camera.gameObject);
            }
        }

        [Fact]
        public void TheIndexedVariantsQueueDrawsWithoutStubHits()
        {
            var index = NewBuffer(GraphicsBuffer.Target.Index, 3, 4);
            var args = NewBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            var rp = new RenderParams(NewMaterial());
            int indexed = Hits("UnityEngine.Graphics.RenderPrimitivesIndexed"), indirect = Hits("UnityEngine.Graphics.RenderPrimitivesIndexedIndirect");
            Graphics.RenderPrimitivesIndexed(rp, MeshTopology.Triangles, index, 3);
            Graphics.RenderPrimitivesIndexedIndirect(rp, MeshTopology.Triangles, index, args);
            Assert.Equal(indexed, Hits("UnityEngine.Graphics.RenderPrimitivesIndexed"));
            Assert.Equal(indirect, Hits("UnityEngine.Graphics.RenderPrimitivesIndexedIndirect"));
            Assert.Equal(2, TakeQueued().Length);
        }
    }
}
