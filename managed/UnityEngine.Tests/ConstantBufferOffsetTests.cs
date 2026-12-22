using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections.LowLevel.Unsafe;
using Xunit;

namespace UnityEngine.Tests
{
    public class ConstantBufferOffsetTests
    {
        unsafe struct FixedBufferConstantData
        {
            public Vector4 Header;
            public fixed float Table[64];
            public Vector4 Tail0;
            public Vector4 Tail1;
            public Vector4 Tail2;
            public Vector4 Tail3;
            public Vector4 Tail4;
            public Vector4 Tail5;
            public Vector4 Tail6;
            public Vector4 Tail7;
            public Vector4 Tail8;
            public Vector4 Tail9;
            public Vector4 Tail10;
        }

        [Fact]
        public unsafe void PrepareIntoCopiesFullFixedBufferConstantStructForArrayAndList()
        {
            int expectedSize = UnsafeUtility.SizeOfAndRegister<FixedBufferConstantData>();
            Assert.Equal(448, expectedSize);
            Assert.Equal(expectedSize, UnsafeUtility.SizeOf(typeof(FixedBufferConstantData)));

            var sample = new FixedBufferConstantData
            {
                Header = new Vector4(1.5f, 2.5f, 3.5f, 4.5f),
                Tail0 = new Vector4(10f, 20f, 30f, 40f),
                Tail10 = new Vector4(101f, 202f, 303f, 404f),
            };
            sample.Table[0] = 7.25f;
            sample.Table[63] = 99.75f;

            using var cb = new ComputeBuffer(1, expectedSize, ComputeBufferType.Constant);
            byte[] slab = Array.Empty<byte>();
            int slabLen = 0;

            // Array path (used by ConstantBuffer<T>.UpdateData -> CommandBuffer.SetBufferData(cb, T[])).
            long offset = cb.Storage.PrepareInto(
                new[] { sample }, 0, 0, 1, GpuBufferStorage.Compute,
                ref slab, ref slabLen, out int sliceStart, out int sliceLength);
            Assert.Equal(0L, offset);
            Assert.Equal(expectedSize, sliceLength);
            var roundTrip = MemoryMarshal.Read<FixedBufferConstantData>(slab.AsSpan(sliceStart, sliceLength));
            Assert.Equal(sample.Header, roundTrip.Header);
            Assert.Equal(7.25f, roundTrip.Table[0]);
            Assert.Equal(99.75f, roundTrip.Table[63]);
            Assert.Equal(sample.Tail0, roundTrip.Tail0);
            Assert.Equal(sample.Tail10, roundTrip.Tail10);

            // List<T> path.
            slabLen = 0;
            long listOffset = cb.Storage.PrepareInto(
                new List<FixedBufferConstantData> { sample }, 0, 0, 1, GpuBufferStorage.Compute,
                ref slab, ref slabLen, out int listStart, out int listLength);
            Assert.Equal(0L, listOffset);
            Assert.Equal(expectedSize, listLength);
            var listRoundTrip = MemoryMarshal.Read<FixedBufferConstantData>(slab.AsSpan(listStart, listLength));
            Assert.Equal(sample.Tail10, listRoundTrip.Tail10);
        }

        [Fact]
        public void MaterialAndShaderSetConstantBufferWithNonZeroOffsetEmitNoUnsupportedWarning()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/ConstantBufferOffset\" { SubShader { Pass { } } }");
            var mat = new Material(shader);
            var cb = new ComputeBuffer(64, sizeof(float) * 4, ComputeBufferType.Constant);
            var gb = new GraphicsBuffer(GraphicsBuffer.Target.Constant, 64, sizeof(float) * 4);
            var mpb = new MaterialPropertyBlock();
            var warnings = new List<string>();
            Application.LogCallback onLog = (msg, _, type) =>
            {
                if (type == LogType.Warning) warnings.Add(msg);
            };
            try
            {
                Application.logMessageReceived += onLog;

                mat.SetConstantBuffer("_TestMatCBuffer", cb, 256, 64);
                mat.SetConstantBuffer("_TestMatCBuffer2", gb, 512, 128);
                Shader.SetGlobalConstantBuffer("_TestGlobalCBuffer", cb, 256, 64);
                Shader.SetGlobalConstantBuffer("_TestGlobalCBuffer2", gb, 512, 128);
                mpb.SetConstantBuffer("_TestMpbCBuffer", cb, 256, 64);

                Assert.DoesNotContain(warnings, w => w.Contains("constant buffers bound at an offset", StringComparison.OrdinalIgnoreCase));

                // Verify MaterialPropertyBlock stored the range IDs alongside the buffer.
                Assert.True(Shader.TryGetConstantBufferRangeIds(Shader.PropertyToID("_TestMpbCBuffer"), out int offId, out int szId));
                Assert.True(mpb.HasProperty(offId));
                Assert.True(mpb.HasProperty(szId));

                // Verify Material copy constructor preserves constant buffer ranges.
                var copy = new Material(mat);
                try
                {
                    Assert.Equal(2, copy.m_Buffers.Count);
                    Assert.NotNull(copy.m_ConstantBufferRanges);
                    Assert.Equal((256, 64), copy.m_ConstantBufferRanges[Shader.PropertyToID("_TestMatCBuffer")]);
                    Assert.Equal((512, 128), copy.m_ConstantBufferRanges[Shader.PropertyToID("_TestMatCBuffer2")]);

                    // Undo snapshot preserves and restores constant buffer ranges.
                    var snap = copy.CaptureUndoSnapshot();
                    copy.SetConstantBuffer("_TestMatCBuffer", (ComputeBuffer)null, 0, 0);
                    Assert.False(copy.m_ConstantBufferRanges.ContainsKey(Shader.PropertyToID("_TestMatCBuffer")));
                    copy.RestoreUndoSnapshot(snap);
                    Assert.Equal((256, 64), copy.m_ConstantBufferRanges[Shader.PropertyToID("_TestMatCBuffer")]);
                    Assert.Equal((512, 128), copy.m_ConstantBufferRanges[Shader.PropertyToID("_TestMatCBuffer2")]);

                    // Clearing via SetBuffer or null removes the constant buffer range cleanly.
                    copy.SetConstantBuffer("_TestMatCBuffer", (ComputeBuffer)null, 0, 0);
                    Assert.False(copy.m_ConstantBufferRanges.ContainsKey(Shader.PropertyToID("_TestMatCBuffer")));
                    copy.SetBuffer("_TestMatCBuffer2", cb);
                    Assert.False(copy.m_ConstantBufferRanges.ContainsKey(Shader.PropertyToID("_TestMatCBuffer2")));
                }
                finally { Object.DestroyImmediate(copy); }
            }
            finally
            {
                Application.logMessageReceived -= onLog;
                Shader.SetGlobalConstantBuffer("_TestGlobalCBuffer", (ComputeBuffer)null, 0, 0);
                Shader.SetGlobalConstantBuffer("_TestGlobalCBuffer2", (GraphicsBuffer)null, 0, 0);
                cb.Dispose();
                gb.Dispose();
                Object.DestroyImmediate(mat);
            }
        }
    }
}
