using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.Scripting;
using UnityEditor.Scripting.Compilers;
using UnityEditor.Scripting.ScriptCompilation;
using UnityEditor.Utils;
using UnityEngine;
using Xunit;
using ScriptAssemblyFlags = UnityEditor.Scripting.ScriptCompilation.AssemblyFlags;
using PipelineAssemblyFlags = UnityEditor.Compilation.AssemblyFlags;

namespace UnityEngine.Tests
{
    [Collection(CollectibleContexts.Name)]
    public sealed class ScriptCompilationSliceTests
    {
        static int HitsOf(string key)
        {
            foreach (var kv in Stubs.HitReport())
                if (kv.Key == key) return kv.Value;
            return 0;
        }

        [Fact]
        public void MonoAndNetStandardFinders_And_SystemAssemblyDirectories_MatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            string prevDataPath = UnityInstallInfo.DataPath;
            UnityInstallInfo.DataPath = OperatingSystem.IsMacOS() ? "/fake/Unity.app/Contents" : "/fake/Editor/Data";
            try
            {
                Assert.DoesNotContain("..", EditorApplication.applicationPath);
                string fw = MonoInstallationFinder.GetFrameWorksFolder();
                Assert.Equal(UnityInstallInfo.DataPath, fw);
                Assert.Equal("Mono", MonoInstallationFinder.MonoInstallation);
                Assert.Equal("MonoBleedingEdge", MonoInstallationFinder.MonoBleedingEdgeInstallation);
                Assert.Equal("NetStandard", NetStandardFinder.NetStandardInstallation);
                Assert.Equal(Path.Combine(fw, "Mono"), MonoInstallationFinder.GetMonoInstallation());
                Assert.Equal(Path.Combine(fw, "MonoBleedingEdge"), MonoInstallationFinder.GetMonoBleedingEdgeInstallation());
                Assert.Equal(Path.Combine(fw, "Custom"), MonoInstallationFinder.GetMonoInstallation("Custom"));
                Assert.Equal(Path.Combine(fw, "Mono", "lib", "mono", "4.5"), MonoInstallationFinder.GetProfileDirectory("4.5"));
                Assert.Equal(Path.Combine(fw, "MonoBleedingEdge", "lib", "mono", "4.5"), MonoInstallationFinder.GetProfileDirectory("4.5", "MonoBleedingEdge"));
                Assert.Equal(Path.Combine(fw, "MonoBleedingEdge", "lib", "mono"), MonoInstallationFinder.GetProfilesDirectory("MonoBleedingEdge"));
                Assert.Equal(Path.Combine(fw, "MonoBleedingEdge", "etc", "mono"), MonoInstallationFinder.GetEtcDirectory("MonoBleedingEdge"));

                Assert.Equal(Path.Combine(fw, "NetStandard", "ref", "2.1.0"), NetStandardFinder.GetReferenceDirectory());
                Assert.Equal(Path.Combine("compat", "2.1.0", "shims"), NetStandardFinder.GetCompatShimsDirectory());
                Assert.Equal(Path.Combine(fw, "NetStandard", "compat", "2.1.0", "shims", "netstandard"), NetStandardFinder.GetNetStandardCompatShimsDirectory());
                Assert.Equal(Path.Combine(fw, "NetStandard", "Extensions", "2.0.0"), NetStandardFinder.GetNetStandardExtensionsDirectory());
                Assert.Equal(Path.Combine(fw, "NetStandard", "EditorExtensions"), NetStandardFinder.GetNetStandardEditorExtensionsDirectory());
                Assert.Equal(Path.Combine(fw, "NetStandard", "compat", "2.1.0", "shims", "netfx"), NetStandardFinder.GetDotNetFrameworkCompatShimsDirectory());

                var nsDirs = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_Standard);
                Assert.Equal(5, nsDirs.Length);
                Assert.Equal(NetStandardFinder.GetReferenceDirectory(), nsDirs[0]);
                Assert.Equal(NetStandardFinder.GetDotNetFrameworkCompatShimsDirectory(), nsDirs[4]);

                var fxDirs = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_Unity_4_8);
                Assert.Equal(2, fxDirs.Length);
                Assert.Equal(Path.Combine(fw, "UnityReferenceAssemblies", "unity-4.8-api"), fxDirs[0]);
                Assert.Equal(Path.Combine(fw, "UnityReferenceAssemblies", "unity-4.8-api", "Facades"), fxDirs[1]);

