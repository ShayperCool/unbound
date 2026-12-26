using System;
using System.Collections.Generic;
using System.Reflection;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class BuildDocumentValidatorTests
    {
        const string AutoWiredGuid = "11112222333344445555666677778801";
        const string PlainScriptGuid = "11112222333344445555666677778802";
        const string DerivedOnValidateGuid = "11112222333344445555666677778803";
        const string ThrowingOnValidateGuid = "11112222333344445555666677778804";
        const string NoOpOnValidateGuid = "11112222333344445555666677778805";
        const string ValidatedSoGuid = "11112222333344445555666677778806";
        const string MaterialAccessorOnValidateGuid = "11112222333344445555666677778807";

        public sealed class AutoWiredRendererBehaviour : MonoBehaviour
        {
            [SerializeField] private MeshRenderer _meshRenderer;
            [SerializeField] private int _editorComputed;
            [SerializeField] private int _overwritten = 1;
            [SerializeField] private string _untouched = "default";

            [NonSerialized] public int RuntimeValidateCalls;

            public MeshRenderer MeshRendererRef => _meshRenderer;
            public int EditorComputed => _editorComputed;
            public int Overwritten => _overwritten;
            public string Untouched => _untouched;

            public void EnableRenderer()
            {
                _meshRenderer.gameObject.SetActive(true);
                _meshRenderer.enabled = true;
            }

            void OnValidate()
            {
                RuntimeValidateCalls++;
                _meshRenderer = GetComponent<MeshRenderer>();
                _editorComputed = Application.isEditor ? 42 : -1;
                _overwritten = 99;
            }
        }

        public sealed class PlainBehaviour : MonoBehaviour
        {
            public int value;
        }

        public class BaseOnValidateBehaviour : MonoBehaviour
        {
            [SerializeField] protected int _inheritedValue;
            protected void OnValidate() => _inheritedValue = 77;
        }

        public sealed class DerivedOnValidateBehaviour : BaseOnValidateBehaviour
        {
            public int InheritedValue => _inheritedValue;
        }

        public sealed class ThrowingOnValidateBehaviour : MonoBehaviour
        {
            void OnValidate() => throw new InvalidOperationException("intentional OnValidate failure");
        }

        public sealed class NoOpOnValidateBehaviour : MonoBehaviour
        {
            [SerializeField] private int _kept = 12;
            void OnValidate() { _ = _kept; }
        }

        public sealed class ValidatedConfigAsset : ScriptableObject
        {
            [SerializeField] private string _bakedLabel;
            [SerializeField] private string _untouched = "initial";

            public string BakedLabel => _bakedLabel;
            public string Untouched => _untouched;

            void OnValidate()
            {
                if (string.IsNullOrEmpty(_bakedLabel))
                    _bakedLabel = Application.isEditor ? "from-editor-validate" : "from-player";
            }
        }

        public sealed class MaterialAccessorBehaviour : MonoBehaviour
        {
            [SerializeField] private MeshRenderer _meshRenderer;

            void OnValidate()
            {
                _meshRenderer = GetComponent<MeshRenderer>();
                // Accessing `.material` creates an owned runtime Material instance; BuildDocumentValidator
                // must NOT overwrite the prefab's persistent `m_Materials` with `{fileID: 0}`.
                if (_meshRenderer != null)
                {
                    var _ = _meshRenderer.material;
                }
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
            var map = (Dictionary<string, Type>)field!.GetValue(null)!;
            map[guid] = type;
            return new ActionDispose(() => map.Remove(guid));
        }

        static string ApplyPatchesToYaml(string yaml, List<BuildDocumentValidator.ValidatedFieldPatch> patches)
        {
            var docs = UnityYamlText.Parse(yaml);
            var byId = new Dictionary<long, YTextDocument>();
            foreach (var doc in docs)
                byId[doc.FileId] = doc;

            foreach (var patch in patches)
            {
                if (!byId.TryGetValue(patch.FileId, out var doc) || doc.Body == null)
                    continue;
                var parsed = UnityYamlText.ParseTopLevel(patch.FieldsYaml);
                if (parsed == null || parsed.Kind != YKind.Map)
                    continue;
                for (int i = 0; i < parsed.Keys.Count; i++)
                    doc.Body.Set(parsed.Keys[i], parsed.Values[i]);
            }

            return UnityYamlText.Write(docs);
        }

        static string BuildAutoWiredPrefabYaml() => $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  - component: {{fileID: 104}}
  m_Layer: 0
  m_Name: AutoWiredItem
  m_TagString: Untagged
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!33 &102
MeshFilter:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Mesh: {{fileID: 0}}
--- !u!23 &103
MeshRenderer:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 0
--- !u!114 &104
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {{fileID: 11500000, guid: {AutoWiredGuid}, type: 3}}
  m_Name: 
  m_EditorClassIdentifier: 
  _overwritten: 5
  _untouched: keep-me
";

        [Fact]
        public void Prefab_OnValidate_BakesMissingSiblingComponentRef_AndStandaloneInstantiateSucceeds()
        {
            using var _reg = RegisterScript(AutoWiredGuid, typeof(AutoWiredRendererBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            string rawYaml = BuildAutoWiredPrefabYaml();

            try
            {
                // 1. Control (unpatched): in standalone player mode, OnValidate does NOT run at
                //    runtime, so omitting `_meshRenderer` from the prefab YAML leaves it null
                //    and throws UnassignedReferenceException.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                Assert.False(Application.isEditor);

                var unpatchedFile = ObjectGraphBuilder.Build(
                    UnityYaml.Parse(rawYaml),
                    "Assets/Prefabs/AutoWiredItem.prefab",
                    "aaaa0000000000000000000000000001",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    null);
                var unpatchedPrefab = (GameObject)unpatchedFile.MainObject;
                var unpatchedClone = Object.Instantiate(unpatchedPrefab);
                try
                {
                    var behaviour = unpatchedClone.GetComponent<AutoWiredRendererBehaviour>();
                    Assert.NotNull(behaviour);
                    Assert.Equal(0, behaviour.RuntimeValidateCalls);
                    Assert.True(behaviour.MeshRendererRef == null);
                    Assert.Throws<UnassignedReferenceException>(() => behaviour.EnableRenderer());
                }
                finally
                {
                    Object.DestroyImmediate(unpatchedClone);
                    foreach (var obj in unpatchedFile.Objects.Values)
                        if (obj != null) Object.DestroyImmediate(obj);
                }

                // 2. Build-time Editor validation: runs OnValidate in Editor domain and produces
                //    minimal field patches only for changed/added keys.
                ProjectInfo.IsAndroidPlayer = false;
                Assert.True(Application.isEditor);

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(rawYaml),
                    "prefab",
                    "aaaa0000000000000000000000000001",
                    "Assets/Prefabs/AutoWiredItem.prefab");

                Assert.Single(patches);
                Assert.Equal(104L, patches[0].FileId);
                Assert.Contains("_meshRenderer: {fileID: 103}", patches[0].FieldsYaml);
                Assert.Contains("_editorComputed: 42", patches[0].FieldsYaml);
                Assert.Contains("_overwritten: 99", patches[0].FieldsYaml);
                Assert.DoesNotContain("_untouched", patches[0].FieldsYaml);
                Assert.DoesNotContain("m_Script", patches[0].FieldsYaml);
                Assert.DoesNotContain("m_GameObject", patches[0].FieldsYaml);

                // 3. Patched standalone load + Instantiate: _meshRenderer resolves to the clone's
                //    own MeshRenderer without running OnValidate at runtime.
                string patchedYaml = ApplyPatchesToYaml(rawYaml, patches);
                ProjectInfo.IsAndroidPlayer = true;
                Assert.False(Application.isEditor);

                var patchedFile = ObjectGraphBuilder.Build(
                    UnityYaml.Parse(patchedYaml),
                    "Assets/Prefabs/AutoWiredItem.prefab",
                    "aaaa0000000000000000000000000002",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    null);
                var patchedPrefab = (GameObject)patchedFile.MainObject;
                var patchedClone = Object.Instantiate(patchedPrefab);
                try
                {
                    var behaviour = patchedClone.GetComponent<AutoWiredRendererBehaviour>();
                    var cloneMr = patchedClone.GetComponent<MeshRenderer>();
                    Assert.NotNull(behaviour);
                    Assert.NotNull(cloneMr);
                    Assert.False(cloneMr.enabled);
                    Assert.Equal(0, behaviour.RuntimeValidateCalls);

                    behaviour.EnableRenderer();
                    Assert.True(cloneMr.enabled);
                    Assert.Same(cloneMr, behaviour.MeshRendererRef);
                    Assert.Equal(42, behaviour.EditorComputed);
                    Assert.Equal(99, behaviour.Overwritten);
                    Assert.Equal("keep-me", behaviour.Untouched);
                }
                finally
                {
                    Object.DestroyImmediate(patchedClone);
                    foreach (var obj in patchedFile.Objects.Values)
                        if (obj != null) Object.DestroyImmediate(obj);
                }
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void ScriptableObject_OnValidate_BakesMissingSerializedFieldsOnly()
        {
            using var _reg = RegisterScript(ValidatedSoGuid, typeof(ValidatedConfigAsset));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {{fileID: 11500000, guid: {ValidatedSoGuid}, type: 3}}
  m_Name: Config
  m_EditorClassIdentifier: 
  _untouched: keep-so
";
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(yaml),
                    "yaml",
                    "bbbb0000000000000000000000000001",
                    "Assets/Settings/Config.asset");

                Assert.Single(patches);
                Assert.Equal(11400000L, patches[0].FileId);
                Assert.Contains("_bakedLabel: from-editor-validate", patches[0].FieldsYaml);
                Assert.DoesNotContain("_untouched", patches[0].FieldsYaml);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void Scene_OnValidate_BakesMissingRef_WithoutLeakingIntoSceneRegistry()
        {
            using var _reg = RegisterScript(AutoWiredGuid, typeof(AutoWiredRendererBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            int scenesBefore = UnityEngine.SceneManagement.SceneManager.sceneCount;

            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(BuildAutoWiredPrefabYaml()),
                    "scene",
                    "cccc0000000000000000000000000001",
                    "Assets/Scenes/Level.unity");

                Assert.Single(patches);
                Assert.Equal(104L, patches[0].FileId);
                Assert.Contains("_meshRenderer: {fileID: 103}", patches[0].FieldsYaml);
                Assert.Equal(scenesBefore, UnityEngine.SceneManagement.SceneManager.sceneCount);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void FilterOnValidateScripts_MatchesDeclaredAndInherited_ExcludesPlain()
        {
            using var _r1 = RegisterScript(AutoWiredGuid, typeof(AutoWiredRendererBehaviour));
            using var _r2 = RegisterScript(PlainScriptGuid, typeof(PlainBehaviour));
            using var _r3 = RegisterScript(DerivedOnValidateGuid, typeof(DerivedOnValidateBehaviour));
            using var _r4 = RegisterScript(ValidatedSoGuid, typeof(ValidatedConfigAsset));

            var matches = BuildDocumentValidator.FilterOnValidateScripts(new[]
            {
                (AutoWiredGuid, 11500000L),
                (PlainScriptGuid, 11500000L),
                (DerivedOnValidateGuid, 11500000L),
                (ValidatedSoGuid, 11500000L),
                ("ffffffffffffffffffffffffffffffff", 11500000L),
            });

            Assert.Equal(3, matches.Count);
            Assert.Contains((AutoWiredGuid, 11500000L), matches);
            Assert.Contains((DerivedOnValidateGuid, 11500000L), matches);
            Assert.Contains((ValidatedSoGuid, 11500000L), matches);
            Assert.DoesNotContain((PlainScriptGuid, 11500000L), matches);
        }

        [Fact]
        public void ThrowingAndNoOpOnValidate_DoNotBreakOtherComponentsOrEmitEmptyPatches()
        {
            using var _r1 = RegisterScript(ThrowingOnValidateGuid, typeof(ThrowingOnValidateBehaviour));
            using var _r2 = RegisterScript(NoOpOnValidateGuid, typeof(NoOpOnValidateBehaviour));
            using var _r3 = RegisterScript(DerivedOnValidateGuid, typeof(DerivedOnValidateBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;

            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  - component: {{fileID: 104}}
  m_Layer: 0
  m_Name: Multi
  m_TagString: Untagged
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!114 &102
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ThrowingOnValidateGuid}, type: 3}}
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {NoOpOnValidateGuid}, type: 3}}
  _kept: 12
--- !u!114 &104
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {DerivedOnValidateGuid}, type: 3}}
";
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(yaml),
                    "prefab",
                    "dddd0000000000000000000000000001",
                    "Assets/Prefabs/Multi.prefab");

                Assert.Single(patches);
                Assert.Equal(104L, patches[0].FileId);
                Assert.Contains("_inheritedValue: 77", patches[0].FieldsYaml);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void ValidateDocuments_NoOpsWhenNotInEditorMode()
        {
            using var _reg = RegisterScript(AutoWiredGuid, typeof(AutoWiredRendererBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(BuildAutoWiredPrefabYaml()),
                    "prefab",
                    "eeee0000000000000000000000000001",
                    "Assets/Prefabs/AutoWiredItem.prefab");

                Assert.Empty(patches);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void RendererMaterialAccessInOnValidate_DoesNotWipePersistentMaterials()
        {
            using var _reg = RegisterScript(MaterialAccessorOnValidateGuid, typeof(MaterialAccessorBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;

            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  m_Layer: 0
  m_Name: MaterialHolder
  m_TagString: Untagged
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!21 &105
Material:
  m_ObjectHideFlags: 0
  m_Name: PersistentMat
  m_Shader: {{fileID: 0}}
--- !u!23 &102
MeshRenderer:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Materials:
  - {{fileID: 105}}
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {MaterialAccessorOnValidateGuid}, type: 3}}
";
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(yaml),
                    "prefab",
                    "ffff0000000000000000000000000001",
                    "Assets/Prefabs/MaterialHolder.prefab");

                // Only the MonoBehaviour receives the `_meshRenderer` patch; MeshRenderer's
                // `m_Materials` must NOT be overwritten with `{fileID: 0}`.
                Assert.Single(patches);
                Assert.Equal(103L, patches[0].FileId);
                Assert.Contains("_meshRenderer: {fileID: 102}", patches[0].FieldsYaml);
                Assert.DoesNotContain(patches, p => p.FileId == 102L && p.FieldsYaml.Contains("m_Materials"));
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }
    }
}
