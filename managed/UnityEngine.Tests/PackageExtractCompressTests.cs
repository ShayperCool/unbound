using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for <see cref="AssetDatabase.ExportPackage(string[], string, ExportPackageOptions)"/>,
    /// <see cref="AssetDatabase.ExtractAsset"/>, and <see cref="EditorUtility.CompressTexture(Texture2D, TextureFormat, int)"/>
    /// (measured against Unity 6000.0.71f1, <c>tests/projects/packageextractcompress</c>).</summary>
    [Collection("EditorState")]
    public sealed class PackageExtractCompressTests : IDisposable
    {
        const string FolderGuid = "10000000000000000000000000000001";
        const string FolderPath = "Assets/Pkg";
        const string SubFolderGuid = "10000000000000000000000000000002";
        const string SubFolderPath = "Assets/Pkg/Sub";
        const string TextGuid = "10000000000000000000000000000003";
        const string TextPath = "Assets/Pkg/Hello.txt";
        const string SubTextGuid = "10000000000000000000000000000004";
        const string SubTextPath = "Assets/Pkg/Sub/Nested.txt";
        const string ShaderGuid = "10000000000000000000000000000005";
        const string ShaderPath = "Assets/Pkg/Test.shader";
        const string IncGuid = "10000000000000000000000000000006";
        const string IncPath = "Assets/Pkg/Helper.cginc";
        const string ModelGuid = "10000000000000000000000000000007";
        const string ModelPath = "Assets/Pkg/Model.fbx";
        const string ExtractedDirGuid = "10000000000000000000000000000008";
        const string ExtractedDirPath = "Assets/Extracted";
        const string RayShaderGuid = "10000000000000000000000000000009";
        const string RayShaderPath = "Assets/Pkg/Trace.raytrace";
        const string ScriptedModelGuid = "1000000000000000000000000000000a";
        const string ScriptedModelPath = "Assets/Pkg/Overridden.fbx";

        readonly string m_TempRoot;
        readonly string m_PrevProjectPath;
        readonly List<Object> m_Objects = new List<Object>();
        readonly List<string> m_LoadedGuids = new List<string>();
        readonly IDisposable m_Listing;

        public PackageExtractCompressTests()
        {
            m_TempRoot = Path.Combine(Path.GetTempPath(), "unbound-pkg-extract-compress-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Pkg", "Sub"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Extracted"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "ProjectSettings"));

            WriteDiskAsset(FolderPath, null, FolderGuid, "DefaultImporter:\n  externalObjects: {}\n  userData: \n", isFolder: true);
            WriteDiskAsset(SubFolderPath, null, SubFolderGuid, "DefaultImporter:\n  externalObjects: {}\n  userData: \n", isFolder: true);
            WriteDiskAsset(ExtractedDirPath, null, ExtractedDirGuid, "DefaultImporter:\n  externalObjects: {}\n  userData: \n", isFolder: true);
            WriteDiskAsset(TextPath, "hello package", TextGuid, "TextScriptImporter:\n  externalObjects: {}\n  userData: \n");
            WriteDiskAsset(SubTextPath, "nested content", SubTextGuid, "TextScriptImporter:\n  externalObjects: {}\n  userData: \n");
            WriteDiskAsset(IncPath, "float4 HelperFn() { return 1; }\n", IncGuid, "DefaultImporter:\n  externalObjects: {}\n  userData: \n");
            WriteDiskAsset(ShaderPath, "Shader \"Pkg/Test\" { SubShader { Pass { CGPROGRAM\n#include \"Helper.cginc\"\nENDCG } } }\n",
                ShaderGuid, "ShaderImporter:\n  externalObjects: {}\n  userData: \n");
            WriteDiskAsset(RayShaderPath, "#include \"Helper.cginc\"\n",
                RayShaderGuid, "RayTracingShaderImporter:\n  externalObjects: {}\n  userData: \n");
            WriteDiskAsset(ModelPath, "; fbx placeholder\n", ModelGuid,
                "ModelImporter:\n  serializedVersion: 22200\n  internalIDToNameTable: []\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n");
            WriteDiskAsset(ScriptedModelPath, "; overridden fbx placeholder\n", ScriptedModelGuid,
                "ScriptedImporter:\n  internalIDToNameTable: []\n  externalObjects: {}\n  serializedVersion: 2\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n  script: {fileID: 0}\n");

            m_PrevProjectPath = ProjectInfo.ProjectPath;
            ProjectInfo.ProjectPath = m_TempRoot;
            SettingsAssets.Reset();
            AssetDatabase.SetRootsForTests(("Assets", true));
            m_Listing = AssetDatabase.ListForTests("[" +
                "{\"path\":\"" + FolderPath + "\",\"guid\":\"" + FolderGuid + "\",\"kind\":\"folder\",\"importer\":\"DefaultImporter\"}," +
                "{\"path\":\"" + SubFolderPath + "\",\"guid\":\"" + SubFolderGuid + "\",\"kind\":\"folder\",\"importer\":\"DefaultImporter\"}," +
                "{\"path\":\"" + ExtractedDirPath + "\",\"guid\":\"" + ExtractedDirGuid + "\",\"kind\":\"folder\",\"importer\":\"DefaultImporter\"}," +
                "{\"path\":\"" + TextPath + "\",\"guid\":\"" + TextGuid + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\"}," +
                "{\"path\":\"" + SubTextPath + "\",\"guid\":\"" + SubTextGuid + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\"}," +
                "{\"path\":\"" + IncPath + "\",\"guid\":\"" + IncGuid + "\",\"kind\":\"text\",\"importer\":\"DefaultImporter\"}," +
                "{\"path\":\"" + ShaderPath + "\",\"guid\":\"" + ShaderGuid + "\",\"kind\":\"shader\",\"importer\":\"ShaderImporter\"}," +
                "{\"path\":\"" + RayShaderPath + "\",\"guid\":\"" + RayShaderGuid + "\",\"kind\":\"shader\",\"importer\":\"RayTracingShaderImporter\"}," +
                "{\"path\":\"" + ModelPath + "\",\"guid\":\"" + ModelGuid + "\",\"kind\":\"model\",\"importer\":\"ModelImporter\"}," +
                "{\"path\":\"" + ScriptedModelPath + "\",\"guid\":\"" + ScriptedModelGuid + "\",\"kind\":\"model\",\"importer\":\"ScriptedImporter\"}" +
                "]");
        }

        void WriteDiskAsset(string relPath, string content, string guid, string importerSection, bool isFolder = false)
        {
            string full = Path.Combine(m_TempRoot, relPath);
            if (isFolder) Directory.CreateDirectory(full);
            else File.WriteAllText(full, content);
            string folderLine = isFolder ? "folderAsset: yes\n" : "";
            File.WriteAllText(full + ".meta", "fileFormatVersion: 2\nguid: " + guid + "\n" + folderLine + importerSection);
        }

        public void Dispose()
        {
            foreach (var guid in m_LoadedGuids)
            {
                AssetDatabaseRuntime.Invalidate(guid);
                AssetDatabaseRuntime.ForgetPersistentIds(guid);
            }
            foreach (var o in m_Objects)
                if (o != null) Object.DestroyImmediate(o, true);
            m_Listing.Dispose();
            SettingsAssets.Reset();
            ProjectInfo.ProjectPath = m_PrevProjectPath;
            try { if (Directory.Exists(m_TempRoot)) Directory.Delete(m_TempRoot, true); } catch { }
        }

        [Fact]
        public void ExportPackageWritesUnityPackageFormatAndHonorsFlagsAndErrors()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var logs = new List<string>();
            Application.LogCallback onLog = (m, _, t) => logs.Add(t + ":" + m);
            Application.logMessageReceived += onLog;
            try
            {
                // Single file export (default overload) round-trips through PackageImports.Unpack
                string out1 = Path.Combine(m_TempRoot, "single.unitypackage");
                AssetDatabase.ExportPackage(TextPath, out1);
                Assert.True(File.Exists(out1));
                var items1 = PackageImports.Unpack(out1);
                Assert.NotNull(items1);
                Assert.Single(items1);
                Assert.Equal(TextGuid, items1[0].Guid);
                Assert.Equal(TextPath, items1[0].Path);
                Assert.Equal("hello package", Encoding.UTF8.GetString(items1[0].Asset));
                Assert.Equal(File.ReadAllBytes(Path.Combine(m_TempRoot, TextPath + ".meta")), items1[0].Meta);

                // Folder without Recurse logs exact error and writes no file
                logs.Clear();
                string outFolder = Path.Combine(m_TempRoot, "folder_default.unitypackage");
                AssetDatabase.ExportPackage(FolderPath, outFolder, ExportPackageOptions.Default);
                Assert.False(File.Exists(outFolder));
                Assert.Contains(logs, l => l.Contains("No assets to export - only folders. Did you mean to use ExportPackageOptions.Recurse?", StringComparison.Ordinal));

                // Folder with Recurse includes folder, nested subfolder, and child files (folders have no asset entry)
                string outRecurse = Path.Combine(m_TempRoot, "folder_recurse.unitypackage");
                AssetDatabase.ExportPackage(FolderPath, outRecurse, ExportPackageOptions.Recurse);
                var itemsRec = PackageImports.Unpack(outRecurse);
                Assert.NotNull(itemsRec);
                Assert.Contains(itemsRec, i => i.Path == FolderPath && i.Asset == null && i.Meta != null);
                Assert.Contains(itemsRec, i => i.Path == SubFolderPath && i.Asset == null && i.Meta != null);
                Assert.Contains(itemsRec, i => i.Path == TextPath && i.Asset != null);
                Assert.Contains(itemsRec, i => i.Path == SubTextPath && i.Asset != null);

                // Array overload deduplicates and relative fileName resolves under ProjectPath
                AssetDatabase.ExportPackage(new[] { TextPath, SubTextPath, TextPath }, "rel_out.unitypackage");
                string relFull = Path.Combine(m_TempRoot, "rel_out.unitypackage");
                Assert.True(File.Exists(relFull));
                var itemsRel = PackageImports.Unpack(relFull);
                Assert.Equal(2, itemsRel.Count);

                // IncludeDependencies picks up shader and raytrace #include (.cginc)
                string outDeps = Path.Combine(m_TempRoot, "shader_deps.unitypackage");
                AssetDatabase.ExportPackage(ShaderPath, outDeps, ExportPackageOptions.IncludeDependencies);
                var itemsDeps = PackageImports.Unpack(outDeps);
                Assert.Contains(itemsDeps, i => i.Path == ShaderPath);
                Assert.Contains(itemsDeps, i => i.Path == IncPath);

                string outRayDeps = Path.Combine(m_TempRoot, "ray_deps.unitypackage");
                AssetDatabase.ExportPackage(RayShaderPath, outRayDeps, ExportPackageOptions.IncludeDependencies);
                var itemsRayDeps = PackageImports.Unpack(outRayDeps);
                Assert.Contains(itemsRayDeps, i => i.Path == RayShaderPath);
                Assert.Contains(itemsRayDeps, i => i.Path == IncPath);

                // Differently-cased input path resolves canonical project path for pathname and disk reads
                string outCase = Path.Combine(m_TempRoot, "case_canonical.unitypackage");
                AssetDatabase.ExportPackage("assets/pkg/hello.txt", outCase);
                var itemsCase = PackageImports.Unpack(outCase);
                Assert.Single(itemsCase);
                Assert.Equal(TextPath, itemsCase[0].Path);
                Assert.NotNull(itemsCase[0].Asset);
                Assert.NotNull(itemsCase[0].Meta);

                // Interactive and IncludeLibraryAssets emit loud Stubs.Ignored notices
                Stubs.Forget("AssetDatabase.ExportPackage's interactive dialog");
                Stubs.Forget("AssetDatabase.ExportPackageOptions.IncludeLibraryAssets");
                var prevHandler = Debug.unityLogger.logHandler;
                var stubCapture = new TestLogCapture();
                Debug.unityLogger.logHandler = stubCapture;
                try
                {
                    string outFlags = Path.Combine(m_TempRoot, "flags.unitypackage");
                    AssetDatabase.ExportPackage(TextPath, outFlags, ExportPackageOptions.Interactive | ExportPackageOptions.IncludeLibraryAssets);
                    Assert.True(File.Exists(outFlags));
                    Assert.Contains(stubCapture.Messages, l => l.Contains("interactive dialog", StringComparison.Ordinal));
                    Assert.Contains(stubCapture.Messages, l => l.Contains("IncludeLibraryAssets", StringComparison.Ordinal));
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                }

                // Error cases: empty array, null array, missing asset throw UnityException; missing parent dir is silent no-op
                Assert.Throws<UnityException>(() => AssetDatabase.ExportPackage(Array.Empty<string>(), Path.Combine(m_TempRoot, "e1.unitypackage")));
                Assert.Throws<UnityException>(() => AssetDatabase.ExportPackage((string[])null, Path.Combine(m_TempRoot, "e2.unitypackage")));
                Assert.Throws<UnityException>(() => AssetDatabase.ExportPackage("Assets/DoesNotExist.txt", Path.Combine(m_TempRoot, "e3.unitypackage")));

                logs.Clear();
                string noParent = Path.Combine(m_TempRoot, "missing_dir", "out.unitypackage");
                AssetDatabase.ExportPackage(TextPath, noParent);
                Assert.False(File.Exists(noParent));
                Assert.Empty(logs);
            }
            finally
            {
                Application.logMessageReceived -= onLog;
                Stubs.Forget("AssetDatabase.ExportPackage's interactive dialog");
                Stubs.Forget("AssetDatabase.ExportPackageOptions.IncludeLibraryAssets");
            }
        }

        [Fact]
        public void ExtractAssetValidationAndExternalObjectsMetaSerializationMatchMeasuredBehaviour()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var shader = Shader.Create("Standard", 2000);
            var nonPersistent = new Material(shader) { name = "NonPersist" };
            var standaloneMat = new Material(shader) { name = "Standalone", IsPersistentAsset = true };
            var modelRoot = new GameObject("Model") { IsPersistentAsset = true };
            var embeddedMat = new Material(shader) { name = "M_Probe", IsPersistentAsset = true };
            var embeddedMesh = new Mesh { name = "Only", IsPersistentAsset = true };
            m_Objects.AddRange(new Object[] { shader, nonPersistent, standaloneMat, modelRoot, embeddedMat, embeddedMesh });

            const string standaloneGuid = "10000000000000000000000000000099";
            const string standalonePath = "Assets/Pkg/Standalone.mat";
            WriteDiskAsset(standalonePath, "%YAML 1.1\n", standaloneGuid, "NativeFormatImporter:\n  externalObjects: {}\n");
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + standalonePath + "\",\"guid\":\"" + standaloneGuid + "\",\"kind\":\"yaml\",\"importer\":\"NativeFormatImporter\"}]}");

            var standaloneFile = AssetDatabaseRuntime.Adopt(standaloneGuid, standalonePath, standaloneMat, 2100000L);
            var modelFile = AssetDatabaseRuntime.Adopt(ModelGuid, ModelPath, modelRoot, 100000L);
            AssetDatabaseRuntime.AddObject(modelFile, embeddedMat, 2100000L);
            AssetDatabaseRuntime.AddObject(modelFile, embeddedMesh, 4300000L);
            m_LoadedGuids.Add(standaloneGuid);
            m_LoadedGuids.Add(ModelGuid);

            var logs = new List<string>();
            Application.LogCallback onLog = (m, _, t) => { if (t == LogType.Error) logs.Add(m); };
            Application.logMessageReceived += onLog;
            try
            {
                // Argument validation
                Assert.Throws<ArgumentNullException>(() => AssetDatabase.ExtractAsset(null, "Assets/Extracted/Null.mat"));
                Assert.Throws<ArgumentException>(() => AssetDatabase.ExtractAsset(embeddedMat, null));
                Assert.Throws<ArgumentException>(() => AssetDatabase.ExtractAsset(embeddedMat, ""));

                // Non-persistent, standalone main asset, and non-material sub-asset return non-empty error with 0 logs
                logs.Clear();
                Assert.NotEmpty(AssetDatabase.ExtractAsset(nonPersistent, "Assets/Extracted/NonPersist.mat"));
                Assert.NotEmpty(AssetDatabase.ExtractAsset(standaloneMat, "Assets/Extracted/Standalone.mat"));
                Assert.NotEmpty(AssetDatabase.ExtractAsset(embeddedMesh, "Assets/Extracted/Only.asset"));
                Assert.Empty(logs);

                // Missing parent folder and outside Assets/ return non-empty error and log 1 error each
                logs.Clear();
                Assert.NotEmpty(AssetDatabase.ExtractAsset(embeddedMat, "Assets/NoSuchDir/M.mat"));
                Assert.Single(logs);
                logs.Clear();
                Assert.NotEmpty(AssetDatabase.ExtractAsset(embeddedMat, "Outside.mat"));
                Assert.Single(logs);

                // Importer externalObjects AddRemap / RemoveRemap marks dirty and serializes exact YAML via ImporterMeta.Rewritten
                string metaDiskPath = Path.Combine(m_TempRoot, ModelPath + ".meta");
                string origMeta = File.ReadAllText(metaDiskPath);
                var importer = AssetImporter.FromMeta(ModelPath, ModelGuid, "ModelImporter",
                    UnityYamlText.ParseTopLevel(origMeta).Get("ModelImporter").ToNode());
                m_Objects.Add(importer);

                // Untouched importer writes nothing
                Assert.Null(ImporterMeta.Rewritten(origMeta, "ModelImporter", importer.m_Settings, importer.m_Settings,
                    ("", "", ""), "", new List<string>()));

                // AddRemap marks dirty and m_SettingsChanged and writes Unity 6000.0.71f1 externalObjects block sequence
                var id = new AssetImporter.SourceAssetIdentifier(typeof(Material), "M_Probe");
                Assert.False(importer.m_SettingsChanged);
                importer.AddRemap(id, standaloneMat);
                Assert.True(EditorUtility.IsDirty(importer));
                Assert.True(importer.m_SettingsChanged);
                string written = ImporterMeta.Rewritten(origMeta, "ModelImporter", importer.m_Settings, importer.m_Settings,
                    ("", "", ""), "", new List<string>());
                Assert.NotNull(written);
                Assert.Contains("  externalObjects:\n  - first:\n      type: UnityEngine:Material\n      assembly: UnityEngine.CoreModule\n      name: M_Probe\n    second: {fileID: 2100000, guid: " + standaloneGuid + ", type: 2}\n", written);

                // Re-parsing written meta restores exact external object map
                var reloadedImp = AssetImporter.FromMeta(ModelPath, ModelGuid, "ModelImporter",
                    UnityYamlText.ParseTopLevel(written).Get("ModelImporter").ToNode());
                m_Objects.Add(reloadedImp);
                Assert.Same(standaloneMat, reloadedImp.GetExternalObjectMap()[id]);

                // ReadExternalObjects on empty externalObjects clears previously populated remaps (Delta R2 Finding 3)
                reloadedImp.ReadExternalObjects(UnityYamlText.ParseTopLevel(origMeta).Get("ModelImporter").ToNode());
                Assert.Empty(reloadedImp.GetExternalObjectMap());

                // RemoveRemap marks m_SettingsChanged and restores externalObjects: {}
                reloadedImp.ReadExternalObjects(UnityYamlText.ParseTopLevel(written).Get("ModelImporter").ToNode());
                reloadedImp.m_SettingsChanged = false;
                Assert.True(reloadedImp.RemoveRemap(id));
                Assert.True(reloadedImp.m_SettingsChanged);
                string cleared = ImporterMeta.Rewritten(written, "ModelImporter", reloadedImp.m_Settings, reloadedImp.m_Settings,
                    ("", "", ""), "", new List<string>());
                Assert.NotNull(cleared);
                Assert.Contains("  externalObjects: {}\n", cleared);

                // ModelImporter guard excludes .fbx overridden by a ScriptedImporter (Finding 1)
                Assert.True(AssetDatabase.IsModelImporterAsset(ModelPath));
                Assert.False(AssetDatabase.IsModelImporterAsset(ScriptedModelPath));

                // UsesDirtyFlagForWrite importer (ShaderImporter / ScriptedImporter) persists externalObjects on Write (Finding 2)
                string shaderMetaOrig = File.ReadAllText(Path.Combine(m_TempRoot, ShaderPath + ".meta"));
                var shaderImp = AssetImporter.FromMeta(ShaderPath, ShaderGuid, "ShaderImporter",
                    UnityYamlText.ParseTopLevel(shaderMetaOrig).Get("ShaderImporter").ToNode());
                m_Objects.Add(shaderImp);
                Assert.True(shaderImp.UsesDirtyFlagForWrite);
                shaderImp.AddRemap(id, standaloneMat);
                Assert.True(EditorUtility.IsDirty(shaderImp));
                Assert.True(ImporterMeta.Write(shaderImp));
                Assert.False(EditorUtility.IsDirty(shaderImp));
                string shaderMetaOnDisk = File.ReadAllText(Path.Combine(m_TempRoot, ShaderPath + ".meta"));
                Assert.Contains("name: M_Probe", shaderMetaOnDisk);
                Assert.Contains(standaloneGuid, shaderMetaOnDisk);

                // AddRemap(default, ...) does not throw; unknown-type entries are preserved; multi-entry sorts by (type, assembly, name) (Finding 6)
                string unknownMeta =
                    "fileFormatVersion: 2\n" +
                    "guid: " + ModelGuid + "\n" +
                    "ModelImporter:\n" +
                    "  serializedVersion: 22200\n" +
                    "  externalObjects:\n" +
                    "  - first:\n" +
                    "      type: Missing.Namespace:NoSuchClass\n" +
                    "      assembly: Missing.Assembly\n" +
                    "      name: KeepMe\n" +
                    "    second: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 2}\n" +
                    "  userData: \n";
                var unknownImp = AssetImporter.FromMeta(ModelPath, ModelGuid, "ModelImporter",
                    UnityYamlText.ParseTopLevel(unknownMeta).Get("ModelImporter").ToNode());
                m_Objects.Add(unknownImp);
                unknownImp.AddRemap(default, standaloneMat);
                unknownImp.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Material), "Z_Mat"), standaloneMat);
                unknownImp.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Material), "A_Mat"), standaloneMat);
                unknownImp.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Texture2D), "B_Tex"), standaloneMat);
                string multiWritten = ImporterMeta.Rewritten(unknownMeta, "ModelImporter", unknownImp.m_Settings, unknownImp.m_Settings,
                    ("", "", ""), "", new List<string>());
                Assert.NotNull(multiWritten);
                Assert.Contains("type: Missing.Namespace:NoSuchClass", multiWritten);
                Assert.Contains("name: KeepMe", multiWritten);
                int idxKeep = multiWritten.IndexOf("name: KeepMe", StringComparison.Ordinal);
                int idxA = multiWritten.IndexOf("name: A_Mat", StringComparison.Ordinal);
                int idxZ = multiWritten.IndexOf("name: Z_Mat", StringComparison.Ordinal);
                int idxB = multiWritten.IndexOf("name: B_Tex", StringComparison.Ordinal);
                Assert.True(idxKeep > 0 && idxA > idxKeep && idxZ > idxA && idxB > idxZ);

                // Minimal .meta lacking externalObjects key receives externalObjects when a remap is added (Finding 8)
                string minimalMeta =
                    "fileFormatVersion: 2\n" +
                    "guid: " + ModelGuid + "\n" +
                    "ModelImporter:\n" +
                    "  serializedVersion: 22200\n" +
                    "  userData: \n";
                var minimalImp = AssetImporter.FromMeta(ModelPath, ModelGuid, "ModelImporter",
                    UnityYamlText.ParseTopLevel(minimalMeta).Get("ModelImporter").ToNode());
                m_Objects.Add(minimalImp);
                Assert.Null(ImporterMeta.Rewritten(minimalMeta, "ModelImporter", minimalImp.m_Settings, minimalImp.m_Settings,
                    ("", "", ""), "", new List<string>()));
                minimalImp.AddRemap(id, standaloneMat);
                string minimalWritten = ImporterMeta.Rewritten(minimalMeta, "ModelImporter", minimalImp.m_Settings, minimalImp.m_Settings,
                    ("", "", ""), "", new List<string>());
                Assert.NotNull(minimalWritten);
                Assert.Contains("externalObjects:", minimalWritten);
                Assert.Contains("name: M_Probe", minimalWritten);

                // ExtractAsset onto an existing dirty loaded destination preserves GUID, overwrites content, replaces object, and leaves it clean
                const string existingDstGuid = "10000000000000000000000000000088";
                const string existingDstPath = "Assets/Extracted/Existing.mat";
                WriteDiskAsset(existingDstPath, "%YAML 1.1\n# old marker\n", existingDstGuid, "NativeFormatImporter:\n  externalObjects: {}\n");
                AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + existingDstPath + "\",\"guid\":\"" + existingDstGuid + "\",\"kind\":\"yaml\",\"importer\":\"NativeFormatImporter\"}]}");
                var existingLoadedBefore = new Material(shader) { name = "Existing", IsPersistentAsset = true };
                var existingSubBefore = new Mesh { name = "ExistingSub", IsPersistentAsset = true };
                m_Objects.AddRange(new Object[] { existingLoadedBefore, existingSubBefore });
                var existingFile = AssetDatabaseRuntime.Adopt(existingDstGuid, existingDstPath, existingLoadedBefore, 2100000L);
                AssetDatabaseRuntime.AddObject(existingFile, existingSubBefore, 4300000L);
                int oldSubId = existingSubBefore.GetInstanceID();
                EditorUtility.SetDirty(existingLoadedBefore);
                EditorUtility.SetDirty(existingSubBefore);
                m_LoadedGuids.Add(existingDstGuid);
                logs.Clear();
                Assert.Equal("", AssetDatabase.ExtractAsset(embeddedMat, existingDstPath));
                Assert.Equal(existingDstGuid, AssetDatabase.AssetPathToGUID(existingDstPath, AssetPathToGUIDOptions.OnlyExistingAssets));
                Assert.Equal("", AssetDatabase.GetAssetPath(existingSubBefore));
                Assert.False(AssetDatabase.Contains(existingSubBefore));
                Assert.False(EditorUtility.IsDirty(existingLoadedBefore));
                Assert.False(EditorUtility.IsDirty(existingSubBefore));
                var existingLoadedAfter = AssetDatabase.LoadAssetAtPath<Material>(existingDstPath);
                Assert.NotNull(existingLoadedAfter);
                m_Objects.Add(existingLoadedAfter);
                Assert.NotSame(existingLoadedBefore, existingLoadedAfter);
                Assert.False(EditorUtility.IsDirty(existingLoadedAfter));
                AssetDatabase.SaveAssets();
                Assert.Empty(logs);
                // Verify ForgetPersistentIds removed stale persistent ID table entries for replaced sub-assets
                var prevExistsOverride = AssetDatabaseRuntime.AssetExistsOverride;
                AssetDatabaseRuntime.AssetExistsOverride = g => string.Equals(g, existingDstGuid, StringComparison.OrdinalIgnoreCase);
                try
                {
                    AssetDatabaseRuntime.Invalidate(existingDstGuid);
                    Assert.False(AssetDatabaseRuntime.HasPersistentId(oldSubId));
                    Assert.False(AssetDatabase.Contains(oldSubId));
                }
                finally
                {
                    AssetDatabaseRuntime.AssetExistsOverride = prevExistsOverride;
                }
                string overwrittenMat = File.ReadAllText(Path.Combine(m_TempRoot, existingDstPath));
                Assert.DoesNotContain("# old marker", overwrittenMat);
                Assert.Contains("Material:", overwrittenMat);
            }
            finally
            {
                Application.logMessageReceived -= onLog;
            }
        }

        static Texture2D MakePattern(int w, int h, bool mipChain)
        {
            var tex = new Texture2D(w, h, TextureFormat.RGBA32, mipChain, linear: false);
            var pixels = new Color32[w * h];
            for (int y = 0; y < h; y++)
            {
                for (int x = 0; x < w; x++)
                {
                    bool right = x >= w / 2;
                    bool top = y >= h / 2;
                    pixels[y * w + x] = (right, top) switch
                    {
                        (false, false) => new Color32(220, 40, 20, 255),
                        (true, false)  => new Color32(40, 200, 60, 255),
                        (false, true)  => new Color32(30, 80, 230, 255),
                        (true, true)   => new Color32(200, 160, 40, 128),
                    };
                }
            }
            tex.SetPixels32(pixels);
            tex.Apply(updateMipmaps: mipChain, makeNoLongerReadable: false);
            return tex;
        }

        [Fact]
        public void EditorUtilityCompressTextureHandlesUncompressedFormatsReadabilityAndValidation()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            Assert.Throws<ArgumentNullException>(() => EditorUtility.CompressTexture(null, TextureFormat.RGB24, TextureCompressionQuality.Normal));
            Assert.Throws<ArgumentNullException>(() => EditorUtility.CompressTexture(null, TextureFormat.RGB24, 50));

            // Measured uncompressed formats (8x8, no mips and with mips)
            var tRgb24 = MakePattern(8, 8, mipChain: true);
            m_Objects.Add(tRgb24);
            EditorUtility.CompressTexture(tRgb24, TextureFormat.RGB24, TextureCompressionQuality.Normal);
            Assert.Equal(TextureFormat.RGB24, tRgb24.format);
            Assert.Equal(4, tRgb24.mipmapCount);
            Assert.Equal(255, tRgb24.GetRawTextureData().Length);
            Assert.Equal(new Color32(200, 160, 40, 255), (Color32)tRgb24.GetPixel(7, 7));

            // RGB565 exact measured quantization (top-bits truncation)
            var t565 = MakePattern(8, 8, mipChain: false);
            m_Objects.Add(t565);
            EditorUtility.CompressTexture(t565, TextureFormat.RGB565, 50);
            Assert.Equal(TextureFormat.RGB565, t565.format);
            Assert.Equal(128, t565.GetRawTextureData().Length);
            Assert.Equal(new Color32(222, 40, 16, 255), (Color32)t565.GetPixel(0, 0));
            Assert.Equal(new Color32(206, 162, 41, 255), (Color32)t565.GetPixel(7, 7));

            // RGBA4444 exact measured quantization (top-nibble truncation: 60 >> 4 = 3 -> 51, 128 >> 4 = 8 -> 136)
            var t4444 = MakePattern(8, 8, mipChain: false);
            m_Objects.Add(t4444);
            EditorUtility.CompressTexture(t4444, TextureFormat.RGBA4444, TextureCompressionQuality.Best);
            Assert.Equal(TextureFormat.RGBA4444, t4444.format);
            Assert.Equal(128, t4444.GetRawTextureData().Length);
            Assert.Equal(new Color32(34, 204, 51, 255), (Color32)t4444.GetPixel(7, 0));
            Assert.Equal(new Color32(204, 170, 34, 136), (Color32)t4444.GetPixel(7, 7));

            // Alpha8, R8, RG16
            var tAlpha = MakePattern(8, 8, mipChain: false);
            var tR8 = MakePattern(8, 8, mipChain: false);
            var tRg16 = MakePattern(8, 8, mipChain: false);
            m_Objects.AddRange(new Object[] { tAlpha, tR8, tRg16 });
            EditorUtility.CompressTexture(tAlpha, TextureFormat.Alpha8, 0);
            EditorUtility.CompressTexture(tR8, TextureFormat.R8, 50);
            EditorUtility.CompressTexture(tRg16, TextureFormat.RG16, 100);
            Assert.Equal(new Color32(255, 255, 255, 128), (Color32)tAlpha.GetPixel(7, 7));
            Assert.Equal(new Color32(220, 255, 255, 255), (Color32)tR8.GetPixel(0, 0));
            Assert.Equal(new Color32(40, 200, 255, 255), (Color32)tRg16.GetPixel(7, 0));

            // Non-readable texture converts cleanly and stays non-readable
            var tUnreadable = MakePattern(8, 8, mipChain: false);
            m_Objects.Add(tUnreadable);
            tUnreadable.Apply(false, makeNoLongerReadable: true);
            Assert.False(tUnreadable.isReadable);
            EditorUtility.CompressTexture(tUnreadable, TextureFormat.RGB24, TextureCompressionQuality.Normal);
            Assert.Equal(TextureFormat.RGB24, tUnreadable.format);
            Assert.False(tUnreadable.isReadable);
            Assert.Equal(192, tUnreadable.GetRawTextureData().Length);

            // Validation errors leave format unchanged and log 1 error
            var errors = new List<string>();
            Application.LogCallback onLog = (m, _, t) => { if (t == LogType.Error) errors.Add(m); };
            Application.logMessageReceived += onLog;
            try
            {
                // Signed EAC unsupported
                var tEac = MakePattern(8, 8, mipChain: false);
                m_Objects.Add(tEac);
                errors.Clear();
                EditorUtility.CompressTexture(tEac, TextureFormat.EAC_R_SIGNED, TextureCompressionQuality.Normal);
                Assert.Equal(TextureFormat.RGBA32, tEac.format);
                Assert.Single(errors);

                // NPOT 6x6 not multiple of 4 -> BC4 fails
                var t6 = MakePattern(6, 6, mipChain: false);
                m_Objects.Add(t6);
                errors.Clear();
                EditorUtility.CompressTexture(t6, TextureFormat.BC4, TextureCompressionQuality.Normal);
                Assert.Equal(TextureFormat.RGBA32, t6.format);
                Assert.Single(errors);

                // NPOT 12x12 with mipmaps -> DXT1 fails with POT+mipmap error
                var t12 = MakePattern(12, 12, mipChain: true);
                m_Objects.Add(t12);
                errors.Clear();
                EditorUtility.CompressTexture(t12, TextureFormat.DXT1, TextureCompressionQuality.Normal);
                Assert.Equal(TextureFormat.RGBA32, t12.format);
                Assert.Single(errors);
                Assert.Contains("Only POT textures", errors[0], StringComparison.Ordinal);

                // Already-compressed texture is left unchanged with 0 errors
                var tDxt5 = new Texture2D(4, 4, TextureFormat.DXT5, mipChain: false);
                m_Objects.Add(tDxt5);
                errors.Clear();
                EditorUtility.CompressTexture(tDxt5, TextureFormat.RGB24, TextureCompressionQuality.Normal);
                Assert.Equal(TextureFormat.DXT5, tDxt5.format);
                Assert.Empty(errors);

                // Non-RGBA32 source formats match measured Unity 6000.0.71f1 Pixel32 expansion (R8, RG16, Alpha8, R16, RGBAFloat)
                var srcSample = new Color(128f / 255f, 64f / 255f, 192f / 255f, 160f / 255f);
                var expectedSources = new (TextureFormat Src, Color32 Expected)[]
                {
                    (TextureFormat.R8, new Color32(128, 255, 255, 255)),
                    (TextureFormat.RG16, new Color32(128, 64, 255, 255)),
                    (TextureFormat.Alpha8, new Color32(0, 0, 0, 160)),
                    (TextureFormat.R16, new Color32(128, 128, 128, 255)),
                    (TextureFormat.RGBAFloat, new Color32(128, 64, 192, 160)),
                };
                foreach (var (srcFmt, expectedPx) in expectedSources)
                {
                    var tSrc = new Texture2D(4, 4, srcFmt, mipChain: false);
                    m_Objects.Add(tSrc);
                    tSrc.SetPixel(0, 0, srcSample);
                    tSrc.Apply(false, false);
                    EditorUtility.CompressTexture(tSrc, TextureFormat.RGBA32, TextureCompressionQuality.Normal);
                    Assert.Equal(TextureFormat.RGBA32, tSrc.format);
                    Assert.Equal(expectedPx, (Color32)tSrc.GetPixel(0, 0));
                }

                // Norm16 EncodeFloatCell clamps out-of-range float channels instead of wrapping (Finding 4)
                Span<byte> norm16Hi = stackalloc byte[2];
                Span<byte> norm16Lo = stackalloc byte[2];
                Texture2DTexels.EncodeFloatCell(TextureFormat.R16, new Color(1.5f, 0f, 0f, 1f), norm16Hi);
                Texture2DTexels.EncodeFloatCell(TextureFormat.R16, new Color(-0.1f, 0f, 0f, 1f), norm16Lo);
                Assert.Equal(65535, norm16Hi[0] | (norm16Hi[1] << 8));
                Assert.Equal(0, norm16Lo[0] | (norm16Lo[1] << 8));

                // Unsupported block formats (PVRTC_RGB4 on 6x6, BC6H on 12x12+mips) and unmeasured uncompressed formats
                // (R16, RGBAFloat) report Stubs.NotImplemented before size/POT errors (Findings 4 & 7)
                var stubKeys = new[]
                {
                    "UnityEditor.EditorUtility.CompressTexture (PVRTC_RGB4)",
                    "UnityEditor.EditorUtility.CompressTexture (BC6H)",
                    "UnityEditor.EditorUtility.CompressTexture (R16)",
                    "UnityEditor.EditorUtility.CompressTexture (RGBAFloat)",
                };
                foreach (var k in stubKeys) Stubs.Forget(k);
                var prevHandler = Debug.unityLogger.logHandler;
                var stubCapture = new TestLogCapture();
                Debug.unityLogger.logHandler = stubCapture;
                try
                {
                    var tPvrtc = MakePattern(6, 6, mipChain: false);
                    var tBc6h = MakePattern(12, 12, mipChain: true);
                    var tR16 = MakePattern(4, 4, mipChain: false);
                    var tFloat = MakePattern(4, 4, mipChain: false);
                    m_Objects.AddRange(new Object[] { tPvrtc, tBc6h, tR16, tFloat });
                    errors.Clear();
                    EditorUtility.CompressTexture(tPvrtc, TextureFormat.PVRTC_RGB4, TextureCompressionQuality.Normal);
                    EditorUtility.CompressTexture(tBc6h, TextureFormat.BC6H, TextureCompressionQuality.Normal);
                    EditorUtility.CompressTexture(tR16, TextureFormat.R16, TextureCompressionQuality.Normal);
                    EditorUtility.CompressTexture(tFloat, TextureFormat.RGBAFloat, TextureCompressionQuality.Normal);
                    Assert.Empty(errors);
                    Assert.Equal(TextureFormat.RGBA32, tPvrtc.format);
                    Assert.Equal(TextureFormat.RGBA32, tBc6h.format);
                    Assert.Equal(TextureFormat.RGBA32, tR16.format);
                    Assert.Equal(TextureFormat.RGBA32, tFloat.format);
                    foreach (var k in stubKeys)
                        Assert.Contains(stubCapture.Messages, m => m.Contains(k, StringComparison.Ordinal));
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                    foreach (var k in stubKeys) Stubs.Forget(k);
                }
            }
            finally
            {
                Application.logMessageReceived -= onLog;
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            var keys = new[]
            {
                "UnityEditor.AssetDatabase.ExportPackage",
                "UnityEditor.AssetDatabase.ExtractAsset",
                "UnityEditor.EditorUtility.CompressTexture",
            };
            foreach (var k in keys) Stubs.Forget(k);

            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new TestLogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                using var release = TestRelease.Pin(TestRelease.Unmeasured);
                var tex = MakePattern(4, 4, mipChain: false);
                m_Objects.Add(tex);

                AssetDatabase.ExportPackage(TextPath, Path.Combine(m_TempRoot, "unmeasured.unitypackage"));
                Assert.False(File.Exists(Path.Combine(m_TempRoot, "unmeasured.unitypackage")));
                Assert.Null(AssetDatabase.ExtractAsset(tex, "Assets/Extracted/Unmeasured.mat"));
                EditorUtility.CompressTexture(tex, TextureFormat.RGB24, TextureCompressionQuality.Normal);
                Assert.Equal(TextureFormat.RGBA32, tex.format);

                foreach (var k in keys)
                    Assert.Contains(capture.Messages, m => m.Contains(k, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var k in keys) Stubs.Forget(k);
            }
        }

        sealed class TestLogCapture : ILogHandler
        {
            internal readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) =>
                Messages.Add(exception?.ToString() ?? "");
        }
    }
}
