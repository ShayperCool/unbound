using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class StandaloneSceneAwakeOrderTests
    {
        const string ParentDeactivatorGuid = "aaaaaaaa111122223333444455556666";
        const string ChildRecorderGuid = "bbbbbbbb111122223333444455556666";
        const string ChildPrefabGuid = "cccccccc111122223333444455556666";

        static readonly List<string> s_Events = new();

        public sealed class ParentDeactivatorBehaviour : MonoBehaviour
        {
            public string label;

            void Awake()
            {
                s_Events.Add($"Parent.Awake:{label}");
                gameObject.SetActive(false);
            }
        }

        public sealed class ChildRecorderBehaviour : MonoBehaviour
        {
            public string label;

            void Awake()
            {
                s_Events.Add($"Child.Awake:{label}");
            }
        }

        sealed class ActionDispose : IDisposable
        {
            readonly Action m_Action;
            internal ActionDispose(Action action) => m_Action = action;
            public void Dispose() => m_Action();
        }

        static IDisposable RegisterScript(string guid, Type type)
        {
            var field = typeof(GameDomain).GetField("s_ScriptsByGuid", BindingFlags.Static | BindingFlags.NonPublic);
            var map = (Dictionary<string, Type>)field.GetValue(null);
            map[guid] = type;
            return new ActionDispose(() => map.Remove(guid));
        }

        static string BuildSceneYaml() => $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Name: Parent2
  m_IsActive: 1
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
--- !u!4 &101
Transform:
  m_GameObject: {{fileID: 100}}
  m_Father: {{fileID: 0}}
  m_Children:
  - {{fileID: 201}}
--- !u!114 &102
MonoBehaviour:
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ParentDeactivatorGuid}, type: 3}}
  label: P2
--- !u!1001 &200
PrefabInstance:
  m_SourcePrefab: {{fileID: 100100000, guid: {ChildPrefabGuid}, type: 3}}
--- !u!1 &300
GameObject:
  m_Name: Parent1
  m_IsActive: 1
  m_Component:
  - component: {{fileID: 301}}
  - component: {{fileID: 302}}
--- !u!4 &301
Transform:
  m_GameObject: {{fileID: 300}}
  m_Father: {{fileID: 0}}
  m_Children:
  - {{fileID: 401}}
  - {{fileID: 501}}
--- !u!114 &302
MonoBehaviour:
  m_GameObject: {{fileID: 300}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ParentDeactivatorGuid}, type: 3}}
  label: P1
--- !u!1 &400
GameObject:
  m_Name: PlainChild1
  m_IsActive: 1
  m_Component:
  - component: {{fileID: 401}}
  - component: {{fileID: 402}}
--- !u!4 &401
Transform:
  m_GameObject: {{fileID: 400}}
  m_Father: {{fileID: 301}}
  m_Children: []
--- !u!114 &402
MonoBehaviour:
  m_GameObject: {{fileID: 400}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ChildRecorderGuid}, type: 3}}
  label: plain_under_P1
--- !u!1001 &500
PrefabInstance:
  m_SourcePrefab: {{fileID: 100100000, guid: {ChildPrefabGuid}, type: 3}}
--- !u!1 &202
GameObject:
  m_CorrespondingSourceObject: {{fileID: 1000, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 200}}
  m_Name: ChildFromPrefab2
  m_IsActive: 1
  m_Component:
  - component: {{fileID: 201}}
  - component: {{fileID: 203}}
--- !u!4 &201
Transform:
  m_CorrespondingSourceObject: {{fileID: 1001, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 200}}
  m_GameObject: {{fileID: 202}}
  m_Father: {{fileID: 101}}
  m_Children: []
--- !u!114 &203
MonoBehaviour:
  m_CorrespondingSourceObject: {{fileID: 1002, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 200}}
  m_GameObject: {{fileID: 202}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ChildRecorderGuid}, type: 3}}
  label: prefab_under_P2
--- !u!1 &502
GameObject:
  m_CorrespondingSourceObject: {{fileID: 1000, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 500}}
  m_Name: ChildFromPrefab1
  m_IsActive: 1
  m_Component:
  - component: {{fileID: 501}}
  - component: {{fileID: 503}}
--- !u!4 &501
Transform:
  m_CorrespondingSourceObject: {{fileID: 1001, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 500}}
  m_GameObject: {{fileID: 502}}
  m_Father: {{fileID: 301}}
  m_Children: []
--- !u!114 &503
MonoBehaviour:
  m_CorrespondingSourceObject: {{fileID: 1002, guid: {ChildPrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: 500}}
  m_GameObject: {{fileID: 502}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ChildRecorderGuid}, type: 3}}
  label: prefab_under_P1
