using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Callbacks;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorGoCallbacksTests
    {
        sealed class RefHolder : MonoBehaviour
        {
            public int Value;
            public GameObject Linked;
            public RefHolder Peer;
        }

        sealed class CustomPreviewSO : ScriptableObject { }

        [CustomEditor(typeof(CustomPreviewSO))]
        sealed class CustomPreviewSOEditor : Editor
        {
            public static int DestroyCount;
            public override Texture2D RenderStaticPreview(string assetPath, Object[] subAssets, int width, int height)
            {
                var tex = new Texture2D(width, height, TextureFormat.RGBA32, false);
                tex.name = $"Prev:{assetPath}:{width}x{height}:{subAssets?.Length ?? -1}";
                return tex;
            }
            void OnDisable() => DestroyCount++;
        }

        #pragma warning disable 618
        sealed class SamplePostProcessAttribute : PostProcessAttribute
        {
            public SamplePostProcessAttribute(int order, int oldOrder)
            {
                m_CallbackOrder = order;
                m_PostprocessOrder = oldOrder;
            }
        }
        #pragma warning restore 618

        sealed class NodeA { }
        sealed class NodeB { }
        sealed class NodeC { }
        sealed class CycleX { }
        sealed class CycleY { }

        sealed class FakeCallback : OrderedCallbackCollection.Callback
        {
            readonly Type m_Type;
            readonly string m_Name;
            readonly Attribute[] m_Attributes;

            public FakeCallback(Type type, string name, params Attribute[] attributes)
            {
                m_Type = type;
                m_Name = name;
                m_Attributes = attributes ?? Array.Empty<Attribute>();
            }

            public override Type classType => m_Type;
            public override string name => m_Name;
            public override IEnumerable<T> GetCustomAttributes<T>() => m_Attributes.OfType<T>();
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.ToString()));
        }

        sealed class FakeCollection : OrderedCallbackCollection
        {
            readonly string m_Name;
            readonly Func<List<Callback>> m_Factory;

            public FakeCollection(string name, Func<List<Callback>> factory)
            {
                m_Name = name;
                m_Factory = factory;
            }

            public override string name => m_Name;
            public override List<Callback> GetCallbacks() => m_Factory();
        }

        static int StubHits(string id) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == id).Value;

        [Fact]
        public void GameObjectUtilityDuplicateAndMissingScriptHelpersMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal("GameObject/Center On Children", GameObjectUtility.GetFirstItemPathAfterGameObjectCreationMenuItems());

            Assert.Throws<ArgumentNullException>(() => GameObjectUtility.DuplicateGameObject(null));
            Assert.Throws<ArgumentNullException>(() => GameObjectUtility.DuplicateGameObjects(null));
            Assert.Throws<ArgumentNullException>(() => GameObjectUtility.DuplicateGameObjects(new GameObject[] { null }));
            Assert.Empty(GameObjectUtility.DuplicateGameObjects(Array.Empty<GameObject>()));
            Assert.Throws<ArgumentNullException>(() => GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(null));
            Assert.Throws<ArgumentNullException>(() => GameObjectUtility.RemoveMonoBehavioursWithMissingScript(null));

            var fakePrefab = new GameObject("PersistentAsset") { IsPersistentAsset = true, m_IsPrefabAsset = true };
            try
            {
                Assert.Throws<ArgumentException>(() => GameObjectUtility.DuplicateGameObject(fakePrefab));
                Assert.Throws<ArgumentException>(() => GameObjectUtility.DuplicateGameObjects(new[] { fakePrefab }));
            }
            finally
            {
                fakePrefab.IsPersistentAsset = false;
                fakePrefab.m_IsPrefabAsset = false;
                Object.DestroyImmediate(fakePrefab);
            }

            var root = new GameObject("DupRoot");
            var child = new GameObject("DupChild");
            child.transform.SetParent(root.transform, false);
            root.transform.position = new Vector3(1f, 2f, 3f);
            child.transform.localPosition = new Vector3(4f, 5f, 6f);
            root.layer = 5;
            root.SetActive(false);
            GameObjectUtility.SetStaticEditorFlags(root, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic);
            root.m_MissingScriptCount = 2;
            var holder = root.AddComponent<RefHolder>();
            holder.Value = 42;
            holder.Linked = child;
            holder.Peer = holder;

            var parent = new GameObject("Parent");
            var subA = new GameObject("SubA");
            var subB = new GameObject("SubB");
            subA.transform.SetParent(parent.transform, false);
            subB.transform.SetParent(parent.transform, false);

            var peerA = new GameObject("PeerA");
            var peerB = new GameObject("PeerB");
            var hA = peerA.AddComponent<RefHolder>();
            var hB = peerB.AddComponent<RefHolder>();
            hA.Peer = hB;
            hB.Peer = hA;

            var pcParent = new GameObject("PCParent");
            var pcChild = new GameObject("PCChild");
            pcChild.transform.SetParent(pcParent.transform, false);

            var toClean = new List<GameObject> { root, parent, peerA, peerB, pcParent };
            var prevSel = Selection.objects;
            Selection.activeGameObject = null;
            try
            {
                Undo.IncrementCurrentGroup();
                var dup1 = GameObjectUtility.DuplicateGameObject(root);
                toClean.Add(dup1);
                Assert.Equal("DupRoot (1)", dup1.name);
                Assert.False(dup1.activeSelf);
                Assert.Equal(5, dup1.layer);
                Assert.Equal(StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic, GameObjectUtility.GetStaticEditorFlags(dup1));
                Assert.Equal(new Vector3(1f, 2f, 3f), dup1.transform.position);
                Assert.Equal(1, dup1.transform.childCount);
                Assert.Equal(root.transform.GetSiblingIndex() + 1, dup1.transform.GetSiblingIndex());
                Assert.Null(Selection.activeGameObject);
                Assert.Equal("Paste DupRoot", Undo.GetCurrentGroupName());

                var dup1Child = dup1.transform.GetChild(0).gameObject;
                var dup1Holder = dup1.GetComponent<RefHolder>();
                Assert.Equal(42, dup1Holder.Value);
                Assert.Same(dup1Child, dup1Holder.Linked);
                Assert.Same(dup1Holder, dup1Holder.Peer);

                // Missing script count is cloned and removable.
                Assert.Equal(2, GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(dup1));
                Assert.Equal(2, GameObjectUtility.RemoveMonoBehavioursWithMissingScript(dup1));
                Assert.Equal(0, GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(dup1));
                Assert.Equal(0, GameObjectUtility.RemoveMonoBehavioursWithMissingScript(dup1));

                var dup2 = GameObjectUtility.DuplicateGameObject(root);
                toClean.Add(dup2);
                Assert.Equal("DupRoot (2)", dup2.name);

                // Child duplicate inserted right after SubA (index 1, before SubB at index 2).
                var subDup = GameObjectUtility.DuplicateGameObject(subA);
                Assert.Same(parent.transform, subDup.transform.parent);
                Assert.Equal(1, subDup.transform.GetSiblingIndex());
                Assert.Equal(2, subB.transform.GetSiblingIndex());

                // Peer cross-references remapped inside one shared map.
                Undo.IncrementCurrentGroup();
                var peerDups = GameObjectUtility.DuplicateGameObjects(new[] { peerA, peerB });
                toClean.AddRange(peerDups);
                Assert.Equal("Paste 2 Objects", Undo.GetCurrentGroupName());
                Assert.Equal(2, peerDups.Length);
                var dhA = peerDups[0].GetComponent<RefHolder>();
                var dhB = peerDups[1].GetComponent<RefHolder>();
                Assert.Same(dhB, dhA.Peer);
                Assert.Same(dhA, dhB.Peer);

                // Ancestor+descendant and repeated-element deduplication.
                var pcDups = GameObjectUtility.DuplicateGameObjects(new[] { pcParent, pcChild, pcParent });
                toClean.AddRange(pcDups);
                Assert.Single(pcDups);
                Assert.Equal("PCParent (1)", pcDups[0].name);
                Assert.Equal(1, pcDups[0].transform.childCount);

                // Two siblings under a parent: each duplicate is inserted right after its original.
                var sibParent = new GameObject("SibParent");
                toClean.Add(sibParent);
                var sib0 = new GameObject("Sib0");
                var sib1 = new GameObject("Sib1");
                var sib2 = new GameObject("Sib2");
                var sib3 = new GameObject("Sib3");
                foreach (var s in new[] { sib0, sib1, sib2, sib3 })
                    s.transform.SetParent(sibParent.transform, false);
                var sibDups = GameObjectUtility.DuplicateGameObjects(new[] { sib1, sib2 });
                Assert.Equal(2, sibDups.Length);
                var sibOrder = Enumerable.Range(0, sibParent.transform.childCount)
                    .Select(i => sibParent.transform.GetChild(i).name)
                    .ToArray();
                Assert.Equal(new[] { "Sib0", "Sib1", "Sib1 (1)", "Sib2", "Sib2 (1)", "Sib3" }, sibOrder);
            }
            finally
            {
                Selection.objects = prevSel;
                foreach (var go in toClean)
                    if (go != null) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CallbackAttributesAndOrderedCallbackCollectionWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var raType = new RunAfterClassAttribute(typeof(string));
            var raAqn = new RunAfterClassAttribute(typeof(int).AssemblyQualifiedName);
            var raBad = new RunAfterClassAttribute("No.Such.Type, NoSuchAsm");
            var raEmpty = new RunAfterClassAttribute("");
            Assert.Equal(typeof(string), raType.classType);
            Assert.Equal(typeof(int), raAqn.classType);
            Assert.Null(raBad.classType);
            Assert.Null(raEmpty.classType);
            Assert.Throws<ArgumentNullException>(() => new RunAfterClassAttribute((string)null));

            var rbType = new RunBeforeClassAttribute(typeof(string));
            var rbAqn = new RunBeforeClassAttribute(typeof(int).AssemblyQualifiedName);
            var rbBad = new RunBeforeClassAttribute("No.Such.Type, NoSuchAsm");
            var rbEmpty = new RunBeforeClassAttribute("");
            Assert.Equal(typeof(string), rbType.classType);
            Assert.Equal(typeof(int), rbAqn.classType);
            Assert.Null(rbBad.classType);
            Assert.Null(rbEmpty.classType);
            Assert.Throws<ArgumentNullException>(() => new RunBeforeClassAttribute((string)null));

            Assert.Equal("MyAsm", new RunAfterAssemblyAttribute("MyAsm").assemblyName);
            Assert.Equal("OtherAsm", new RunBeforeAssemblyAttribute("OtherAsm").assemblyName);
            Assert.Equal("com.unity.test", new RunAfterPackageAttribute("com.unity.test").packageName);
            Assert.Equal("com.unity.other", new RunBeforePackageAttribute("com.unity.other").packageName);

            Assert.Equal(1, new RegisterPluginsAttribute().callbackOrder);
            Assert.Equal(7, new RegisterPluginsAttribute(7).callbackOrder);

            var pp = new SamplePostProcessAttribute(5, 15);
            Assert.Equal(5, pp.callbackOrder);
            #pragma warning disable 618
            Assert.Equal(15, pp.GetPostprocessOrder);
            #pragma warning restore 618

            // Topological sort: C -> B -> A via RunAfterClass and RunBeforeClass.
            var col = new FakeCollection("TestPass", () => new List<OrderedCallbackCollection.Callback>
            {
                new FakeCallback(typeof(NodeA), "NodeA", new RunAfterClassAttribute(typeof(NodeB))),
                new FakeCallback(typeof(NodeB), "NodeB"),
                new FakeCallback(typeof(NodeC), "NodeC", new RunBeforeClassAttribute(typeof(NodeB))),
            });
            var sorted = col.sortedCallbacks;
            Assert.Equal(new[] { "NodeC", "NodeB", "NodeA" }, sorted.Select(c => c.name).ToArray());
            Assert.Same(sorted, col.sortedCallbacks);

            // Assembly ordering: RunAfterAssembly and RunBeforeAssembly across distinct assemblies.
            string coreAsmName = typeof(string).Assembly.GetName().Name;
            string engineAsmName = typeof(GameObject).Assembly.GetName().Name;
            var asmCol = new FakeCollection("AsmPass", () => new List<OrderedCallbackCollection.Callback>
            {
                new FakeCallback(typeof(NodeA), "AfterCore", new RunAfterAssemblyAttribute(coreAsmName)),
                new FakeCallback(typeof(string), "CoreType"),
                new FakeCallback(typeof(GameObject), "BeforeCore", new RunBeforeAssemblyAttribute(coreAsmName)),
            });
            Assert.Equal(new[] { "BeforeCore", "CoreType", "AfterCore" }, asmCol.sortedCallbacks.Select(c => c.name).ToArray());

            // Package ordering: RunAfterPackage and RunBeforePackage using each callback's packageName.
            var pkgField = typeof(OrderedCallbackCollection.Callback).GetField("m_PackageName", BindingFlags.Instance | BindingFlags.NonPublic);
            FakeCallback WithPkg(Type t, string n, string pkg, params Attribute[] attrs)
            {
                var cb = new FakeCallback(t, n, attrs);
                pkgField.SetValue(cb, pkg);
                return cb;
            }
            var pkgCol = new FakeCollection("PkgPass", () => new List<OrderedCallbackCollection.Callback>
            {
                WithPkg(typeof(NodeA), "PkgAfter", "com.test.a", new RunAfterPackageAttribute("com.test.mid")),
                WithPkg(typeof(NodeB), "PkgMid", "com.test.mid"),
                WithPkg(typeof(NodeC), "PkgBefore", "com.test.z", new RunBeforePackageAttribute("com.test.mid")),
            });
            Assert.Equal(new[] { "PkgBefore", "PkgMid", "PkgAfter" }, pkgCol.sortedCallbacks.Select(c => c.name).ToArray());
            Assert.Equal(engineAsmName, typeof(GameObject).Assembly.GetName().Name);

            // Cycle detection omits cyclic nodes, logs Unity's exact cycle error format, and diagram writes .dot + logs Stubs.Ignored.
            var cyclic = new FakeCollection("CyclePass", () => new List<OrderedCallbackCollection.Callback>
            {
                new FakeCallback(typeof(CycleX), "CycleX", new RunAfterClassAttribute(typeof(CycleY))),
                new FakeCallback(typeof(CycleY), "CycleY", new RunAfterClassAttribute(typeof(CycleX))),
                new FakeCallback(typeof(NodeA), "NodeA"),
            });
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            List<OrderedCallbackCollection.Callback> cycleSorted;
            try
            {
                cycleSorted = cyclic.GenerateSortedCallbacks();
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
            Assert.Equal(new[] { "NodeA" }, cycleSorted.Select(c => c.name).ToArray());
            var cycleErr = Assert.Single(capture.Entries, e => e.Type == LogType.Error);
            Assert.Contains("Found cycles in callback dependency graph for CyclePass.\nThe following nodes could not be added:\n", cycleErr.Message);
            Assert.Contains("CycleX", cycleErr.Message);
            Assert.Contains("CycleY", cycleErr.Message);
            Assert.Contains("<color=red>CycleX</color>", cycleErr.Message);

            string dotPath = Path.Combine(Path.GetTempPath(), $"unbound_cb_{Guid.NewGuid():N}.dot");
            int dotIgnoredBefore = StubHits("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateDependencyDiagram");
            try
            {
                prevHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = new CapturingLogHandler();
                try { cyclic.GenerateDependencyDiagram(dotPath); }
                finally { Debug.unityLogger.logHandler = prevHandler; }
                string dot = File.ReadAllText(dotPath);
                Assert.Contains("digraph DependenciesDiagram {", dot);
                Assert.Contains("<CycleX>", dot);
                Assert.Contains("<CycleY>", dot);
                Assert.True(StubHits("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateDependencyDiagram") > dotIgnoredBefore);
            }
            finally
            {
                if (File.Exists(dotPath)) File.Delete(dotPath);
            }
        }

        [Fact]
        public void EditorGuiUtilityScopesIconsAndDomainReloadCleanupWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var orig = EditorGUIUtility.GetIconSize();
            EditorGUIUtility.SetIconSize(new Vector2(12f, 14f));
            try
            {
                using (var outer = new EditorGUIUtility.IconSizeScope(new Vector2(32f, 32f)))
                {
                    Assert.Equal(new Vector2(32f, 32f), EditorGUIUtility.GetIconSize());
                    using (new EditorGUIUtility.IconSizeScope(new Vector2(64f, 48f)))
                        Assert.Equal(new Vector2(64f, 48f), EditorGUIUtility.GetIconSize());
                    Assert.Equal(new Vector2(32f, 32f), EditorGUIUtility.GetIconSize());
                    outer.Dispose();
                    Assert.Equal(new Vector2(12f, 14f), EditorGUIUtility.GetIconSize());
                }
                Assert.Equal(new Vector2(12f, 14f), EditorGUIUtility.GetIconSize());
            }
            finally
            {
                EditorGUIUtility.SetIconSize(orig);
            }

            int calls = 0;
            Action<Rect, SerializedProperty> cb = (_, _) => calls++;
            using (var scope = new EditorGUIUtility.PropertyCallbackScope(cb))
            {
                EditorGUIUtility.NotifyBeginProperty(default, null);
                Assert.Equal(1, calls);
                scope.Dispose();
                EditorGUIUtility.NotifyBeginProperty(default, null);
                Assert.Equal(1, calls);
            }
            using (new EditorGUIUtility.PropertyCallbackScope(null)) { }

            Assert.Null(EditorGUIUtility.LoadGeneratedIconOrNormalIcon(null));
            Assert.Null(EditorGUIUtility.LoadGeneratedIconOrNormalIcon(""));
            Assert.Null(EditorGUIUtility.LoadGeneratedIconOrNormalIcon("NoSuchIcon_XYZ_12345"));

            float prevPpp = GUIUtility.pixelsPerPoint;
            int hidpiIgnoredBefore = StubHits("UnityEditor.EditorGUIUtility.LoadGeneratedIconOrNormalIcon.HiDPI");
            try
            {
                GUIUtility.pixelsPerPoint = 2f;
                Assert.Null(EditorGUIUtility.LoadGeneratedIconOrNormalIcon("NoSuchIcon_XYZ_12345"));
                Assert.True(StubHits("UnityEditor.EditorGUIUtility.LoadGeneratedIconOrNormalIcon.HiDPI") > hidpiIgnoredBefore);
            }
            finally
            {
                GUIUtility.pixelsPerPoint = prevPpp;
            }

            var tmp = new Texture2D(2, 2);
            EditorGUIUtility.RegisterResourceForCleanupOnDomainReload(tmp);
            EditorGUIUtility.RegisterResourceForCleanupOnDomainReload(tmp);
            EditorGUIUtility.RegisterResourceForCleanupOnDomainReload(null);
            EditorGUIUtility.CleanupDomainReloadResources();
            Assert.True(tmp == null);
        }

        [Fact]
        public void ApplicationTitleDescriptorAndMainWindowTitleWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            #pragma warning disable 618
            var d5 = new ApplicationTitleDescriptor("MyProj", "6000.0.71f1", "MyScene", "Android", false);
            #pragma warning restore 618
            Assert.Equal("", d5.title);
            Assert.Equal("MyProj", d5.projectName);
            Assert.Equal("Unity", d5.unityProductName);
            Assert.Equal("6000.0.71f1", d5.unityVersion);
            Assert.Equal("MyScene", d5.activeSceneName);
            Assert.Equal("Android", d5.targetName);
            Assert.False(d5.codeCoverageEnabled);

            var d6 = new ApplicationTitleDescriptor("ProjA", "UnityPro", "6000.0.71f1", "SceneB", "", true);
            string expected5 = Application.platform == RuntimePlatform.OSXEditor
                ? "MyScene - MyProj - Android - Unity (6000.0.71f1)"
                : "MyProj - MyScene - Android - Unity (6000.0.71f1)";
            string expected6 = Application.platform == RuntimePlatform.OSXEditor
                ? "SceneB - ProjA - UnityPro (6000.0.71f1) [CODE COVERAGE]"
                : "ProjA - SceneB - UnityPro (6000.0.71f1) [CODE COVERAGE]";
            Assert.Equal(expected5, EditorApplication.GetDefaultMainWindowTitle(d5));
            Assert.Equal(expected6, EditorApplication.GetDefaultMainWindowTitle(d6));
            Assert.Throws<NullReferenceException>(() => EditorApplication.GetDefaultMainWindowTitle(null));

            var cur = EditorApplication.GetApplicationTitleDescriptor();
            Assert.Equal("Unity 6.0", cur.unityProductName);
            Assert.Equal(Application.unityVersion, cur.unityVersion);
            Assert.False(cur.codeCoverageEnabled);
            Assert.False(string.IsNullOrEmpty(cur.title));

            Action<ApplicationTitleDescriptor> hook = desc => desc.title = "HOOK:" + desc.unityProductName;
            EditorApplication.updateMainWindowTitle += hook;
            try
            {
                Assert.Equal("HOOK:Unity 6.0", EditorApplication.BuildMainWindowTitle());
            }
            finally
            {
                EditorApplication.updateMainWindowTitle -= hook;
            }
        }

        [Fact]
        public void AssetPreviewAndUpdaterHelpersMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("APTest");
            var custom = ScriptableObject.CreateInstance<CustomPreviewSO>();
            try
            {
                Assert.Null(AssetPreview.GetMiniTypeThumbnail((Object)null));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnail((Object)go));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnailFromClassID(1));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnailFromClassID(4));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnailFromClassID(21));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnailFromClassID(28));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnailFromClassID(114));
                Assert.Null(AssetPreview.GetMiniTypeThumbnailFromClassID(-1));
                Assert.Null(AssetPreview.GetMiniTypeThumbnailFromClassID(999999));

                Assert.False(AssetPreview.IsLoadingAssetPreview(0));
                Assert.False(AssetPreview.IsLoadingAssetPreview(go.GetInstanceID(), 1));
                Assert.False(AssetPreview.IsLoadingAssetPreviews());
                Assert.False(AssetPreview.IsLoadingAssetPreviews(1));
                Assert.False(AssetPreview.HasAnyNewPreviewTexturesAvailable());
                Assert.False(AssetPreview.HasAnyNewPreviewTexturesAvailable(1));
                Assert.False(AssetPreview.HasAssetPreview(go.GetInstanceID(), 0));
                Assert.Null(AssetPreview.GetAssetPreview(null));
                Assert.Null(AssetPreview.GetAssetPreview(go));
                int previewIgnoredBefore = StubHits("UnityEditor.AssetPreview.GetAssetPreview");
                custom.IsPersistentAsset = true;
                try
                {
                    Assert.Null(AssetPreview.GetAssetPreview(custom));
                    Assert.True(StubHits("UnityEditor.AssetPreview.GetAssetPreview") > previewIgnoredBefore);
                }
                finally
                {
                    custom.IsPersistentAsset = false;
                }
                Assert.Null(AssetPreview.GetAssetPreviewFromGUID(""));
                Assert.Null(AssetPreview.GetAssetPreviewFromGUID("00000000000000000000000000000000", 0));
                AssetPreview.SetPreviewTextureCacheSize(32);
                AssetPreview.SetPreviewTextureCacheSize(32, 1);
                AssetPreview.ClearTemporaryAssetPreviews();
                AssetPreview.DeletePreviewTextureManagerByID(1);

                CustomPreviewSOEditor.DestroyCount = 0;
                var assemblies = (List<Assembly>)typeof(GameDomain).GetField("s_Assemblies", BindingFlags.Static | BindingFlags.NonPublic).GetValue(null);
                var generation = typeof(GameDomain).GetField("s_Generation", BindingFlags.Static | BindingFlags.NonPublic);
                var prevAssemblies = assemblies.ToArray();
                int prevGen = (int)generation.GetValue(null);
                try
                {
                    if (!assemblies.Contains(typeof(EditorGoCallbacksTests).Assembly))
                    {
                        assemblies.Add(typeof(EditorGoCallbacksTests).Assembly);
                        generation.SetValue(null, prevGen + 1);
                    }
                    var prev = AssetPreviewUpdater.CreatePreview(custom, Array.Empty<Object>(), "Assets/X.asset", 32, 24);
                    Assert.NotNull(prev);
                    Assert.Equal("Prev:Assets/X.asset:32x24:0", prev.name);
                    Assert.Equal(32, prev.width);
                    Assert.Equal(24, prev.height);
                    Assert.Equal(1, CustomPreviewSOEditor.DestroyCount);
                    Object.DestroyImmediate(prev);

                    var prev128 = AssetPreviewUpdater.CreatePreviewForAsset(custom, Array.Empty<Object>(), "Assets/Y.asset");
                    Assert.NotNull(prev128);
                    Assert.Equal(128, prev128.width);
                    Assert.Equal(128, prev128.height);
                    Object.DestroyImmediate(prev128);

                    Assert.Null(AssetPreviewUpdater.CreatePreview(go, Array.Empty<Object>(), "Assets/G.prefab", 32, 24));
                }
                finally
                {
                    assemblies.Clear();
                    assemblies.AddRange(prevAssemblies);
                    generation.SetValue(null, prevGen + 2);
                }

                // ClearForDomainReload must invalidate (not mark empty cache fresh) so built-in editors rebuild.
                CustomEditorAttributes.ClearForDomainReload();
                Assert.Equal(
                    typeof(UnityEditor.AssetImporters.ScriptedImporterEditor),
                    CustomEditorAttributes.FindCustomEditorTypeByType(typeof(UnityEditor.AssetImporters.ScriptedImporter), false));
            }
            finally
            {
                Object.DestroyImmediate(custom);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void BuildPipelinePostprocessBuildPlayerAndParseMenuNameWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.True(BuildPipeline.ValidateScenePaths(null, out var err) && err == "");
            Assert.True(BuildPipeline.ValidateScenePaths(Array.Empty<string>(), out err) && err == "");
            Assert.True(BuildPipeline.ValidateScenePaths(new[] { "Assets/A.unity", "Assets\\B.unity" }, out err) && err == "");
            Assert.False(BuildPipeline.ValidateScenePaths(new[] { "Assets///Bad.unity" }, out err));
            Assert.Equal("Scene path \"Assets///Bad.unity\" contains invalid directory separators.", err);
            Assert.False(BuildPipeline.ValidateScenePaths(new[] { "Assets\\\\\\Bad.unity" }, out err));
            Assert.Equal("Scene path \"Assets\\\\\\Bad.unity\" contains invalid directory separators.", err);
            Assert.Throws<NullReferenceException>(() => BuildPipeline.ValidateScenePaths(new string[] { null }, out _));

            // Use a controlled fake DataPath with AndroidPlayer and iOSSupport installed (and Win64/WebGL uninstalled).
            string fakeRoot = Path.Combine(Path.GetTempPath(), $"unbound_unity_data_{Guid.NewGuid():N}");
            string fakeData = Path.Combine(fakeRoot, "Unity.app", "Contents");
            Directory.CreateDirectory(Path.Combine(fakeData, "PlaybackEngines", "AndroidPlayer"));
            Directory.CreateDirectory(Path.Combine(fakeData, "PlaybackEngines", "iOSSupport"));
            string prevDataPath = UnityInstallInfo.DataPath;
            var prevTarget = EditorUserBuildSettingsInfo.ActiveBuildTarget;
            bool prevAab = EditorUserBuildSettings.buildAppBundle;
            bool prevExport = EditorUserBuildSettings.exportAsGoogleAndroidProject;
            try
            {
                UnityInstallInfo.DataPath = fakeData;

                var hostTarget = OperatingSystem.IsMacOS() ? BuildTarget.StandaloneOSX : BuildTarget.StandaloneLinux64;
                Assert.False(BuildPipeline.IsBuildPlatformSupported(BuildTarget.NoTarget));
                Assert.True(BuildPipeline.IsBuildPlatformSupported(hostTarget));
                Assert.True(BuildPipeline.IsBuildPlatformSupported(BuildTarget.Android));
                Assert.True(BuildPipeline.IsBuildPlatformSupported(BuildTarget.iOS));
                Assert.False(BuildPipeline.IsBuildPlatformSupported(BuildTarget.StandaloneWindows64));
                Assert.False(BuildPipeline.IsBuildPlatformSupported(BuildTarget.WebGL));

                Assert.Equal(OperatingSystem.IsMacOS() ? "macos" : "linux", BuildTargetDiscovery.GetPlatformProfileSuffix(hostTarget));
                Assert.Equal("linux", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.Android));
                Assert.Equal("macos", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.iOS));
                Assert.Equal("", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.StandaloneWindows64));
                Assert.Equal("", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.WebGL));
                Assert.Equal("", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.NoTarget));

                Assert.False(BuildPipeline.ValidateLocationPathNameForBuildTarget("", BuildTarget.Android, 0, BuildOptions.None, out err));
                Assert.Equal("The 'locationPathName' parameter for BuildPipeline.BuildPlayer should not be null or empty.", err);
                Assert.True(BuildPipeline.ValidateLocationPathNameForBuildTarget("", BuildTarget.Android, 0, BuildOptions.InstallInBuildFolder, out err) && err == "");
                Assert.False(BuildPipeline.ValidateLocationPathNameForBuildTarget("", BuildTarget.WebGL, 0, BuildOptions.InstallInBuildFolder, out err));
                Assert.False(BuildPipeline.ValidateLocationPathNameForBuildTarget("Builds/And/", BuildTarget.Android, 0, BuildOptions.None, out err));
                Assert.Contains("expected a path with the extension '.apk'.", err);
                Assert.True(BuildPipeline.ValidateLocationPathNameForBuildTarget("Builds/Web/", BuildTarget.WebGL, 0, BuildOptions.None, out err));
                Assert.True(BuildPipeline.ValidateLocationPathNameForBuildTarget("Builds/And/Game.apk", BuildTarget.Android, 0, BuildOptions.None, out err));

                Assert.Equal(PlayerConnectionInitiateMode.PlayerListens, BuildPipeline.GetPlayerConnectionInitiateMode(hostTarget, BuildOptions.None));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerConnectsToHost, BuildPipeline.GetPlayerConnectionInitiateMode(hostTarget, BuildOptions.ConnectToHost));
                var expectedHostProf = OperatingSystem.IsMacOS()
                    ? PlayerConnectionInitiateMode.PlayerConnectsToHost
                    : PlayerConnectionInitiateMode.PlayerListens;
                Assert.Equal(expectedHostProf, BuildPipeline.GetPlayerConnectionInitiateMode(hostTarget, BuildOptions.ConnectWithProfiler));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerConnectsToHost, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.Android, BuildOptions.ConnectWithProfiler));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerConnectsToHost, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.iOS, BuildOptions.ConnectWithProfiler));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerListens, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.StandaloneWindows64, BuildOptions.ConnectWithProfiler));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerListens, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.WebGL, BuildOptions.ConnectWithProfiler));
                Assert.Equal(PlayerConnectionInitiateMode.PlayerListens, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.NoTarget, BuildOptions.ConnectWithProfiler));

                EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.Android;
                Assert.Equal("unityjit-linux", BuildPipeline.CompatibilityProfileToClassLibFolder(ApiCompatibilityLevel.NET_Unity_4_8));
                Assert.Equal("unityaot-linux", BuildPipeline.CompatibilityProfileToClassLibFolder(ApiCompatibilityLevel.NET_Standard));
                EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.iOS;
                Assert.Equal("unityjit-macos", BuildPipeline.CompatibilityProfileToClassLibFolder(ApiCompatibilityLevel.NET_Unity_4_8));
                EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.StandaloneWindows64;
                Assert.Equal("unityjit-", BuildPipeline.CompatibilityProfileToClassLibFolder(ApiCompatibilityLevel.NET_Unity_4_8));
                Assert.Equal("unityjit", BuildPipeline.CompatibilityProfileToClassLibFolder((ApiCompatibilityLevel)999));

                Assert.EndsWith("Tools", BuildPipeline.GetBuildToolsDirectory(hostTarget));
                Assert.Equal(
                    BuildPipeline.GetPlaybackEngineDirectory(hostTarget, BuildOptions.None, false),
                    BuildPipeline.GetPlaybackEngineDirectory(BuildTargetGroup.Standalone, hostTarget, BuildOptions.None, false));
                Assert.Equal(
                    BuildPipeline.GetPlaybackEngineDirectory(hostTarget, BuildOptions.None, false),
                    BuildPipeline.GetPlaybackEngineDirectory(BuildTargetGroup.iOS, hostTarget, BuildOptions.None, false));

                EditorUserBuildSettings.buildAppBundle = false;
                EditorUserBuildSettings.exportAsGoogleAndroidProject = false;
                Assert.Equal("apk", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.Android, 0, BuildOptions.None));
                Assert.Equal("apk", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.Android, BuildOptions.None));
                Assert.Equal("apk", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTargetGroup.Android, BuildTarget.Android, BuildOptions.None));
                EditorUserBuildSettings.buildAppBundle = true;
                Assert.Equal("aab", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.Android, 0, BuildOptions.None));
                EditorUserBuildSettings.exportAsGoogleAndroidProject = true;
                Assert.Equal("", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.Android, 0, BuildOptions.None));
                Assert.Equal("", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.iOS, 0, BuildOptions.None));
                Assert.Equal(OperatingSystem.IsMacOS() ? "app" : "x86_64", PostprocessBuildPlayer.GetExtensionForBuildTarget(hostTarget, 0, BuildOptions.None));
                Assert.Equal(OperatingSystem.IsMacOS() ? "" : "x86_64", PostprocessBuildPlayer.GetExtensionForBuildTarget(hostTarget, (int)StandaloneBuildSubtarget.Server, BuildOptions.None));
                // Uninstalled target returns empty extension and false for capabilities.
                Assert.Equal("", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.StandaloneWindows64, 0, BuildOptions.None));
                Assert.False(PostprocessBuildPlayer.SupportsInstallInBuildFolder(BuildTarget.StandaloneWindows64));
                Assert.False(PostprocessBuildPlayer.SupportsLz4Compression(BuildTarget.StandaloneWindows64));
                Assert.True(PostprocessBuildPlayer.SupportsInstallInBuildFolder(BuildTarget.Android));
                Assert.True(PostprocessBuildPlayer.SupportsInstallInBuildFolder(BuildTarget.iOS));
                Assert.True(PostprocessBuildPlayer.SupportsInstallInBuildFolder(hostTarget));
                Assert.True(PostprocessBuildPlayer.SupportsLz4Compression(BuildTarget.Android));
                Assert.True(PostprocessBuildPlayer.SupportsLz4Compression(BuildTargetGroup.Android, BuildTarget.Android));
                Assert.True(PostprocessBuildPlayer.SupportsLz4Compression(BuildTarget.iOS));
                Assert.True(PostprocessBuildPlayer.SupportsLz4Compression(hostTarget));
                Assert.Throws<ArgumentException>(() => PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.NoTarget, 0, BuildOptions.None));
                Assert.Throws<ArgumentException>(() => PostprocessBuildPlayer.SupportsInstallInBuildFolder(BuildTarget.NoTarget));
                Assert.Throws<ArgumentException>(() => PostprocessBuildPlayer.SupportsLz4Compression(BuildTarget.NoTarget));

                // Unmeasured installed targets (e.g. WindowsStandaloneSupport, WebGLSupport) report Stubs.Ignored loudly.
                Directory.CreateDirectory(Path.Combine(fakeData, "PlaybackEngines", "WindowsStandaloneSupport"));
                Directory.CreateDirectory(Path.Combine(fakeData, "PlaybackEngines", "WebGLSupport"));
                Assert.True(BuildPipeline.IsBuildPlatformSupported(BuildTarget.StandaloneWindows64));
                Assert.True(BuildPipeline.IsBuildPlatformSupported(BuildTarget.WebGL));

                int connWinBefore = StubHits("UnityEditor.BuildPipeline.GetPlayerConnectionInitiateMode.StandaloneWindows64");
                Assert.Equal(PlayerConnectionInitiateMode.PlayerListens, BuildPipeline.GetPlayerConnectionInitiateMode(BuildTarget.StandaloneWindows64, BuildOptions.ConnectWithProfiler));
                Assert.True(StubHits("UnityEditor.BuildPipeline.GetPlayerConnectionInitiateMode.StandaloneWindows64") > connWinBefore);

                int suffixWebBefore = StubHits("UnityEditor.BuildTargetDiscovery.GetPlatformProfileSuffix.WebGL");
                Assert.Equal("linux", BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.WebGL));
                Assert.True(StubHits("UnityEditor.BuildTargetDiscovery.GetPlatformProfileSuffix.WebGL") > suffixWebBefore);

                int extWinBefore = StubHits("UnityEditor.PostprocessBuildPlayer.GetExtensionForBuildTarget.StandaloneWindows64");
                Assert.Equal("", PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.StandaloneWindows64, (int)StandaloneBuildSubtarget.Server, BuildOptions.None));
                Assert.True(StubHits("UnityEditor.PostprocessBuildPlayer.GetExtensionForBuildTarget.StandaloneWindows64") > extWinBefore);

                int instWebBefore = StubHits("UnityEditor.PostprocessBuildPlayer.SupportsInstallInBuildFolder.WebGL");
                Assert.False(PostprocessBuildPlayer.SupportsInstallInBuildFolder(BuildTarget.WebGL));
                Assert.True(StubHits("UnityEditor.PostprocessBuildPlayer.SupportsInstallInBuildFolder.WebGL") > instWebBefore);

                int lz4WebBefore = StubHits("UnityEditor.PostprocessBuildPlayer.SupportsLz4Compression.WebGL");
                Assert.False(PostprocessBuildPlayer.SupportsLz4Compression(BuildTarget.WebGL));
                Assert.True(StubHits("UnityEditor.PostprocessBuildPlayer.SupportsLz4Compression.WebGL") > lz4WebBefore);
            }
            finally
            {
                UnityInstallInfo.DataPath = prevDataPath;
                EditorUserBuildSettingsInfo.ActiveBuildTarget = prevTarget;
                EditorUserBuildSettings.buildAppBundle = prevAab;
                EditorUserBuildSettings.exportAsGoogleAndroidProject = prevExport;
                if (Directory.Exists(fakeRoot)) Directory.Delete(fakeRoot, true);
            }

            string bundlePath = Path.Combine(Path.GetTempPath(), $"unbound_bundle_{Guid.NewGuid():N}");
            string manifestPath = bundlePath + ".manifest";
            try
            {
                Assert.False(BuildPipeline.GetCRCForAssetBundle(bundlePath, out uint crc) && crc != 0);
                Assert.False(BuildPipeline.GetHashForAssetBundle(bundlePath, out Hash128 hash) && hash.isValid);

                File.WriteAllText(manifestPath,
                    "ManifestFileVersion: 0\n" +
                    "CRC: 3456789012\n" +
                    "Hashes:\n" +
                    "  AssetFileHash:\n" +
                    "    serializedVersion: 2\n" +
                    "    Hash: 0123456789abcdef0123456789abcdef\n" +
                    "  TypeTreeHash:\n" +
                    "    serializedVersion: 2\n" +
                    "    Hash: fedcba9876543210fedcba9876543210\n");

                Assert.False(BuildPipeline.GetCRCForAssetBundle(manifestPath, out _));
                Assert.False(BuildPipeline.GetHashForAssetBundle(manifestPath, out _));
                Assert.True(BuildPipeline.GetCRCForAssetBundle(bundlePath, out crc));
                Assert.Equal(3456789012u, crc);
                Assert.True(BuildPipeline.GetHashForAssetBundle(bundlePath, out hash));
                Assert.Equal("0123456789abcdef0123456789abcdef", hash.ToString());
            }
            finally
            {
                if (File.Exists(manifestPath)) File.Delete(manifestPath);
            }

            Assert.Equal("", EditorUtility.ParseMenuName(null));
            Assert.Equal("", EditorUtility.ParseMenuName(""));
            Assert.Equal("File/Save", EditorUtility.ParseMenuName("File/Save"));
            Assert.Equal("File/Save", EditorUtility.ParseMenuName("File/Save %s"));
            Assert.Equal("Edit/Play", EditorUtility.ParseMenuName("Edit/Play #&p"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run _g"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run _F1"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run ^b"));
            Assert.Equal("Tools/Run %k", EditorUtility.ParseMenuName("Tools/Run %k  "));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run   "));
            Assert.Equal("  Tools/Run", EditorUtility.ParseMenuName("  Tools/Run  "));
            Assert.Equal("Tools/Run fast", EditorUtility.ParseMenuName("Tools/Run fast"));
            Assert.Equal("NoSpace%s", EditorUtility.ParseMenuName("NoSpace%s"));
            Assert.Equal("Tools/Run %s extra", EditorUtility.ParseMenuName("Tools/Run %s extra"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run %"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run _"));
            Assert.Equal("A&B/Item", EditorUtility.ParseMenuName("A&B/Item"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run &a"));
            Assert.Equal("Tools/Foo", EditorUtility.ParseMenuName("Tools/Foo #1/Bar"));
            Assert.Equal("A / B", EditorUtility.ParseMenuName("A / B %#x"));
            Assert.Equal("Tools/Run", EditorUtility.ParseMenuName("Tools/Run  %g"));
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplementedForAllNewSlice16Apis()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmGO");
            try
            {
                int b1 = StubHits("UnityEditor.GameObjectUtility.GetFirstItemPathAfterGameObjectCreationMenuItems");
                Assert.Null(GameObjectUtility.GetFirstItemPathAfterGameObjectCreationMenuItems());
                Assert.True(StubHits("UnityEditor.GameObjectUtility.GetFirstItemPathAfterGameObjectCreationMenuItems") > b1);

                int b2 = StubHits("UnityEditor.GameObjectUtility.DuplicateGameObject");
                Assert.Null(GameObjectUtility.DuplicateGameObject(go));
                Assert.True(StubHits("UnityEditor.GameObjectUtility.DuplicateGameObject") > b2);

                int b3 = StubHits("UnityEditor.GameObjectUtility.DuplicateGameObjects");
                Assert.Empty(GameObjectUtility.DuplicateGameObjects(new[] { go }));
                Assert.True(StubHits("UnityEditor.GameObjectUtility.DuplicateGameObjects") > b3);

                int b4 = StubHits("UnityEditor.GameObjectUtility.GetMonoBehavioursWithMissingScriptCount");
                Assert.Equal(0, GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(go));
                Assert.True(StubHits("UnityEditor.GameObjectUtility.GetMonoBehavioursWithMissingScriptCount") > b4);

                int b5 = StubHits("UnityEditor.GameObjectUtility.RemoveMonoBehavioursWithMissingScript");
                Assert.Equal(0, GameObjectUtility.RemoveMonoBehavioursWithMissingScript(go));
                Assert.True(StubHits("UnityEditor.GameObjectUtility.RemoveMonoBehavioursWithMissingScript") > b5);

                int b6 = StubHits("UnityEditor.Callbacks.RunAfterClassAttribute.ctor");
                var ra = new RunAfterClassAttribute(typeof(string));
                Assert.Null(ra.classType);
                Assert.True(StubHits("UnityEditor.Callbacks.RunAfterClassAttribute.ctor") > b6);

                int b7 = StubHits("UnityEditor.EditorGUIUtility.IconSizeScope.ctor");
                var origSize = EditorGUIUtility.GetIconSize();
                using (new EditorGUIUtility.IconSizeScope(new Vector2(99f, 99f)))
                    Assert.Equal(origSize, EditorGUIUtility.GetIconSize());
                Assert.True(StubHits("UnityEditor.EditorGUIUtility.IconSizeScope.ctor") > b7);

                int b8 = StubHits("UnityEditor.ApplicationTitleDescriptor.ctor");
                #pragma warning disable 618
                var desc = new ApplicationTitleDescriptor("P", "6000.3.0f1", "S", "T", false);
                #pragma warning restore 618
                Assert.Null(desc.projectName);
                Assert.True(StubHits("UnityEditor.ApplicationTitleDescriptor.ctor") > b8);

                int b9 = StubHits("UnityEditor.EditorApplication.BuildMainWindowTitle");
                Assert.Null(EditorApplication.BuildMainWindowTitle());
                Assert.True(StubHits("UnityEditor.EditorApplication.BuildMainWindowTitle") > b9);

                int b10 = StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnailFromClassID");
                Assert.Null(AssetPreview.GetMiniTypeThumbnailFromClassID(1));
                Assert.True(StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnailFromClassID") > b10);

                int b11 = StubHits("UnityEditor.AssetPreviewUpdater.CreatePreview");
                Assert.Null(AssetPreviewUpdater.CreatePreview(go, Array.Empty<Object>(), "Assets/A.asset", 16, 16));
                Assert.True(StubHits("UnityEditor.AssetPreviewUpdater.CreatePreview") > b11);

                int b12 = StubHits("UnityEditor.BuildPipeline.ValidateScenePaths");
                Assert.False(BuildPipeline.ValidateScenePaths(Array.Empty<string>(), out _));
                Assert.True(StubHits("UnityEditor.BuildPipeline.ValidateScenePaths") > b12);

                int b13 = StubHits("UnityEditor.PostprocessBuildPlayer.GetExtensionForBuildTarget");
                Assert.Null(PostprocessBuildPlayer.GetExtensionForBuildTarget(BuildTarget.Android, 0, BuildOptions.None));
                Assert.True(StubHits("UnityEditor.PostprocessBuildPlayer.GetExtensionForBuildTarget") > b13);

                int b14 = StubHits("UnityEditor.EditorUtility.ParseMenuName");
                Assert.Null(EditorUtility.ParseMenuName("File/Save %s"));
                Assert.True(StubHits("UnityEditor.EditorUtility.ParseMenuName") > b14);

                int b15 = StubHits("UnityEditor.BuildTargetDiscovery.GetPlatformProfileSuffix");
                Assert.Null(BuildTargetDiscovery.GetPlatformProfileSuffix(BuildTarget.Android));
                Assert.True(StubHits("UnityEditor.BuildTargetDiscovery.GetPlatformProfileSuffix") > b15);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
