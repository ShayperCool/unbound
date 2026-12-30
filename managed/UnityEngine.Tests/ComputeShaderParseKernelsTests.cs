using System;
using System.IO;
using System.Text.Json;
using Unbound.Runtime;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression tests for <see cref="ComputeShader.ParseKernels"/> covering
    /// <c>#include_with_pragmas</c> resolution (relative, nested, root-sibling,
    /// <c>Assets/</c> and <c>Packages/</c> roots), plain <c>#include</c> isolation,
    /// cycle protection, comment/string/continuation handling, and <c>ReloadImported</c>.
    /// </summary>
    public sealed class ComputeShaderParseKernelsTests
    {
        static string CreateTempRoot(string tag)
        {
            string root = Path.Combine(Path.GetTempPath(), $"unbound-compute-kernels-{tag}-{Guid.NewGuid():N}");
            Directory.CreateDirectory(root);
            return root;
        }

        static string WriteFile(string root, string relativePath, string content)
        {
            string full = Path.Combine(root, relativePath.Replace('/', Path.DirectorySeparatorChar));
            Directory.CreateDirectory(Path.GetDirectoryName(full)!);
            File.WriteAllText(full, content);
            return full;
        }

        [Fact]
        public void IncludeWithPragmasResolvesRelativeNestedAndPreservesKernelOrder()
        {
            string root = CreateTempRoot("nested");
            try
            {
                WriteFile(root, "Assets/Shaders/Sub/Leaf.hlsl", "#pragma kernel LeafKernel\n");
                WriteFile(root, "Assets/Shaders/RootSibling.hlsl", "#pragma kernel SiblingKernel DEFINE_A=1\n");
                WriteFile(root, "Assets/Shaders/Common/ParentRelative.hlsl", "#pragma kernel ParentRelKernel\n");
                WriteFile(root, "Assets/Shaders/Sub/Nested.hlsl",
                    "#pragma kernel NestedOne FOO=1 BAR\n" +
                    "#include_with_pragmas \"Leaf.hlsl\"\n" +
                    "#include_with_pragmas \"RootSibling.hlsl\"\n" +
                    "#include_with_pragmas \"../Common/ParentRelative.hlsl\"\n" +
                    "#pragma kernel NestedTwo\n");
                string mainPath = WriteFile(root, "Assets/Shaders/Main.compute",
                    "#pragma kernel First\n" +
                    "#include_with_pragmas \"Sub/Nested.hlsl\"\n" +
                    "#pragma kernel Last\n");

                var shader = ComputeShader.FromFile(mainPath, "Main", File.ReadAllText(mainPath));
                try
                {
                    string[] expected =
                    {
                        "First",
                        "NestedOne",
                        "LeafKernel",
                        "SiblingKernel",
                        "ParentRelKernel",
                        "NestedTwo",
                        "Last",
                    };
                    for (int i = 0; i < expected.Length; i++)
                    {
                        Assert.True(shader.HasKernel(expected[i]), $"Expected kernel '{expected[i]}'");
                        Assert.Equal(i, shader.FindKernel(expected[i]));
                    }
                    Assert.False(shader.IsSupported(expected.Length));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void PlainIncludeDoesNotDeclareKernelsOrNestedIncludeWithPragmas()
        {
            string root = CreateTempRoot("plain-include");
            try
            {
                WriteFile(root, "Assets/Shaders/Inner.hlsl", "#pragma kernel InnerIgnored\n");
                WriteFile(root, "Assets/Shaders/Plain.hlsl",
                    "#pragma kernel PlainIgnored\n" +
                    "#include_with_pragmas \"Inner.hlsl\"\n");
                string mainPath = WriteFile(root, "Assets/Shaders/Main.compute",
                    "#pragma kernel MainOnly\n" +
                    "#include \"Plain.hlsl\"\n");

                var shader = ComputeShader.FromFile(mainPath, "Main", File.ReadAllText(mainPath));
                try
                {
                    Assert.True(shader.HasKernel("MainOnly"));
                    Assert.Equal(0, shader.FindKernel("MainOnly"));
                    Assert.False(shader.HasKernel("PlainIgnored"));
                    Assert.False(shader.HasKernel("InnerIgnored"));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void IncludeWithPragmasResolvesAssetsAndPackagesRootsAndBlocksTraversalEscape()
        {
            string outer = CreateTempRoot("roots");
            string project = Path.Combine(outer, "Project");
            string externalComputeDir = Path.Combine(outer, "Generated");
            string prevProjectPath = ProjectInfo.ProjectPath;
            string prevProjectRoot = ProjectInfo.ProjectRootPath;
            try
            {
                string outsidePath = WriteFile(outer, "Outside.hlsl", "#pragma kernel EscapedKernel\n");
                WriteFile(project, "Assets/Includes/AssetRoot.hlsl", "#pragma kernel FromAssetsRoot\n");
                WriteFile(project, "Packages/com.example.pkg/Shaders/PkgRoot.hlsl", "#pragma kernel FromPackagesRoot\n");
                string mainInAssets = WriteFile(project, "Assets/Shaders/Main.compute",
                    "#include_with_pragmas \"Assets/Includes/AssetRoot.hlsl\"\n" +
                    "#include_with_pragmas <Packages/com.example.pkg/Shaders/PkgRoot.hlsl>\n" +
                    "#include_with_pragmas \"Assets\\Includes\\AssetRoot.hlsl\"\n" +
                    $"#include_with_pragmas \"{outsidePath.Replace('\\', '/')}\"\n" +
                    "#include_with_pragmas \"Assets/../../Outside.hlsl\"\n" +
                    "#include_with_pragmas \"../../../Outside.hlsl\"\n");

                // Inferred project root from the .compute path even when ProjectInfo.ProjectPath is empty.
                ProjectInfo.ProjectPath = "";
                ProjectInfo.ProjectRootPath = "";
                var inferredShader = ComputeShader.FromFile(mainInAssets, "Main", File.ReadAllText(mainInAssets));
                try
                {
                    Assert.Equal(0, inferredShader.FindKernel("FromAssetsRoot"));
                    Assert.Equal(1, inferredShader.FindKernel("FromPackagesRoot"));
                    Assert.False(inferredShader.HasKernel("EscapedKernel"));
                }
                finally
                {
                    Object.DestroyImmediate(inferredShader);
                }

                // Explicit ProjectInfo.ProjectPath resolves Assets/ and Packages/ even for a .compute outside the project tree.
                string externalCompute = WriteFile(externalComputeDir, "Gen.compute",
                    "#include_with_pragmas \"Packages/com.example.pkg/Shaders/PkgRoot.hlsl\"\n" +
                    "#include_with_pragmas \"Assets/Includes/AssetRoot.hlsl\"\n" +
                    "#include_with_pragmas \"Assets/../../Outside.hlsl\"\n");
                ProjectInfo.ProjectPath = project;
                var projectPathShader = ComputeShader.FromFile(externalCompute, "Gen", File.ReadAllText(externalCompute));
                try
                {
                    Assert.Equal(0, projectPathShader.FindKernel("FromPackagesRoot"));
                    Assert.Equal(1, projectPathShader.FindKernel("FromAssetsRoot"));
                    Assert.False(projectPathShader.HasKernel("EscapedKernel"));
                }
                finally
                {
                    Object.DestroyImmediate(projectPathShader);
                }
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ProjectRootPath = prevProjectRoot;
                Directory.Delete(outer, recursive: true);
            }
        }

        [Fact]
        public void CycleProtectionHandlesSelfDirectIndirectCyclesAndDiamondDeduplication()
        {
            string root = CreateTempRoot("cycles");
            try
            {
                WriteFile(root, "Assets/Shaders/D.hlsl", "#pragma kernel DiamondKernel\n");
                WriteFile(root, "Assets/Shaders/B.hlsl",
                    "#pragma kernel KernelB\n" +
                    "#include_with_pragmas \"C.hlsl\"\n" +
                    "#include_with_pragmas \"D.hlsl\"\n");
                WriteFile(root, "Assets/Shaders/C.hlsl",
                    "#pragma kernel KernelC\n" +
                    "#include_with_pragmas \"B.hlsl\"\n" +
                    "#include_with_pragmas \"A.compute\"\n" +
                    "#include_with_pragmas \"D.hlsl\"\n");
                string aPath = WriteFile(root, "Assets/Shaders/A.compute",
                    "#pragma kernel KernelA\n" +
                    "#include_with_pragmas \"A.compute\"\n" +
                    "#include_with_pragmas \"B.hlsl\"\n" +
                    "#pragma kernel KernelA\n" +
                    "#pragma kernel KernelTail\n");

                var shader = ComputeShader.FromFile(aPath, "A", File.ReadAllText(aPath));
                try
                {
                    Assert.Equal(0, shader.FindKernel("KernelA"));
                    Assert.Equal(1, shader.FindKernel("KernelB"));
                    Assert.Equal(2, shader.FindKernel("KernelC"));
                    Assert.Equal(3, shader.FindKernel("DiamondKernel"));
                    Assert.Equal(4, shader.FindKernel("KernelTail"));
                    Assert.False(shader.IsSupported(5));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void CommentsContinuationsBomAndInvalidDirectivesAreHandledAccurately()
        {
            string root = CreateTempRoot("comments");
            try
            {
                WriteFile(root, "Assets/Shaders/CommentedInclude.hlsl", "#pragma kernel FromCommentedInclude\n");
                WriteFile(root, "Assets/Shaders/RealInclude.hlsl", "\uFEFF#pragma kernel FromRealInclude\n");
                string mainPath = WriteFile(root, "Assets/Shaders/Main.compute",
                    "\uFEFF#pragma kernel BomKernel\n" +
                    "// #pragma kernel LineCommented\n" +
                    "// #include_with_pragmas \"CommentedInclude.hlsl\"\n" +
                    "/* #pragma kernel InlineBlockCommented */\n" +
                    "/*\n" +
                    "#pragma kernel MultiLineBlockCommented\n" +
                    "#include_with_pragmas \"CommentedInclude.hlsl\"\n" +
                    "*/\n" +
                    "// continued line comment \\\n" +
                    "#pragma kernel ContinuedCommented\n" +
                    "/* lead comment */ #pragma kernel AfterInlineBlock\n" +
                    "# pragma /* mid */ kernel /* mid2 */ MidCommentKernel\n" +
                    "#pragma kernel \\\n" +
                    "SplitLineKernel\n" +
                    "#include_with_pragmasX \"CommentedInclude.hlsl\"\n" +
                    "#pragma kernelX NotAKernel\n" +
                    "#pragma kernel Bad+Name\n" +
                    "#include_with_pragmas \"DoesNotExist.hlsl\"\n" +
                    "#include_with_pragmas \"RealInclude.hlsl\" // trailing comment\n");

                var shader = ComputeShader.FromFile(mainPath, "Main", File.ReadAllText(mainPath));
                try
                {
                    Assert.Equal(0, shader.FindKernel("BomKernel"));
                    Assert.Equal(1, shader.FindKernel("AfterInlineBlock"));
                    Assert.Equal(2, shader.FindKernel("MidCommentKernel"));
                    Assert.Equal(3, shader.FindKernel("SplitLineKernel"));
                    Assert.Equal(4, shader.FindKernel("FromRealInclude"));
                    Assert.False(shader.IsSupported(5));

                    Assert.False(shader.HasKernel("LineCommented"));
                    Assert.False(shader.HasKernel("InlineBlockCommented"));
                    Assert.False(shader.HasKernel("MultiLineBlockCommented"));
                    Assert.False(shader.HasKernel("ContinuedCommented"));
                    Assert.False(shader.HasKernel("FromCommentedInclude"));
                    Assert.False(shader.HasKernel("NotAKernel"));
                    Assert.False(shader.HasKernel("Bad"));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void ReloadImportedReparsesIncludedKernels()
        {
            string root = CreateTempRoot("reload");
            try
            {
                string incPath = WriteFile(root, "Assets/Shaders/Inc.hlsl", "#pragma kernel InitialKernel\n");
                string mainPath = WriteFile(root, "Assets/Shaders/Main.compute",
                    "#include_with_pragmas \"Inc.hlsl\"\n");

                var shader = ComputeShader.FromFile(mainPath, "Main", File.ReadAllText(mainPath));
                try
                {
                    Assert.Equal(0, shader.FindKernel("InitialKernel"));
                    Assert.False(shader.HasKernel("AddedKernel"));

                    File.WriteAllText(incPath, "#pragma kernel InitialKernel\n#pragma kernel AddedKernel\n");
                    Assert.True(shader.ReloadImported("Main"));
                    Assert.Equal(0, shader.FindKernel("InitialKernel"));
                    Assert.Equal(1, shader.FindKernel("AddedKernel"));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void IncludeWithPragmasResolvesExternalPackageViaAssetDatabaseFallbackAndCollapsesDotDot()
        {
            string tag = Guid.NewGuid().ToString("N");
            string root = CreateTempRoot("assetdb");
            string project = Path.Combine(root, "Project");
            string externalPkgDir = Path.Combine(root, "PackageCache", $"com.example.ext.{tag}");
            var prevOverride = Native.CallOverride;
            string prevProjectPath = ProjectInfo.ProjectPath;
            string prevProjectRoot = ProjectInfo.ProjectRootPath;
            try
            {
                string extFile = WriteFile(externalPkgDir, "Shaders/ExtKernels.hlsl", "#pragma kernel ExternalPkgKernel\n");
                string expectedAssetPath = $"Packages/com.example.ext.{tag}/Shaders/ExtKernels.hlsl";
                string mainPath = WriteFile(project, "Assets/Shaders/Main.compute",
                    $"#include_with_pragmas \"Packages/com.example.ext.{tag}/Shaders/Sub/../ExtKernels.hlsl\"\n" +
                    "#pragma kernel LocalKernel\n");

                ProjectInfo.ProjectPath = project;
                ProjectInfo.ProjectRootPath = project;
                Native.CallOverride = (method, req) =>
                {
                    if (method == "asset-info")
                    {
                        using var doc = JsonDocument.Parse(req);
                        if (doc.RootElement.TryGetProperty("path", out var p)
                            && string.Equals(p.GetString(), expectedAssetPath, StringComparison.OrdinalIgnoreCase))
                        {
                            return JsonSerializer.Serialize(new { path = expectedAssetPath, file = extFile });
                        }
                    }
                    throw new InvalidOperationException("not found");
                };

                var shader = ComputeShader.FromFile(mainPath, "Main", File.ReadAllText(mainPath));
                try
                {
                    Assert.Equal(0, shader.FindKernel("ExternalPkgKernel"));
                    Assert.Equal(1, shader.FindKernel("LocalKernel"));
                    Assert.False(shader.IsSupported(2));
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ProjectRootPath = prevProjectRoot;
                Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void ClassCoverageClassifiesComputeShader72AsReadAndReadSerializedLoadsKernels()
        {
            Assert.True(AssetAdapters.HasReader(typeof(ComputeShader)));
            Assert.Equal(typeof(ComputeShader), AssetAdapters.Reader(typeof(ComputeShader))?.DeclaringType);
            Assert.Equal(ClassReading.Read, ClassCoverage.Classify(72, null).Reading);

            string root = CreateTempRoot("serialized");
            string prevProjectPath = ProjectInfo.ProjectPath;
            string prevProjectRoot = ProjectInfo.ProjectRootPath;
            try
            {
                string src = "#pragma kernel CSMain\n#pragma kernel CSSecondary\n";
                string fullPath = WriteFile(root, "Assets/Shaders/TestCompute.compute", src);
                ProjectInfo.ProjectPath = root;
                ProjectInfo.ProjectRootPath = root;

                // 1. Unbound-synthesized class 72 bundle document with m_Name + m_Script + m_UnboundSourcePath.
                var body = YNode.MakeMap(
                    ("m_Name", YNode.MakeScalar("TestCompute")),
                    ("m_Script", YNode.MakeScalar(src)),
                    ("m_UnboundSourcePath", YNode.MakeScalar("Assets/Shaders/TestCompute.compute"))
                );
                var shader = (ComputeShader)Activator.CreateInstance(typeof(ComputeShader), nonPublic: true)!;
                try
                {
                    shader.ReadSerialized(body, null);
                    Assert.Equal("TestCompute", shader.name);
                    Assert.True(shader.HasKernel("CSMain"));
                    Assert.Equal(0, shader.FindKernel("CSMain"));
                    Assert.True(shader.HasKernel("CSSecondary"));
                    Assert.Equal(1, shader.FindKernel("CSSecondary"));
                    Assert.Equal(fullPath, shader.m_File);
                }
                finally
                {
                    Object.DestroyImmediate(shader);
                }

                // 2. Standalone player mode: m_File stays the Unity asset path for shaders.ushader
                //    lookup, and packed shader headers supply kernels when m_Script relies on
                //    #include_with_pragmas whose include file is not present on disk.
                bool prevAndroid = ProjectInfo.IsAndroidPlayer;
                var prevPackedLookup = BuiltinShaders.PackedSourceLookup;
                try
                {
                    ProjectInfo.IsAndroidPlayer = true;
                    Assert.True(ProjectInfo.IsStandalonePlayer);
                    BuiltinShaders.PackedSourceLookup = p =>
                        p == "Assets/Shaders/IncludedCompute.compute"
                            ? "#pragma kernel PrecompiledKernelA\n#pragma kernel PrecompiledKernelB\n"
                            : null;

                    var standaloneBody = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("IncludedCompute")),
                        ("m_Script", YNode.MakeScalar("#include_with_pragmas \"MissingHeader.hlsl\"\n")),
                        ("m_UnboundSourcePath", YNode.MakeScalar("Assets/Shaders/IncludedCompute.compute"))
                    );
                    var standaloneShader = (ComputeShader)Activator.CreateInstance(typeof(ComputeShader), nonPublic: true)!;
                    try
                    {
                        standaloneShader.ReadSerialized(standaloneBody, null);
                        Assert.Equal("Assets/Shaders/IncludedCompute.compute", standaloneShader.m_File);
                        Assert.True(standaloneShader.HasKernel("PrecompiledKernelA"));
                        Assert.Equal(0, standaloneShader.FindKernel("PrecompiledKernelA"));
                        Assert.True(standaloneShader.HasKernel("PrecompiledKernelB"));
                        Assert.Equal(1, standaloneShader.FindKernel("PrecompiledKernelB"));
                    }
                    finally
                    {
                        Object.DestroyImmediate(standaloneShader);
                    }
                }
                finally
                {
                    ProjectInfo.IsAndroidPlayer = prevAndroid;
                    BuiltinShaders.PackedSourceLookup = prevPackedLookup;
                }

                // 3. Unity-serialized class 72 fallback document with variants[].kernels[].name (no m_Script).
                using var unityJson = System.Text.Json.JsonDocument.Parse(
                    "{\"m_Name\":\"CompiledCompute\",\"variants\":[{\"kernels\":[{\"name\":\"VariantKernelA\"},{\"name\":\"VariantKernelB\"}]}]}");
                var unityBody = YNode.FromJson(unityJson.RootElement);

                var unityShader = (ComputeShader)Activator.CreateInstance(typeof(ComputeShader), nonPublic: true)!;
                try
                {
                    unityShader.ReadSerialized(unityBody, null);
                    Assert.Equal("CompiledCompute", unityShader.name);
                    Assert.True(unityShader.HasKernel("VariantKernelA"));
                    Assert.Equal(0, unityShader.FindKernel("VariantKernelA"));
                    Assert.True(unityShader.HasKernel("VariantKernelB"));
                    Assert.Equal(1, unityShader.FindKernel("VariantKernelB"));
                    Assert.False(unityShader.HasKernel("MissingKernel"));
                }
                finally
                {
                    Object.DestroyImmediate(unityShader);
                }
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ProjectRootPath = prevProjectRoot;
                Directory.Delete(root, recursive: true);
            }
        }
    }
}
