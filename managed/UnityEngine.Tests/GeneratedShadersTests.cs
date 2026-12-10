using System;
using System.IO;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.AssetImporters;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Shaders an importer generates (Shader Graph, Visual Effect Graph outputs) are kept
    /// in Library/Unbound/GeneratedShaders and known to the renderer by their ShaderLab name with
    /// their source's hash: Unity draws each material with its own shader asset, also when two
    /// generated shaders share a name (graphs of one file name in different folders, outputs of
    /// one system named alike, a graph's earlier versions left in the folder). Scripts still see
    /// the ShaderLab name.</summary>
    public sealed class GeneratedShadersTests : IDisposable
    {
        readonly string m_Project = Path.Combine(Path.GetTempPath(), "unbound-generated-shaders-" + Guid.NewGuid().ToString("N"));
        readonly string m_Previous = ProjectInfo.ProjectPath;

        public GeneratedShadersTests()
        {
            Directory.CreateDirectory(m_Project);
            ProjectInfo.ProjectPath = m_Project;
        }

        public void Dispose()
        {
            ShaderPassInfo.ResetForTests();
            Shader.globalMaximumLOD = int.MaxValue;
            ProjectInfo.ProjectPath = m_Previous;
            try { Directory.Delete(m_Project, true); } catch (IOException) { }
        }

        static string Source(string body) => "Shader \"Hidden/VFX/Twin/System/Output Particle|Unlit Quad\" { SubShader { Pass { " + body + " } } }";

        [Fact]
        public void TwoGeneratedShadersOfOneNameAreKnownToTheRendererApart()
        {
            var a = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/A/Twin.vfx"), Source("Blend One One"), false);
            var b = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/B/Twin.vfx"), Source("ZWrite On"), false);
            try
            {
                Assert.Equal("Hidden/VFX/Twin/System/Output Particle|Unlit Quad", a.name);
                Assert.Equal(a.name, b.name);
                Assert.NotEqual(a.DrawnName, b.DrawnName);
                Assert.StartsWith(a.name + "#", a.DrawnName);
                // Each file declares the name the renderer knows its shader by.
                var files = Directory.GetFiles(Path.Combine(m_Project, ProjectInfo.UnboundFolder, "GeneratedShaders"), "*.shader");
                Assert.Equal(2, files.Length);
                foreach (var shader in new[] { a, b })
                    Assert.Single(files, f => ShaderLab.Name(File.ReadAllText(f)) == shader.SourceName);
                // The same source of the same asset again: the same key and file.
                var again = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/A/Twin.vfx"), Source("Blend One One"), false);
                Assert.Equal(a.DrawnName, again.DrawnName);
                Object.DestroyImmediate(again);
                Assert.Equal(2, Directory.GetFiles(Path.Combine(m_Project, ProjectInfo.UnboundFolder, "GeneratedShaders"), "*.shader").Length);
            }
            finally
            {
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
            }
        }

        [Fact]
        public void AGeneratedShaderHiddenByTheMaximumLodIsAskedForByItsKey()
        {
            // Its SubShaders all above the maximum LOD: hidden (not drawn), which the renderer
            // tells for the name it knows the shader by.
            var shader = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/A/Twin.vfx"), Source(""), false);
            try
            {
                var asked = new System.Collections.Generic.List<string>();
                ShaderPassInfo.s_CallForTests = name =>
                {
                    asked.Add(name);
                    bool found = name == shader.SourceName;
                    return System.Text.Json.JsonSerializer.Serialize(new { shader = name, found, tags = new System.Collections.Generic.Dictionary<string, string>(), passes = Array.Empty<object>() });
                };
                Shader.globalMaximumLOD = 200;
                Assert.True(shader.IsLodHidden);
                Assert.Contains(shader.SourceName, asked);
            }
            finally { Object.DestroyImmediate(shader); }
        }

        [Fact]
        public void AGeneratedSourceWithoutADeclarationOrContextIsWritten()
        {
            // No Shader declaration: no key, known by its (empty) name as before.
            var plain = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/A/Odd.vfx"), "SubShader { Pass { } }", false);
            // No import context: the asset path is empty, the key is still made.
            var bare = ShaderUtil.CreateShaderAsset(null, Source(""), false);
            try
            {
                Assert.Null(plain.m_SourceKey);
                Assert.StartsWith(bare.name + "#", bare.DrawnName);
            }
            finally
            {
                Object.DestroyImmediate(plain);
                Object.DestroyImmediate(bare);
            }
        }

        [Fact]
        public void AProjectShadersContentKeyIsTheNativeSides()
        {
            // FNV-1a 64 of the file's bytes, as crates/unbound-app's content_key computes it.
            Assert.Equal("N#cbf29ce484222325", Shader.ContentKey("N", Array.Empty<byte>()));
            Assert.Equal("N#af63dc4c8601ec8c", Shader.ContentKey("N", new[] { (byte)'a' }));
            Assert.Equal("Unbound/Dup", Shader.ShownName(Shader.ContentKey("Unbound/Dup", new byte[] { 1, 2, 3 })));
        }

        [Fact]
        public void AShownNameLeavesOutTheKey()
        {
            Assert.Equal("Hidden/VFX/T/S/Output Particle|Unlit Quad", Shader.ShownName("Hidden/VFX/T/S/Output Particle|Unlit Quad#0123456789abcdef"));
            Assert.Equal("A#0123456789abcdeg", Shader.ShownName("A#0123456789abcdeg"));
            Assert.Equal("Plain", Shader.ShownName("Plain"));
        }

        [Fact]
        public void AShaderMadeFromSourceAloneIsKnownByItsName()
        {
            var shader = ShaderUtil.CreateShaderAsset(Source(""), false);
            try { Assert.Equal(shader.name, shader.DrawnName); }
            finally { Object.DestroyImmediate(shader); }
        }

        [Fact]
        public void AnUpdatedGeneratedShaderTakesItsNewSourcesKey()
        {
            var context = new AssetImportContext("Assets/A/Twin.vfx");
            var shader = ShaderUtil.CreateShaderAsset(context, Source("Blend One One"), false);
            try
            {
                var material = new Material(shader);
                var sent = typeof(Material).GetProperty("m_SentShader", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
                try
                {
                    material.Sync();
                    string before = shader.DrawnName;
                    Assert.Equal(before, (string)sent.GetValue(material));
                    ShaderUtil.UpdateShaderAsset(context, shader, Source("ZWrite Off"), false);
                    Assert.NotEqual(before, shader.DrawnName);
                    Assert.StartsWith(shader.name + "#", shader.DrawnName);
                    // A material sends the new name with its next sync.
                    material.Sync();
                    Assert.Equal(shader.DrawnName, (string)sent.GetValue(material));
                    // Updated without a generated file: known by its name only.
                    ShaderUtil.UpdateShaderAsset(shader, Source("Cull Off"), false);
                    Assert.Equal(shader.name, shader.DrawnName);
                }
                finally { Object.DestroyImmediate(material); }
            }
            finally { Object.DestroyImmediate(shader); }
        }

        [Fact]
        public void VfxGeneratedComputeAndShaderNormalizeRandomizedFunctionHashes()
        {
            static string VfxCompute(string setAttrHex, string curveHex, string customHlslHex, string customBlockHex) =>
                $"#pragma kernel CSMain\n" +
                $"void CustomFn_{customHlslHex}_VFX(inout float v)\n" +
                $"{{\n" +
                $"    v += 1.0;\n" +
                $"}}\n" +
                $"float CustomFn_{customHlslHex}_VFX_Wrapper(float v)\n" +
                $"{{\n" +
                $"    CustomFn_{customHlslHex}_VFX(v);\n" +
                $"    return v;\n" +
                $"}}\n" +
                $"void SetAttribute_{setAttrHex}(inout float lifetime, float _Lifetime) /*channels:XYZ */\n" +
                $"{{\n" +
                $"    lifetime = _Lifetime;\n" +
                $"}}\n" +
                $"void AttributeFromCurve_{curveHex}(inout float size, float age) /*SampleMode:OverLife */\n" +
                $"{{\n" +
                $"    size = age;\n" +
                $"}}\n" +
                $"void CustomHLSL_{customBlockHex}(inout float size)\n" +
                $"{{\n" +
                $"    CustomFn_{customHlslHex}_VFX(size);\n" +
                $"}}\n" +
                $"[numthreads(64,1,1)]\n" +
                $"void CSMain(uint3 id : SV_DispatchThreadID)\n" +
                $"{{\n" +
                $"    float lifetime = 0, size = 0;\n" +
                $"    SetAttribute_{setAttrHex}(lifetime, 1.0);\n" +
                $"    AttributeFromCurve_{curveHex}(size, 0.5);\n" +
                $"    CustomHLSL_{customBlockHex}(size);\n" +
                $"    size = CustomFn_{customHlslHex}_VFX_Wrapper(size);\n" +
                $"}}\n";

            // Simulate two consecutive processes whose string.GetHashCode() produces different hex suffixes.
            var run1 = GeneratedShaders.Write("Assets/VFX/Burst.vfx", VfxCompute("8C5256", "B72C4452", "1122AABB", "4455CCDD"), ".compute");
            var run2 = GeneratedShaders.Write("Assets/VFX/Burst.vfx", VfxCompute("86B79A11", "D7E784B8", "9988EEFF", "77660011"), ".compute");
            Assert.Equal(run1, run2);
            var computeFiles = Directory.GetFiles(Path.Combine(m_Project, ProjectInfo.UnboundFolder, "GeneratedShaders"), "*.compute");
            Assert.Single(computeFiles);
            var text = File.ReadAllText(run1);
            Assert.DoesNotContain("8C5256", text);
            Assert.DoesNotContain("86B79A11", text);
            Assert.DoesNotContain("1122AABB", text);
            Assert.DoesNotContain("9988EEFF", text);

            // Multi-pass VFX ShaderLab outputs also produce identical DrawnName and single file.
            static string VfxShader(string curveHex) =>
                "Shader \"Hidden/VFX/Burst/System/Output Quad\" {\n" +
                "SubShader {\n" +
                "  Pass {\n" +
                "    HLSLPROGRAM\n" +
                $"    void AttributeFromCurve_{curveHex}(inout float size, float age) /*SampleMode:OverLife */\n" +
                "    {\n" +
                "        size = age;\n" +
                "    }\n" +
                "    void vert() {\n" +
                "        float s = 0;\n" +
                $"        AttributeFromCurve_{curveHex}(s, 0.5);\n" +
                "    }\n" +
                "    ENDHLSL\n" +
                "  }\n" +
                "  Pass {\n" +
                "    HLSLPROGRAM\n" +
                $"    void AttributeFromCurve_{curveHex}(inout float size, float age) /*SampleMode:OverLife */\n" +
                "    {\n" +
                "        size = age;\n" +
                "    }\n" +
                "    void vert() {\n" +
                "        float s = 0;\n" +
                $"        AttributeFromCurve_{curveHex}(s, 0.5);\n" +
                "    }\n" +
                "    ENDHLSL\n" +
                "  }\n" +
                "}\n}\n";

            var s1 = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/VFX/Burst.vfx"), VfxShader("B72C4452"), false);
            var s2 = ShaderUtil.CreateShaderAsset(new AssetImportContext("Assets/VFX/Burst.vfx"), VfxShader("D7E784B8"), false);
            try
            {
                Assert.Equal(s1.DrawnName, s2.DrawnName);
                Assert.Single(Directory.GetFiles(Path.Combine(m_Project, ProjectInfo.UnboundFolder, "GeneratedShaders"), "*.shader"));
            }
            finally
            {
                Object.DestroyImmediate(s1);
                Object.DestroyImmediate(s2);
            }

            // Nested CustomHLSL helpers calling other CustomHLSL helpers must also be deterministic.
            static string NestedCustomHlsl(string innerHex, string outerHex) =>
                $"#pragma kernel CSMain\n" +
                $"void InnerFn_{innerHex}_VFX(inout float v)\n{{\n    v *= 2.0;\n}}\n" +
                $"void OuterFn_{outerHex}_VFX(inout float v)\n{{\n    InnerFn_{innerHex}_VFX(v);\n}}\n" +
                $"[numthreads(64,1,1)]\n" +
                $"void CSMain(uint3 id : SV_DispatchThreadID)\n{{\n    float x = 1.0;\n    OuterFn_{outerHex}_VFX(x);\n}}\n";
            var nested1 = GeneratedShaders.Write("Assets/VFX/Nested.vfx", NestedCustomHlsl("1A2B3C4D", "5E6F7081"), ".compute");
            var nested2 = GeneratedShaders.Write("Assets/VFX/Nested.vfx", NestedCustomHlsl("DEADBEEF", "CAFEBABE"), ".compute");
            Assert.Equal(nested1, nested2);
            var nestedText = File.ReadAllText(nested1);
            Assert.DoesNotContain("1A2B3C4D", nestedText);
            Assert.DoesNotContain("5E6F7081", nestedText);
            Assert.DoesNotContain("DEADBEEF", nestedText);
            Assert.DoesNotContain("CAFEBABE", nestedText);

            // Primary CustomHLSL helper calling a _Wrapper helper must also be deterministic, and
            // #pragma entry points ending in _<hex> must never be renamed.
            static string WrapperCallAndEntryPoint(string innerHex, string outerHex) =>
                $"#pragma kernel CSMain_0\n" +
                $"void InnerFn_{innerHex}_VFX(inout float v)\n{{\n    v *= 2.0;\n}}\n" +
                $"float InnerFn_{innerHex}_VFX_Wrapper(float v)\n{{\n    InnerFn_{innerHex}_VFX(v);\n    return v;\n}}\n" +
                $"void OuterFn_{outerHex}_VFX(inout float v)\n{{\n    v = InnerFn_{innerHex}_VFX_Wrapper(v);\n}}\n" +
                $"[numthreads(64,1,1)]\n" +
                $"void CSMain_0(uint3 id : SV_DispatchThreadID)\n{{\n    float x = 1.0;\n    OuterFn_{outerHex}_VFX(x);\n}}\n";
            var wrap1 = GeneratedShaders.Write("Assets/VFX/WrapperCall.vfx", WrapperCallAndEntryPoint("1122AABB", "3344CCDD"), ".compute");
            var wrap2 = GeneratedShaders.Write("Assets/VFX/WrapperCall.vfx", WrapperCallAndEntryPoint("9988EEFF", "77660011"), ".compute");
            Assert.Equal(wrap1, wrap2);
            var wrapText = File.ReadAllText(wrap1);
            Assert.DoesNotContain("1122AABB", wrapText);
            Assert.DoesNotContain("3344CCDD", wrapText);
            Assert.DoesNotContain("9988EEFF", wrapText);
            Assert.DoesNotContain("77660011", wrapText);
            Assert.Contains("void CSMain_0(", wrapText);

            // Non-VFX shaders keep their original function identifiers untouched.
            const string nonVfx = "void MyHelper_ABCDEF12(inout float x)\n{\n    x += 1;\n}\n";
            var nonVfxFile = GeneratedShaders.Write("Assets/Shaders/User.compute", nonVfx, ".compute");
            Assert.Contains("MyHelper_ABCDEF12", File.ReadAllText(nonVfxFile));
        }

        [Fact]
        public void GeneratedShaderLabDeduplicatesConsecutiveZTestAndZWriteOutsideCodeBlocks()
        {
            const string singleStates =
                "Shader \"Shader Graphs/SpriteTest\" {\n" +
                "SubShader {\n" +
                "  Pass {\n" +
                "    Cull Off\n" +
                "    ZTest LEqual\n" +
                "    ZWrite Off\n" +
                "    HLSLPROGRAM\n" +
                "    // ZTest LEqual\n" +
                "    // ZTest LEqual\n" +
                "    ENDHLSL\n" +
                "  }\n" +
                "}\n}\n";

            const string repeatedStates =
                "Shader \"Shader Graphs/SpriteTest\" {\n" +
                "SubShader {\n" +
                "  Pass {\n" +
                "    Cull Off\n" +
                "    ZTest LEqual\n" +
                "    ZTest LEqual\n" +
                "    ZTest LEqual\n" +
                "    ZWrite Off\n" +
                "    ZWrite Off\n" +
                "    HLSLPROGRAM\n" +
                "    // ZTest LEqual\n" +
                "    // ZTest LEqual\n" +
                "    ENDHLSL\n" +
                "  }\n" +
                "}\n}\n";

            var ctx = new AssetImportContext("Assets/Shaders/SpriteTest.shadergraph");
            var a = ShaderUtil.CreateShaderAsset(ctx, singleStates, false);
            var b = ShaderUtil.CreateShaderAsset(ctx, repeatedStates, false);
            try
            {
                Assert.Equal(a.DrawnName, b.DrawnName);
                var files = Directory.GetFiles(Path.Combine(m_Project, ProjectInfo.UnboundFolder, "GeneratedShaders"), "*.shader");
                Assert.Single(files);
                var text = File.ReadAllText(files[0]);
                // Comments inside HLSLPROGRAM are preserved verbatim.
                Assert.Contains("    // ZTest LEqual\n    // ZTest LEqual\n", text);
            }
            finally
            {
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
            }
        }
    }
}
