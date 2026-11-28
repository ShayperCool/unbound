using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class PrefabAddedComponentDuplicateTests : IDisposable
    {
        [DisallowMultipleComponent]
        public class DisallowedComp : MonoBehaviour
        {
            public string tagValue = "default";
        }

        [DisallowMultipleComponent]
        public abstract class DisallowedBaseComp : MonoBehaviour
        {
            public string tagValue = "default";
        }

        public class DisallowedDerivedA : DisallowedBaseComp { }
        public class DisallowedDerivedB : DisallowedBaseComp { }

        [DisallowMultipleComponent]
        public class StackedBaseComp : MonoBehaviour { }

        [DisallowMultipleComponent]
        public class StackedSubA : StackedBaseComp { }

        public class StackedSubB : StackedBaseComp { }

        public class AllowedComp : MonoBehaviour
        {
            public string tagValue = "default";
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            public readonly List<(LogType Type, string Message)> WarningsAndErrors = new List<(LogType, string)>();

            public CapturingLogHandler(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning || logType == LogType.Error || logType == LogType.Exception)
                    WarningsAndErrors.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
                m_Inner.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, Object context)
            {
                WarningsAndErrors.Add((LogType.Exception, exception.Message));
                m_Inner.LogException(exception, context);
            }
        }

        const string DisallowedGuid = "11111111111111111111111111111111";
        const string DerivedAGuid = "22222222222222222222222222222222";
        const string DerivedBGuid = "33333333333333333333333333333333";
        const string AllowedGuid = "44444444444444444444444444444444";

        static readonly Dictionary<string, Type> s_ScriptsByGuid =
            (Dictionary<string, Type>)typeof(GameDomain)
                .GetField("s_ScriptsByGuid", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);

        readonly Dictionary<string, Type> m_SavedScripts;
        readonly List<SceneData> m_Scenes = new List<SceneData>();
        readonly ILogHandler m_PrevLogHandler;
        readonly CapturingLogHandler m_LogCapture;

        public PrefabAddedComponentDuplicateTests()
        {
            m_SavedScripts = new Dictionary<string, Type>(s_ScriptsByGuid, StringComparer.OrdinalIgnoreCase);
            s_ScriptsByGuid[DisallowedGuid] = typeof(DisallowedComp);
            s_ScriptsByGuid[DerivedAGuid] = typeof(DisallowedDerivedA);
            s_ScriptsByGuid[DerivedBGuid] = typeof(DisallowedDerivedB);
            s_ScriptsByGuid[AllowedGuid] = typeof(AllowedComp);
            m_PrevLogHandler = Debug.unityLogger.logHandler;
            m_LogCapture = new CapturingLogHandler(m_PrevLogHandler);
            Debug.unityLogger.logHandler = m_LogCapture;
        }

        public void Dispose()
        {
            Debug.unityLogger.logHandler = m_PrevLogHandler;
            foreach (var scene in m_Scenes)
            {
                foreach (var root in scene.Roots.ToArray())
                    if (root != null) Object.DestroyImmediate(root);
                if (SceneRegistry.Get(scene.Handle) != null) SceneRegistry.Forget(scene);
            }
            s_ScriptsByGuid.Clear();
            foreach (var kv in m_SavedScripts) s_ScriptsByGuid[kv.Key] = kv.Value;
        }

        SceneData MakeScene(string name)
        {
            var scene = SceneRegistry.Create(name, $"Assets/{name}.unity", -1);
            m_Scenes.Add(scene);
            return scene;
        }

        static YNode AddedEntry(long cid, int insertIndex = -1) =>
            YNode.MakeMap(
                ("component", YNode.MakeMap(("fileID", YNode.MakeScalar(cid.ToString())))),
                ("insertIndex", YNode.MakeScalar(insertIndex.ToString())));

        static YNode RemovedScriptEntry(string scriptGuid) =>
            YNode.MakeMap(
                ("removed", YNode.MakeScalar("1")),
                ("classId", YNode.MakeScalar(EngineTypes.MonoBehaviourId.ToString())),
                ("typeName", YNode.MakeScalar("MonoBehaviour")),
                ("m_Script", YNode.MakeMap(
                    ("fileID", YNode.MakeScalar("11500000")),
                    ("guid", YNode.MakeScalar(scriptGuid)),
                    ("type", YNode.MakeScalar("3")))));

        static YDocument GameObjectDoc(long id, string name, long[] components, YNode[][] addedLayers = null, long prefabInstanceId = 0, long sourceFileId = 0)
        {
            var entries = new List<(string, YNode)>
            {
                ("m_Name", YNode.MakeScalar(name)),
                ("m_IsActive", YNode.MakeScalar("1")),
                ("m_Component", new YNode
                {
                    Kind = YKind.Seq,
                    Items = components.Select(cid => YNode.MakeMap(
                        ("component", YNode.MakeMap(("fileID", YNode.MakeScalar(cid.ToString())))))).ToArray(),
                }),
            };
            if (prefabInstanceId != 0 && sourceFileId != 0)
            {
                entries.Add(("m_PrefabInstance", YNode.MakeMap(("fileID", YNode.MakeScalar(prefabInstanceId.ToString())))));
                entries.Add(("m_CorrespondingSourceObject", YNode.MakeMap(
                    ("fileID", YNode.MakeScalar(sourceFileId.ToString())),
                    ("guid", YNode.MakeScalar("55555555555555555555555555555555")),
                    ("type", YNode.MakeScalar("3")))));
            }
            if (addedLayers != null)
            {
                entries.Add((PrefabLinks.AddedComponentLayers, new YNode
                {
                    Kind = YKind.Seq,
                    Items = addedLayers.Select(layer => new YNode
                    {
                        Kind = YKind.Seq,
                        Items = layer,
                    }).ToArray(),
                }));
            }
            return new YDocument { ClassId = EngineTypes.GameObjectId, FileId = id, TypeName = "GameObject", Body = YNode.MakeMap(entries.ToArray()) };
        }

        static YDocument TransformDoc(long id, long goId) =>
            new YDocument
            {
                ClassId = EngineTypes.TransformId,
                FileId = id,
                TypeName = "Transform",
                Body = YNode.MakeMap(
                    ("m_GameObject", YNode.MakeMap(("fileID", YNode.MakeScalar(goId.ToString())))),
                    ("m_Children", new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() }),
                    ("m_Father", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))),
            };

        static YDocument ScriptDoc(long id, long goId, string scriptGuid, string tagValue, long prefabInstanceId = 0, long sourceFileId = 0)
        {
            var entries = new List<(string, YNode)>
            {
                ("m_GameObject", YNode.MakeMap(("fileID", YNode.MakeScalar(goId.ToString())))),
                ("m_Enabled", YNode.MakeScalar("1")),
                ("m_Script", YNode.MakeMap(
                    ("fileID", YNode.MakeScalar("11500000")),
                    ("guid", YNode.MakeScalar(scriptGuid)),
                    ("type", YNode.MakeScalar("3")))),
                ("tagValue", YNode.MakeScalar(tagValue)),
            };
            if (prefabInstanceId != 0 && sourceFileId != 0)
            {
                entries.Add(("m_PrefabInstance", YNode.MakeMap(("fileID", YNode.MakeScalar(prefabInstanceId.ToString())))));
                entries.Add(("m_CorrespondingSourceObject", YNode.MakeMap(
                    ("fileID", YNode.MakeScalar(sourceFileId.ToString())),
                    ("guid", YNode.MakeScalar("55555555555555555555555555555555")),
                    ("type", YNode.MakeScalar("3")))));
            }
            return new YDocument
            {
                ClassId = EngineTypes.MonoBehaviourId,
                FileId = id,
                TypeName = "MonoBehaviour",
                Body = YNode.MakeMap(entries.ToArray()),
            };
        }

        static YDocument PrefabInstanceDoc(long id) =>
            new YDocument
            {
                ClassId = EngineTypes.PrefabInstanceId,
                FileId = id,
                TypeName = "PrefabInstance",
                Body = YNode.MakeMap(
                    ("m_SourcePrefab", YNode.MakeMap(
                        ("fileID", YNode.MakeScalar("100100000")),
                        ("guid", YNode.MakeScalar("55555555555555555555555555555555")),
                        ("type", YNode.MakeScalar("3")))),
                    ("m_Modification", YNode.MakeMap(
                        ("m_Modifications", new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() })))),
            };

        static YDocument CameraDoc(long id, long goId, float fov) =>
            new YDocument
            {
                ClassId = 20,
                FileId = id,
                TypeName = "Camera",
                Body = YNode.MakeMap(
                    ("m_GameObject", YNode.MakeMap(("fileID", YNode.MakeScalar(goId.ToString())))),
                    ("m_Enabled", YNode.MakeScalar("1")),
                    ("field of view", YNode.MakeScalar(fov.ToString(System.Globalization.CultureInfo.InvariantCulture)))),
            };

        [Fact]
        public void AddedComponentsReplaceConflictingPrefabComponentsSilentlyOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var docs = new List<YDocument>
            {
                PrefabInstanceDoc(50),
                GameObjectDoc(100, "Inst", new long[] { 101, 102, 103, 104, 105, 202, 203, 204, 205 },
                    new[] { new[] { AddedEntry(202), AddedEntry(203), AddedEntry(204), AddedEntry(205) } },
                    prefabInstanceId: 50, sourceFileId: 100001),
                TransformDoc(101, 100),
                ScriptDoc(102, 100, DisallowedGuid, "from_prefab", prefabInstanceId: 50, sourceFileId: 100003),
                ScriptDoc(103, 100, DerivedAGuid, "derived_a_prefab"),
                ScriptDoc(104, 100, AllowedGuid, "allowed_prefab"),
                CameraDoc(105, 100, 30f),
                ScriptDoc(202, 100, DisallowedGuid, "from_added"),
                ScriptDoc(203, 100, DerivedBGuid, "derived_b_added"),
                ScriptDoc(204, 100, AllowedGuid, "allowed_added"),
                CameraDoc(205, 100, 75f),
            };

            var scene = MakeScene("DupTest");
            bool prevPlaying = EditorSession.IsPlaying;
            EditorSession.IsPlaying = false;
            LoadedFile file;
            try
            {
                file = ObjectGraphBuilder.Build(docs, "Assets/DupTest.unity", "aaaa", ObjectGraphBuilder.Kind.Scene, scene);
            }
            finally
            {
                EditorSession.IsPlaying = prevPlaying;
            }
            var go = Assert.IsType<GameObject>(file.Objects[100]);

            Assert.Empty(m_LogCapture.WarningsAndErrors);

            var disallowed = go.GetComponents<DisallowedComp>();
            Assert.Single(disallowed);
            Assert.Equal("from_added", disallowed[0].tagValue);
            Assert.False(file.Objects.ContainsKey(102));

            var derived = go.GetComponents<DisallowedBaseComp>();
            Assert.Single(derived);
            Assert.IsType<DisallowedDerivedB>(derived[0]);
            Assert.Equal("derived_b_added", derived[0].tagValue);
            Assert.False(file.Objects.ContainsKey(103));

            var allowed = go.GetComponents<AllowedComp>();
            Assert.Equal(2, allowed.Length);
            Assert.Equal(new[] { "allowed_prefab", "allowed_added" }, allowed.Select(c => c.tagValue).ToArray());

            var cameras = go.GetComponents<Camera>();
            Assert.Single(cameras);
            Assert.Equal(75f, cameras[0].fieldOfView);
            Assert.False(file.Objects.ContainsKey(105));

            // Edit-mode save tracking records the conflict-dropped source component so SaveScene does not synthesize m_RemovedComponents.
            var instData = PrefabLinks.Of(go)?.Instance;
            Assert.NotNull(instData);
            Assert.NotNull(instData.ConflictDroppedSources);
            Assert.Contains((go, 100003L), instData.ConflictDroppedSources);
        }

        [Fact]
        public void MidListInsertIndexDropsConflictingBaseBeforeInserting()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            // Base m_Component: [0:Transform, 1:DisallowedComp, 2:DerivedA, 3:Allowed, 4:Camera]
            // Adding DisallowedComp at insertIndex: 3 drops index 1 first -> [T, DerivedA, Allowed, Camera],
            // then inserts at 3 -> [T, DerivedA, Allowed, DisallowedComp, Camera].
            var docs = new List<YDocument>
            {
                GameObjectDoc(100, "Mid", new long[] { 101, 102, 103, 202, 104, 105 },
                    new[] { new[] { AddedEntry(202, insertIndex: 3) } }),
                TransformDoc(101, 100),
                ScriptDoc(102, 100, DisallowedGuid, "from_prefab"),
                ScriptDoc(103, 100, DerivedAGuid, "derived_a"),
                ScriptDoc(104, 100, AllowedGuid, "allowed"),
                CameraDoc(105, 100, 30f),
                ScriptDoc(202, 100, DisallowedGuid, "added_mid"),
            };

            var scene = MakeScene("MidIndexTest");
            var file = ObjectGraphBuilder.Build(docs, "Assets/MidIndexTest.unity", "eeee", ObjectGraphBuilder.Kind.Scene, scene);
            var go = Assert.IsType<GameObject>(file.Objects[100]);

            Assert.Empty(m_LogCapture.WarningsAndErrors);
            var order = go.GetComponents<Component>().Where(c => !(c is Transform)).Select(c => c.GetType().Name).ToArray();
            Assert.Equal(new[] { nameof(DisallowedDerivedA), nameof(AllowedComp), nameof(DisallowedComp), nameof(Camera) }, order);
        }

        [Fact]
        public void NestedVariantOuterRemovalDoesNotResurrectReplacedBaseOrDroppedSameLayerDuplicate()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var docs = new List<YDocument>
            {
                // Root: variant added DisallowedComp over base 102, then outer scene removed variant's component (tombstone).
                GameObjectDoc(100, "OuterRemoveRoot", new long[] { 101, 102 },
                    new[] { new[] { RemovedScriptEntry(DisallowedGuid) } }),
                TransformDoc(101, 100),
                ScriptDoc(102, 100, DisallowedGuid, "from_base"),

                // Child: variant added [v1 (removed tombstone), v2 (still present)] over base 202; neither base nor v2 resurrects.
                GameObjectDoc(200, "OuterRemoveChild", new long[] { 201, 202, 203 },
                    new[] { new[] { RemovedScriptEntry(DisallowedGuid), AddedEntry(203) } }),
                TransformDoc(201, 200),
                ScriptDoc(202, 200, DisallowedGuid, "child_base"),
                ScriptDoc(203, 200, DisallowedGuid, "child_var_2"),

                // Nested outer-over-inner + same-layer double add.
                GameObjectDoc(300, "NestedOuterAdd", new long[] { 301, 302, 303, 304, 305 },
                    new[] { new[] { AddedEntry(303), AddedEntry(304) }, new[] { AddedEntry(305) } }),
                TransformDoc(301, 300),
                ScriptDoc(302, 300, DisallowedGuid, "base"),
                ScriptDoc(303, 300, DisallowedGuid, "variant_1"),
                ScriptDoc(304, 300, DisallowedGuid, "variant_2"),
                ScriptDoc(305, 300, DisallowedGuid, "scene_outer"),
            };

            var scene = MakeScene("VariantRemoveTest");
            var file = ObjectGraphBuilder.Build(docs, "Assets/VariantRemoveTest.unity", "bbbb", ObjectGraphBuilder.Kind.Scene, scene);

            Assert.Empty(m_LogCapture.WarningsAndErrors);

            var root = Assert.IsType<GameObject>(file.Objects[100]);
            Assert.Empty(root.GetComponents<DisallowedComp>());
            Assert.False(file.Objects.ContainsKey(102));

            var child = Assert.IsType<GameObject>(file.Objects[200]);
            Assert.Empty(child.GetComponents<DisallowedComp>());
            Assert.False(file.Objects.ContainsKey(202));
            Assert.False(file.Objects.ContainsKey(203));

            var outer = Assert.IsType<GameObject>(file.Objects[300]);
            var outerDis = outer.GetComponents<DisallowedComp>();
            Assert.Single(outerDis);
            Assert.Equal("scene_outer", outerDis[0].tagValue);
        }

        [Fact]
        public void StackedDisallowMultipleComponentRefusesSiblingSubclassInAddComponentAndConflicts()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Assert.True(ComponentFactory.Conflicts(typeof(StackedSubB), typeof(StackedSubA)));
            Assert.True(ComponentFactory.Conflicts(typeof(StackedSubA), typeof(StackedSubB)));

            var go = new GameObject("Stacked");
            try
            {
                Assert.NotNull(go.AddComponent<StackedSubB>());
                Assert.Null(go.AddComponent<StackedSubA>());
                Assert.Single(go.GetComponents<StackedBaseComp>());
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DirectSceneDuplicatesAndUnmeasuredReleaseKeepBothComponents()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var directDocs = new List<YDocument>
                {
                    GameObjectDoc(100, "Direct", new long[] { 101, 102, 103 }),
                    TransformDoc(101, 100),
                    ScriptDoc(102, 100, DisallowedGuid, "first"),
                    ScriptDoc(103, 100, DisallowedGuid, "second"),
                };
                var scene = MakeScene("DirectTest");
                var file = ObjectGraphBuilder.Build(directDocs, "Assets/DirectTest.unity", "cccc", ObjectGraphBuilder.Kind.Scene, scene);
                var go = Assert.IsType<GameObject>(file.Objects[100]);
                Assert.Equal(2, go.GetComponents<DisallowedComp>().Length);
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var addedDocs = new List<YDocument>
                {
                    GameObjectDoc(100, "Unmeasured", new long[] { 101, 102, 202 }, new[] { new[] { AddedEntry(202) } }),
                    TransformDoc(101, 100),
                    ScriptDoc(102, 100, DisallowedGuid, "from_prefab"),
                    ScriptDoc(202, 100, DisallowedGuid, "from_added"),
                };
                var scene = MakeScene("UnmeasuredTest");
                var file = ObjectGraphBuilder.Build(addedDocs, "Assets/UnmeasuredTest.unity", "dddd", ObjectGraphBuilder.Kind.Scene, scene);
                var go = Assert.IsType<GameObject>(file.Objects[100]);
                Assert.Equal(2, go.GetComponents<DisallowedComp>().Length);
            }
        }
    }
}
