using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class CollectHierarchyDepsTests : IDisposable
    {
        readonly ILogHandler m_Handler = Debug.unityLogger.logHandler;
        readonly Capture m_Logs = new Capture();
        readonly List<Object> m_Created = new List<Object>();
        readonly List<Shader> m_RegisteredShaders = new List<Shader>();

        public CollectHierarchyDepsTests()
        {
            Debug.unityLogger.logHandler = m_Logs;
        }

        public void Dispose()
        {
            Debug.unityLogger.logHandler = m_Handler;
            for (int i = m_RegisteredShaders.Count - 1; i >= 0; i--)
                Shader.Unregister(m_RegisteredShaders[i]);
            for (int i = m_Created.Count - 1; i >= 0; i--)
            {
                var obj = m_Created[i];
                if (obj != null)
                {
                    obj.IsPersistentAsset = false;
                    Object.DestroyImmediate(obj, true);
                }
            }
        }

        T Track<T>(T obj, bool persistent = false) where T : Object
        {
            obj.IsPersistentAsset = persistent;
            m_Created.Add(obj);
            return obj;
        }

        sealed class Capture : ILogHandler
        {
            internal readonly List<string> Lines = new List<string>();
            public void LogException(Exception exception, Object context) => Lines.Add("Exception: " + exception.Message);
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Lines.Add(type + ": " + string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args));
        }

        [Serializable]
        struct NestedHolder
        {
            public Material persistentMat;
            public GameObject runtimeGo;
        }

        [Serializable]
        sealed class ManagedBox
        {
            public Texture2D inside;
            [SerializeReference] public ManagedBox loop;
        }

        sealed class SampleBehaviour : MonoBehaviour
        {
            public SampleData data;
            [SerializeField] Object[] arrayRefs;
            [SerializeField] List<Object> listRefs;
            public NestedHolder nested;
            [SerializeReference] public ManagedBox managedRef;
            [NonSerialized] public Texture2D nonSerializedTex;
            public Mesh runtimeMesh;
            public Component runtimeComp;

            internal void Populate(SampleData d, Object[] arr, List<Object> list, NestedHolder n, ManagedBox box,
                Texture2D nonSer, Mesh mesh, Component comp)
            {
                data = d;
                arrayRefs = arr;
                listRefs = list;
                nested = n;
                managedRef = box;
                nonSerializedTex = nonSer;
                runtimeMesh = mesh;
                runtimeComp = comp;
            }
        }

        sealed class SampleData : ScriptableObject
        {
            public SampleData next;
            public Texture2D leaf;
        }

        [Serializable]
        sealed class DeepNode
        {
            public List<DeepNode> children;
            public Texture2D leaf;
        }

        sealed class DeepChainData : ScriptableObject
        {
            public List<DeepNode> roots;
        }

        [Serializable]
        sealed class ManagedDagNode
        {
            [SerializeReference] public ManagedDagNode left;
            [SerializeReference] public ManagedDagNode right;
            public Texture2D leaf;
        }

        sealed class ManagedDagData : ScriptableObject
        {
            [SerializeReference] public ManagedDagNode root;
        }

        static string InvokeObsoleteMetaDataPath(string path)
        {
            var m = typeof(AssetDatabase).GetMethod("GetTextMetaDataPathFromAssetPath",
                BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(string) }, null);
            Assert.NotNull(m);
            return (string)m.Invoke(null, new object[] { path });
        }

        [Fact]
        public void CollectDeepHierarchyHandlesNullsDestroyedOverlapComponentsAndInactiveChildren()
        {
            if (!Compat.CollectHierarchyDepsMeasured) return;

            Assert.Empty(EditorUtility.CollectDeepHierarchy(null));
            Assert.Empty(EditorUtility.CollectDeepHierarchy(Array.Empty<Object>()));
            Assert.Empty(EditorUtility.CollectDeepHierarchy(new Object[] { null }));

            var destroyed = new GameObject("Gone");
            Object.DestroyImmediate(destroyed);
            Assert.Empty(EditorUtility.CollectDeepHierarchy(new Object[] { destroyed }));

            var parent = Track(new GameObject("Parent"));
            var childA = Track(new GameObject("ChildA"));
            childA.transform.SetParent(parent.transform);
            var box = childA.AddComponent<BoxCollider>();
            var grand = Track(new GameObject("GrandChild"));
            grand.transform.SetParent(childA.transform);
            grand.SetActive(false);

            var childB = Track(new GameObject("ChildB"));
            childB.transform.SetParent(parent.transform);
            var beh = childB.AddComponent<SampleBehaviour>();

            var full = EditorUtility.CollectDeepHierarchy(new Object[] { parent });
            Assert.Equal(10, full.Length);
            Assert.Contains(parent, full);
            Assert.Contains(grand, full);
            Assert.Contains(box, full);
            Assert.Contains(beh, full);

            var overlap = EditorUtility.CollectDeepHierarchy(new Object[] { parent, childA, parent, box, null });
            Assert.Equal(10, overlap.Length);

            var fromTransform = EditorUtility.CollectDeepHierarchy(new Object[] { childA.transform });
            Assert.Equal(5, fromTransform.Length);
            Assert.DoesNotContain(parent, fromTransform);
            Assert.Contains(childA, fromTransform);
            Assert.Contains(box, fromTransform);
            Assert.Contains(grand, fromTransform);

            var fromComponent = EditorUtility.CollectDeepHierarchy(new Object[] { box });
            Assert.Equal(fromTransform.Length, fromComponent.Length);
            Assert.All(fromTransform, o => Assert.Contains(o, fromComponent));

            var data = Track(ScriptableObject.CreateInstance<SampleData>(), persistent: true);
            Assert.Equal(new Object[] { data }, EditorUtility.CollectDeepHierarchy(new Object[] { data }));
            Assert.Empty(m_Logs.Lines);
        }

        [Fact]
        public void CollectDependenciesThrowsOnNullAndFollowsOnlyPersistentSerializedRefs()
        {
            if (!Compat.CollectHierarchyDepsMeasured) return;

            var ex = Assert.Throws<NullReferenceException>(() => EditorUtility.CollectDependencies(null));
            Assert.Equal("Array is null", ex.Message);

            Assert.Empty(EditorUtility.CollectDependencies(Array.Empty<Object>()));
            Assert.Empty(EditorUtility.CollectDependencies(new Object[] { null }));

            var texA = Track(new Texture2D(2, 2) { name = "TexA" }, persistent: true);
            var texB = Track(new Texture2D(2, 2) { name = "TexB" }, persistent: true);
            var texC = Track(new Texture2D(2, 2) { name = "TexC" }, persistent: true);
            var texNonSer = Track(new Texture2D(2, 2) { name = "NonSer" }, persistent: true);
            var texDefault = Track(new Texture2D(2, 2) { name = "DefaultOnly" }, persistent: true);
            var texLocked = Track(new Texture2D(2, 2) { name = "Locked" }, persistent: true);

            var fallbackShader = Track(Shader.Create("TestCollect/FallbackShader", 2000), persistent: false);
            AssetDatabaseRuntime.Builtin(fallbackShader, BuiltinShaders.ExtraGuid, 999001);
            Shader.Register(fallbackShader);
            m_RegisteredShaders.Add(fallbackShader);

            var customShader = Track(Shader.Create("TestCollect/CustomShader", 2000), persistent: true);
            customShader.m_Fallback = "TestCollect/FallbackShader";
            var baseMat = Track(new Material(customShader) { name = "BaseMat" }, persistent: true);
            baseMat.SetTexture("_MainTex", texA);
            var variantMat = Track(new Material(customShader) { name = "VariantMat" }, persistent: true);
            variantMat.parent = baseMat;

            customShader.m_DefaultTextures["_Other"] = texDefault;
            customShader.m_NonModifiableTextures["_Locked"] = texLocked;

            // Shader dependency collection includes non-modifiable textures and Fallback chain, not defaultTextures.
            var shaderOnlyDeps = EditorUtility.CollectDependencies(new Object[] { customShader });
            Assert.Contains(customShader, shaderOnlyDeps);
            Assert.Contains(fallbackShader, shaderOnlyDeps);
            Assert.Contains(texLocked, shaderOnlyDeps);
            Assert.DoesNotContain(texDefault, shaderOnlyDeps);

            var cycA = Track(ScriptableObject.CreateInstance<SampleData>(), persistent: true);
            var cycB = Track(ScriptableObject.CreateInstance<SampleData>(), persistent: true);
            cycA.next = cycB;
            cycB.next = cycA;
            cycB.leaf = texB;

            var runtimeMesh = Track(new Mesh { name = "RuntimeMesh" }, persistent: false);
            var runtimeTarget = Track(new GameObject("RuntimeTarget"), persistent: false);
            var runtimeCol = runtimeTarget.AddComponent<SphereCollider>();

            var host = Track(new GameObject("Host"), persistent: false);
            var mf = host.AddComponent<MeshFilter>();
            mf.sharedMesh = runtimeMesh;
            var mr = host.AddComponent<MeshRenderer>();
            mr.sharedMaterials = new[] { variantMat };
            var beh = host.AddComponent<SampleBehaviour>();
            var box = new ManagedBox { inside = texC };
            box.loop = box;
            beh.Populate(
                cycA,
                new Object[] { texA, null, cycA },
                new List<Object> { texB },
                new NestedHolder { persistentMat = variantMat, runtimeGo = runtimeTarget },
                box,
                texNonSer,
                runtimeMesh,
                runtimeCol);

            var deps = EditorUtility.CollectDependencies(new Object[] { host });
            Assert.Contains(host, deps);
            Assert.Contains(variantMat, deps);
            Assert.Contains(baseMat, deps);
            Assert.Contains(customShader, deps);
            Assert.Contains(fallbackShader, deps);
            Assert.Contains(texA, deps);
            Assert.Contains(texB, deps);
            Assert.Contains(texC, deps);
            Assert.Contains(texLocked, deps);
            Assert.Contains(cycA, deps);
            Assert.Contains(cycB, deps);

            Assert.DoesNotContain(texDefault, deps);
            Assert.DoesNotContain(texNonSer, deps);
            Assert.DoesNotContain(runtimeMesh, deps);
            Assert.DoesNotContain(runtimeTarget, deps);
            Assert.DoesNotContain(runtimeCol, deps);

            // Runtime ScriptableObject cycle skips non-persistent target.
            var rtA = Track(ScriptableObject.CreateInstance<SampleData>(), persistent: false);
            var rtB = Track(ScriptableObject.CreateInstance<SampleData>(), persistent: false);
            rtA.next = rtB;
            rtB.next = rtA;
            rtB.leaf = texA;
            var rtDeps = EditorUtility.CollectDependencies(new Object[] { rtA });
            Assert.Contains(rtA, rtDeps);
            Assert.DoesNotContain(rtB, rtDeps);
            Assert.DoesNotContain(texA, rtDeps);
        }

        [Fact]
        public void CollectDependenciesFollowsSpriteSecondaryTexturesAndShaderFallbackCycles()
        {
            if (!Compat.CollectHierarchyDepsMeasured) return;

            var primary = Track(new Texture2D(4, 4) { name = "Primary" }, persistent: true);
            var secondary = Track(new Texture2D(4, 4) { name = "Secondary" }, persistent: true);
            var rtSecondary = Track(new Texture2D(4, 4) { name = "RtSecondary" }, persistent: false);
            var sprite = Track(Sprite.Create(primary, new Rect(0, 0, 4, 4), Vector2.zero), persistent: true);
            sprite.SetSecondaryTextures(new[]
            {
                new SecondarySpriteTexture { name = "_Second", texture = secondary },
                new SecondarySpriteTexture { name = "_Rt", texture = rtSecondary },
            });

            var spriteDeps = EditorUtility.CollectDependencies(new Object[] { sprite });
            Assert.Contains(sprite, spriteDeps);
            Assert.Contains(primary, spriteDeps);
            Assert.Contains(secondary, spriteDeps);
            Assert.DoesNotContain(rtSecondary, spriteDeps);

            // Cyclic shader fallbacks terminate cleanly.
            var s1 = Track(Shader.Create("TestCollect/CycleA", 2000), persistent: true);
            var s2 = Track(Shader.Create("TestCollect/CycleB", 2000), persistent: true);
            s1.m_Fallback = "TestCollect/CycleB";
            s2.m_Fallback = "TestCollect/CycleA";
            Shader.Register(s1);
            Shader.Register(s2);
            m_RegisteredShaders.Add(s1);
            m_RegisteredShaders.Add(s2);

            var shaderDeps = EditorUtility.CollectDependencies(new Object[] { s1 });
            Assert.Equal(2, shaderDeps.Length);
            Assert.Contains(s1, shaderDeps);
            Assert.Contains(s2, shaderDeps);
        }

        [Fact]
        public void ShaderLabFallbackParsesTopLevelAndCategoryFallbackAndIgnoresCommentsAndNestedBlocks()
        {
            Assert.Equal("Diffuse", ShaderLab.Fallback("Shader \"A\" { SubShader { Pass {} } Fallback \"Diffuse\" }"));
            Assert.Equal("Probe/Custom", ShaderLab.Fallback("Shader \"A\" { // Fallback \"Commented\"\n /* Fallback \"Block\" */\n FallBack \"Probe/Custom\" }"));
            Assert.Equal("Diffuse", ShaderLab.Fallback("Shader \"A\" { Category { SubShader { Pass {} } Fallback \"Diffuse\" } }"));
            Assert.Equal("VertexLit", ShaderLab.Fallback("Shader \"A\" { Fallback \"Diffuse\" Category { Tags { \"Queue\"=\"Geometry\" } Fallback \"VertexLit\" } }"));
            Assert.Null(ShaderLab.Fallback("Shader \"A\" { SubShader { Category { Fallback \"Ignored\" } } }"));
            Assert.Null(ShaderLab.Fallback("Shader \"A\" { Fallback \"Diffuse\" Fallback Off }"));
            Assert.Null(ShaderLab.Fallback("Shader \"A\" { SubShader { Pass { CGPROGRAM\n Fallback \"Inside\"\n ENDCG } } }"));
            Assert.Null(ShaderLab.Fallback("Shader \"A\" { SubShader { Pass {} } }"));
        }

        [Fact]
        public void CollectDependenciesPreservesClonedFallbackRespectsFallbackOffAndAvoidsTextMeshDefaultFont()
        {
            if (!Compat.CollectHierarchyDepsMeasured) return;

            var fb = Track(Shader.Create("TestCollect/ClonedFb", 2000), persistent: true);
            Shader.Register(fb);
            m_RegisteredShaders.Add(fb);

            var created = Track(ShaderUtil.CreateShaderAsset(
                "Shader \"TestCollect/ClonedSrc\" { SubShader { Pass {} } Fallback \"TestCollect/ClonedFb\" }", false),
                persistent: true);
            m_RegisteredShaders.Add(created);
            var cloned = Track(Object.Instantiate(created), persistent: true);

            var clonedDeps = EditorUtility.CollectDependencies(new Object[] { cloned });
            Assert.Contains(fb, clonedDeps);

            // Updating a shader to Fallback Off must not fall through to stale ShaderPassInfo.Fallback.
            ShaderPassInfo.ResetForTests();
            try
            {
                ShaderPassInfo.s_CallForTests = _ =>
                    "{\"shader\":\"TestCollect/ClonedSrc\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[],\"fallback\":\"TestCollect/ClonedFb\"}";
                ShaderUtil.UpdateShaderAsset(created,
                    "Shader \"TestCollect/ClonedSrc\" { SubShader { Pass {} } Fallback Off }", false);
                var updatedDeps = EditorUtility.CollectDependencies(new Object[] { created });
                Assert.DoesNotContain(fb, updatedDeps);
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
            }

            // TextMesh with null m_Font must not call Font.GetDefault() / synthesize LegacyRuntime.ttf.
            var textGo = Track(new GameObject("TextHost"));
            var tm = textGo.AddComponent<TextMesh>();
            tm.m_Font = null;
            var mr = textGo.GetComponent<MeshRenderer>();
            if (mr != null) mr.sharedMaterials = Array.Empty<Material>();
            var textDeps = EditorUtility.CollectDependencies(new Object[] { textGo });
            Assert.DoesNotContain(textDeps, o => o is Font);
            Assert.DoesNotContain(textDeps, o => o is Material);

            // ParticleSystemRenderer collects all meshes set via SetMeshes, not only index 0.
            var psGo = Track(new GameObject("PsHost"));
            var psr = psGo.AddComponent<ParticleSystemRenderer>();
            psr.sharedMaterials = Array.Empty<Material>();
            var mesh0 = Track(new Mesh { name = "PsMesh0" }, persistent: true);
            var mesh1 = Track(new Mesh { name = "PsMesh1" }, persistent: true);
            psr.SetMeshes(new[] { mesh0, mesh1 });
            var psDeps = EditorUtility.CollectDependencies(new Object[] { psGo });
            Assert.Contains(mesh0, psDeps);
            Assert.Contains(mesh1, psDeps);

            // 6-level List<DeepNode> chain does not double-increment nesting depth.
            var deepTex = Track(new Texture2D(2, 2) { name = "DeepLeaf" }, persistent: true);
            var n6 = new DeepNode { leaf = deepTex };
            var n5 = new DeepNode { children = new List<DeepNode> { n6 } };
            var n4 = new DeepNode { children = new List<DeepNode> { n5 } };
            var n3 = new DeepNode { children = new List<DeepNode> { n4 } };
            var n2 = new DeepNode { children = new List<DeepNode> { n3 } };
            var n1 = new DeepNode { children = new List<DeepNode> { n2 } };
            var chain = Track(ScriptableObject.CreateInstance<DeepChainData>(), persistent: true);
            chain.roots = new List<DeepNode> { n1 };
            var chainDeps = EditorUtility.CollectDependencies(new Object[] { chain });
            Assert.Contains(deepTex, chainDeps);

            // Built-in / unparsed shader fallback lookup bypasses Shader.maximumLOD (queries SourceName, not DrawnName).
            var unparsedFb = Track(Shader.Create("TestCollect/LodFb", 2000), persistent: true);
            Shader.Register(unparsedFb);
            m_RegisteredShaders.Add(unparsedFb);
            var unparsedShader = Track(Shader.Create("TestCollect/LodSrc", 2000), persistent: true);
            unparsedShader.maximumLOD = 100;
            ShaderPassInfo.ResetForTests();
            try
            {
                var queried = new List<string>();
                ShaderPassInfo.s_CallForTests = name =>
                {
                    queried.Add(name);
                    if (name == "TestCollect/LodSrc")
                        return "{\"shader\":\"TestCollect/LodSrc\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[],\"fallback\":\"TestCollect/LodFb\"}";
                    return "{\"shader\":\"TestCollect/LodFb\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[]}";
                };
                var lodDeps = EditorUtility.CollectDependencies(new Object[] { unparsedShader });
                Assert.Contains("TestCollect/LodSrc", queried);
                Assert.DoesNotContain(queried, q => q.Contains("|lod=", StringComparison.Ordinal));
                Assert.Contains(unparsedFb, lodDeps);
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
            }

            // Animation reads m_Animation/m_Animations directly without BuildStates() side effects or name-collision drops.
            var animGo = Track(new GameObject("AnimHost"));
            var anim = animGo.AddComponent<Animation>();
            var clipA = Track(new AnimationClip { name = "Idle" }, persistent: true);
            var clipB = Track(new AnimationClip { name = "Idle" }, persistent: true);
            anim.m_Animation = clipA;
            anim.m_Animations.Add(clipA);
            anim.m_Animations.Add(clipB);
            var animDeps = EditorUtility.CollectDependencies(new Object[] { animGo });
            Assert.Contains(clipA, animDeps);
            Assert.Contains(clipB, animDeps);

            // Deep (12-node) SerializeReference chain and 20-level diamond DAG both walk linearly without 10-level truncation.
            var dagTex = Track(new Texture2D(2, 2) { name = "DagLeaf" }, persistent: true);
            var tail = new ManagedDagNode { leaf = dagTex };
            var cur = tail;
            for (int i = 0; i < 20; i++)
                cur = new ManagedDagNode { left = cur, right = cur };
            var dagData = Track(ScriptableObject.CreateInstance<ManagedDagData>(), persistent: true);
            dagData.root = cur;
            var dagDeps = EditorUtility.CollectDependencies(new Object[] { dagData });
            Assert.Contains(dagTex, dagDeps);
        }

        [Fact]
        public void FindAssetGUIDsAndObsoleteMetaDataPathMatch6000_0()
        {
            if (!Compat.CollectHierarchyDepsMeasured) return;

            using var listing = AssetDatabase.ListForTests("""
                [
                  {"guid":"00000000000000001000000000000000","path":"Assets","kind":"folder","importer":"DefaultImporter","labels":[]},
                  {"guid":"10000000000000000000000000000001","path":"Assets/Deps","kind":"folder","importer":"DefaultImporter","labels":[]},
                  {"guid":"10000000000000000000000000000002","path":"Assets/Deps/Mat.mat","kind":"yaml","importer":"NativeFormatImporter","labels":[]},
                  {"guid":"10000000000000000000000000000003","path":"Assets/Other.mat","kind":"yaml","importer":"NativeFormatImporter","labels":[]},
                  {"guid":"10000000000000000000000000000004","path":"Packages/com.example.pkg","kind":"folder","importer":"DefaultImporter","labels":[]},
                  {"guid":"10000000000000000000000000000005","path":"Packages/com.example.pkg/Pkg.mat","kind":"yaml","importer":"NativeFormatImporter","labels":[]}
                ]
                """);

            var all = AssetDatabase.FindAssetGUIDs("t:Material");
            Assert.Equal(AssetDatabase.FindAssets("t:Material").Select(s => new GUID(s)), all);
            Assert.Equal(3, all.Length);

            Assert.Equal(all, AssetDatabase.FindAssetGUIDs("t:Material", null));
            Assert.Equal(all, AssetDatabase.FindAssetGUIDs("t:Material", Array.Empty<string>()));

            var scoped = AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets/Deps" });
            Assert.Equal(new[] { new GUID("10000000000000000000000000000002") }, scoped);

            // Virtual "Packages" search root searches inside packages with no warning.
            m_Logs.Lines.Clear();
            var pkgScoped = AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Packages" });
            Assert.Equal(new[] { new GUID("10000000000000000000000000000005") }, pkgScoped);
            Assert.Empty(m_Logs.Lines);

            m_Logs.Lines.Clear();
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets/NoSuchFolder" }));
            Assert.Equal(new[] { "Warning: AssetDatabase.FindAssets: Folder not found: 'Assets/NoSuchFolder'" }, m_Logs.Lines);

            // Trailing slashes and backslashes are sanitized before warning text; non-folder assets yield 0 without warning.
            m_Logs.Lines.Clear();
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets/NoSuchFolder/", "Assets\\NoSuchFolder\\" }));
            Assert.Equal(new[]
            {
                "Warning: AssetDatabase.FindAssets: Folder not found: 'Assets/NoSuchFolder'",
                "Warning: AssetDatabase.FindAssets: Folder not found: 'Assets/NoSuchFolder'",
            }, m_Logs.Lines);

            m_Logs.Lines.Clear();
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets/Deps/Mat.mat" }));
            Assert.Empty(m_Logs.Lines);

            // Only exact "Packages" is expanded (and only once); "Packages/", "packages", and a second "Packages" warn.
            m_Logs.Lines.Clear();
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Packages/", "packages" }));
            Assert.Equal(new[]
            {
                "Warning: AssetDatabase.FindAssets: Folder not found: 'Packages'",
                "Warning: AssetDatabase.FindAssets: Folder not found: 'packages'",
            }, m_Logs.Lines);

            m_Logs.Lines.Clear();
            var dupPkg = AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Packages", "Packages" });
            Assert.Equal(new[] { new GUID("10000000000000000000000000000005") }, dupPkg);
            Assert.Equal(new[] { "Warning: AssetDatabase.FindAssets: Folder not found: 'Packages'" }, m_Logs.Lines);

            // Null element inside searchInFolders throws NullReferenceException (matching Unity 6000.0).
            Assert.Throws<NullReferenceException>(() => AssetDatabase.FindAssetGUIDs("t:Material", new string[] { null }));

            // Mixed missing + valid folder still returns matches from the valid folder.
            m_Logs.Lines.Clear();
            var mixed = AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets/NoSuchFolder", "Assets/Deps" });
            Assert.Equal(new[] { new GUID("10000000000000000000000000000002") }, mixed);
            Assert.Single(m_Logs.Lines);

            // Obsolete GetTextMetaDataPathFromAssetPath has IsError=true and always returns null.
            m_Logs.Lines.Clear();
            var method = typeof(AssetDatabase).GetMethod("GetTextMetaDataPathFromAssetPath",
                BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(string) }, null);
            var obs = method?.GetCustomAttribute<ObsoleteAttribute>();
            Assert.NotNull(obs);
            Assert.True(obs.IsError);
            foreach (var p in new[] { "Assets/Deps/Mat.mat", "Assets/Deps/", "Assets\\Deps\\Mat.mat", "Assets/Missing", "", null })
                Assert.Null(InvokeObsoleteMetaDataPath(p));
            Assert.Empty(m_Logs.Lines);
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            static int Hits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            using var listing = AssetDatabase.ListForTests("""
                [
                  {"guid":"00000000000000001000000000000000","path":"Assets","kind":"folder","importer":"DefaultImporter","labels":[]},
                  {"guid":"10000000000000000000000000000002","path":"Assets/Mat.mat","kind":"yaml","importer":"NativeFormatImporter","labels":[]}
                ]
                """);
            int h1 = Hits("UnityEditor.EditorUtility.CollectDeepHierarchy");
            int h2 = Hits("UnityEditor.EditorUtility.CollectDependencies");
            int h3 = Hits("UnityEditor.AssetDatabase.FindAssetGUIDs");
            int h4 = Hits("UnityEditor.AssetDatabase.GetTextMetaDataPathFromAssetPath");
            Assert.Empty(EditorUtility.CollectDeepHierarchy(new Object[] { Track(new GameObject("Go")) }));
            Assert.Empty(EditorUtility.CollectDependencies(null));
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material"));
            Assert.Empty(AssetDatabase.FindAssetGUIDs("t:Material", new[] { "Assets" }));
            Assert.Null(InvokeObsoleteMetaDataPath("Assets/Mat.mat"));
            Assert.Equal(h1 + 1, Hits("UnityEditor.EditorUtility.CollectDeepHierarchy"));
            Assert.Equal(h2 + 1, Hits("UnityEditor.EditorUtility.CollectDependencies"));
            Assert.Equal(h3 + 2, Hits("UnityEditor.AssetDatabase.FindAssetGUIDs"));
            Assert.Equal(h4 + 1, Hits("UnityEditor.AssetDatabase.GetTextMetaDataPathFromAssetPath"));
        }
    }
}
