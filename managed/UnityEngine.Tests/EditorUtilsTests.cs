using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.AI;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditorUtilsTests
    {
        [Fact]
        public void ArrayUtilityMatchesUnityOperationsAndEdgeCases()
        {
            int[] arr = Array.Empty<int>();
            ArrayUtility.Add(ref arr, 10);
            ArrayUtility.AddRange(ref arr, new[] { 20, 30 });
            ArrayUtility.Insert(ref arr, 1, 15);
            Assert.Equal(new[] { 10, 15, 20, 30 }, arr);

            ArrayUtility.Insert(ref arr, 0, 5);
            ArrayUtility.Insert(ref arr, arr.Length, 40);
            Assert.Equal(new[] { 5, 10, 15, 20, 30, 40 }, arr);

            Assert.Equal(2, ArrayUtility.IndexOf(arr, 15));
            Assert.Equal(-1, ArrayUtility.IndexOf(arr, 99));
            ArrayUtility.Add(ref arr, 15);
            Assert.Equal(2, ArrayUtility.IndexOf(arr, 15));
            Assert.Equal(6, ArrayUtility.LastIndexOf(arr, 15));
            Assert.Equal(new List<int> { 15, 15 }, ArrayUtility.FindAll(arr, x => x == 15));
            Assert.Equal(20, ArrayUtility.Find(arr, x => x > 15));
            Assert.Equal(0, ArrayUtility.Find(arr, x => x > 100));
            Assert.Equal(3, ArrayUtility.FindIndex(arr, x => x > 15));
            Assert.Equal(-1, ArrayUtility.FindIndex(arr, x => x > 100));
            Assert.True(ArrayUtility.Contains(arr, 20));
            Assert.False(ArrayUtility.Contains(arr, 21));

            // Remove removes only the first occurrence.
            ArrayUtility.Remove(ref arr, 15);
            Assert.Equal(new[] { 5, 10, 20, 30, 40, 15 }, arr);
            ArrayUtility.RemoveAt(ref arr, 0);
            Assert.Equal(new[] { 10, 20, 30, 40, 15 }, arr);

            // Clear zeroes the old array elements before resizing to 0.
            var strs = new[] { "a", "b" };
            var backing = strs;
            ArrayUtility.Clear(ref strs);
            Assert.Empty(strs);
            Assert.Null(backing[0]);
            Assert.Null(backing[1]);

            // ArrayEquals vs ArrayReferenceEquals.
            string s1 = new string(new[] { 'x', 'y' });
            string s2 = new string(new[] { 'x', 'y' });
            Assert.True(ArrayUtility.ArrayEquals<string>(null, null));
            Assert.False(ArrayUtility.ArrayEquals(new[] { s1 }, null));
            Assert.True(ArrayUtility.ArrayEquals(new[] { s1 }, new[] { s2 }));
            Assert.Throws<NullReferenceException>(() => ArrayUtility.ArrayEquals(new string[] { null }, new string[] { null }));
            Assert.False(ArrayUtility.ArrayEquals(new[] { "a" }, new string[] { null }));

            Assert.True(ArrayUtility.ArrayReferenceEquals<string>(null, null));
            Assert.False(ArrayUtility.ArrayReferenceEquals(new[] { s1 }, null));
            Assert.True(ArrayUtility.ArrayReferenceEquals(new[] { s1 }, new[] { s1 }));
            Assert.False(ArrayUtility.ArrayReferenceEquals(new[] { s1 }, new[] { s2 }));
            Assert.True(ArrayUtility.ArrayReferenceEquals(new string[] { null }, new string[] { null }));
            Assert.False(ArrayUtility.ArrayReferenceEquals(new[] { 1 }, new[] { 1 }));

            int[] nullArr = null;
            Assert.Throws<NullReferenceException>(() => ArrayUtility.Add(ref nullArr, 1));
            Assert.Throws<NullReferenceException>(() => ArrayUtility.AddRange(ref nullArr, new[] { 1 }));
            Assert.Throws<ArgumentNullException>(() => ArrayUtility.Insert(ref nullArr, 0, 1));
            Assert.Throws<ArgumentNullException>(() => ArrayUtility.Remove(ref nullArr, 1));
            Assert.Throws<ArgumentNullException>(() => ArrayUtility.RemoveAt(ref nullArr, 0));
            Assert.Throws<ArgumentOutOfRangeException>(() => { var a = new[] { 1 }; ArrayUtility.Insert(ref a, 2, 0); });
            Assert.Throws<ArgumentOutOfRangeException>(() => { var a = new[] { 1 }; ArrayUtility.RemoveAt(ref a, 1); });
            Assert.Throws<NullReferenceException>(() => ArrayUtility.Clear(ref nullArr));
        }

        [Fact]
        public void GameObjectUtilityStaticFlagsAndNavMeshAreasMatchMeasuredRules()
        {
            var go = new GameObject("UtilGo");
            var child = new GameObject("UtilChild");
            child.transform.SetParent(go.transform, false);
            try
            {
                Assert.Equal((StaticEditorFlags)0, GameObjectUtility.GetStaticEditorFlags(go));
                Assert.False(GameObjectUtility.AreStaticEditorFlagsSet(go, 0));

                GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
                Assert.True(go.isStatic);
                Assert.Equal((StaticEditorFlags)0, GameObjectUtility.GetStaticEditorFlags(child));
                Assert.False(GameObjectUtility.AreStaticEditorFlagsSet(go, 0));
                Assert.True(GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI));
                // AreStaticEditorFlagsSet tests whether ANY requested bit is set.
                Assert.True(GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic));
                Assert.False(GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.BatchingStatic | StaticEditorFlags.OccluderStatic));

                GameObjectUtility.SetStaticEditorFlags(go, (StaticEditorFlags)(-1));
                Assert.Equal(-1, (int)GameObjectUtility.GetStaticEditorFlags(go));
                GameObjectUtility.SetStaticEditorFlags(go, (StaticEditorFlags)128);
                Assert.Equal(128, (int)GameObjectUtility.GetStaticEditorFlags(go));
                GameObjectUtility.SetStaticEditorFlags(go, 0);
                Assert.False(go.isStatic);
                EditorUtility.ClearDirty(go);
                GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
                Assert.True(EditorUtility.IsDirty(go));
                EditorUtility.ClearDirty(go);
                GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
                Assert.True(EditorUtility.IsDirty(go));

                Assert.Throws<ArgumentNullException>(() => GameObjectUtility.SetStaticEditorFlags(null, StaticEditorFlags.ContributeGI));
                Assert.Throws<ArgumentNullException>(() => GameObjectUtility.AreStaticEditorFlagsSet(null, StaticEditorFlags.ContributeGI));

