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

        public class AllowedComp : MonoBehaviour
        {
            public string tagValue = "default";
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

        public PrefabAddedComponentDuplicateTests()
        {
            m_SavedScripts = new Dictionary<string, Type>(s_ScriptsByGuid, StringComparer.OrdinalIgnoreCase);
            s_ScriptsByGuid[DisallowedGuid] = typeof(DisallowedComp);
            s_ScriptsByGuid[DerivedAGuid] = typeof(DisallowedDerivedA);
            s_ScriptsByGuid[DerivedBGuid] = typeof(DisallowedDerivedB);
            s_ScriptsByGuid[AllowedGuid] = typeof(AllowedComp);
        }

        public void Dispose()
        {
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

        static YDocument GameObjectDoc(long id, string name, long[] components, long[][] addedLayers = null)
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
            if (addedLayers != null)
            {
                entries.Add((PrefabLinks.AddedComponentLayers, new YNode
                {
                    Kind = YKind.Seq,
                    Items = addedLayers.Select(layer => new YNode
                    {
                        Kind = YKind.Seq,
                        Items = layer.Select(cid => YNode.MakeMap(("fileID", YNode.MakeScalar(cid.ToString())))).ToArray(),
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

        static YDocument ScriptDoc(long id, long goId, string scriptGuid, string tagValue) =>
            new YDocument
            {
                ClassId = EngineTypes.MonoBehaviourId,
                FileId = id,
                TypeName = "MonoBehaviour",
                Body = YNode.MakeMap(
                    ("m_GameObject", YNode.MakeMap(("fileID", YNode.MakeScalar(goId.ToString())))),
                    ("m_Enabled", YNode.MakeScalar("1")),
                    ("m_Script", YNode.MakeMap(
                        ("fileID", YNode.MakeScalar("11500000")),
                        ("guid", YNode.MakeScalar(scriptGuid)),
                        ("type", YNode.MakeScalar("3")))),
                    ("tagValue", YNode.MakeScalar(tagValue))),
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
        public void AddedComponentsReplaceConflictingPrefabComponentsOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var docs = new List<YDocument>
            {
                GameObjectDoc(100, "Inst", new long[] { 101, 102, 103, 104, 105, 202, 203, 204, 205 },
                    new[] { new long[] { 202, 203, 204, 205 } }),
                TransformDoc(101, 100),
                ScriptDoc(102, 100, DisallowedGuid, "from_prefab"),
                ScriptDoc(103, 100, DerivedAGuid, "derived_a_prefab"),
                ScriptDoc(104, 100, AllowedGuid, "allowed_prefab"),
                CameraDoc(105, 100, 30f),
                ScriptDoc(202, 100, DisallowedGuid, "from_added"),
                ScriptDoc(203, 100, DerivedBGuid, "derived_b_added"),
                ScriptDoc(204, 100, AllowedGuid, "allowed_added"),
                CameraDoc(205, 100, 75f),
            };

            var scene = MakeScene("DupTest");
            var file = ObjectGraphBuilder.Build(docs, "Assets/DupTest.unity", "aaaa", ObjectGraphBuilder.Kind.Scene, scene);
            var go = Assert.IsType<GameObject>(file.Objects[100]);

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
        }

        [Fact]
        public void SameLayerDoubleAddKeepsFirstAndOuterLayerWinsOverInnerVariant()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var docs = new List<YDocument>
            {
                GameObjectDoc(100, "Nested", new long[] { 101, 102, 202, 203, 302 },
                    new[] { new long[] { 202, 203 }, new long[] { 302 } }),
                TransformDoc(101, 100),
                ScriptDoc(102, 100, DisallowedGuid, "base"),
                ScriptDoc(202, 100, DisallowedGuid, "variant_first"),
                ScriptDoc(203, 100, DisallowedGuid, "variant_second"),
                ScriptDoc(302, 100, DisallowedGuid, "scene_outer"),
                GameObjectDoc(400, "TwiceSameLayer", new long[] { 401, 402, 403, 404 },
                    new[] { new long[] { 403, 404 } }),
                TransformDoc(401, 400),
                ScriptDoc(402, 400, DisallowedGuid, "base"),
                ScriptDoc(403, 400, DisallowedGuid, "added_1"),
                ScriptDoc(404, 400, DisallowedGuid, "added_2"),
            };

            var scene = MakeScene("LayerTest");
            var file = ObjectGraphBuilder.Build(docs, "Assets/LayerTest.unity", "bbbb", ObjectGraphBuilder.Kind.Scene, scene);

            var nested = Assert.IsType<GameObject>(file.Objects[100]);
            var nestedDisallowed = nested.GetComponents<DisallowedComp>();
            Assert.Single(nestedDisallowed);
            Assert.Equal("scene_outer", nestedDisallowed[0].tagValue);

            var twice = Assert.IsType<GameObject>(file.Objects[400]);
            var twiceDisallowed = twice.GetComponents<DisallowedComp>();
            Assert.Single(twiceDisallowed);
            Assert.Equal("added_1", twiceDisallowed[0].tagValue);
            Assert.False(file.Objects.ContainsKey(402));
            Assert.False(file.Objects.ContainsKey(404));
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
                    GameObjectDoc(100, "Unmeasured", new long[] { 101, 102, 202 }, new[] { new long[] { 202 } }),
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