";

        [Theory]
        [InlineData(true, false)] // Android standalone player
        [InlineData(false, true)] // Desktop standalone player
        public void BuiltPlayerScene_PrefabInstanceChildrenGetPositiveIdsAndRespectParentAwakeDeactivation(
            bool isAndroid, bool isDesktop)
        {
            using var _pin = TestRelease.Pin(TestRelease.Measured);
            using var _regParent = RegisterScript(ParentDeactivatorGuid, typeof(ParentDeactivatorBehaviour));
            using var _regChild = RegisterScript(ChildRecorderGuid, typeof(ChildRecorderBehaviour));

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevScene = SceneRegistry.Active;
            var scene = SceneRegistry.Create("BuiltPlayerAwake", "Assets/BuiltPlayerAwake.unity", -1);
            LoadedFile file = null;
            s_Events.Clear();

            try
            {
                ProjectInfo.IsAndroidPlayer = isAndroid;
                ProjectInfo.IsDesktopPlayer = isDesktop;
                ProjectInfo.IsIosPlayer = false;
                EditorSession.IsPlaying = true;
                scene.IsLoaded = true;
                SceneRegistry.Loaded.Add(scene);
                SceneRegistry.Active = scene;

                var docs = UnityYaml.Parse(BuildSceneYaml());
                file = ObjectGraphBuilder.Build(docs, scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);

                var parent2 = (ParentDeactivatorBehaviour)file.Objects[102];
                var parent1 = (ParentDeactivatorBehaviour)file.Objects[302];
                var plainChild1 = (ChildRecorderBehaviour)file.Objects[402];
                var prefabChild2 = (ChildRecorderBehaviour)file.Objects[203];
                var prefabChild1 = (ChildRecorderBehaviour)file.Objects[503];

                // Unity 6000.0.71f1 built player bakes prefab instances into the scene with positive
                // instance IDs strictly after scene-own objects (no negative runtime copy IDs).
                Assert.True(parent2.GetInstanceID() > 0);
                Assert.True(parent1.GetInstanceID() > 0);
                Assert.True(plainChild1.GetInstanceID() > 0);
                Assert.True(prefabChild1.GetInstanceID() > 0);
                Assert.True(prefabChild2.GetInstanceID() > 0);
                Assert.True(prefabChild2.GetInstanceID() > parent2.GetInstanceID());
                Assert.True(prefabChild1.GetInstanceID() > parent1.GetInstanceID());

                SceneLoader.ActivateRoots(file.Roots);

                // Both parents deactivate themselves in Awake(); no child (prefab or plain) wakes yet.
                Assert.Equal(new[] { "Parent.Awake:P2", "Parent.Awake:P1" }, s_Events);
                Assert.False(prefabChild1.gameObject.activeInHierarchy);
                Assert.False(prefabChild2.gameObject.activeInHierarchy);

                // Activating Parent1 later wakes its previously skipped children.
                s_Events.Clear();
                parent1.gameObject.SetActive(true);
                Assert.Contains("Child.Awake:prefab_under_P1", s_Events);
                Assert.Contains("Child.Awake:plain_under_P1", s_Events);
            }
            finally
            {
                if (file != null)
                    foreach (var root in file.Roots)
                        if (root != null) Object.DestroyImmediate(root);
                SceneRegistry.Forget(scene);
                SceneRegistry.Active = prevScene;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
                EditorSession.IsPlaying = prevPlaying;
                s_Events.Clear();
            }
        }

        [Fact]
        public void EditorPlayModeControl_PrefabInstanceChildrenKeepNegativeRuntimeIds()
        {
            using var _pin = TestRelease.Pin(TestRelease.Measured);
            using var _regParent = RegisterScript(ParentDeactivatorGuid, typeof(ParentDeactivatorBehaviour));
            using var _regChild = RegisterScript(ChildRecorderGuid, typeof(ChildRecorderBehaviour));

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevScene = SceneRegistry.Active;
            var scene = SceneRegistry.Create("EditorPlayAwake", "Assets/EditorPlayAwake.unity", -1);
            LoadedFile file = null;
            s_Events.Clear();

            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                EditorSession.IsPlaying = true;
                scene.IsLoaded = true;
                SceneRegistry.Loaded.Add(scene);
                SceneRegistry.Active = scene;

                var docs = UnityYaml.Parse(BuildSceneYaml());
                file = ObjectGraphBuilder.Build(docs, scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);

                var parent2 = (ParentDeactivatorBehaviour)file.Objects[102];
                var parent1 = (ParentDeactivatorBehaviour)file.Objects[302];
                var plainChild1 = (ChildRecorderBehaviour)file.Objects[402];
                var prefabChild2 = (ChildRecorderBehaviour)file.Objects[203];
                var prefabChild1 = (ChildRecorderBehaviour)file.Objects[503];

                // Unity 6000.0.71f1 Editor Play Mode copies prefab instances with negative runtime IDs,
                // so they wake before their scene-own parents (matching tests/projects/activationcontrols).
                Assert.True(parent2.GetInstanceID() > 0);
                Assert.True(parent1.GetInstanceID() > 0);
                Assert.True(plainChild1.GetInstanceID() > 0);
                Assert.True(prefabChild2.GetInstanceID() < 0);
                Assert.True(prefabChild1.GetInstanceID() < 0);

                SceneLoader.ActivateRoots(file.Roots);

                Assert.Equal(
                    new[]
                    {
                        "Child.Awake:prefab_under_P1",
                        "Child.Awake:prefab_under_P2",
                        "Parent.Awake:P2",
                        "Parent.Awake:P1",
                    },
                    s_Events);
            }
            finally
            {
                if (file != null)
                    foreach (var root in file.Roots)
                        if (root != null) Object.DestroyImmediate(root);
                SceneRegistry.Forget(scene);
                SceneRegistry.Active = prevScene;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
                EditorSession.IsPlaying = prevPlaying;
                s_Events.Clear();
            }
        }
    }
}