#pragma warning disable CS0618
                Assert.Equal(0, GameObjectUtility.GetNavMeshArea(go));
                GameObjectUtility.SetNavMeshArea(go, 2);
                Assert.Equal(2, GameObjectUtility.GetNavMeshArea(go));
                Assert.Equal(2, GameObjectUtility.GetNavMeshLayer(go));
                EditorUtility.ClearDirty(go);
                GameObjectUtility.SetNavMeshArea(go, 2);
                Assert.True(EditorUtility.IsDirty(go));
                GameObjectUtility.SetNavMeshLayer(go, -1);
                Assert.Equal(-1, GameObjectUtility.GetNavMeshArea(go));
                GameObjectUtility.SetNavMeshArea(go, 100);
                Assert.Equal(100, GameObjectUtility.GetNavMeshArea(go));
                Assert.Throws<ArgumentNullException>(() => GameObjectUtility.GetNavMeshArea(null));
                Assert.Throws<ArgumentNullException>(() => GameObjectUtility.SetNavMeshArea(null, 1));

                Assert.Equal(0, GameObjectUtility.GetNavMeshAreaFromName("Walkable"));
                Assert.Equal(2, GameObjectUtility.GetNavMeshLayerFromName("Jump"));
                Assert.Equal(-1, GameObjectUtility.GetNavMeshAreaFromName("NoSuchArea"));
                Assert.Equal(3, GameObjectUtility.GetNavMeshAreaFromName(""));
                Assert.Equal(3, GameObjectUtility.GetNavMeshAreaFromName(null));
                Assert.Equal(NavMesh.GetAreaNames(), GameObjectUtility.GetNavMeshAreaNames());
                Assert.Equal(NavMesh.GetAreaNames(), GameObjectUtility.GetNavMeshLayerNames());