                var legacyDirs = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_2_0);
                Assert.Single(legacyDirs);
                Assert.Equal(MonoInstallationFinder.GetProfileDirectory("2.0-api", MonoInstallationFinder.MonoBleedingEdgeInstallation), legacyDirs[0]);
            }
            finally
            {
                UnityInstallInfo.DataPath = prevDataPath;
            }
        }

        [Fact]
        public void CommandLineFormatter_And_ManagedProgram_MatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            Assert.Equal("\"abc\"", CommandLineFormatter.EscapeCharsQuote("abc"));
            Assert.Equal("'a\"b'", CommandLineFormatter.EscapeCharsQuote("a\"b"));
            Assert.Null(CommandLineFormatter.EscapeCharsQuote("a\"b'c"));

            Assert.Equal("\"\"", CommandLineFormatter.EscapeCharsWindows(""));
            Assert.Equal("plain123", CommandLineFormatter.EscapeCharsWindows("plain123"));
            Assert.Equal("\"a_b\"", CommandLineFormatter.EscapeCharsWindows("a_b"));
            Assert.Equal("\"a b\"", CommandLineFormatter.EscapeCharsWindows("a b"));
            Assert.Equal("\"a\"\"b\"", CommandLineFormatter.EscapeCharsWindows("a\"b"));
            Assert.Equal("\"a\u001bb\"", CommandLineFormatter.EscapeCharsWindows("a\u001bb"));

            using (var logs = new RecordedLogs())
            {
                Assert.Equal("\"\"", CommandLineFormatter.EscapeCharsWindows("a\u0001b"));
                Assert.Contains("Warning: Cannot escape control characters in string", logs.Logged);
            }

            // GenerateResponseFile creates Temp/ automatically on a clean project directory and skips nulls
            string tmpDir = Path.Combine(Path.GetTempPath(), "unbound-rsp-test-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmpDir);
            string prevCwd = Directory.GetCurrentDirectory();
            try
            {
                Directory.SetCurrentDirectory(tmpDir);
                Assert.False(Directory.Exists(Path.Combine(tmpDir, "Temp")));
                string rspPath = CommandLineFormatter.GenerateResponseFile(new[] { "-define:FOO", null, "-unsafe" });
                Assert.StartsWith("Temp/UnityTempFile-", rspPath.Replace('\\', '/'));
                Assert.True(File.Exists(rspPath));
                Assert.Equal(new[] { "-define:FOO", "-unsafe" }, File.ReadAllLines(rspPath));
            }
            finally
            {
                Directory.SetCurrentDirectory(prevCwd);
                if (Directory.Exists(tmpDir)) Directory.Delete(tmpDir, true);
            }

            bool setupCalled = false;
            using (var p1 = new ManagedProgram("/fake/mono", "4.5", "/fake/tool.exe", "--arg 1", si =>
            {
                setupCalled = true;
                si.EnvironmentVariables["TEST_TAG"] = "ok";
            }))
            {
                var si = p1.GetProcessStartInfo();
                Assert.True(setupCalled);
                Assert.Equal(Path.Combine("/fake/mono", "bin", "mono"), si.FileName);
                Assert.Equal("\"/fake/tool.exe\" --arg 1", si.Arguments);
                Assert.True(si.CreateNoWindow);
                Assert.False(si.UseShellExecute);
                Assert.True(si.RedirectStandardOutput);
                Assert.True(si.RedirectStandardError);
                Assert.Equal(Path.Combine("/fake/mono", "lib", "mono", "4.5"), si.EnvironmentVariables["MONO_PATH"]);
                Assert.Equal(Path.Combine("/fake/mono", "etc"), si.EnvironmentVariables["MONO_CFG_DIR"]);
                Assert.Equal("ok", si.EnvironmentVariables["TEST_TAG"]);
            }

            using (var p2 = new ManagedProgram("/fake/mono", "4.5", "/fake/tool.exe", "--arg 2", false, null))
            {
                var si = p2.GetProcessStartInfo();
                Assert.False(si.EnvironmentVariables.ContainsKey("MONO_PATH"));
                Assert.False(si.EnvironmentVariables.ContainsKey("MONO_CFG_DIR"));
            }
        }

        [Fact]
        public void CustomScriptAssembly_Data_Platforms_DefineConstraints_And_Helpers_MatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            string json = "{\"name\":\"SampleAsm\",\"rootNamespace\":\"Sample.NS\",\"references\":[\"Unity.RenderPipelines.Lightweight.Runtime\"],\"includePlatforms\":[\"Editor\"],\"allowUnsafeCode\":true,\"overrideReferences\":true,\"precompiledReferences\":[\"Alpha.dll\",\"Beta.dll\"],\"autoReferenced\":false,\"defineConstraints\":[\"FOO\",\"!BAR\"],\"noEngineReferences\":true}";
            var data = CustomScriptAssemblyData.FromJson(json);
            var csa = CustomScriptAssembly.FromCustomScriptAssemblyData("Assets/Sample/SampleAsm.asmdef", "0123456789abcdef0123456789abcdef", data);
            Assert.NotNull(csa);
            Assert.Equal("SampleAsm", csa.Name);
            Assert.Equal("Sample.NS", csa.RootNamespace);
            Assert.Equal("Assets/Sample/SampleAsm.asmdef", csa.FilePath);
            Assert.Equal("Assets/Sample/", csa.PathPrefix);
            Assert.Equal(new[] { "Unity.RenderPipelines.Lightweight.Runtime", "Unity.RenderPipelines.Universal.Runtime" }, csa.References);
            Assert.Equal(new[] { "Alpha.dll", "Beta.dll" }, csa.PrecompiledReferences);
            Assert.True(csa.IsCompatibleWithEditor());
            Assert.True(csa.CompilerOptions.AllowUnsafeCode);
            Assert.Equal(
                ScriptAssemblyFlags.UserAssembly | ScriptAssemblyFlags.EditorOnly | ScriptAssemblyFlags.ExplicitReferences | ScriptAssemblyFlags.ExplicitlyReferenced | ScriptAssemblyFlags.NoEngineReferences,
                csa.AssemblyFlags);
            Assert.Null(CustomScriptAssembly.FromCustomScriptAssemblyData("Assets/X.asmdef", "g", null));

            var copy = CustomScriptAssembly.FromCustomScriptAssemblyData("Assets/Sample/SampleAsm.asmdef", "0123456789abcdef0123456789abcdef", data);
            Assert.False(csa.Equals(copy)); // CompilerOptions / arrays are reference-compared like Unity
            Assert.True(csa.Equals((object)csa));
            Assert.Equal("0123456789abcdef0123456789abcdef".GetHashCode(), csa.GetHashCode());

            // Legacy optionalUnityReferences
            var leg = CustomScriptAssemblyData.FromJson("{\"name\":\"LegTest\",\"optionalUnityReferences\":[\"TestAssemblies\"]}");
            Assert.False(leg.autoReferenced);
            Assert.True(leg.overrideReferences);
            Assert.Equal(new[] { "UnityEngine.TestRunner", "UnityEditor.TestRunner" }, leg.references);
            Assert.Equal(new[] { "nunit.framework.dll" }, leg.precompiledReferences);
            Assert.Equal(new[] { "UNITY_INCLUDE_TESTS" }, leg.defineConstraints);
            Assert.Contains("\"name\"", CustomScriptAssemblyData.ToJson(leg));

            Assert.Throws<Exception>(() => CustomScriptAssemblyData.FromJson("{}"));
            Assert.Throws<Exception>(() => CustomScriptAssemblyData.FromJson("{\"name\":\"Bad\",\"includePlatforms\":[\"Editor\"],\"excludePlatforms\":[\"Editor\"]}"));
            Assert.Throws<Exception>(() => CustomScriptAssemblyData.FromJson("{\"name\":\"Unity.Foo.CodeGen\",\"autoReferenced\":true}"));

            var created = CustomScriptAssembly.Create("CreatedAsm", "Assets\\CreatedDir");
            Assert.Equal("CreatedAsm", created.Name);
            Assert.Equal("CreatedAsm", created.RootNamespace);
            Assert.Equal("Assets/CreatedDir/", created.FilePath);
            Assert.Equal("Assets/CreatedDir/", created.PathPrefix);
            Assert.Equal(ScriptAssemblyFlags.UserAssembly, created.AssemblyFlags);

            Assert.True(CustomScriptAssembly.IsDeprecatedPlatformName("Stadia"));
            Assert.True(CustomScriptAssembly.IsDeprecatedPlatformName("Bratwurst"));
            Assert.False(CustomScriptAssembly.IsDeprecatedPlatformName("Editor"));
            Assert.Equal(BuildTarget.NoTarget, CustomScriptAssembly.GetPlatformFromName("Editor").BuildTarget);
            Assert.Equal(BuildTarget.Android, CustomScriptAssembly.GetPlatformFromBuildTarget(BuildTarget.Android).BuildTarget);
            Assert.Equal("CloudRendering", CustomScriptAssembly.GetPlatformFromBuildTarget(BuildTarget.LinuxHeadlessSimulation).Name);
            Assert.Equal("PlayStation\u00AE5", CustomScriptAssembly.GetPlatformFromBuildTarget(BuildTarget.PS5).DisplayName);
            Assert.Equal("Nintendo Switch 2", CustomScriptAssembly.GetPlatformFromBuildTarget(BuildTarget.Switch2).DisplayName);
            Assert.Equal(22, CustomScriptAssembly.Platforms.Count(p => !p.HasSubTarget));
            Assert.Throws<ArgumentException>(() => CustomScriptAssembly.GetPlatformFromName("NotARealPlatform"));

            // ExcludePlatforms Editor makes IsCompatibleWithEditor false
            var excl = CustomScriptAssembly.FromCustomScriptAssemblyData(
                "Assets/Excl/Excl.asmdef",
                "abcdef",
                CustomScriptAssemblyData.FromJson("{\"name\":\"Excl\",\"excludePlatforms\":[\"Editor\"]}"));
            Assert.False(excl.IsCompatibleWithEditor());

            // DefineConstraintsHelper & CompilationPipeline delegation
            Assert.True(DefineConstraintsHelper.IsDefineConstraintsCompatible(new[] { "A" }, new[] { "A", "!B", "C || A" }));
            Assert.False(DefineConstraintsHelper.IsDefineConstraintsCompatible(new[] { "A", "B" }, new[] { "A", "!B" }));
            Assert.Equal(DefineConstraintsHelper.DefineConstraintStatus.Invalid, DefineConstraintsHelper.GetDefineConstraintCompatibility(new[] { "A" }, "A || || B"));
            Assert.Equal(DefineConstraintsHelper.DefineConstraintStatus.Invalid, DefineConstraintsHelper.GetDefineConstraintCompatibility(new[] { "A" }, "A || !A"));
            Assert.Equal(DefineConstraintsHelper.DefineConstraintStatus.Invalid, DefineConstraintsHelper.GetDefineConstraintCompatibility(new[] { "A" }, "A && B"));
            Assert.True(DefineConstraintsHelper.IsDefineConstraintValid("FOO_1"));
            Assert.True(DefineConstraintsHelper.IsDefineConstraintValid(""));
            Assert.False(DefineConstraintsHelper.IsDefineConstraintValid("!"));
            Assert.False(DefineConstraintsHelper.IsDefineConstraintValid("1BAD"));
            Assert.False(CompilationPipeline.IsDefineConstraintsCompatible(new[] { "A" }, new[] { "A && B" }));

            // UnityCodeGenHelpers & AssetPath
            Assert.True(UnityCodeGenHelpers.IsCodeGen("Unity.Foo.CodeGen.dll"));
            Assert.True(UnityCodeGenHelpers.IsCodeGen("Unity.Foo.Compiler"));
            Assert.False(UnityCodeGenHelpers.IsCodeGen("MyGame.CodeGen"));
            Assert.True(UnityCodeGenHelpers.IsCodeGenTest("Unity.Foo.CodeGen.Tests.dll"));
            Assert.True(UnityCodeGenHelpers.IsCodeGenTest("Unity.Foo.Compiler.Tests"));
            Assert.True(AssetPath.ComparePaths("Assets\\Foo/Bar.cs", "assets/foo\\bar.cs"));
            Assert.Equal("My.Asm", AssetPath.GetAssemblyNameWithoutExtension("Library/ScriptAssemblies/My.Asm.dll"));
            Assert.Equal("My.Asm", AssetPath.GetAssemblyNameWithoutExtension("My.Asm"));
            Assert.Throws<NullReferenceException>(() => AssetPath.GetAssemblyNameWithoutExtension(null));
        }

        [Fact]
        public void EditorCompilation_OutputDir_Lookup_And_CompilationPipeline_RoundTrip()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            string origOut = EditorCompilationInterface.GetCompileScriptsOutputDirectory();
            Assert.Equal("Library/ScriptAssemblies", origOut);
            try
            {
                EditorCompilationInterface.SetCompileScriptsOutputDirectory("Temp/TestOut");
                Assert.Equal("Temp/TestOut", EditorCompilationInterface.GetCompileScriptsOutputDirectory());

                EditorCompilationInterface.SetCompileScriptsOutputDirectory("");
                Assert.Throws<Exception>(() => EditorCompilationInterface.Instance.GetCompileScriptsOutputDirectory());
                using (var logs = new RecordedLogs())
                {
                    Assert.Equal("", EditorCompilationInterface.GetCompileScriptsOutputDirectory());
                    Assert.Contains(logs.Logged, l => l.Contains("Must set an output directory through SetCompileScriptsOutputDirectory before compiling"));
                }
            }
            finally
            {
                EditorCompilationInterface.SetCompileScriptsOutputDirectory(origOut);
            }

            bool origDet = PlayerSettings.UseDeterministicCompilation;
            bool origDev = EditorUserBuildSettings.development;
            try
            {
                Assert.True(origDet);
                Assert.Equal(EditorScriptCompilationOptions.BuildingUseDeterministicCompilation, EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions());
                var edOpts = EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.Editor);
                Assert.Equal(
                    EditorScriptCompilationOptions.BuildingForEditor | EditorScriptCompilationOptions.BuildingIncludingTestAssemblies | EditorScriptCompilationOptions.BuildingUseDeterministicCompilation,
                    edOpts);
                var plOpts = EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.Player);
                Assert.Equal(
                    EditorScriptCompilationOptions.BuildingIncludingTestAssemblies | EditorScriptCompilationOptions.BuildingUseDeterministicCompilation,
                    plOpts);
                var noTestOpts = EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.PlayerWithoutTestAssemblies);
                Assert.Equal(EditorScriptCompilationOptions.BuildingUseDeterministicCompilation, noTestOpts);

                PlayerSettings.UseDeterministicCompilation = false;
                Assert.Equal(EditorScriptCompilationOptions.BuildingEmpty, EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions());
                Assert.Equal(
                    EditorScriptCompilationOptions.BuildingForEditor | EditorScriptCompilationOptions.BuildingIncludingTestAssemblies,
                    EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.Editor));

                PlayerSettings.UseDeterministicCompilation = true;
                EditorUserBuildSettings.development = true;
                Assert.True((EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.Player) & EditorScriptCompilationOptions.BuildingDevelopmentBuild) != 0);
                Assert.Throws<ArgumentOutOfRangeException>(() => EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions((AssembliesType)99));
            }
            finally
            {
                PlayerSettings.UseDeterministicCompilation = origDet;
                EditorUserBuildSettings.development = origDev;
            }

            // Predefined assembly path matching without project files
            var ec = EditorCompilationInterface.Instance;
            Assert.Equal("Assembly-CSharp", ec.FindCustomScriptAssemblyFromScriptPath("Assets/Scripts/Foo.cs").Name);
            Assert.Equal("Assembly-CSharp-Editor", ec.FindCustomScriptAssemblyFromScriptPath("Assets/Scripts/Editor/Bar.cs").Name);
            Assert.Equal("Assembly-CSharp-firstpass", ec.FindCustomScriptAssemblyFromScriptPath("Assets/Plugins/Baz.cs").Name);
            Assert.Equal("Assembly-CSharp-Editor-firstpass", ec.FindCustomScriptAssemblyFromScriptPath("Assets/Plugins/Editor/Qux.cs").Name);
            Assert.Null(ec.FindCustomScriptAssemblyFromScriptPath("Packages/com.unknown/Foo.cs"));
            Assert.False(ec.TryFindCustomScriptAssemblyFromScriptPath("Assets/Scripts/Foo.cs", out var predefOut));
            Assert.Null(predefOut);
            Assert.Throws<NullReferenceException>(() => ec.TryFindCustomScriptAssemblyFromAssemblyName(null, out _));
            Assert.Throws<NullReferenceException>(() => ec.FindCustomScriptAssemblyFromScriptPath(null));
            var exName = Assert.Throws<InvalidOperationException>(() => ec.FindCustomScriptAssemblyFromAssemblyName("NoSuchAssembly"));
            Assert.Contains("Cannot find CustomScriptAssembly with name 'NoSuchAssembly'. Assembly names:", exName.Message);
            Assert.Throws<InvalidOperationException>(() => ec.FindCustomScriptAssemblyFromAssemblyReference("GUID:00000000000000000000000000000000"));

            // CompilationPipeline.GetScriptAssemblies null check, FullPath trailing slash & ToAssemblies round-trip
            Assert.Throws<NullReferenceException>(() =>
                CompilationPipeline.GetScriptAssemblies(null, EditorScriptCompilationOptions.BuildingForEditor, null));
            Assert.Equal("Temp/Out/A.dll", new ScriptAssembly { OutputDirectory = "Temp/Out/", Filename = "A.dll" }.FullPath);

            // ScriptAssembly.GetResponseFiles fallback order (folder csc.rsp > Assets/csc.rsp > Assets/mcs.rsp)
            string rspProj = Path.Combine(Path.GetTempPath(), "unbound-sa-rsp-" + Guid.NewGuid().ToString("N"));
            string prevProj = UnityEngine.ProjectInfo.ProjectPath;
            try
            {
                Directory.CreateDirectory(Path.Combine(rspProj, "Assets", "Rt"));
                UnityEngine.ProjectInfo.ProjectPath = rspProj;
                var probeSa = new ScriptAssembly { OriginPath = "Assets/Rt/" };
                Assert.Empty(probeSa.GetResponseFiles());

                string mcs = Path.Combine(rspProj, "Assets", "mcs.rsp");
                string rootCsc = Path.Combine(rspProj, "Assets", "csc.rsp");
                string ownCsc = Path.Combine(rspProj, "Assets", "Rt", "csc.rsp");
                File.WriteAllText(mcs, "-define:A\n");
                Assert.Equal(new[] { mcs.Replace('\\', '/') }, probeSa.GetResponseFiles());
                File.WriteAllText(rootCsc, "-define:B\n");
                Assert.Equal(new[] { rootCsc.Replace('\\', '/') }, probeSa.GetResponseFiles());
                File.WriteAllText(ownCsc, "-define:C\n");
                Assert.Equal(new[] { ownCsc.Replace('\\', '/') }, probeSa.GetResponseFiles());
            }
            finally
            {
                UnityEngine.ProjectInfo.ProjectPath = prevProj;
                if (Directory.Exists(rspProj)) Directory.Delete(rspProj, true);
            }

            // Disk discovery: custom Assets/Editor/*.asmdef overrides predefined Assembly-CSharp-Editor,
            // while hidden folders (Samples~/, .hidden/, CVS/) are skipped.
            string scanProj = Path.Combine(Path.GetTempPath(), "unbound-sa-scan-" + Guid.NewGuid().ToString("N"));
            string prevScanProj = UnityEngine.ProjectInfo.ProjectPath;
            string prevScanOut = EditorCompilationInterface.GetCompileScriptsOutputDirectory();
            bool prevScanDet = PlayerSettings.UseDeterministicCompilation;
            bool prevScanUnsafe = PlayerSettings.allowUnsafeCode;
            bool prevScanDev = EditorUserBuildSettings.development;
            var prevDescs = GameDomain.Descriptions.ToArray();
            try
            {
                Directory.CreateDirectory(Path.Combine(scanProj, "Assets", "Editor"));
                Directory.CreateDirectory(Path.Combine(scanProj, "Assets", "Samples~", "Demo"));
                Directory.CreateDirectory(Path.Combine(scanProj, "Assets", ".hidden"));
                Directory.CreateDirectory(Path.Combine(scanProj, "Assets", "CVS"));
                File.WriteAllText(Path.Combine(scanProj, "Assets", "Editor", "MyEditor.asmdef"),
                    "{\"name\":\"MyEditor\",\"includePlatforms\":[\"Editor\"]}");
                File.WriteAllText(Path.Combine(scanProj, "Assets", "Samples~", "Demo", "HiddenSample.asmdef"),
                    "{\"name\":\"HiddenSample\"}");
                File.WriteAllText(Path.Combine(scanProj, "Assets", ".hidden", "HiddenDot.asmdef"),
                    "{\"name\":\"HiddenDot\"}");
                File.WriteAllText(Path.Combine(scanProj, "Assets", "CVS", "HiddenCvs.asmdef"),
                    "{\"name\":\"HiddenCvs\"}");

                UnityEngine.ProjectInfo.ProjectPath = scanProj;
                var unitDescs = new[]
                {
                    new GameAssembly
                    {
                        Name = "Assembly-CSharp",
                        Sources = new[] { "Assets/Main.cs" },
                        Defines = new[] { "UNITY_EDITOR" },
                        Asmdef = "",
                        AllowUnsafe = false,
                    },
                    new GameAssembly
                    {
                        Name = "MyEditor",
                        Editor = true,
                        Sources = new[] { "Assets/Editor/Tool.cs" },
                        Defines = new[] { "UNITY_EDITOR" },
                        Asmdef = "Assets/Editor/MyEditor.asmdef",
                        AllowUnsafe = false,
                    },
                };
                GameDomain.Load(unitDescs, facadeDir: null, collectible: true);
                EditorCompilationInterface.ClearDomainState();

                // Custom Assets/Editor/MyEditor.asmdef beats predefined Assembly-CSharp-Editor
                var edFound = ec.FindCustomScriptAssemblyFromScriptPath("Assets/Editor/Tool.cs");
                Assert.NotNull(edFound);
                Assert.Equal("MyEditor", edFound.Name);
                Assert.False(edFound.IsPredefined);
                Assert.True(ec.TryFindCustomScriptAssemblyFromScriptPath("Assets/Editor/Tool.cs", out var edTry));
                Assert.Equal("MyEditor", edTry.Name);

                // Hidden directories are excluded
                Assert.False(ec.TryFindCustomScriptAssemblyFromAssemblyName("HiddenSample", out _));
                Assert.False(ec.TryFindCustomScriptAssemblyFromAssemblyName("HiddenDot", out _));
                Assert.False(ec.TryFindCustomScriptAssemblyFromAssemblyName("HiddenCvs", out _));

                // Deterministic compilation & predefined allowUnsafeCode flow into ScriptAssembly.CompilerOptions
                PlayerSettings.UseDeterministicCompilation = false;
                PlayerSettings.allowUnsafeCode = true;
                var sasDetOff = CompilationPipeline.GetScriptAssemblies(ec, AssembliesType.Editor);
                var predefSa = Assert.Single(sasDetOff, a => a.Filename == "Assembly-CSharp.dll");
                var customEdSa = Assert.Single(sasDetOff, a => a.Filename == "MyEditor.dll");
                Assert.False(predefSa.CompilerOptions.UseDeterministicCompilation);
                Assert.False(customEdSa.CompilerOptions.UseDeterministicCompilation);
                Assert.True(predefSa.CompilerOptions.AllowUnsafeCode);
                Assert.False(customEdSa.CompilerOptions.AllowUnsafeCode);

                PlayerSettings.UseDeterministicCompilation = true;
                PlayerSettings.allowUnsafeCode = false;
                var sasDetOn = CompilationPipeline.GetScriptAssemblies(ec, AssembliesType.Editor);
                var predefSaOn = Assert.Single(sasDetOn, a => a.Filename == "Assembly-CSharp.dll");
                Assert.True(predefSaOn.CompilerOptions.UseDeterministicCompilation);
                Assert.False(predefSaOn.CompilerOptions.AllowUnsafeCode);

                // Public GetAssemblies agrees with internal GetAssemblies on custom output dir & development build
                EditorCompilationInterface.SetCompileScriptsOutputDirectory("Temp/UnitOut");
                EditorUserBuildSettings.development = true;
                var pubEd = CompilationPipeline.GetAssemblies(AssembliesType.Editor);
                var intEd = CompilationPipeline.GetAssemblies(ec, AssembliesType.Editor);
                Assert.Equal(2, pubEd.Length);
                Assert.Equal(pubEd.Select(a => a.outputPath), intEd.Select(a => a.outputPath));
                Assert.Contains("Temp/UnitOut/Assembly-CSharp.dll", pubEd.Select(a => a.outputPath));

                var pubPl = CompilationPipeline.GetAssemblies(AssembliesType.Player);
                var intPl = CompilationPipeline.GetAssemblies(ec, AssembliesType.Player);
                Assert.Single(pubPl);
                Assert.Equal(CodeOptimization.Debug, pubPl[0].compilerOptions.CodeOptimization);
                Assert.Equal(pubPl[0].compilerOptions.CodeOptimization, intPl[0].compilerOptions.CodeOptimization);
                Assert.Equal("Temp/UnitOut/Assembly-CSharp.dll", pubPl[0].outputPath);

                // Empty output directory throws in BuildScriptAssemblies / GetAllEditorScriptAssemblies
                EditorCompilationInterface.SetCompileScriptsOutputDirectory("");
                Assert.Throws<Exception>(() => ec.GetAllEditorScriptAssemblies(EditorScriptCompilationOptions.BuildingEmpty));
            }
            finally
            {
                EditorCompilationInterface.SetCompileScriptsOutputDirectory(prevScanOut);
                PlayerSettings.UseDeterministicCompilation = prevScanDet;
                PlayerSettings.allowUnsafeCode = prevScanUnsafe;
                EditorUserBuildSettings.development = prevScanDev;
                UnityEngine.ProjectInfo.ProjectPath = prevScanProj;
                var unloaded = GameDomain.UnloadCurrent();
                if (unloaded != null) CollectibleContexts.WaitForCollection(unloaded);
                GameDomain.Load(prevDescs, facadeDir: null, collectible: false);
                EditorCompilationInterface.ClearDomainState();
                if (Directory.Exists(scanProj)) Directory.Delete(scanProj, true);
            }

            var rtSa = new ScriptAssembly
            {
                Filename = "UnitRt.dll",
                OutputDirectory = "Library/ScriptAssemblies",
                OriginPath = "Assets/Rt/",
                RootNamespace = "Unit.Rt",
                Flags = ScriptAssemblyFlags.UserAssembly,
                Files = new[] { "Assets/Rt/A.cs" },
                Defines = new[] { "UNITY_EDITOR" },
                References = new[] { "ref.dll" },
                ScriptAssemblyReferences = Array.Empty<ScriptAssembly>(),
                CompilerOptions = new ScriptCompilerOptions { AllowUnsafeCode = true },
            };
            var edSa = new ScriptAssembly
            {
                Filename = "UnitEd.dll",
                OutputDirectory = "Library/ScriptAssemblies",
                OriginPath = "Assets/Ed/",
                RootNamespace = "Unit.Ed",
                Flags = ScriptAssemblyFlags.EditorOnly,
                Files = new[] { "Assets/Ed/B.cs" },
                Defines = new[] { "UNITY_EDITOR" },
                References = Array.Empty<string>(),
                ScriptAssemblyReferences = new[] { rtSa },
                CompilerOptions = new ScriptCompilerOptions { AllowUnsafeCode = false },
            };

            Assert.Equal(new[] { "Library/ScriptAssemblies/UnitRt.dll" }, edSa.GetAllReferences());
            Assert.Equal(new[] { "UnitRt.dll", "UnitEd.dll" }, edSa.AllRecursiveScripAssemblyReferencesIncludingSelf().Select(a => a.Filename).ToArray());

            var assemblies = CompilationPipeline.ToAssemblies(new[] { rtSa, edSa });
            Assert.Equal(2, assemblies.Length);
            Assert.Equal("UnitRt", assemblies[0].name);
            Assert.Equal(PipelineAssemblyFlags.None, assemblies[0].flags);
            Assert.True(assemblies[0].compilerOptions.AllowUnsafeCode);
            Assert.Equal("UnitEd", assemblies[1].name);
            Assert.Equal(PipelineAssemblyFlags.EditorAssembly, assemblies[1].flags);
            Assert.Single(assemblies[1].assemblyReferences);
            Assert.Same(assemblies[0], assemblies[1].assemblyReferences[0]);
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented_And_DomainReloadClearIsQuiet()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            var keys = new[]
            {
                "UnityEditor.Utils.MonoInstallationFinder.ctor",
                "UnityEditor.Utils.MonoInstallationFinder.GetFrameWorksFolder",
                "UnityEditor.Utils.MonoInstallationFinder.GetMonoInstallation",
                "UnityEditor.Utils.MonoInstallationFinder.GetMonoBleedingEdgeInstallation",
                "UnityEditor.Utils.MonoInstallationFinder.GetProfileDirectory",
                "UnityEditor.Utils.MonoInstallationFinder.GetProfilesDirectory",
                "UnityEditor.Utils.MonoInstallationFinder.GetEtcDirectory",
                "UnityEditor.Utils.NetStandardFinder.ctor",
                "UnityEditor.Utils.NetStandardFinder.GetReferenceDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetCompatShimsDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetNetStandardCompatShimsDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetNetStandardExtensionsDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetNetStandardEditorExtensionsDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetDotNetFrameworkCompatShimsDirectory",
                "UnityEditor.Utils.NetStandardFinder.GetNetStandardInstallation",
                "UnityEditor.Scripting.Compilers.CommandLineFormatter.EscapeCharsQuote",
                "UnityEditor.Scripting.Compilers.CommandLineFormatter.PrepareFileName",
                "UnityEditor.Scripting.Compilers.CommandLineFormatter.EscapeCharsWindows",
                "UnityEditor.Scripting.Compilers.CommandLineFormatter.GenerateResponseFile",
                "UnityEditor.Scripting.ManagedProgram.ctor",
                "UnityEditor.Scripting.ScriptCompilation.MonoLibraryHelpers.GetSystemReferenceDirectories",
                "UnityEditor.Compilation.CompilationPipeline.GetSystemAssemblyDirectories",
                "UnityEditor.Compilation.CompilationPipeline.GetAssemblies",
                "UnityEditor.Compilation.CompilationPipeline.GetScriptAssemblies",
                "UnityEditor.Compilation.CompilationPipeline.ToAssemblies",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions",
                "UnityEditor.PlayerSettings.UseDeterministicCompilation",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilationInterface.SetCompileScriptsOutputDirectory",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilationInterface.GetCompileScriptsOutputDirectory",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.SetCompileScriptsOutputDirectory",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.GetCompileScriptsOutputDirectory",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.FindCustomScriptAssemblyFromScriptPath",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.TryFindCustomScriptAssemblyFromScriptPath",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.TryFindCustomScriptAssemblyFromAssemblyName",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.FindCustomScriptAssemblyFromAssemblyName",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.TryFindCustomScriptAssemblyFromAssemblyReference",
                "UnityEditor.Scripting.ScriptCompilation.EditorCompilation.FindCustomScriptAssemblyFromAssemblyReference",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.BuildTarget",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.CompilerOptions",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.GeneratedResponseFile",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.SkipCodeGen",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.GetAllReferences",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.AllRecursiveScripAssemblyReferencesIncludingSelf",
                "UnityEditor.Scripting.ScriptCompilation.ScriptAssembly.GetResponseFiles",
                "UnityEditor.Scripting.ScriptCompilation.SymbolNameRestrictions.ctor",
                "UnityEditor.Scripting.ScriptCompilation.SymbolNameRestrictions.IsValid",
                "UnityEditor.Scripting.ScriptCompilation.AssetPath.ComparePaths",
                "UnityEditor.Scripting.ScriptCompilation.AssetPath.GetAssemblyNameWithoutExtension",
                "UnityEditor.Scripting.ScriptCompilation.UnityCodeGenHelpers.IsCodeGen",
                "UnityEditor.Scripting.ScriptCompilation.UnityCodeGenHelpers.IsCodeGenTest",
                "UnityEditor.Scripting.ScriptCompilation.DefineConstraintsHelper.IsDefineConstraintsCompatible",
                "UnityEditor.Scripting.ScriptCompilation.DefineConstraintsHelper.IsDefineConstraintValid",
                "UnityEditor.Scripting.ScriptCompilation.DefineConstraintsHelper.GetDefineConstraintCompatibility",
                "UnityEditor.Scripting.ScriptCompilation.VersionDefine.ctor",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData.ctor",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData.FromJson",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData.FromJsonNoFieldValidation",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData.ValidateFields",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData.ToJson",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyPlatform.ctor",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyPlatform.Name",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.ctor",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.AssemblyFlags",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.PrecompiledReferences",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.IsCompatibleWithEditor",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.Create",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.FromCustomScriptAssemblyData",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.IsDeprecatedPlatformName",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.GetPlatformFromName",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.GetPlatformsFromNames",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.GetPlatformFromBuildTarget",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.Platforms",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.DeprecatedPlatforms",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.RenamedPlatforms",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.Equals",
                "UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly.GetHashCode",
            };
            foreach (var k in keys) Stubs.Forget(k);

            GameDomain.Load(Array.Empty<GameAssembly>(), facadeDir: null, collectible: true);
            Assert.True(EditStartupDomainReload.Reload());
            foreach (var k in keys) Assert.Equal(0, HitsOf(k));

            _ = new MonoInstallationFinder();
            _ = MonoInstallationFinder.GetFrameWorksFolder();
            _ = MonoInstallationFinder.GetMonoInstallation();
            _ = MonoInstallationFinder.GetMonoBleedingEdgeInstallation();
            _ = MonoInstallationFinder.GetProfileDirectory("4.5");
            _ = MonoInstallationFinder.GetProfilesDirectory("Mono");
            _ = MonoInstallationFinder.GetEtcDirectory("Mono");

            _ = new NetStandardFinder();
            _ = NetStandardFinder.GetReferenceDirectory();
            _ = NetStandardFinder.GetCompatShimsDirectory();
            _ = NetStandardFinder.GetNetStandardCompatShimsDirectory();
            _ = NetStandardFinder.GetNetStandardExtensionsDirectory();
            _ = NetStandardFinder.GetNetStandardEditorExtensionsDirectory();
            _ = NetStandardFinder.GetDotNetFrameworkCompatShimsDirectory();
            _ = NetStandardFinder.GetNetStandardInstallation();

            _ = CommandLineFormatter.EscapeCharsQuote("a");
            _ = CommandLineFormatter.PrepareFileName("a");
            _ = CommandLineFormatter.EscapeCharsWindows("a");
            _ = CommandLineFormatter.GenerateResponseFile(Array.Empty<string>());
            using (var _mp = new ManagedProgram("/a", "4.5", "/b", "", null)) { }

            _ = MonoLibraryHelpers.GetSystemReferenceDirectories(ApiCompatibilityLevel.NET_Standard);
            _ = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_Standard);
            _ = CompilationPipeline.GetAssemblies(EditorCompilationInterface.Instance, AssembliesType.Editor);
            _ = CompilationPipeline.GetScriptAssemblies(EditorCompilationInterface.Instance, AssembliesType.Editor);
            _ = CompilationPipeline.ToAssemblies(Array.Empty<ScriptAssembly>());

            _ = EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions(AssembliesType.Editor);
            _ = PlayerSettings.UseDeterministicCompilation;
            Assert.Equal(EditorScriptCompilationOptions.BuildingIncludingTestAssemblies, EditorCompilationInterface.GetAdditionalEditorScriptCompilationOptions());
            EditorCompilationInterface.SetCompileScriptsOutputDirectory("x");
            _ = EditorCompilationInterface.GetCompileScriptsOutputDirectory();

            var ec = EditorCompilationInterface.Instance;
            ec.SetCompileScriptsOutputDirectory("x");
            _ = ec.GetCompileScriptsOutputDirectory();
            _ = ec.FindCustomScriptAssemblyFromScriptPath("Assets/a.cs");
            _ = ec.TryFindCustomScriptAssemblyFromScriptPath("Assets/a.cs", out _);
            _ = ec.TryFindCustomScriptAssemblyFromAssemblyName("a", out _);
            _ = ec.FindCustomScriptAssemblyFromAssemblyName("a");
            _ = ec.TryFindCustomScriptAssemblyFromAssemblyReference("a", out _);
            _ = ec.FindCustomScriptAssemblyFromAssemblyReference("a");

            var sa = new ScriptAssembly();
            _ = sa.BuildTarget;
            _ = sa.CompilerOptions;
            _ = sa.GeneratedResponseFile;
            _ = sa.SkipCodeGen;
            _ = sa.GetAllReferences();
            _ = sa.AllRecursiveScripAssemblyReferencesIncludingSelf();
            _ = sa.GetResponseFiles();

            _ = new SymbolNameRestrictions();
            _ = SymbolNameRestrictions.IsValid("A");
            _ = AssetPath.ComparePaths("a", "b");
            _ = AssetPath.GetAssemblyNameWithoutExtension("a.dll");
            _ = UnityCodeGenHelpers.IsCodeGen("a");
            _ = UnityCodeGenHelpers.IsCodeGenTest("a");
            _ = DefineConstraintsHelper.IsDefineConstraintsCompatible(Array.Empty<string>(), Array.Empty<string>());
            _ = DefineConstraintsHelper.IsDefineConstraintValid("A");
            _ = DefineConstraintsHelper.GetDefineConstraintCompatibility(Array.Empty<string>(), "A");
            _ = new VersionDefine();

            var csd = new CustomScriptAssemblyData();
            csd.ValidateFields();
            _ = CustomScriptAssemblyData.FromJson("{}");
            _ = CustomScriptAssemblyData.FromJsonNoFieldValidation("{}");
            _ = CustomScriptAssemblyData.ToJson(csd);

            var plat = new CustomScriptAssemblyPlatform("Editor", BuildTarget.NoTarget);
            _ = plat.Name;

            var csa = new CustomScriptAssembly();
            _ = csa.AssemblyFlags;
            _ = csa.PrecompiledReferences;
            _ = csa.IsCompatibleWithEditor();
            _ = CustomScriptAssembly.Create("A", "Assets");
            _ = CustomScriptAssembly.FromCustomScriptAssemblyData("Assets/A.asmdef", "g", csd);
            _ = CustomScriptAssembly.IsDeprecatedPlatformName("Stadia");
            _ = CustomScriptAssembly.GetPlatformFromName("Editor");
            _ = CustomScriptAssembly.GetPlatformsFromNames(Array.Empty<string>());
            _ = CustomScriptAssembly.GetPlatformFromBuildTarget(BuildTarget.Android);
            _ = CustomScriptAssembly.Platforms;
            _ = CustomScriptAssembly.DeprecatedPlatforms;
            _ = CustomScriptAssembly.RenamedPlatforms;
            _ = csa.Equals(csa);
            _ = csa.GetHashCode();

            foreach (var k in keys)
                Assert.True(HitsOf(k) > 0, $"Expected Stubs.NotImplemented hit for {k} on unmeasured release");
        }
    }
}
