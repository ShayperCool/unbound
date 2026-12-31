using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>Verifies <see cref="GfxStream"/> selective resource-mutation flushing preserves
    /// command ordering on aliased handles while batching unrelated mutations into a single
    /// end-of-frame hand-over.</summary>
    [Collection("Frames")]
    public class GfxStreamBatchingTests
    {
        static void ResetStream()
        {
            GfxStream.ResetExternalTexturesForTests();
            GfxStream.Flush();
            GfxStream.SetTarget(0, 0);
            GfxStream.Flush();
        }

        [Fact]
        public void DistinctMaterialAndMeshMutationsDoNotFlushBufferedDraws()
        {
            ResetStream();
            long before = GfxStream.FlushCount;

            GfxStream.BeginFrame(64, 64, ColorSpace.Linear);
            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);

            // Mutating unrelated material/mesh handles must keep the stream buffered.
            GfxStream.FlushForMaterial(20);
            GfxStream.FlushForMesh(2);

            Assert.Equal(before, GfxStream.FlushCount);
            Assert.True(GfxStream.Pending);

            GfxStream.EndFrame();
            Assert.Equal(before + 1, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);
        }

        [Fact]
        public void SameMaterialOrMeshMutationFlushesBufferedDraws()
        {
            ResetStream();
            long before = GfxStream.FlushCount;

            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);
            GfxStream.FlushForMaterial(10);
            Assert.Equal(before + 1, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);

            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);
            GfxStream.FlushForMesh(1);
            Assert.Equal(before + 2, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);
        }

        [Fact]
        public void PipelineTagChangeForcesFlushBeforeMaterialUpdate()
        {
            ResetStream();
            long before = GfxStream.FlushCount;

            GfxStream.RenderPipeline("UniversalPipeline");
            GfxStream.FlushForMaterial(999);

            Assert.Equal(before + 1, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);
        }

        [Fact]
        public void TextureMutationRespectsTargetsClearsDepthElementBitsAndDraws()
        {
            ResetStream();
            long before = GfxStream.FlushCount;

            // Unrelated texture mutation before any draw stays batched.
            GfxStream.SetTarget(color: 100, depth: 0);
            GfxStream.FlushForTexture(200);
            Assert.Equal(before, GfxStream.FlushCount);
            Assert.True(GfxStream.Pending);

            // Depth-element flag bit on a tracked texture handle must strip and flush.
            const ulong DepthElementBit = 1UL << 62;
            GfxStream.FlushForTexture(100 | DepthElementBit);
            Assert.Equal(before + 1, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);

            // Clear re-tracks active target 100 even after an intervening flush.
            GfxStream.Clear(GfxStream.ClearColor, Color.black);
            GfxStream.FlushForTexture(200);
            Assert.Equal(before + 1, GfxStream.FlushCount);
            GfxStream.FlushForTexture(100);
            Assert.Equal(before + 2, GfxStream.FlushCount);

            // Once a draw is recorded, any texture mutation flushes conservatively because
            // materials or global properties may sample it indirectly.
            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);
            GfxStream.FlushForTexture(300);
            Assert.Equal(before + 3, GfxStream.FlushCount);
        }

        [Fact]
        public void ExternalTextureAliasCausesTextureMutationToFlushPendingTextureOps()
        {
            ResetStream();
            GfxStream.ResetExternalTexturesForTests();
            try
            {
                long before = GfxStream.FlushCount;
                GfxStream.MarkExternalTextureCreated();

                // A non-draw texture command referencing alias handle 501 must flush before
                // mutating source handle 500 when external texture aliasing is active.
                GfxStream.GenerateMips(501);
                GfxStream.FlushForTexture(500);

                Assert.Equal(before + 1, GfxStream.FlushCount);
                Assert.False(GfxStream.Pending);
            }
            finally
            {
                GfxStream.ResetExternalTexturesForTests();
            }
        }

        [Fact]
        public void InlineUpdateMaterialAvoidsFlushAndTracksSampledTextures()
        {
            ResetStream();
            long before = GfxStream.FlushCount;

            GfxStream.BeginFrame(64, 64, ColorSpace.Linear);
            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);
            Assert.True(GfxStream.NeedsMaterialFlush(10));
            Assert.False(GfxStream.NeedsMaterialFlush(20));

            int mainTexId = Shader.PropertyToID("_MainTex");
            int colorId = Shader.PropertyToID("_Color");
            var props = new[]
            {
                new MaterialPropertyPacket { Kind = 2, Texture = 777, TextureST = new Vector4(1, 1, 0, 0) },
                new MaterialPropertyPacket { Kind = 1, Value = new Vector4(0, 1, 0, 1) },
            };
            int[] propIds = { mainTexId, colorId };
            int[] dataOffsets = { -1, -1 };
            var keywords = new System.Collections.Generic.HashSet<string> { "_ALPHATEST_ON" };

            int lenBefore = GfxStream.RecordedLength;
            GfxStream.InlineUpdateMaterial(10, "Unlit/Texture", 2000, keywords, props, propIds, dataOffsets, System.Array.Empty<float>(), props.Length);

            // Must NOT flush buffered draws when encoding an inline material update.
            Assert.Equal(before, GfxStream.FlushCount);
            Assert.True(GfxStream.Pending);
            Assert.True(GfxStream.RecordedLength > lenBefore);

            // Follow-up draw with the updated material still stays in the same buffered stream.
            GfxStream.Draw(mesh: 1, submesh: 0, material: 10, pass: 0, Matrix4x4.identity, Color.white);
            Assert.Equal(before, GfxStream.FlushCount);

            // Texture handle 777 referenced by the inline update must flush if mutated.
            GfxStream.FlushForTexture(777);
            Assert.Equal(before + 1, GfxStream.FlushCount);
            Assert.False(GfxStream.Pending);
        }
    }
}