#pragma warning restore CS0618
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void GameObjectUtilitySetParentAndAlignAndInternalQueriesWork()
        {
            var parent = new GameObject("P") { layer = 7 };
            var child = new GameObject("C") { layer = 1 };
            var grand = new GameObject("G") { layer = 2 };
            var rectGo = new GameObject("R", typeof(RectTransform)) { layer = 3 };
            try
            {
                grand.transform.SetParent(child.transform, false);
                child.transform.localPosition = new Vector3(4f, 5f, 6f);
                child.transform.localRotation = Quaternion.Euler(10f, 20f, 30f);
                child.transform.localScale = new Vector3(2f, 3f, 4f);

                GameObjectUtility.SetParentAndAlign(child, parent);
                Assert.Same(parent.transform, child.transform.parent);
                Assert.Equal(Vector3.zero, child.transform.localPosition);
                Assert.Equal(Quaternion.identity, child.transform.localRotation);
                Assert.Equal(Vector3.one, child.transform.localScale);
                Assert.Equal(7, child.layer);
                Assert.Equal(7, grand.layer);

                var rt = rectGo.GetComponent<RectTransform>();
                rt.anchoredPosition = new Vector2(10f, -20f);
                rt.localPosition = new Vector3(10f, -20f, 30f);
                GameObjectUtility.SetParentAndAlign(rectGo, parent);
                Assert.Same(parent.transform, rt.parent);
                Assert.Equal(Vector2.zero, rt.anchoredPosition);
                Assert.Equal(0f, rt.localPosition.z);
                Assert.Equal(7, rectGo.layer);

                // Null parent is a no-op even with null child.
                child.transform.localPosition = new Vector3(1f, 2f, 3f);
                GameObjectUtility.SetParentAndAlign(child, null);
                Assert.Same(parent.transform, child.transform.parent);
                Assert.Equal(new Vector3(1f, 2f, 3f), child.transform.localPosition);
                GameObjectUtility.SetParentAndAlign(null, null);
                Assert.Throws<NullReferenceException>(() => GameObjectUtility.SetParentAndAlign(null, parent));

                var containsStatic = typeof(GameObjectUtility).GetMethod("ContainsStatic", BindingFlags.Static | BindingFlags.NonPublic);
                var containsMainStage = typeof(GameObjectUtility).GetMethod("ContainsMainStageGameObjects", BindingFlags.Static | BindingFlags.NonPublic);
                var hasChildren = typeof(GameObjectUtility).GetMethod("HasChildren", BindingFlags.Static | BindingFlags.NonPublic);
                Assert.False((bool)containsStatic.Invoke(null, new object[] { null }));
                Assert.False((bool)containsStatic.Invoke(null, new object[] { new GameObject[] { null, parent } }));
                GameObjectUtility.SetStaticEditorFlags(parent, StaticEditorFlags.OccluderStatic);
                Assert.True((bool)containsStatic.Invoke(null, new object[] { new GameObject[] { null, parent } }));
                Assert.False((bool)containsMainStage.Invoke(null, new object[] { null }));
                Assert.False((bool)containsMainStage.Invoke(null, new object[] { Array.Empty<GameObject>() }));
                Assert.True((bool)containsMainStage.Invoke(null, new object[] { new GameObject[] { null, parent } }));
                Assert.True((bool)hasChildren.Invoke(null, new object[] { new[] { parent } }));
                Assert.False((bool)hasChildren.Invoke(null, new object[] { new[] { grand } }));

                Assert.Equal(0xFFUL, GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(0xFFUL, parent));
                Assert.Throws<ArgumentNullException>(() => GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(0xFFUL, null));
            }
            finally
            {
                Object.DestroyImmediate(parent);
                if (child != null) Object.DestroyImmediate(child);
                if (rectGo != null) Object.DestroyImmediate(rectGo);
            }
        }

        static string Repo()
        {
            var dir = Directory.GetCurrentDirectory();
            while (!Directory.Exists(Path.Combine(dir, "tests", "projects"))) dir = Path.GetDirectoryName(dir);
            return dir;
        }

        [Fact]
        public void ObjectNamesUniqueSmartRenameAndDragTitleMatchEditor()
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-editor-utils-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            File.Copy(
                Path.Combine(Repo(), "tests", "projects", "settings", "ProjectSettings", "EditorSettings.asset"),
                Path.Combine(project, "ProjectSettings", "EditorSettings.asset"));
            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            ProjectInfo.ProjectPath = project;
            EditorSession.IsPlaying = true;
            SettingsAssets.Reset();

            var go = new GameObject("Alpha");
            var box = go.AddComponent<BoxCollider>();
            var dead = new GameObject("Dead");
            Object.DestroyImmediate(dead);
            try
            {
                EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.SpaceParenthesis;
                EditorSettings.gameObjectNamingDigits = 1;
                Assert.Equal("Foo", ObjectNames.GetUniqueName(null, "Foo"));
                Assert.Equal("", ObjectNames.GetUniqueName(new[] { "Foo" }, null));
                Assert.Equal(" (1)", ObjectNames.GetUniqueName(new string[] { null }, ""));
                Assert.Equal(" (1)", ObjectNames.GetUniqueName(new string[] { null }, null));
                Assert.Equal(" (2)", ObjectNames.GetUniqueName(new string[] { null, " (1)" }, ""));
                Assert.Equal("Foo (1)", ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo"));
                Assert.Equal("Foo (2)", ObjectNames.GetUniqueName(new[] { "Foo", "Foo (1)", "Foo (3)" }, "Foo"));
                Assert.Equal("Foo (6)", ObjectNames.GetUniqueName(new[] { "Foo (5)" }, "Foo (5)"));
                Assert.Equal("Foo (02)", ObjectNames.GetUniqueName(new[] { "Foo (01)" }, "Foo (01)"));
                Assert.Equal("Foo (10)", ObjectNames.GetUniqueName(new[] { "Foo (09)" }, "Foo (09)"));
                Assert.Equal("Foo (100)", ObjectNames.GetUniqueName(new[] { "Foo (99)" }, "Foo (99)"));
                Assert.Equal("Foo (01)", ObjectNames.GetUniqueName(new[] { "Foo (00)" }, "Foo (00)"));
                Assert.Equal("Foo (2147483647) (1)", ObjectNames.GetUniqueName(new[] { "Foo (2147483647)" }, "Foo (2147483647)"));
                Assert.Equal("Foo (2147483646) (1)", ObjectNames.GetUniqueName(new[] { "Foo (2147483646)", "Foo (2147483647)" }, "Foo (2147483646)"));
                Assert.Equal("Foo (9999999999) (1)", ObjectNames.GetUniqueName(new[] { "Foo (9999999999)" }, "Foo (9999999999)"));
                Assert.Equal(" (1)", ObjectNames.GetUniqueName(new[] { "" }, ""));

                EditorSettings.gameObjectNamingDigits = 3;
                Assert.Equal("Foo (005)", ObjectNames.GetUniqueName(new[] { "Foo (5)" }, "Foo (5)"));
                Assert.Equal("Foo (006)", ObjectNames.GetUniqueName(new[] { "Foo (5)", "Foo (005)" }, "Foo (5)"));
                Assert.Equal("Foo (001)", ObjectNames.GetUniqueName(new[] { "Foo (0)" }, "Foo (0)"));

                EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.Dot;
                EditorSettings.gameObjectNamingDigits = 1;
                Assert.Equal("Foo.06", ObjectNames.GetUniqueName(new[] { "Foo.05" }, "Foo.05"));
                EditorSettings.gameObjectNamingDigits = 2;
                Assert.Equal("Foo.01", ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo"));
                Assert.Equal("Foo.05", ObjectNames.GetUniqueName(new[] { "Foo.5" }, "Foo.5"));
                Assert.Equal("Foo.06", ObjectNames.GetUniqueName(new[] { "Foo.5", "Foo.05" }, "Foo.5"));

                EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.Underscore;
                EditorSettings.gameObjectNamingDigits = 2;
                Assert.Equal("Foo_05", ObjectNames.GetUniqueName(new[] { "Foo_5" }, "Foo_5"));
                EditorSettings.gameObjectNamingDigits = 3;
                Assert.Equal("Foo_001", ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo"));

                EditorUtility.ClearDirty(go);
                EditorUtility.ClearDirty(box);
                ObjectNames.SetNameSmart(box, "Beta");
                Assert.Equal("Beta", go.name);
                Assert.True(EditorUtility.IsDirty(go));
                Assert.False(EditorUtility.IsDirty(box));
                EditorUtility.ClearDirty(go);
                ObjectNames.SetNameSmart(box, "Beta");
                Assert.False(EditorUtility.IsDirty(go));
                ObjectNames.SetNameSmartWithInstanceID(go.GetInstanceID(), "Gamma");
                Assert.Equal("Gamma", go.name);
                Assert.True(EditorUtility.IsDirty(go));
                EditorUtility.ClearDirty(go);
                ObjectNames.SetNameSmart(go, "Gamma");
                Assert.False(EditorUtility.IsDirty(go));
                ObjectNames.SetNameSmart(go, null);
                Assert.Equal("", go.name);
                Assert.True(EditorUtility.IsDirty(go));
                ObjectNames.SetNameSmart(null, "Ignored");
                ObjectNames.SetNameSmart(dead, "Ignored");
                ObjectNames.SetNameSmartWithInstanceID(0, "Ignored");

                go.name = "Drag";
                Assert.Equal("Nothing Selected", ObjectNames.GetDragAndDropTitle(null));
                Assert.Equal("Nothing Selected", ObjectNames.GetDragAndDropTitle(dead));
                Assert.Equal("Drag (GameObject)", ObjectNames.GetDragAndDropTitle(go));
                Assert.Equal("Drag (BoxCollider)", ObjectNames.GetDragAndDropTitle(box));
            }
            finally
            {
                Object.DestroyImmediate(go);
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = beforePlaying;
                SettingsAssets.Reset();
                Directory.Delete(project, true);
            }
        }

        [Fact]
        public void RenameMainObjectUpdatesFoldersTextAssetsAndPlainPrefabsWithoutOverwritingShadersPluginsOrScriptedImporters()
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-rename-main-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "Assets"));
            var beforeProject = ProjectInfo.ProjectPath;
            ProjectInfo.ProjectPath = project;
            var guids = new List<string>();
            var objects = new List<Object>();

            void Register(string guid, string assetPath, Object obj, long fileId)
            {
                guids.Add(guid);
                objects.Add(obj);
                obj.IsPersistentAsset = true;
                var loaded = new LoadedFile { Guid = guid, Path = assetPath, MainObject = obj };
                loaded.Objects[fileId] = obj;
                AssetDatabaseRuntime.AddLoaded(loaded);
            }

            try
            {
                // Plain folder (including dot in folder name): updates to full folder name without dirtying.
                const string folderGuid = "11111111111111111111111111111101";
                Directory.CreateDirectory(Path.Combine(project, "Assets", "Folder.B"));
                File.WriteAllText(Path.Combine(project, "Assets", "Folder.B.meta"),
                    $"fileFormatVersion: 2\nguid: {folderGuid}\nfolderAsset: yes\nDefaultImporter:\n");
                var folderObj = DefaultAsset.Create("Folder.A", HideFlags.NotEditable);
                Register(folderGuid, "Assets/Folder.B", folderObj, DefaultAsset.FileId);
                AssetDatabase.RenameMainObject("Assets/Folder.B");
                Assert.Equal("Folder.B", folderObj.name);
                Assert.False(EditorUtility.IsDirty(folderObj));

                // TextScriptImporter text asset: updates to filename stem without dirtying.
                const string textGuid = "11111111111111111111111111111102";
                File.WriteAllText(Path.Combine(project, "Assets", "DocB.txt"), "hello");
                File.WriteAllText(Path.Combine(project, "Assets", "DocB.txt.meta"),
                    $"fileFormatVersion: 2\nguid: {textGuid}\nTextScriptImporter:\n");
                var textObj = new TextAsset("hello") { name = "DocA" };
                Register(textGuid, "Assets/DocB.txt", textObj, 4900000);
                AssetDatabase.RenameMainObject("Assets/DocB.txt");
                Assert.Equal("DocB", textObj.name);
                Assert.False(EditorUtility.IsDirty(textObj));

                // Shader (.shader): keeps declared ShaderLab name.
                const string shaderGuid = "11111111111111111111111111111103";
                File.WriteAllText(Path.Combine(project, "Assets", "Dup.shader"), "Shader \"Unbound/Dup\" {}");
                File.WriteAllText(Path.Combine(project, "Assets", "Dup.shader.meta"),
                    $"fileFormatVersion: 2\nguid: {shaderGuid}\nShaderImporter:\n");
                var shaderObj = Shader.Create("Unbound/Dup", 2000);
                Register(shaderGuid, "Assets/Dup.shader", shaderObj, 4800000);
                AssetDatabase.RenameMainObject("Assets/Dup.shader");
                Assert.Equal("Unbound/Dup", shaderObj.name);

                // Managed plug-in (.dll): keeps empty name.
                const string dllGuid = "11111111111111111111111111111104";
                File.WriteAllBytes(Path.Combine(project, "Assets", "ProbeSame.dll"), Array.Empty<byte>());
                File.WriteAllText(Path.Combine(project, "Assets", "ProbeSame.dll.meta"),
                    $"fileFormatVersion: 2\nguid: {dllGuid}\nPluginImporter:\n");
                var dllObj = DefaultAsset.Create("", HideFlags.None);
                Register(dllGuid, "Assets/ProbeSame.dll", dllObj, DefaultAsset.FileId);
                AssetDatabase.RenameMainObject("Assets/ProbeSame.dll");
                Assert.Equal("", dllObj.name);

                // Folder plug-in (.bundle): not treated as a plain folder, keeps stem name without extension.
                const string bundleGuid = "11111111111111111111111111111105";
                Directory.CreateDirectory(Path.Combine(project, "Assets", "Kit.bundle"));
                File.WriteAllText(Path.Combine(project, "Assets", "Kit.bundle.meta"),
                    $"fileFormatVersion: 2\nguid: {bundleGuid}\nPluginImporter:\n");
                var bundleObj = DefaultAsset.Create("Kit", HideFlags.None);
                Register(bundleGuid, "Assets/Kit.bundle", bundleObj, DefaultAsset.FileId);
                AssetDatabase.RenameMainObject("Assets/Kit.bundle");
                Assert.Equal("Kit", bundleObj.name);

                // Plain prefab (.prefab) renamed to a new stem: updates both loaded in-memory root name
                // (without dirtying) and on-disk root m_Name (tests/projects/prefabrootname renamePlain.*).
                const string prefabGuid = "11111111111111111111111111111106";
                var prefabPath = Path.Combine(project, "Assets", "Bar.prefab");
                File.WriteAllText(prefabPath, "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Foo\n");
                File.WriteAllText(prefabPath + ".meta",
                    $"fileFormatVersion: 2\nguid: {prefabGuid}\nPrefabImporter:\n");
                var prefabObj = new GameObject("Foo");
                Register(prefabGuid, "Assets/Bar.prefab", prefabObj, 1);
                EditorUtility.ClearDirty(prefabObj);
                AssetDatabase.RenameMainObject("Assets/Bar.prefab", "Assets/Foo.prefab");
                Assert.Equal("Bar", prefabObj.name);
                Assert.False(EditorUtility.IsDirty(prefabObj));
                Assert.Contains("  m_Name: Bar", File.ReadAllText(prefabPath));

                // ScriptedImporter asset (even with a TextAsset main object): keeps custom importer name.
                const string scriptedGuid = "11111111111111111111111111111107";
                File.WriteAllText(Path.Combine(project, "Assets", "OtherStem.custom"), "data");
                File.WriteAllText(Path.Combine(project, "Assets", "OtherStem.custom.meta"),
                    $"fileFormatVersion: 2\nguid: {scriptedGuid}\nScriptedImporter:\n");
                var scriptedObj = new TextAsset("data") { name = "CustomMain" };
                Register(scriptedGuid, "Assets/OtherStem.custom", scriptedObj, 4900000);
                AssetDatabase.RenameMainObject("Assets/OtherStem.custom");
                Assert.Equal("CustomMain", scriptedObj.name);

                // ScriptedImporter override on a .txt file (meta keeps TextScriptImporter: below importerOverride:):
                // keeps the overriding importer's custom name.
                const string overrideGuid = "11111111111111111111111111111108";
                File.WriteAllText(Path.Combine(project, "Assets", "OverriddenB.txt"), "data");
                File.WriteAllText(Path.Combine(project, "Assets", "OverriddenB.txt.meta"),
                    $"fileFormatVersion: 2\nguid: {overrideGuid}\nimporterOverride:\n  nativeImporterType: 2089858483\n  scriptedImporterType:\n    serializedVersion: 2\n    Hash: 0123456789abcdef0123456789abcdef\nTextScriptImporter:\n");
                var overrideObj = new TextAsset("data") { name = "OverrideMain" };
                Register(overrideGuid, "Assets/OverriddenB.txt", overrideObj, 4900000);
                AssetDatabase.RenameMainObject("Assets/OverriddenB.txt");
                Assert.Equal("OverrideMain", overrideObj.name);

                // Text file under StreamingAssets (DefaultImporter folder): keeps existing name.
                const string streamingGuid = "11111111111111111111111111111109";
                Directory.CreateDirectory(Path.Combine(project, "Assets", "StreamingAssets"));
                File.WriteAllText(Path.Combine(project, "Assets", "StreamingAssets", "StreamB.txt"), "data");
                File.WriteAllText(Path.Combine(project, "Assets", "StreamingAssets", "StreamB.txt.meta"),
                    $"fileFormatVersion: 2\nguid: {streamingGuid}\nTextScriptImporter:\n");
                var streamingObj = DefaultAsset.Create("StreamA", HideFlags.NotEditable);
                Register(streamingGuid, "Assets/StreamingAssets/StreamB.txt", streamingObj, DefaultAsset.FileId);
                AssetDatabase.RenameMainObject("Assets/StreamingAssets/StreamB.txt");
                Assert.Equal("StreamA", streamingObj.name);
            }
            finally
            {
                foreach (var g in guids) AssetDatabaseRuntime.Invalidate(g);
                foreach (var o in objects)
                    if (o != null) Object.DestroyImmediate(o, allowDestroyingAssets: true);
                ProjectInfo.ProjectPath = beforeProject;
                Directory.Delete(project, true);
            }
        }
    }
}
