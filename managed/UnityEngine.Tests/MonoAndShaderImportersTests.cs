using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class MonoImporterPluginBehaviourA : MonoBehaviour { }
    public sealed class MonoImporterPluginBehaviourB : MonoBehaviour { }
    [DefaultExecutionOrder(100)]
    public sealed class MonoImporterAttrOrderedBehaviour : MonoBehaviour { }

    /// <summary>MonoImporter (SetExecutionOrder, default references, icon) and ShaderImporter
    /// (GetShader, default/non-modifiable textures), measured against Unity 6000.0.71f1
    /// (tests/projects/monoshaderimporters).</summary>
    [Collection("EditorState")]
    public sealed class MonoAndShaderImportersTests : IDisposable
    {

        const string ScriptGuid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const string ScriptPath = "Assets/Scripts/Sample.cs";
        const string ShaderGuid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        const string ShaderPath = "Assets/Shaders/Blank.shader";
        const string TexAGuid = "cccccccccccccccccccccccccccccccc";
        const string TexAPath = "Assets/Textures/TexA.png";
        const string TexBGuid = "dddddddddddddddddddddddddddddddd";
        const string TexBPath = "Assets/Textures/TexB.png";
        const string MatGuid = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        const string MatPath = "Assets/Materials/Mat.mat";
        const string BuiltinExtraGuid = "0000000000000000f000000000000000";
        const string BuiltinDefaultGuid = "0000000000000000e000000000000000";

        const string SampleMonoMeta =
            "fileFormatVersion: 2\n" +
            "guid: " + ScriptGuid + "\n" +
            "MonoImporter:\n" +
            "  externalObjects: {}\n" +
            "  serializedVersion: 2\n" +
            "  defaultReferences: []\n" +
            "  executionOrder: 0\n" +
            "  icon: {instanceID: 0}\n" +
            "  userData: \n" +
            "  assetBundleName: \n" +
            "  assetBundleVariant: \n";

        const string SampleShaderMeta =
            "fileFormatVersion: 2\n" +
            "guid: " + ShaderGuid + "\n" +
            "ShaderImporter:\n" +
            "  externalObjects: {}\n" +
            "  defaultTextures: []\n" +
            "  nonModifiableTextures: []\n" +
            "  preprocessorOverride: 0\n" +
            "  userData: \n" +
            "  assetBundleName: \n" +
            "  assetBundleVariant: \n";

        readonly List<Object> m_Objects = new List<Object>();
        readonly List<string> m_AdoptedGuids = new List<string>();
        readonly IDisposable m_Listing;
        readonly string m_PrevProject;
        readonly string m_TempRoot;

        public MonoAndShaderImportersTests()
        {
            m_TempRoot = Path.Combine(Path.GetTempPath(), "unbound-monoshader-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Scripts"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Shaders"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Textures"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Materials"));
            m_PrevProject = ProjectInfo.ProjectPath;
            ProjectInfo.ProjectPath = m_TempRoot;
            AssetDatabase.SetRootsForTests(("Assets", true));
            m_Listing = AssetDatabase.ListForTests($$"""
                [
                  {"guid":"00000000000000001000000000000000","path":"Assets","kind":"folder","importer":"DefaultImporter","labels":[]},
                  {"guid":"{{ScriptGuid}}","path":"{{ScriptPath}}","kind":"script","importer":"MonoImporter","labels":[]},
                  {"guid":"{{ShaderGuid}}","path":"{{ShaderPath}}","kind":"shader","importer":"ShaderImporter","labels":[]},
                  {"guid":"{{TexAGuid}}","path":"{{TexAPath}}","kind":"texture","importer":"TextureImporter","labels":[]},
                  {"guid":"{{TexBGuid}}","path":"{{TexBPath}}","kind":"texture","importer":"TextureImporter","labels":[]},
                  {"guid":"{{MatGuid}}","path":"{{MatPath}}","kind":"material","importer":"NativeFormatImporter","labels":[]}
                ]
                """);
        }

        public void Dispose()
        {
            foreach (var guid in m_AdoptedGuids)
                AssetDatabaseRuntime.Invalidate(guid);
            AssetImporter.Evict(ScriptPath);
            AssetImporter.Evict(ShaderPath);
            GameDomain.SetExecutionOrders(null);
            ScriptMessages.SetExecutionOrder(typeof(MonoImporterPluginBehaviourA), 0);
            ScriptMessages.SetExecutionOrder(typeof(MonoImporterPluginBehaviourB), 0);
            ScriptMessages.SetExecutionOrder(typeof(MonoImporterAttrOrderedBehaviour), 0);
            foreach (var obj in m_Objects)
                if (obj != null) Object.DestroyImmediate(obj, true);
            m_Listing.Dispose();
            AssetDatabase.SetRootsForTests(null);
            ProjectInfo.ProjectPath = m_PrevProject;
            try { Directory.Delete(m_TempRoot, true); } catch { }
        }

        T Track<T>(T obj) where T : Object
        {
            m_Objects.Add(obj);
            return obj;
        }

        void Adopt(string guid, string path, Object obj, long fileId, bool nativeAsset = false)
        {
            obj.m_InNativeFile = nativeAsset;
            AssetDatabaseRuntime.Adopt(guid, path, obj, fileId);
            m_AdoptedGuids.Add(guid);
        }

        MonoImporter CreateMonoImporter(string metaText = SampleMonoMeta)
        {
            var scriptFile = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs");
            File.WriteAllText(scriptFile, "public class Sample {}\n");
            File.WriteAllText(scriptFile + ".meta", metaText);
            var body = UnityYamlText.ParseTopLevel(metaText).Get("MonoImporter").ToNode();
            return Track((MonoImporter)AssetImporter.FromMeta(ScriptPath, ScriptGuid, "MonoImporter", body));
        }

        ShaderImporter CreateShaderImporter(string metaText = SampleShaderMeta)
        {
            var shaderFile = Path.Combine(m_TempRoot, "Assets", "Shaders", "Blank.shader");
            File.WriteAllText(shaderFile, "Shader \"UnboundTest/Blank\" { SubShader { Pass {} } }\n");
            File.WriteAllText(shaderFile + ".meta", metaText);
            var body = UnityYamlText.ParseTopLevel(metaText).Get("ShaderImporter").ToNode();
            return Track((ShaderImporter)AssetImporter.FromMeta(ShaderPath, ShaderGuid, "ShaderImporter", body));
        }

        sealed class LogCapture : ILogHandler
        {
            internal readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogException(Exception exception, Object context) => Entries.Add((LogType.Exception, exception.Message));
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args)));
        }

        [Fact]
        public void SetExecutionOrderWrapsInt16PersistsStagedEditsAndResolvesHeldScript()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            Assert.Throws<ArgumentNullException>(() => MonoImporter.SetExecutionOrder(null, 10));

            var importer = CreateMonoImporter();
            var script = Track(new MonoScript(Array.Empty<byte>(), "Sample", ScriptGuid));
            Adopt(ScriptGuid, ScriptPath, script, 11500000);
            var icon = Track(new Texture2D(2, 2) { name = "TexA" });
            Adopt(TexAGuid, TexAPath, icon, 2800000);

            using (AssetImporter.Importing(ScriptPath, importer))
            {
                // Stage an unsaved icon edit on the MonoImporter before SetExecutionOrder.
                // Measured in Unity 6000.0.71f1 (mono.order.stagedEdits): SetExecutionOrder saves
                // the MonoImporter settings (including staged icon/defaultReferences) and reimports.
                importer.SetIcon(icon);
                Assert.True(EditorUtility.IsDirty(importer));

                // Signed 16-bit wraparound measured on Unity 6000.0.71f1: 50000 -> -15536, -50000 -> 15536.
                MonoImporter.SetExecutionOrder(script, 50000);
                Assert.Equal(-15536, MonoImporter.GetExecutionOrder(script));

                var metaPath = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs.meta");
                var afterOrder = File.ReadAllText(metaPath);
                Assert.Contains("executionOrder: -15536", afterOrder);
                Assert.Contains($"icon: {{fileID: 2800000, guid: {TexAGuid}, type: 3}}", afterOrder);

                // Script reference held across Invalidate (as after SaveAndReimport) still resolves via m_Guid.
                AssetDatabaseRuntime.Invalidate(ScriptGuid);
                MonoImporter.SetExecutionOrder(script, -50000);
                Assert.Equal(15536, MonoImporter.GetExecutionOrder(script));
                Assert.Contains("executionOrder: 15536", File.ReadAllText(metaPath));

                // External .meta reload via ReadSettings wraps Int16 and syncs GameDomain so GetExecutionOrder updates.
                var editedMeta = File.ReadAllText(metaPath).Replace("executionOrder: 15536", "executionOrder: 40000");
                importer.ReadSettings(UnityYamlText.ParseTopLevel(editedMeta).Get("MonoImporter").ToNode());
                Assert.Equal(unchecked((short)40000), MonoImporter.GetExecutionOrder(script));

                // Resetting back to 0 overrides the prior non-zero order.
                MonoImporter.SetExecutionOrder(script, 0);
                Assert.Equal(0, MonoImporter.GetExecutionOrder(script));
                Assert.Contains("executionOrder: 0", File.ReadAllText(metaPath));
            }
        }

        [Fact]
        public void SetExecutionOrderUpdatesCachedScriptMessagesAndDoesNotAliasPluginScripts()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            // Pre-populate ScriptMessages.s_Cache before SetExecutionOrder.
            var cachedA = ScriptMessages.For(typeof(MonoImporterPluginBehaviourA));
            var cachedB = ScriptMessages.For(typeof(MonoImporterPluginBehaviourB));
            var cachedAttr = ScriptMessages.For(typeof(MonoImporterAttrOrderedBehaviour));
            Assert.Equal(0, cachedA.ExecutionOrder);
            Assert.Equal(0, cachedB.ExecutionOrder);
            Assert.Equal(100, cachedAttr.ExecutionOrder);

            // Two plugin DLL scripts sharing one DLL GUID must not alias each other,
            // and calling SetExecutionOrder on a non-.cs plugin script reports loudly via Stubs.Ignored.
            const string dllGuid = "1234567890abcdef1234567890abcdef";
            var scriptA = Track(MonoScript.ForPluginClass(typeof(MonoImporterPluginBehaviourA), dllGuid, 1001));
            var scriptB = Track(MonoScript.ForPluginClass(typeof(MonoImporterPluginBehaviourB), dllGuid, 1002));
            var scriptAttr = Track(MonoScript.ForPluginClass(typeof(MonoImporterAttrOrderedBehaviour), dllGuid, 1003));

            Stubs.Forget("UnityEditor.MonoImporter.SetExecutionOrder(plugin)");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                MonoImporter.SetExecutionOrder(scriptA, -120);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
            Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("SetExecutionOrder(plugin)"));
            Assert.Equal(-120, MonoImporter.GetExecutionOrder(scriptA));
            Assert.Equal(-120, ScriptMessages.For(typeof(MonoImporterPluginBehaviourA)).ExecutionOrder);
            Assert.Equal(0, MonoImporter.GetExecutionOrder(scriptB));
            Assert.Equal(0, ScriptMessages.For(typeof(MonoImporterPluginBehaviourB)).ExecutionOrder);

            // Setting order to non-zero overrides [DefaultExecutionOrder(100)] immediately in s_Cache;
            // setting back to 0 removes the override so s_Cache matches startup (config.rs) and GetExecutionOrder stays 0.
            MonoImporter.SetExecutionOrder(scriptAttr, -50);
            Assert.Equal(-50, MonoImporter.GetExecutionOrder(scriptAttr));
            Assert.Equal(-50, ScriptMessages.For(typeof(MonoImporterAttrOrderedBehaviour)).ExecutionOrder);
            MonoImporter.SetExecutionOrder(scriptAttr, 0);
            Assert.Equal(0, MonoImporter.GetExecutionOrder(scriptAttr));
            Assert.Equal(100, ScriptMessages.For(typeof(MonoImporterAttrOrderedBehaviour)).ExecutionOrder);

            // Startup bulk SetExecutionOrders also wraps Int16 identically to MonoImporter.ReadSettings.
            GameDomain.SetExecutionOrders(new Dictionary<string, int> { [ScriptGuid] = 50000 });
            Assert.True(GameDomain.TryGetExecutionOrder(ScriptGuid, out int wrappedStartup));
            Assert.Equal(-15536, wrappedStartup);
        }

        [Fact]
        public void SetExecutionOrderReportsIgnoredOnReadOnlyPackageScript()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            const string pkgGuid = "ffffffffffffffffffffffffffffffff";
            const string pkgPath = "Packages/com.example/ReadOnly.cs";
            var pkgDir = Path.Combine(m_TempRoot, "Packages", "com.example");
            Directory.CreateDirectory(pkgDir);
            File.WriteAllText(Path.Combine(pkgDir, "ReadOnly.cs"), "public class ReadOnly {}\n");
            var pkgMeta = SampleMonoMeta.Replace(ScriptGuid, pkgGuid);
            File.WriteAllText(Path.Combine(pkgDir, "ReadOnly.cs.meta"), pkgMeta);

            AssetDatabase.SetRootsForTests(("Assets", true), ("Packages/com.example", false));
            using var pkgList = AssetDatabase.ListForTests($$"""
                [
                  {"guid":"{{pkgGuid}}","path":"{{pkgPath}}","kind":"script","importer":"MonoImporter","labels":[]}
                ]
                """);
            var script = Track(new MonoScript(Array.Empty<byte>(), "ReadOnly", pkgGuid));
            Adopt(pkgGuid, pkgPath, script, 11500000);

            Stubs.Forget("UnityEditor.MonoImporter.SetExecutionOrder(read-only)");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                MonoImporter.SetExecutionOrder(script, 42);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }

            Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("SetExecutionOrder(read-only)"));
            Assert.Equal(42, MonoImporter.GetExecutionOrder(script));
            Assert.Equal(pkgMeta, File.ReadAllText(Path.Combine(pkgDir, "ReadOnly.cs.meta")));
        }

        [Fact]
        public void ShaderInvalidateUnregistersStaleShaderFromShaderFindAndReflectsUpdatedTextures()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            const string shaderName = "UnboundTest/ReimportBlank";
            var texA = Track(new Texture2D(2, 2) { name = "TexA" });
            Adopt(TexAGuid, TexAPath, texA, 2800000, nativeAsset: false);
            var texB = Track(new Texture2D(2, 2) { name = "TexB" });
            Adopt(TexBGuid, TexBPath, texB, 2800000, nativeAsset: false);

            var oldShader = Track(Shader.Create(shaderName, 2000));
            Shader.Register(oldShader);
            Adopt(ShaderGuid, ShaderPath, oldShader, 4800000, nativeAsset: false);
            Shader reloadedShader = null;
            try
            {
                Assert.Same(oldShader, Shader.Find(shaderName));
                var beforeMat = Track(new Material(Shader.Find(shaderName)));
                Assert.Null(beforeMat.GetTexture("_MainTex"));

                // Invalidating the shader GUID (as ShaderImporter.SaveAndReimport does) unregisters
                // the stale Shader from Shader.s_ByName so the reimported Shader takes its place.
                AssetDatabaseRuntime.Invalidate(ShaderGuid);
                reloadedShader = Track(Shader.Create(shaderName, 2000));
                reloadedShader.m_Properties.AddRange(ShaderLab.Properties(
                    "Shader \"UnboundTest/ReimportBlank\" { Properties { _MainTex (\"Main\", 2D) = \"white\" {} [NonModifiableTextureData] _Locked (\"Locked\", 2D) = \"white\" {} } SubShader { Pass {} } }",
                    out bool _));
                reloadedShader.m_ImporterTextures = new List<(string, ObjectRef, bool)>
                {
                    ("_MainTex", new ObjectRef(2800000, TexAGuid, 3), false),
                    ("_Locked", new ObjectRef(2800000, TexBGuid, 3), true),
                };
                Shader.Register(reloadedShader);
                Adopt(ShaderGuid, ShaderPath, reloadedShader, 4800000, nativeAsset: false);

                var found = Shader.Find(shaderName);
                Assert.Same(reloadedShader, found);
                Assert.NotSame(oldShader, found);
                var afterMat = Track(new Material(found));
                Assert.Same(texA, afterMat.GetTexture("_MainTex"));
                Assert.Same(texB, afterMat.GetTexture("_Locked"));
            }
            finally
            {
                Shader.Unregister(oldShader);
                if (reloadedShader != null) Shader.Unregister(reloadedShader);
            }
        }

        [Fact]
        public void SetExecutionOrderWarnsOnGuidOnlyScriptMetaWithoutMonoImporterSection()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            var scriptFile = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs");
            const string guidOnlyMeta = "fileFormatVersion: 2\nguid: " + ScriptGuid + "\n";
            File.WriteAllText(scriptFile, "public class Sample {}\n");
            File.WriteAllText(scriptFile + ".meta", guidOnlyMeta);
            var script = Track(new MonoScript(Array.Empty<byte>(), "Sample", ScriptGuid));
            Adopt(ScriptGuid, ScriptPath, script, 11500000);

            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                MonoImporter.SetExecutionOrder(script, 25);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }

            Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("no MonoImporter section"));
            Assert.Equal(25, MonoImporter.GetExecutionOrder(script));
            Assert.Equal(guidOnlyMeta, File.ReadAllText(scriptFile + ".meta"));
        }

        [Fact]
        public void BuiltinReferencesPreserveAndWriteTypeZeroAcrossRoundTripAndLiveSet()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            // 1. Existing .meta containing built-in type: 0 refs must stay type: 0 when saving unrelated userData.
            string presetMeta =
                "fileFormatVersion: 2\n" +
                "guid: " + ScriptGuid + "\n" +
                "MonoImporter:\n" +
                "  externalObjects: {}\n" +
                "  serializedVersion: 2\n" +
                "  defaultReferences:\n" +
                "  - defaultMat: {fileID: 10303, guid: " + BuiltinExtraGuid + ", type: 0}\n" +
                "  executionOrder: 0\n" +
                "  icon: {fileID: 10305, guid: " + BuiltinDefaultGuid + ", type: 0}\n" +
                "  userData: \n" +
                "  assetBundleName: \n" +
                "  assetBundleVariant: \n";

            var importer = CreateMonoImporter(presetMeta);
            var metaPath = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs.meta");

            importer.userData = "touched";
            Assert.True(ImporterMeta.Write(importer));
            var afterUserData = File.ReadAllText(metaPath);
            Assert.Contains($"- defaultMat: {{fileID: 10303, guid: {BuiltinExtraGuid}, type: 0}}", afterUserData);
            Assert.Contains($"icon: {{fileID: 10305, guid: {BuiltinDefaultGuid}, type: 0}}", afterUserData);

            // 2. Setting a live built-in resource emits type: 0 (matching mono.refs.builtin).
            var matShader = Track(Shader.Create("UnboundTest/BuiltinMat", 2000));
            var builtinMat = Track(new Material(matShader) { name = "Default-Material" });
            Adopt(BuiltinExtraGuid, "Resources/unity_builtin_extra", builtinMat, 10303, nativeAsset: false);

            importer.SetDefaultReferences(new[] { "builtin" }, new Object[] { builtinMat });
            Assert.True(ImporterMeta.Write(importer));
            Assert.Contains($"- builtin: {{fileID: 10303, guid: {BuiltinExtraGuid}, type: 0}}", File.ReadAllText(metaPath));
        }

        [Fact]
        public void MonoDefaultReferencesPreserveOrderDuplicatesTypesAndResolveHeldScriptReferences()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            var importer = CreateMonoImporter();
            var script = Track(new MonoScript(Array.Empty<byte>(), "Sample", ScriptGuid));
            Adopt(ScriptGuid, ScriptPath, script, 11500000);
            var texA = Track(new Texture2D(2, 2) { name = "TexA" });
            Adopt(TexAGuid, TexAPath, texA, 2800000, nativeAsset: false);
            var matShader = Track(Shader.Create("UnboundTest/MatShader", 2000));
            var mat = Track(new Material(matShader) { name = "Mat" });
            Adopt(MatGuid, MatPath, mat, 2100000, nativeAsset: true);
            var runtimeTex = Track(new Texture2D(2, 2) { name = "RuntimeTex" });

            Assert.Throws<ArgumentException>(() => importer.SetDefaultReferences(new[] { "a", "b" }, new Object[] { texA }));
            Assert.Throws<ArgumentException>(() => importer.SetDefaultReferences(new[] { "a" }, null));
            Assert.Throws<ArgumentException>(() => importer.SetDefaultReferences(null, new Object[] { texA }));

            using (AssetImporter.Importing(ScriptPath, importer))
            {
                importer.SetDefaultReferences(
                    new[] { "dup", "dup", "mat", "rt", "nil", "" },
                    new Object[] { texA, mat, mat, runtimeTex, null, texA });

                // Duplicates: getter returns first match and its instance ID.
                Assert.Same(texA, importer.GetDefaultReference("dup"));
                Assert.Same(texA, importer.GetDefaultReference("dup", out int dupId));
                Assert.Equal(texA.GetInstanceID(), dupId);
                Assert.Same(mat, importer.GetDefaultReference("mat", out int matId));
                Assert.Equal(mat.GetInstanceID(), matId);
                Assert.Same(runtimeTex, importer.GetDefaultReference("rt"));
                Assert.Null(importer.GetDefaultReference("nil", out int nilId));
                Assert.Equal(0, nilId);
                Assert.Null(importer.GetDefaultReference("missing", out int missingId));
                Assert.Equal(0, missingId);
                Assert.Null(importer.GetDefaultReference(null));
                Assert.Same(texA, importer.GetDefaultReference(""));

                // Persist to .meta and verify type: 3 (foreign) vs type: 2 (native) and {instanceID: 0}.
                Assert.True(ImporterMeta.Write(importer));
                var metaPath = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs.meta");
                var written = File.ReadAllText(metaPath);
                Assert.Contains($"- dup: {{fileID: 2800000, guid: {TexAGuid}, type: 3}}", written);
                Assert.Contains($"- dup: {{fileID: 2100000, guid: {MatGuid}, type: 2}}", written);
                Assert.Contains($"- mat: {{fileID: 2100000, guid: {MatGuid}, type: 2}}", written);
                Assert.Contains("- rt: {instanceID: 0}", written);
                Assert.Contains("- nil: {instanceID: 0}", written);

                // Reload settings from disk YAML: runtime and null entries resolve to null.
                var reloadedBody = UnityYamlText.ParseTopLevel(written).Get("MonoImporter").ToNode();
                importer.ReadSettings(reloadedBody);
                Assert.Same(texA, importer.GetDefaultReference("dup"));
                Assert.Same(mat, importer.GetDefaultReference("mat"));
                Assert.Null(importer.GetDefaultReference("rt"));
                Assert.Null(importer.GetDefaultReference("nil"));

                // GetDefaultReferencesInternal clears pre-existing lists and works on a held script
                // reference even after AssetDatabaseRuntime.Invalidate(ScriptGuid).
                AssetDatabaseRuntime.Invalidate(ScriptGuid);
                var names = new List<string> { "stale" };
                var targets = new List<Object> { texA };
                MonoImporter.GetDefaultReferencesInternal(script, names, targets);
                Assert.Equal(new[] { "dup", "dup", "mat", "rt", "nil", "" }, names);
                Assert.Equal(new Object[] { texA, mat, mat, null, null, texA }, targets);

                Assert.Throws<ArgumentNullException>(() => MonoImporter.GetDefaultReferencesInternal(null, names, targets));
                Assert.Throws<NullReferenceException>(() => MonoImporter.GetDefaultReferencesInternal(script, null, targets));
                Assert.Throws<NullReferenceException>(() => MonoImporter.GetDefaultReferencesInternal(script, names, null));

                // Passing (null, null) clears defaultReferences and writes [].
                importer.SetDefaultReferences(null, null);
                Assert.Null(importer.GetDefaultReference("dup"));
                Assert.True(ImporterMeta.Write(importer));
                Assert.Contains("defaultReferences: []", File.ReadAllText(metaPath));
            }
        }

        [Fact]
        public void MonoIconDistinguishesPersistentAndRuntimeTexturesAcrossMetaReload()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            var importer = CreateMonoImporter();
            var persistentTex = Track(new Texture2D(2, 2) { name = "TexA" });
            Adopt(TexAGuid, TexAPath, persistentTex, 2800000, nativeAsset: false);
            var runtimeTex = Track(new Texture2D(2, 2) { name = "RuntimeIcon" });
            var metaPath = Path.Combine(m_TempRoot, "Assets", "Scripts", "Sample.cs.meta");

            Assert.Null(importer.GetIcon());

            // Persistent texture survives save + reload.
            importer.SetIcon(persistentTex);
            Assert.Same(persistentTex, importer.GetIcon());
            Assert.True(ImporterMeta.Write(importer));
            var savedPersistent = File.ReadAllText(metaPath);
            Assert.Contains($"icon: {{fileID: 2800000, guid: {TexAGuid}, type: 3}}", savedPersistent);
            importer.ReadSettings(UnityYamlText.ParseTopLevel(savedPersistent).Get("MonoImporter").ToNode());
            Assert.Same(persistentTex, importer.GetIcon());

            // Runtime texture returns itself in memory before save, writes {instanceID: 0}, reloads as null.
            importer.SetIcon(runtimeTex);
            Assert.Same(runtimeTex, importer.GetIcon());
            Assert.True(ImporterMeta.Write(importer));
            var savedRuntime = File.ReadAllText(metaPath);
            Assert.Contains("icon: {instanceID: 0}", savedRuntime);
            importer.ReadSettings(UnityYamlText.ParseTopLevel(savedRuntime).Get("MonoImporter").ToNode());
            Assert.Null(importer.GetIcon());
        }

        [Fact]
        public void ShaderImporterGetShaderAndTextureListsRoundTripIndependently()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            var importer = CreateShaderImporter();
            var shader = Track(Shader.Create("UnboundTest/Blank", 2000));
            Adopt(ShaderGuid, ShaderPath, shader, 4800000, nativeAsset: false);
            var texA = Track(new Texture2D(2, 2) { name = "TexA" });
            Adopt(TexAGuid, TexAPath, texA, 2800000, nativeAsset: false);
            var texB = Track(new Texture2D(2, 2) { name = "TexB" });
            Adopt(TexBGuid, TexBPath, texB, 2800000, nativeAsset: false);
            var runtimeTex = Track(new Texture2D(2, 2) { name = "RuntimeTex" });
            var metaPath = Path.Combine(m_TempRoot, "Assets", "Shaders", "Blank.shader.meta");

            Assert.Same(shader, importer.GetShader());
            Assert.Throws<ArgumentException>(() => importer.SetDefaultTextures(new[] { "_A", "_B" }, new Texture[] { texA }));
            Assert.Throws<ArgumentException>(() => importer.SetDefaultTextures(new[] { "_A" }, null));
            Assert.Throws<ArgumentException>(() => importer.SetDefaultTextures(null, new Texture[] { texA }));
            Assert.Throws<ArgumentException>(() => importer.SetNonModifiableTextures(new[] { "_A" }, new Texture[] { texA, texB }));
            Assert.Throws<ArgumentException>(() => importer.SetNonModifiableTextures(new[] { "_A" }, null));
            Assert.Throws<ArgumentException>(() => importer.SetNonModifiableTextures(null, new Texture[] { texA }));

            importer.SetDefaultTextures(new[] { "_MainTex", "_MainTex", "_Runtime" }, new Texture[] { texA, texB, runtimeTex });
            importer.SetNonModifiableTextures(new[] { "_Locked", "_Null" }, new Texture[] { texB, null });

            Assert.Same(texA, importer.GetDefaultTexture("_MainTex"));
            Assert.Same(runtimeTex, importer.GetDefaultTexture("_Runtime"));
            Assert.Null(importer.GetDefaultTexture("_Locked"));
            Assert.Same(texB, importer.GetNonModifiableTexture("_Locked"));
            Assert.Null(importer.GetNonModifiableTexture("_MainTex"));
            Assert.Null(importer.GetNonModifiableTexture("_Null"));

            Assert.True(ImporterMeta.Write(importer));
            var written = File.ReadAllText(metaPath);
            Assert.Contains($"- _MainTex: {{fileID: 2800000, guid: {TexAGuid}, type: 3}}", written);
            Assert.Contains($"- _MainTex: {{fileID: 2800000, guid: {TexBGuid}, type: 3}}", written);
            Assert.Contains("- _Runtime: {instanceID: 0}", written);
            Assert.Contains($"- _Locked: {{fileID: 2800000, guid: {TexBGuid}, type: 3}}", written);
            Assert.Contains("- _Null: {instanceID: 0}", written);
            Assert.Contains("preprocessorOverride: 0", written);

            importer.ReadSettings(UnityYamlText.ParseTopLevel(written).Get("ShaderImporter").ToNode());
            Assert.Same(texA, importer.GetDefaultTexture("_MainTex"));
            Assert.Null(importer.GetDefaultTexture("_Runtime"));
            Assert.Same(texB, importer.GetNonModifiableTexture("_Locked"));
            Assert.Null(importer.GetNonModifiableTexture("_Null"));

            importer.SetDefaultTextures(null, null);
            importer.SetNonModifiableTextures(Array.Empty<string>(), Array.Empty<Texture>());
            Assert.True(ImporterMeta.Write(importer));
            var cleared = File.ReadAllText(metaPath);
            Assert.Contains("defaultTextures: []", cleared);
            Assert.Contains("nonModifiableTextures: []", cleared);
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplementedForAllNewMembers()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            using var engine = MainThreadCheck.Engine();

            var mono = CreateMonoImporter();
            var shader = CreateShaderImporter();
            var script = Track(new MonoScript(Array.Empty<byte>(), "Sample", ScriptGuid));
            Adopt(ScriptGuid, ScriptPath, script, 11500000);

            Assert.False(mono.UsesDirtyFlagForWrite);
            Assert.False(shader.UsesDirtyFlagForWrite);

            var before = Stubs.HitReport().ToDictionary(p => p.Key, p => p.Value);
            MonoImporter.SetExecutionOrder(script, 10);
            mono.SetDefaultReferences(new[] { "a" }, new Object[] { null });
            Assert.Null(mono.GetDefaultReference("a"));
            Assert.Null(mono.GetDefaultReference("a", out int id));
            Assert.Equal(0, id);
            var names = new List<string> { "keep" };
            var targets = new List<Object> { script };
            MonoImporter.GetDefaultReferencesInternal(script, names, targets);
            Assert.Single(names);
            mono.SetIcon(null);
            Assert.Null(mono.GetIcon());

            Assert.Null(shader.GetShader());
            shader.SetDefaultTextures(new[] { "_MainTex" }, new Texture[] { null });
            Assert.Null(shader.GetDefaultTexture("_MainTex"));
            shader.SetNonModifiableTextures(new[] { "_Locked" }, new Texture[] { null });
            Assert.Null(shader.GetNonModifiableTexture("_Locked"));

            var after = Stubs.HitReport().ToDictionary(p => p.Key, p => p.Value);
            int Delta(string key) => after.GetValueOrDefault(key) - before.GetValueOrDefault(key);
            Assert.Equal(1, Delta("UnityEditor.MonoImporter.SetExecutionOrder"));
            Assert.Equal(1, Delta("UnityEditor.MonoImporter.SetDefaultReferences"));
            Assert.Equal(2, Delta("UnityEditor.MonoImporter.GetDefaultReference"));
            Assert.Equal(1, Delta("UnityEditor.MonoImporter.GetDefaultReferencesInternal"));
            Assert.Equal(1, Delta("UnityEditor.MonoImporter.SetIcon"));
            Assert.Equal(1, Delta("UnityEditor.MonoImporter.GetIcon"));
            Assert.Equal(1, Delta("UnityEditor.ShaderImporter.GetShader"));
            Assert.Equal(1, Delta("UnityEditor.ShaderImporter.SetDefaultTextures"));
            Assert.Equal(1, Delta("UnityEditor.ShaderImporter.GetDefaultTexture"));
            Assert.Equal(1, Delta("UnityEditor.ShaderImporter.SetNonModifiableTextures"));
            Assert.Equal(1, Delta("UnityEditor.ShaderImporter.GetNonModifiableTexture"));
        }
    }
}
