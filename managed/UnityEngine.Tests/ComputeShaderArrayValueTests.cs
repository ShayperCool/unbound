using System.Linq;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>ComputeShader's array setters take the elements an array has at the call: a caller
    /// may fill one scratch array for several variables (the GPU Resident Drawer sets its wind
    /// parameter addresses and its history addresses from one array before a dispatch).</summary>
    public class ComputeShaderArrayValueTests
    {
        static float[] Values(ComputeShader shader, string name) =>
            shader.Properties(0, null).Single(p => p.Name == name).Array;

        [Fact]
        public void ArraysAreCopiedAtTheCall()
        {
            var shader = ComputeShader.FromFile("arrays.compute", "arrays", "#pragma kernel Main");
            var scratch = new int[8];
            for (int i = 0; i < 8; i++) scratch[i] = i;
            shader.SetInts("_First", scratch);
            for (int i = 0; i < 8; i++) scratch[i] = 100 + i;
            shader.SetInts("_Second", scratch);
            Assert.Equal(new float[] { 0, 1, 2, 3, 4, 5, 6, 7 }, Values(shader, "_First"));
            Assert.Equal(new float[] { 100, 101, 102, 103, 104, 105, 106, 107 }, Values(shader, "_Second"));

            // Setting a variable again with a changed array takes the new elements, also with
            // another length.
            scratch[0] = 42;
            shader.SetInts("_First", scratch);
            Assert.Equal(42f, Values(shader, "_First")[0]);
            shader.SetInts("_First", 9, 8);
            Assert.Equal(new float[] { 9, 8 }, Values(shader, "_First"));

            var floats = new[] { 1f, 2f };
            shader.SetFloats("_Floats", floats);
            floats[0] = 5f;
            Assert.Equal(new[] { 1f, 2f }, Values(shader, "_Floats"));

            var vectors = new[] { new Vector4(1, 2, 3, 4) };
            shader.SetVectorArray("_Vectors", vectors);
            vectors[0] = Vector4.zero;
            Assert.Equal(new[] { 1f, 2f, 3f, 4f }, Values(shader, "_Vectors"));

            var matrices = new[] { Matrix4x4.identity };
            shader.SetMatrixArray("_Matrices", matrices);
            matrices[0] = Matrix4x4.zero;
            Assert.Equal(1f, Values(shader, "_Matrices")[0]);
            Object.DestroyImmediate(shader);
        }

        [Fact]
        public void TypedScalarVectorMatrixAndBindingSettersWorkWithoutSteadyStateBoxing()
        {
            var shader = ComputeShader.FromFile("typed.compute", "typed", "#pragma kernel Main");
            var tex = new Texture2D(2, 2);
            var buf = new ComputeBuffer(4, 16);
            int floatId = Shader.PropertyToID("_F");
            int intId = Shader.PropertyToID("_I");
            int boolId = Shader.PropertyToID("_B");
            int vecId = Shader.PropertyToID("_V");
            int matId = Shader.PropertyToID("_M");
            int texId = Shader.PropertyToID("_T");
            int globalTexId = Shader.PropertyToID("_GT");
            int cbId = Shader.PropertyToID("_CB");
            try
            {
                Shader.SetGlobalTexture(globalTexId, tex);
                var m = Matrix4x4.Translate(new Vector3(3f, 4f, 5f));

                // Warm up dictionaries and property ID tables.
                shader.SetFloat(floatId, 1.5f);
                shader.SetInt(intId, 7);
                shader.SetBool(boolId, true);
                shader.SetVector(vecId, new Vector4(1f, 2f, 3f, 4f));
                shader.SetMatrix(matId, m);
                shader.SetTexture(0, texId, tex);
                shader.SetTextureFromGlobal(0, Shader.PropertyToID("_GTSlot"), globalTexId);
                shader.SetConstantBuffer(cbId, buf, 16, 64);

                // Verify typed values resolve accurately via Properties().
                var props = shader.Properties(0, null);
                Assert.Equal(1.5f, props.Single(p => p.Name == "_F").Vector.x);
                Assert.Equal(7, props.Single(p => p.Name == "_I").Int);
                Assert.Equal(1, props.Single(p => p.Name == "_B").Int);
                Assert.Equal(new Vector4(1f, 2f, 3f, 4f), props.Single(p => p.Name == "_V").Vector);
                Assert.Equal(m, props.Single(p => p.Name == "_M").Matrix);
                Assert.Equal(16, props.Single(p => p.Name == "_CB@offset").Int);
                Assert.Equal(64, props.Single(p => p.Name == "_CB@size").Int);

                // Control: overwriting a slot with a different kind replaces cleanly.
                shader.SetVector(floatId, new Vector4(9f, 8f, 7f, 6f));
                Assert.Equal(new Vector4(9f, 8f, 7f, 6f), shader.Properties(0, null).Single(p => p.Name == "_F").Vector);
                shader.SetFloat(floatId, 2.25f);
                Assert.Equal(2.25f, shader.Properties(0, null).Single(p => p.Name == "_F").Vector.x);

                // Warm up the exact steady-state loop once (Tier0 JIT / dictionary tables), then
                // verify 64 iterations allocate 0 bytes (no boxing of float/int/Vector4/Matrix4x4).
                void WriteAll(int i)
                {
                    shader.SetFloat(floatId, i);
                    shader.SetInt(intId, i);
                    shader.SetBool(boolId, (i & 1) != 0);
                    shader.SetVector(vecId, new Vector4(i, 1f, 2f, 3f));
                    shader.SetMatrix(matId, m);
                    shader.SetTexture(0, texId, tex);
                    shader.SetConstantBuffer(cbId, buf, 0, 64);
                }
                WriteAll(0);
                long before = System.GC.GetAllocatedBytesForCurrentThread();
                for (int i = 1; i <= 64; i++) WriteAll(i);
                long allocated = System.GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0L, allocated);
            }
            finally
            {
                buf.Release();
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void PackedComputeShaderImporterResolvesRawBinAndPackedHeaderFallback()
        {
            string tmpDir = System.IO.Path.Combine(
                System.IO.Path.GetTempPath(),
                $"unbound-packed-compute-test-{System.Guid.NewGuid():N}");
            System.IO.Directory.CreateDirectory(tmpDir);
            var prevLookup = Unbound.Runtime.BuiltinShaders.PackedSourceLookup;
            try
            {
                string rawBin = System.IO.Path.Combine(tmpDir, "0123456789abcdef0123456789abcdef.bin");
                System.IO.File.WriteAllText(rawBin, "#pragma kernel CSMain\n#pragma kernel CSFill\n");

                var loaded = Unbound.Runtime.ComputeShaderImporter.Import(
                    new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = "0123456789abcdef0123456789abcdef",
                        Path = "Assets/Shaders/Sim.compute",
                        File = rawBin,
                        Kind = "compute",
                    });
                var cs = Assert.IsType<ComputeShader>(loaded.MainObject);
                Assert.Same(cs, loaded.Objects[Unbound.Runtime.ComputeShaderImporter.FileId]);
                Assert.Equal("Assets/Shaders/Sim.compute", cs.m_File);
                Assert.Equal("Sim", cs.name);
                Assert.True(cs.HasKernel("CSMain"));
                Assert.True(cs.HasKernel("CSFill"));
                Object.DestroyImmediate(cs);

                // Fallback control: when raw file is absent, BuiltinShaders.PackedSourceLookup supplies headers.
                Unbound.Runtime.BuiltinShaders.PackedSourceLookup = p =>
                    p == "Assets/Shaders/HeaderOnly.compute" ? "#pragma kernel HeaderKernel\n" : null;
                var fallback = Unbound.Runtime.ComputeShaderImporter.Import(
                    new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = "fedcba9876543210fedcba9876543210",
                        Path = "Assets/Shaders/HeaderOnly.compute",
                        File = System.IO.Path.Combine(tmpDir, "missing.bin"),
                        Kind = "compute",
                    });
                var csFallback = Assert.IsType<ComputeShader>(fallback.MainObject);
                Assert.Equal("Assets/Shaders/HeaderOnly.compute", csFallback.m_File);
                Assert.True(csFallback.HasKernel("HeaderKernel"));
                Object.DestroyImmediate(csFallback);
            }
            finally
            {
                Unbound.Runtime.BuiltinShaders.PackedSourceLookup = prevLookup;
                try { System.IO.Directory.Delete(tmpDir, true); } catch { }
            }
        }
    }
}
