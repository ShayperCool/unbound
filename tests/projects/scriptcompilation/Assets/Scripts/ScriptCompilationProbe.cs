using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEngine;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.Compilation;
#endif

public class ScriptCompilationProbe : MonoBehaviour
{
    static bool s_Booted;
    static readonly List<string> s_Rows = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("SCRIPT_COMPILATION_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        try
        {
#if UNITY_EDITOR
            RunAll();
#endif
        }
        catch (Exception ex)
        {
            UnityEngine.Debug.LogException(ex);
            Row("fatal", ex.GetType().Name + ":" + ex.Message);
        }
        Directory.CreateDirectory(outDir);
        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), s_Rows);
#if UNITY_EDITOR
        if (Application.isBatchMode) EditorApplication.Exit(0);
        else EditorApplication.isPlaying = false;
#endif
    }

    static void Row(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Rows.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string Esc(string s)
    {
        if (s == null) return "";
        var sb = new StringBuilder(s.Length);
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string TryStr(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name + ":" + tie.InnerException.Message;
        }
        catch (Exception ex)
        {
            return "EX:" + ex.GetType().Name + ":" + ex.Message;
        }
    }

    static string Norm(string p) => p == null ? "<null>" : p.Replace('\\', '/');

    static string RelTo(string path, string root)
    {
        if (path == null) return "<null>";
        string np = Norm(path);
        string nr = Norm(root).TrimEnd('/');
        if (np.Equals(nr, StringComparison.Ordinal)) return ".";
        if (np.StartsWith(nr + "/", StringComparison.Ordinal)) return np.Substring(nr.Length + 1);
        return "OTHER:" + np;
    }

#if UNITY_EDITOR
    static readonly BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    static readonly BindingFlags AnyInst = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    static object GetProp(object obj, string name) => obj.GetType().GetProperty(name, AnyInst).GetValue(obj);
    static void SetProp(object obj, string name, object v) => obj.GetType().GetProperty(name, AnyInst).SetValue(obj, v);

    static void RunAll()
    {
        var edAsm = typeof(Editor).Assembly;
        string contents = Norm(EditorApplication.applicationContentsPath).TrimEnd('/');
        string projectRoot = Norm(Path.GetFullPath(Path.Combine(Application.dataPath, ".."))).TrimEnd('/');

        // 1. MonoInstallationFinder
        {
            var mif = edAsm.GetType("UnityEditor.Utils.MonoInstallationFinder");
            Row("mif.const.mono", mif.GetField("MonoInstallation", AnyStatic).GetRawConstantValue());
            Row("mif.const.be", mif.GetField("MonoBleedingEdgeInstallation", AnyStatic).GetRawConstantValue());
            string fw = (string)mif.GetMethod("GetFrameWorksFolder", AnyStatic).Invoke(null, null);
            Row("mif.frameworksEqContents", string.Equals(Norm(fw).TrimEnd('/'), contents, StringComparison.Ordinal));
            Row("mif.mono", RelTo((string)mif.GetMethod("GetMonoInstallation", AnyStatic, null, Type.EmptyTypes, null).Invoke(null, null), fw));
            Row("mif.be", RelTo((string)mif.GetMethod("GetMonoBleedingEdgeInstallation", AnyStatic).Invoke(null, null), fw));
            Row("mif.custom", RelTo((string)mif.GetMethod("GetMonoInstallation", AnyStatic, null, new[] { typeof(string) }, null).Invoke(null, new object[] { "CustomMono" }), fw));
            Row("mif.profile1", RelTo((string)mif.GetMethod("GetProfileDirectory", AnyStatic, null, new[] { typeof(string) }, null).Invoke(null, new object[] { "4.5" }), fw));
            Row("mif.profile2", RelTo((string)mif.GetMethod("GetProfileDirectory", AnyStatic, null, new[] { typeof(string), typeof(string) }, null).Invoke(null, new object[] { "4.5", "MonoBleedingEdge" }), fw));
            Row("mif.profiles", RelTo((string)mif.GetMethod("GetProfilesDirectory", AnyStatic).Invoke(null, new object[] { "MonoBleedingEdge" }), fw));
            Row("mif.etc", RelTo((string)mif.GetMethod("GetEtcDirectory", AnyStatic).Invoke(null, new object[] { "MonoBleedingEdge" }), fw));

            // 2. NetStandardFinder
            var nsf = edAsm.GetType("UnityEditor.Utils.NetStandardFinder");
            Row("nsf.const", nsf.GetField("NetStandardInstallation", AnyStatic).GetRawConstantValue());
            Row("nsf.install", RelTo((string)nsf.GetMethod("GetNetStandardInstallation", AnyStatic).Invoke(null, null), fw));
            Row("nsf.ref", RelTo((string)nsf.GetMethod("GetReferenceDirectory", AnyStatic).Invoke(null, null), fw));
            Row("nsf.compat", Norm((string)nsf.GetMethod("GetCompatShimsDirectory", AnyStatic).Invoke(null, null)));
            Row("nsf.nsCompat", RelTo((string)nsf.GetMethod("GetNetStandardCompatShimsDirectory", AnyStatic).Invoke(null, null), fw));
            Row("nsf.nsExt", RelTo((string)nsf.GetMethod("GetNetStandardExtensionsDirectory", AnyStatic).Invoke(null, null), fw));
            Row("nsf.nsEdExt", RelTo((string)nsf.GetMethod("GetNetStandardEditorExtensionsDirectory", AnyStatic).Invoke(null, null), fw));
            Row("nsf.netfxCompat", RelTo((string)nsf.GetMethod("GetDotNetFrameworkCompatShimsDirectory", AnyStatic).Invoke(null, null), fw));

            // 3. CompilationPipeline.GetSystemAssemblyDirectories
            var nsDirs = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_Standard);
            Row("sysdir.netstandard", string.Join("|", nsDirs.Select(d => RelTo(d, fw))));
            var fxDirs = CompilationPipeline.GetSystemAssemblyDirectories(ApiCompatibilityLevel.NET_Unity_4_8);
            Row("sysdir.net48", string.Join("|", fxDirs.Select(d => RelTo(d, fw))));
        }

        // 4. CommandLineFormatter
        {
            var clf = edAsm.GetType("UnityEditor.Scripting.Compilers.CommandLineFormatter");
            var escQuote = clf.GetMethod("EscapeCharsQuote", AnyStatic);
            var escWin = clf.GetMethod("EscapeCharsWindows", AnyStatic);
            var prepFile = clf.GetMethod("PrepareFileName", AnyStatic);
            Row("clf.quote.plain", escQuote.Invoke(null, new object[] { "abc" }));
            Row("clf.quote.dquote", escQuote.Invoke(null, new object[] { "a\"b" }));
            Row("clf.quote.both", escQuote.Invoke(null, new object[] { "a\"b'c" }));
            Row("clf.win.empty", escWin.Invoke(null, new object[] { "" }));
            Row("clf.win.plain", escWin.Invoke(null, new object[] { "plain123" }));
            Row("clf.win.underscore", escWin.Invoke(null, new object[] { "a_b" }));
            Row("clf.win.space", escWin.Invoke(null, new object[] { "a b" }));
            Row("clf.win.dquote", escWin.Invoke(null, new object[] { "a\"b" }));
            Row("clf.win.ctrl", escWin.Invoke(null, new object[] { "a\x01b" }));
            Row("clf.win.ctrl01", escWin.Invoke(null, new object[] { "a\u0001b" }));
            Row("clf.prep", Norm((string)prepFile.Invoke(null, new object[] { "Assets/Scripts/ScriptCompilationProbe.cs" })));
            var genRsp = clf.GetMethod("GenerateResponseFile", AnyStatic);
            string rspPath = null;
            try
            {
                rspPath = (string)genRsp.Invoke(null, new object[] { new[] { "-define:FOO", null, "-unsafe" } });
                Row("clf.rsp.prefix", rspPath != null && Norm(rspPath).StartsWith("Temp/UnityTempFile-", StringComparison.Ordinal));
                Row("clf.rsp.exists", rspPath != null && File.Exists(rspPath));
                Row("clf.rsp.lines", rspPath != null && File.Exists(rspPath) ? string.Join("|", File.ReadAllLines(rspPath)) : "<missing>");
            }
            finally
            {
                if (!string.IsNullOrEmpty(rspPath) && File.Exists(rspPath))
                    File.Delete(rspPath);
            }
        }

        // 5. ManagedProgram
        {
            var mp = edAsm.GetType("UnityEditor.Scripting.ManagedProgram");
            var getPsi = mp.GetMethod("GetProcessStartInfo", AnyInst);
            bool setupCalled = false;
            var ctor5 = mp.GetConstructor(AnyInst, null, new[] { typeof(string), typeof(string), typeof(string), typeof(string), typeof(Action<ProcessStartInfo>) }, null);
            using (var p1 = (IDisposable)ctor5.Invoke(new object[] { "/fake/mono", "4.5", "/fake/tool.exe", "--arg 1", (Action<ProcessStartInfo>)(si => { setupCalled = true; si.EnvironmentVariables["PROBE_TAG"] = "yes"; }) }))
            {
                var si = (ProcessStartInfo)getPsi.Invoke(p1, null);
                Row("mp.c5.setup", setupCalled);
                Row("mp.c5.file", Norm(si.FileName));
                Row("mp.c5.args", Norm(si.Arguments));
                Row("mp.c5.wdEqProj", string.Equals(Norm(Path.GetFullPath(si.WorkingDirectory)).TrimEnd('/'), projectRoot, StringComparison.Ordinal));
                Row("mp.c5.flags", si.CreateNoWindow + "|" + si.UseShellExecute + "|" + si.RedirectStandardOutput + "|" + si.RedirectStandardError);
                Row("mp.c5.monoPath", Norm(si.EnvironmentVariables["MONO_PATH"]));
                Row("mp.c5.monoCfg", Norm(si.EnvironmentVariables["MONO_CFG_DIR"]));
                Row("mp.c5.tag", si.EnvironmentVariables["PROBE_TAG"]);
            }
            var ctor6 = mp.GetConstructor(AnyInst, null, new[] { typeof(string), typeof(string), typeof(string), typeof(string), typeof(bool), typeof(Action<ProcessStartInfo>) }, null);
            using (var p2 = (IDisposable)ctor6.Invoke(new object[] { "/fake/mono", "4.5", "/fake/tool.exe", "--arg 2", false, null }))
            {
                var si = (ProcessStartInfo)getPsi.Invoke(p2, null);
                Row("mp.c6.noEnv", (!si.EnvironmentVariables.ContainsKey("MONO_PATH")) + "|" + (!si.EnvironmentVariables.ContainsKey("MONO_CFG_DIR")));
            }
        }

        // 6. EditorCompilationInterface output dir & options
        var eci = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.EditorCompilationInterface");
        var ecInst = eci.GetProperty("Instance", AnyStatic).GetValue(null);
        {
            var getOut = eci.GetMethod("GetCompileScriptsOutputDirectory", AnyStatic);
            var setOut = eci.GetMethod("SetCompileScriptsOutputDirectory", AnyStatic);
            var ecGetOut = ecInst.GetType().GetMethod("GetCompileScriptsOutputDirectory", AnyInst);
            string origOut = (string)getOut.Invoke(null, null);
            Row("eci.out.orig", Norm(origOut));
            try
            {
                setOut.Invoke(null, new object[] { "Temp/ProbeScriptOut" });
                Row("eci.out.custom", Norm((string)getOut.Invoke(null, null)));

                setOut.Invoke(null, new object[] { "" });
                Row("eci.out.emptyEcThrows", TryStr(() => (string)ecGetOut.Invoke(ecInst, null)));
                Row("eci.out.emptyEci", (string)getOut.Invoke(null, null));
            }
            finally
            {
                setOut.Invoke(null, new object[] { origOut });
            }

            var psDetProp = typeof(PlayerSettings).GetProperty("UseDeterministicCompilation", AnyStatic);
            bool origDet = (bool)psDetProp.GetValue(null);
            Row("ps.det.default", origDet);

            var getOpts0 = eci.GetMethod("GetAdditionalEditorScriptCompilationOptions", AnyStatic, null, Type.EmptyTypes, null);
            Row("eci.opts0", Convert.ToInt32(getOpts0.Invoke(null, null), CultureInfo.InvariantCulture));

            var getOpts = eci.GetMethod("GetAdditionalEditorScriptCompilationOptions", AnyStatic, null, new[] { typeof(AssembliesType) }, null);
            foreach (var at in new[] { AssembliesType.Editor, AssembliesType.Player, AssembliesType.PlayerWithoutTestAssemblies })
            {
                int val = Convert.ToInt32(getOpts.Invoke(null, new object[] { at }), CultureInfo.InvariantCulture);
                Row("eci.opts." + at, val);
            }

            try
            {
                psDetProp.SetValue(null, false);
                Row("eci.opts.Editor.noDet", Convert.ToInt32(getOpts.Invoke(null, new object[] { AssembliesType.Editor }), CultureInfo.InvariantCulture));
            }
            finally
            {
                psDetProp.SetValue(null, origDet);
            }

            bool origDev = EditorUserBuildSettings.development;
            try
            {
                EditorUserBuildSettings.development = true;
                Row("eci.opts.Player.dev", Convert.ToInt32(getOpts.Invoke(null, new object[] { AssembliesType.Player }), CultureInfo.InvariantCulture));
            }
            finally
            {
                EditorUserBuildSettings.development = origDev;
            }
        }

        // 7. CustomScriptAssemblyData, CustomScriptAssembly, DefineConstraintsHelper, UnityCodeGenHelpers, AssetPath
        {
            var csaDataType = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.CustomScriptAssemblyData");
            var fromJson = csaDataType.GetMethod("FromJson", AnyStatic);
            var csaType = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.CustomScriptAssembly");
            var fromData = csaType.GetMethod("FromCustomScriptAssemblyData", AnyStatic);
            var createCsa = csaType.GetMethod("Create", AnyStatic);
            var isDep = csaType.GetMethod("IsDeprecatedPlatformName", AnyStatic);

            // Valid JSON with renamed LWRP reference & precompiledReferences
            string j1 = "{\"name\":\"SampleAsm\",\"rootNamespace\":\"Sample.NS\",\"references\":[\"Unity.RenderPipelines.Lightweight.Runtime\"],\"includePlatforms\":[\"Editor\"],\"allowUnsafeCode\":true,\"overrideReferences\":true,\"precompiledReferences\":[\"Alpha.dll\",\"Beta.dll\"],\"autoReferenced\":false,\"defineConstraints\":[\"FOO\",\"!BAR\"],\"noEngineReferences\":true}";
            var d1 = fromJson.Invoke(null, new object[] { j1 });
            var c1 = fromData.Invoke(null, new object[] { "Assets/Sample/SampleAsm.asmdef", "0123456789abcdef0123456789abcdef", d1 });
            Row("csa.fromData.name", GetProp(c1, "Name") + "|" + GetProp(c1, "RootNamespace") + "|" + GetProp(c1, "GUID"));
            Row("csa.fromData.paths", GetProp(c1, "FilePath") + "|" + GetProp(c1, "PathPrefix"));
            Row("csa.fromData.refs", string.Join(",", (string[])GetProp(c1, "References")));
            Row("csa.fromData.precomp", string.Join(",", (string[])GetProp(c1, "PrecompiledReferences")));
            Row("csa.fromData.flags", GetProp(c1, "AssemblyFlags").ToString());
            Row("csa.fromData.compatEd", csaType.GetMethod("IsCompatibleWithEditor", AnyInst).Invoke(c1, null));
            Row("csa.fromData.unsafe", ((ScriptCompilerOptions)GetProp(c1, "CompilerOptions")).AllowUnsafeCode);
            Row("csa.fromData.null", fromData.Invoke(null, new object[] { "Assets/X.asmdef", "g", null }) == null);

            // Legacy optionalUnityReferences
            string jLeg = "{\"name\":\"LegTest\",\"optionalUnityReferences\":[\"TestAssemblies\"]}";
            var dLeg = fromJson.Invoke(null, new object[] { jLeg });
            Row("csa.legacy", string.Join(",", (string[])csaDataType.GetField("references").GetValue(dLeg))
                + "|" + string.Join(",", (string[])csaDataType.GetField("precompiledReferences").GetValue(dLeg))
                + "|" + string.Join(",", (string[])csaDataType.GetField("defineConstraints").GetValue(dLeg))
                + "|" + csaDataType.GetField("autoReferenced").GetValue(dLeg)
                + "|" + csaDataType.GetField("overrideReferences").GetValue(dLeg));

            // Validation errors
            Row("csa.err.noName", TryStr(() => { fromJson.Invoke(null, new object[] { "{}" }); return "ok"; }));
            Row("csa.err.bothPlat", TryStr(() => { fromJson.Invoke(null, new object[] { "{\"name\":\"Bad\",\"includePlatforms\":[\"Editor\"],\"excludePlatforms\":[\"Editor\"]}" }); return "ok"; }));
            Row("csa.err.codegen", TryStr(() => { fromJson.Invoke(null, new object[] { "{\"name\":\"Unity.Foo.CodeGen\",\"autoReferenced\":true}" }); return "ok"; }));

            // Create & deprecated platforms
            var cCreated = createCsa.Invoke(null, new object[] { "CreatedAsm", "Assets\\CreatedDir" });
            Row("csa.create", GetProp(cCreated, "Name") + "|" + GetProp(cCreated, "RootNamespace") + "|" + GetProp(cCreated, "FilePath") + "|" + GetProp(cCreated, "PathPrefix") + "|" + GetProp(cCreated, "AutoReferenced") + "|" + GetProp(cCreated, "AssemblyFlags"));
            Row("csa.dep", isDep.Invoke(null, new object[] { "Stadia" }) + "|" + isDep.Invoke(null, new object[] { "Bratwurst" }) + "|" + isDep.Invoke(null, new object[] { "Editor" }));
            var getByBt = csaType.GetMethod("GetPlatformFromBuildTarget", AnyStatic);
            foreach (var bt in new[] { BuildTarget.NoTarget, BuildTarget.StandaloneWindows, BuildTarget.StandaloneWindows64, BuildTarget.StandaloneOSX, BuildTarget.StandaloneLinux64, BuildTarget.Android, BuildTarget.iOS, BuildTarget.WebGL, BuildTarget.WSAPlayer, BuildTarget.tvOS })
            {
                Row("csa.plat." + bt, TryStr(() =>
                {
                    var pl = getByBt.Invoke(null, new object[] { bt });
                    return GetProp(pl, "Name") + "|" + GetProp(pl, "DisplayName") + "|" + GetProp(pl, "HasSubTarget") + "|" + GetProp(pl, "SubTarget");
                }));
            }
            var platforms = ((IEnumerable)csaType.GetProperty("Platforms", AnyStatic).GetValue(null)).Cast<object>().ToList();
            var basePlatforms = platforms.Where(pl => !(bool)GetProp(pl, "HasSubTarget")).ToList();
            Row("csa.platforms.baseCount", basePlatforms.Count);
            Row("csa.platforms.base", string.Join(";", basePlatforms.Select(pl =>
                GetProp(pl, "Name") + "|" + GetProp(pl, "DisplayName") + "|" + GetProp(pl, "BuildTarget") + "|" + GetProp(pl, "HasSubTarget") + "|" + GetProp(pl, "SubTarget"))));
            string hostServerName = Application.platform == RuntimePlatform.OSXEditor ? "macOSStandaloneServer"
                : Application.platform == RuntimePlatform.LinuxEditor ? "LinuxStandalone64Server"
                : "WindowsStandalone64Server";
            var hostServer = platforms.FirstOrDefault(pl => (string)GetProp(pl, "Name") == hostServerName);
            Row("csa.platforms.hostServer", hostServer == null ? "<missing>" : (GetProp(hostServer, "HasSubTarget") + "|" + GetProp(hostServer, "SubTarget")));

            // DefineConstraintsHelper
            var dch = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.DefineConstraintsHelper");
            var isCompat = dch.GetMethod("IsDefineConstraintsCompatible", AnyStatic);
            var isValid = dch.GetMethod("IsDefineConstraintValid", AnyStatic);
            var getStatus = dch.GetMethod("GetDefineConstraintCompatibility", AnyStatic);
            Row("dch.compat", isCompat.Invoke(null, new object[] { new[] { "A" }, new[] { "A", "!B", "C || A" } })
                + "|" + isCompat.Invoke(null, new object[] { new[] { "A", "B" }, new[] { "A", "!B" } })
                + "|" + isCompat.Invoke(null, new object[] { Array.Empty<string>(), new[] { "!A" } }));
            Row("dch.valid", isValid.Invoke(null, new object[] { "FOO_1" })
                + "|" + isValid.Invoke(null, new object[] { "!FOO || BAR" })
                + "|" + isValid.Invoke(null, new object[] { "" })
                + "|" + isValid.Invoke(null, new object[] { "!" })
                + "|" + isValid.Invoke(null, new object[] { "A && B" }));
            Row("dch.status", getStatus.Invoke(null, new object[] { new[] { "A" }, "A" })
                + "|" + getStatus.Invoke(null, new object[] { new[] { "A" }, "!A" })
                + "|" + getStatus.Invoke(null, new object[] { new[] { "A" }, "A && B" }));

            // UnityCodeGenHelpers
            var cg = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.UnityCodeGenHelpers");
            var isCg = cg.GetMethod("IsCodeGen", AnyStatic);
            var isCgTest = cg.GetMethod("IsCodeGenTest", AnyStatic);
            Row("cg.vals", isCg.Invoke(null, new object[] { "Unity.Foo.CodeGen.dll" })
                + "|" + isCg.Invoke(null, new object[] { "Unity.Foo.Compiler" })
                + "|" + isCg.Invoke(null, new object[] { "MyGame.CodeGen" })
                + "|" + isCgTest.Invoke(null, new object[] { "Unity.Foo.CodeGen.Tests.dll" })
                + "|" + isCgTest.Invoke(null, new object[] { "Unity.Foo.Compiler.Tests" }));

            // AssetPath
            var ap = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.AssetPath");
            Row("ap.cmp", ap.GetMethod("ComparePaths", AnyStatic).Invoke(null, new object[] { "Assets\\Foo/Bar.cs", "assets/foo\\bar.cs" })
                + "|" + ap.GetMethod("GetAssemblyNameWithoutExtension", AnyStatic).Invoke(null, new object[] { "Library/ScriptAssemblies/My.Asm.dll" })
                + "|" + ap.GetMethod("GetAssemblyNameWithoutExtension", AnyStatic).Invoke(null, new object[] { "My.Asm" }));
            Row("ap.null.getName", TryStr(() => (string)ap.GetMethod("GetAssemblyNameWithoutExtension", AnyStatic).Invoke(null, new object[] { null }) ?? "<null>").Split(':')[1]);
        }

        // 8. EditorCompilation.FindCustomScriptAssemblyFromScriptPath & TryFind* & Find*
        {
            var ecType = ecInst.GetType();
            var findFromPath = ecType.GetMethod("FindCustomScriptAssemblyFromScriptPath", AnyInst);
            var tryFromPath = ecType.GetMethod("TryFindCustomScriptAssemblyFromScriptPath", AnyInst);
            var tryFromName = ecType.GetMethod("TryFindCustomScriptAssemblyFromAssemblyName", AnyInst);
            var findFromName = ecType.GetMethod("FindCustomScriptAssemblyFromAssemblyName", AnyInst);
            var tryFromRef = ecType.GetMethod("TryFindCustomScriptAssemblyFromAssemblyReference", AnyInst);
            var findFromRef = ecType.GetMethod("FindCustomScriptAssemblyFromAssemblyReference", AnyInst);

            string DescribeCsa(object csa)
            {
                if (csa == null) return "<null>";
                return GetProp(csa, "Name")
                    + "|" + (GetProp(csa, "RootNamespace") ?? "<null>")
                    + "|" + Norm((string)GetProp(csa, "FilePath"))
                    + "|" + Norm((string)GetProp(csa, "PathPrefix"))
                    + "|" + GetProp(csa, "AssemblyFlags")
                    + "|" + GetProp(csa, "OverrideReferences")
                    + "|" + GetProp(csa, "AutoReferenced")
                    + "|" + GetProp(csa, "NoEngineReferences")
                    + "|" + GetProp(csa, "IsPredefined")
                    + "|" + (((string[])GetProp(csa, "PrecompiledReferences"))?.Length ?? -1)
                    + "|" + string.Join(",", (string[])GetProp(csa, "References") ?? Array.Empty<string>())
                    + "|" + ((ScriptCompilerOptions)GetProp(csa, "CompilerOptions")).AllowUnsafeCode
                    + "|" + (!string.IsNullOrEmpty((string)GetProp(csa, "GUID")));
            }

            string DescribeAddPrefixes(object csa)
            {
                if (csa == null) return "<nullCsa>";
                var arr = (string[])GetProp(csa, "AdditionalPrefixes");
                if (arr == null) return "<null>";
                return arr.Length + ":" + string.Join(",", arr.Select(Norm).OrderBy(x => x, StringComparer.Ordinal));
            }

            var edCsa = findFromPath.Invoke(ecInst, new object[] { "Assets/EditorAsm/EditorAsmMarker.cs" });
            var rtCsa = findFromPath.Invoke(ecInst, new object[] { "Assets/RuntimeAsm/RuntimeAsmMarker.cs" });
            Row("ec.find.editor", DescribeCsa(edCsa));
            Row("ec.find.runtime", DescribeCsa(rtCsa));
            Row("ec.find.consumer", DescribeCsa(findFromPath.Invoke(ecInst, new object[] { "Assets/ConsumerAsm/ConsumerAsmMarker.cs" })));
            Row("ec.addPrefixes.editor", DescribeAddPrefixes(edCsa));
            Row("ec.addPrefixes.runtime", DescribeAddPrefixes(rtCsa));
            var refByNameCsa = findFromPath.Invoke(ecInst, new object[] { "Assets/RefByNameAsm/RefByNameMarker.cs" });
            var refByGuidCsa = findFromPath.Invoke(ecInst, new object[] { "Assets/RefByGuidAsm/RefByGuidMarker.cs" });
            Row("ec.find.refByName", refByNameCsa == null ? "<null>" : GetProp(refByNameCsa, "Name") + "|" + DescribeAddPrefixes(refByNameCsa));
            Row("ec.find.refByGuid", refByGuidCsa == null ? "<null>" : GetProp(refByGuidCsa, "Name") + "|" + DescribeAddPrefixes(refByGuidCsa));
            var predef = findFromPath.Invoke(ecInst, new object[] { "Assets/Scripts/ScriptCompilationProbe.cs" });
            Row("ec.find.predef", predef == null ? "<null>" : (GetProp(predef, "Name") + "|" + GetProp(predef, "IsPredefined") + "|" + GetProp(predef, "AssemblyFlags")));
            string absRuntime = Path.Combine(projectRoot, "Assets/RuntimeAsm/RuntimeAsmMarker.cs");
            var absRes = findFromPath.Invoke(ecInst, new object[] { absRuntime });
            Row("ec.find.abs", absRes == null ? "<null>" : GetProp(absRes, "Name"));
            var missingRes = findFromPath.Invoke(ecInst, new object[] { "Assets/NoSuchFolder/Missing.cs" });
            Row("ec.find.missing", missingRes == null ? "<null>" : (GetProp(missingRes, "Name") + "|" + GetProp(missingRes, "IsPredefined")));
            var edPredef = findFromPath.Invoke(ecInst, new object[] { "Assets/Editor/FakeEd.cs" });
            Row("ec.find.edPredef", edPredef == null ? "<null>" : (GetProp(edPredef, "Name") + "|" + GetProp(edPredef, "IsPredefined")));
            var fpPredef = findFromPath.Invoke(ecInst, new object[] { "Assets/Plugins/FakeFp.cs" });
            Row("ec.find.fpPredef", fpPredef == null ? "<null>" : (GetProp(fpPredef, "Name") + "|" + GetProp(fpPredef, "IsPredefined")));
            var fpEdPredef = findFromPath.Invoke(ecInst, new object[] { "Assets/Plugins/Editor/FakeFpEd.cs" });
            Row("ec.find.fpEdPredef", fpEdPredef == null ? "<null>" : (GetProp(fpEdPredef, "Name") + "|" + GetProp(fpEdPredef, "IsPredefined")));
            var unkPkg = findFromPath.Invoke(ecInst, new object[] { "Packages/com.unknown/Foo.cs" });
            Row("ec.find.unkPkg", unkPkg == null ? "<null>" : GetProp(unkPkg, "Name"));

            foreach (var pair in new[] {
                ("editor", "Assets/EditorAsm/EditorAsmMarker.cs"),
                ("runtime", "Assets/RuntimeAsm/RuntimeAsmMarker.cs"),
                ("refByName", "Assets/RefByNameAsm/RefByNameMarker.cs"),
                ("refByGuid", "Assets/RefByGuidAsm/RefByGuidMarker.cs"),
                ("predef", "Assets/Scripts/ScriptCompilationProbe.cs"),
                ("missing", "Assets/NoSuchFolder/Missing.cs") })
            {
                var args = new object[] { pair.Item2, null };
                bool ok = (bool)tryFromPath.Invoke(ecInst, args);
                Row("ec.tryPath." + pair.Item1, ok + "|" + (args[1] == null ? "<null>" : GetProp(args[1], "Name")));
            }

            var rtGuid = AssetDatabase.AssetPathToGUID("Assets/RuntimeAsm/ProbeRuntimeAsm.asmdef");
            foreach (var pair in new[] {
                ("name", "ProbeRuntimeAsm"),
                ("dll", "ProbeRuntimeAsm.dll"),
                ("missing", "NoSuchAsm") })
            {
                var args = new object[] { pair.Item2, null };
                bool ok = (bool)tryFromName.Invoke(ecInst, args);
                Row("ec.tryName." + pair.Item1, ok + "|" + (args[1] == null ? "<null>" : GetProp(args[1], "Name")));
            }
            Row("ec.findName.ok", GetProp(findFromName.Invoke(ecInst, new object[] { "ProbeRuntimeAsm" }), "Name"));
            Row("ec.findName.miss", TryStr(() =>
            {
                findFromName.Invoke(ecInst, new object[] { "NoSuchAsm" });
                return "ok";
            }).Split(new[] { " Assembly names:" }, StringSplitOptions.None)[0]);

            foreach (var pair in new[] {
                ("name", "ProbeRuntimeAsm"),
                ("guid", "GUID:" + rtGuid),
                ("badGuid", "GUID:00000000000000000000000000000000") })
            {
                var args = new object[] { pair.Item2, null };
                bool ok = (bool)tryFromRef.Invoke(ecInst, args);
                Row("ec.tryRef." + pair.Item1, ok + "|" + (args[1] == null ? "<null>" : GetProp(args[1], "Name")));
            }
            Row("ec.findRef.ok", GetProp(findFromRef.Invoke(ecInst, new object[] { "ProbeRuntimeAsm" }), "Name"));
            Row("ec.findRef.guid", GetProp(findFromRef.Invoke(ecInst, new object[] { "GUID:" + rtGuid }), "Name"));
            Row("ec.findRef.miss", TryStr(() => { findFromRef.Invoke(ecInst, new object[] { "GUID:00000000000000000000000000000000" }); return "ok"; }));

            // Null-arg checks (exception type only: Mono vs CoreCLR NRE message differs by trailing period)
            Row("ec.null.tryName", TryStr(() => { var args = new object[] { null, null }; return tryFromName.Invoke(ecInst, args).ToString(); }).Split(':')[1]);
            Row("ec.null.findPath", TryStr(() => { var r = findFromPath.Invoke(ecInst, new object[] { null }); return r == null ? "<null>" : GetProp(r, "Name").ToString(); }).Split(':')[1]);
        }

        // 9. CompilationPipeline.GetScriptAssemblies, GetAssemblies, ToAssemblies, ScriptAssembly.GetResponseFiles
        {
            var iEdComp = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.IEditorCompilation");
            var optsType = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.EditorScriptCompilationOptions");
            var saType = edAsm.GetType("UnityEditor.Scripting.ScriptCompilation.ScriptAssembly");
            var getSaByType = typeof(CompilationPipeline).GetMethod("GetScriptAssemblies", AnyStatic, null, new[] { iEdComp, typeof(AssembliesType), typeof(string[]) }, null);
            var getSaByOpts = typeof(CompilationPipeline).GetMethod("GetScriptAssemblies", AnyStatic, null, new[] { iEdComp, optsType, typeof(string[]) }, null);
            var getAsmInternal = typeof(CompilationPipeline).GetMethod("GetAssemblies", AnyStatic, null, new[] { ecInst.GetType(), typeof(AssembliesType), typeof(string[]) }, null);
            var toAsm = typeof(CompilationPipeline).GetMethod("ToAssemblies", AnyStatic, null, new[] { saType.MakeArrayType() }, null);

            var edSas = (Array)getSaByType.Invoke(null, new object[] { ecInst, AssembliesType.Editor, null });
            var edMap = new Dictionary<string, object>(StringComparer.Ordinal);
            foreach (var sa in edSas) edMap[(string)GetProp(sa, "Filename")] = sa;

            foreach (var fn in new[] { "ProbeEditorAsm.dll", "ProbeRuntimeAsm.dll", "ProbeConsumerAsm.dll", "Assembly-CSharp.dll" })
            {
                bool found = edMap.TryGetValue(fn, out var sa);
                Row("cp.sa.ed." + fn, found ? (
                    Norm((string)GetProp(sa, "FullPath"))
                    + "|" + Norm((string)GetProp(sa, "OriginPath"))
                    + "|" + Norm((string)GetProp(sa, "AsmDefPath"))
                    + "|" + (GetProp(sa, "RootNamespace") ?? "<null>")
                    + "|" + GetProp(sa, "Flags")
                    + "|" + ((ScriptCompilerOptions)GetProp(sa, "CompilerOptions")).AllowUnsafeCode
                    + "|" + string.Join(",", ((Array)GetProp(sa, "ScriptAssemblyReferences")).Cast<object>().Select(r => (string)GetProp(r, "Filename")).Where(x => x.StartsWith("Probe", StringComparison.Ordinal)).OrderBy(x => x, StringComparer.Ordinal)))
                    : "<missing>");
            }

            // ScriptAssembly.FullPath with trailing slash
            var saTrailing = Activator.CreateInstance(saType);
            SetProp(saTrailing, "OutputDirectory", "Temp/Out/");
            SetProp(saTrailing, "Filename", "A.dll");
            Row("sa.fullPath.trailing", Norm((string)GetProp(saTrailing, "FullPath")));

            // Consumer GetAllReferences & AllRecursiveScripAssemblyReferencesIncludingSelf
            if (edMap.TryGetValue("ProbeConsumerAsm.dll", out var consSa))
            {
                var allRefs = (string[])saType.GetMethod("GetAllReferences", AnyInst).Invoke(consSa, null);
                Row("cp.sa.cons.hasRtRef", allRefs.Any(r => Norm(r).EndsWith("/ProbeRuntimeAsm.dll", StringComparison.Ordinal)));
                var rec = ((IEnumerable)saType.GetMethod("AllRecursiveScripAssemblyReferencesIncludingSelf", AnyInst).Invoke(consSa, null))
                    .Cast<object>().Select(x => (string)GetProp(x, "Filename")).OrderBy(x => x, StringComparer.Ordinal);
                Row("cp.sa.cons.recursive", string.Join(",", rec));
            }

            // extraScriptingDefines filtering (ProbeRuntimeAsm has defineConstraints: ["!PROBE_EXCLUDED"])
            var saExcl = (Array)getSaByType.Invoke(null, new object[] { ecInst, AssembliesType.Editor, new[] { "PROBE_EXCLUDED", "PROBE_EXTRA_DEF" } });
            var exclMap = new Dictionary<string, object>(StringComparer.Ordinal);
            foreach (var sa in saExcl) exclMap[(string)GetProp(sa, "Filename")] = sa;
            bool edHasExtra = exclMap.TryGetValue("ProbeEditorAsm.dll", out var edExclSa)
                && ((string[])GetProp(edExclSa, "Defines")).Contains("PROBE_EXTRA_DEF");
            Row("cp.sa.extra.excl", exclMap.ContainsKey("ProbeEditorAsm.dll")
                + "|" + exclMap.ContainsKey("ProbeRuntimeAsm.dll")
                + "|" + exclMap.ContainsKey("ProbeConsumerAsm.dll")
                + "|" + edHasExtra);

            // EditorCompilation.GetAllEditorScriptAssemblies (both 1-arg and 2-arg with defines)
            var getAllEd = ecInst.GetType().GetMethod("GetAllEditorScriptAssemblies", AnyInst, null, new[] { optsType }, null);
            var allEdSas = ((Array)getAllEd.Invoke(ecInst, new object[] { Enum.ToObject(optsType, 0) })).Cast<object>().ToDictionary(s => (string)GetProp(s, "Filename"), StringComparer.Ordinal);
            if (allEdSas.TryGetValue("ProbeEditorAsm.dll", out var allEdProbe))
            {
                var defs = (string[])GetProp(allEdProbe, "Defines");
                Row("ec.allEd.editor", Norm((string)GetProp(allEdProbe, "OutputDirectory"))
                    + "|" + GetProp(allEdProbe, "Flags")
                    + "|" + defs.Contains("UNITY_EDITOR_ONLY_COMPILATION"));
            }
            var getAllEd2 = ecInst.GetType().GetMethod("GetAllEditorScriptAssemblies", AnyInst, null, new[] { optsType, typeof(string[]) }, null);
            var allEdExclSas = ((Array)getAllEd2.Invoke(ecInst, new object[] { Enum.ToObject(optsType, 0), new[] { "PROBE_EXCLUDED", "PROBE_EXTRA_DEF" } })).Cast<object>().ToDictionary(s => (string)GetProp(s, "Filename"), StringComparer.Ordinal);
            bool allEdHasExtra = allEdExclSas.TryGetValue("ProbeEditorAsm.dll", out var allEdExtraProbe)
                && ((string[])GetProp(allEdExtraProbe, "Defines")).Contains("PROBE_EXTRA_DEF");
            Row("ec.allEd.extra", allEdExclSas.ContainsKey("ProbeEditorAsm.dll")
                + "|" + allEdExclSas.ContainsKey("ProbeRuntimeAsm.dll")
                + "|" + allEdExclSas.ContainsKey("ProbeConsumerAsm.dll")
                + "|" + allEdHasExtra);

            // Options overload (BuildingForEditor vs BuildingEmpty)
            var optEd = Enum.ToObject(optsType, 2); // BuildingForEditor
            var optPl = Enum.ToObject(optsType, 0); // BuildingEmpty
            var saOptEd = ((Array)getSaByOpts.Invoke(null, new object[] { ecInst, optEd, null })).Cast<object>().Select(s => (string)GetProp(s, "Filename")).ToHashSet(StringComparer.Ordinal);
            var saOptPl = ((Array)getSaByOpts.Invoke(null, new object[] { ecInst, optPl, null })).Cast<object>().Select(s => (string)GetProp(s, "Filename")).ToHashSet(StringComparer.Ordinal);
            Row("cp.sa.opts.ed", saOptEd.Contains("ProbeEditorAsm.dll") + "|" + saOptEd.Contains("ProbeRuntimeAsm.dll") + "|" + saOptEd.Contains("ProbeConsumerAsm.dll"));
            Row("cp.sa.opts.pl", saOptPl.Contains("ProbeEditorAsm.dll") + "|" + saOptPl.Contains("ProbeRuntimeAsm.dll") + "|" + saOptPl.Contains("ProbeConsumerAsm.dll"));

            var plSas = ((Array)getSaByType.Invoke(null, new object[] { ecInst, AssembliesType.Player, null })).Cast<object>().Select(s => (string)GetProp(s, "Filename")).ToHashSet(StringComparer.Ordinal);
            Row("cp.sa.player", plSas.Contains("ProbeEditorAsm.dll") + "|" + plSas.Contains("ProbeRuntimeAsm.dll") + "|" + plSas.Contains("ProbeConsumerAsm.dll"));

            // Internal GetAssemblies vs public GetAssemblies agreement
            var pubEd = CompilationPipeline.GetAssemblies(AssembliesType.Editor).ToDictionary(a => a.name, StringComparer.Ordinal);
            var intEd = ((UnityEditor.Compilation.Assembly[])getAsmInternal.Invoke(null, new object[] { ecInst, AssembliesType.Editor, null })).ToDictionary(a => a.name, StringComparer.Ordinal);
            Row("cp.getAsm.ed.eq",
                (pubEd["ProbeRuntimeAsm"].outputPath == intEd["ProbeRuntimeAsm"].outputPath)
                + "|" + (pubEd["ProbeRuntimeAsm"].flags == intEd["ProbeRuntimeAsm"].flags)
                + "|" + (pubEd["ProbeRuntimeAsm"].compilerOptions.CodeOptimization == intEd["ProbeRuntimeAsm"].compilerOptions.CodeOptimization)
                + "|" + (pubEd["ProbeEditorAsm"].compilerOptions.AllowUnsafeCode == intEd["ProbeEditorAsm"].compilerOptions.AllowUnsafeCode));

            bool origDev2 = EditorUserBuildSettings.development;
            try
            {
                EditorUserBuildSettings.development = true;
                var pubPlDev = CompilationPipeline.GetAssemblies(AssembliesType.Player).First(a => a.name == "ProbeRuntimeAsm");
                var intPlDev = ((UnityEditor.Compilation.Assembly[])getAsmInternal.Invoke(null, new object[] { ecInst, AssembliesType.Player, null })).First(a => a.name == "ProbeRuntimeAsm");
                Row("cp.getAsm.player.dev", pubPlDev.compilerOptions.CodeOptimization + "|" + intPlDev.compilerOptions.CodeOptimization);
            }
            finally
            {
                EditorUserBuildSettings.development = origDev2;
            }

            var setOut2 = eci.GetMethod("SetCompileScriptsOutputDirectory", AnyStatic);
            var getOut2 = eci.GetMethod("GetCompileScriptsOutputDirectory", AnyStatic);
            string origOut2 = (string)getOut2.Invoke(null, null);
            try
            {
                setOut2.Invoke(null, new object[] { "Temp/CustomAsmOut" });
                var pubCustom = CompilationPipeline.GetAssemblies(AssembliesType.Editor).First(a => a.name == "ProbeRuntimeAsm");
                var intCustom = ((UnityEditor.Compilation.Assembly[])getAsmInternal.Invoke(null, new object[] { ecInst, AssembliesType.Editor, null })).First(a => a.name == "ProbeRuntimeAsm");
                Row("cp.getAsm.customOut", Norm(pubCustom.outputPath) + "|" + Norm(intCustom.outputPath));
            }
            finally
            {
                setOut2.Invoke(null, new object[] { origOut2 });
            }

            // ScriptAssembly.GetResponseFiles (folder csc.rsp, Assets/csc.rsp, Assets/mcs.rsp)
            var getRspFiles = saType.GetMethod("GetResponseFiles", AnyInst);
            var saRt = Activator.CreateInstance(saType);
            SetProp(saRt, "OriginPath", "Assets/RuntimeAsm/");
            var saEmpty = Activator.CreateInstance(saType);
            SetProp(saEmpty, "OriginPath", "");
            string rootCsc = Path.Combine(projectRoot, "Assets", "csc.rsp");
            string rootMcs = Path.Combine(projectRoot, "Assets", "mcs.rsp");
            string ownCsc = Path.Combine(projectRoot, "Assets", "RuntimeAsm", "csc.rsp");
            string RelRsp(string[] arr) => string.Join(",", arr.Select(p => RelTo(p, projectRoot)));
            try
            {
                Row("rsp.none", RelRsp((string[])getRspFiles.Invoke(saRt, null)));
                File.WriteAllText(rootMcs, "-define:MCS_TEST\n");
                Row("rsp.fallbackMcs", RelRsp((string[])getRspFiles.Invoke(saRt, null)));
                File.WriteAllText(rootCsc, "-define:CSC_TEST\n");
                Row("rsp.fallbackCsc", RelRsp((string[])getRspFiles.Invoke(saRt, null)));
                Row("rsp.emptyOrigin", RelRsp((string[])getRspFiles.Invoke(saEmpty, null)));
                File.WriteAllText(ownCsc, "-define:OWN_TEST\n");
                Row("rsp.ownCsc", RelRsp((string[])getRspFiles.Invoke(saRt, null)));
            }
            finally
            {
                if (File.Exists(ownCsc)) File.Delete(ownCsc);
                if (File.Exists(rootCsc)) File.Delete(rootCsc);
                if (File.Exists(rootMcs)) File.Delete(rootMcs);
            }

            // ToAssemblies round-trip
            var converted = (UnityEditor.Compilation.Assembly[])toAsm.Invoke(null, new object[] { edSas });
            var convMap = converted.ToDictionary(a => a.name, StringComparer.Ordinal);
            foreach (var nm in new[] { "ProbeEditorAsm", "ProbeRuntimeAsm", "ProbeConsumerAsm" })
            {
                bool found = convMap.TryGetValue(nm, out var a);
                Row("cp.toAsm." + nm, found ? (
                    Norm(a.outputPath)
                    + "|" + (a.rootNamespace ?? "<null>")
                    + "|" + a.flags
                    + "|" + a.compilerOptions.AllowUnsafeCode
                    + "|" + string.Join(",", a.assemblyReferences.Select(r => r.name).OrderBy(x => x, StringComparer.Ordinal))
                    + "|" + string.Join(",", a.sourceFiles.Select(Norm).OrderBy(x => x, StringComparer.Ordinal)))
                    : "<missing>");
            }
        }
    }
#endif
}
