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
        const string ParticleCleanupOnValidateGuid = "11112222333344445555666677778808";

        public sealed class ParticleArrayCleanupBehaviour : MonoBehaviour
        {
            [SerializeField] private ParticleSystem[] _particleSystems;

            public ParticleSystem[] ParticleSystems => _particleSystems;

            void OnValidate()
            {
                _particleSystems = GetComponentsInChildren<ParticleSystem>(true);
            }
        }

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

        [Fact]
        public void ContentBuildInterface_WriteSerializedFile_CollectsOnValidatePatches_ForPrefabAndPreservesControl()
        {
            const string prefabGuid = "aaaa1111222233334444555566667701";
            const string controlPrefabGuid = "aaaa1111222233334444555566667702";
            const string prefabPath = "Assets/Prefabs/FxVariantCleanup.prefab";
            const string controlPrefabPath = "Assets/Prefabs/PlainControl.prefab";

            string variantYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  m_Layer: 0
  m_Name: FxVariant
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
--- !u!198 &102
ParticleSystem:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ParticleCleanupOnValidateGuid}, type: 3}}
  _particleSystems:
  - {{fileID: 0}}
  - {{fileID: 102}}
  - {{fileID: 999999}}
";
            string controlYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &200
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 201}}
  - component: {{fileID: 202}}
  m_Layer: 0
  m_Name: PlainControl
  m_IsActive: 1
--- !u!4 &201
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 200}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!114 &202
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 200}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {PlainScriptGuid}, type: 3}}
  Value: 99
";

            using var _regVal = RegisterScript(ParticleCleanupOnValidateGuid, typeof(ParticleArrayCleanupBehaviour));
            using var _regPlain = RegisterScript(PlainScriptGuid, typeof(PlainBehaviour));

            var prevInfoLookup = AssetDatabaseRuntime.InfoOverride;
            var prevDocReader = SceneLoader.DocumentReader;
            var prevNativeCall = Native.CallOverride;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            string outDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-cbi-onval-" + Guid.NewGuid().ToString("N"));
            string capturedWriteReq = null;

            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                UnityEditor.Build.Content.ContentBuildInterface.ClearInspectCache();

                AssetDatabaseRuntime.InfoOverride = guid =>
                {
                    if (string.Equals(guid, prefabGuid, StringComparison.OrdinalIgnoreCase))
                        return new AssetDatabaseRuntime.AssetInfo { Guid = prefabGuid, Path = prefabPath, Kind = "prefab" };
                    if (string.Equals(guid, controlPrefabGuid, StringComparison.OrdinalIgnoreCase))
                        return new AssetDatabaseRuntime.AssetInfo { Guid = controlPrefabGuid, Path = controlPrefabPath, Kind = "prefab" };
                    return null;
                };
                SceneLoader.DocumentReader = path =>
                {
                    if (string.Equals(path, prefabPath, StringComparison.OrdinalIgnoreCase))
                        return UnityYaml.Parse(variantYaml);
                    if (string.Equals(path, controlPrefabPath, StringComparison.OrdinalIgnoreCase))
                        return UnityYaml.Parse(controlYaml);
                    return null;
                };
                Native.CallOverride = (cmd, payload) =>
                {
                    if (cmd == "content-build-inspect-asset")
                    {
                        using var doc = System.Text.Json.JsonDocument.Parse(payload);
                        string g = doc.RootElement.GetProperty("guid").GetString() ?? "";
                        if (string.Equals(g, prefabGuid, StringComparison.OrdinalIgnoreCase))
                        {
                            return $@"{{
                                ""objects"": [
                                    {{ ""localId"": 100, ""classId"": 1, ""isMain"": true, ""isRepresentation"": true }},
                                    {{ ""localId"": 102, ""classId"": 198, ""isMain"": false, ""isRepresentation"": true }},
                                    {{ ""localId"": 103, ""classId"": 114, ""isMain"": false, ""isRepresentation"": true, ""scriptGuid"": ""{ParticleCleanupOnValidateGuid}"", ""scriptLocalId"": 11500000 }}
                                ],
                                ""references"": [],
                                ""isScripted"": false
                            }}";
                        }
                        if (string.Equals(g, controlPrefabGuid, StringComparison.OrdinalIgnoreCase))
                        {
                            return $@"{{
                                ""objects"": [
                                    {{ ""localId"": 200, ""classId"": 1, ""isMain"": true, ""isRepresentation"": true }},
                                    {{ ""localId"": 202, ""classId"": 114, ""isMain"": false, ""isRepresentation"": true, ""scriptGuid"": ""{PlainScriptGuid}"", ""scriptLocalId"": 11500000 }}
                                ],
                                ""references"": [],
                                ""isScripted"": false
                            }}";
                        }
                        return "{\"objects\":[],\"references\":[],\"isScripted\":false}";
                    }
                    if (cmd == "content-build-write-serialized")
                    {
                        capturedWriteReq = payload;
                        return "{\"resourceFiles\":[],\"serializedObjects\":[],\"externalFileReferences\":[]}";
                    }
                    return "{}";
                };

                var writeCmd = new UnityEditor.Build.Content.WriteCommand
                {
                    fileName = "CAB-onval-test",
                    internalName = "archive:/CAB-onval-test/CAB-onval-test",
                    serializeObjects = new List<UnityEditor.Build.Content.SerializationInfo>
                    {
                        new UnityEditor.Build.Content.SerializationInfo
                        {
                            serializationObject = UnityEditor.Build.Content.ObjectIdentifier.Of(prefabGuid, 100, UnityEditor.Build.Content.FileType.MetaAssetType, prefabPath),
                            serializationIndex = 1,
                        },
                        new UnityEditor.Build.Content.SerializationInfo
                        {
                            serializationObject = UnityEditor.Build.Content.ObjectIdentifier.Of(controlPrefabGuid, 200, UnityEditor.Build.Content.FileType.MetaAssetType, controlPrefabPath),
                            serializationIndex = 2,
                        },
                    },
                };

                UnityEditor.Build.Content.ContentBuildInterface.WriteSerializedFile(
                    outDir,
                    writeCmd,
                    new UnityEditor.Build.Content.BuildSettings { target = BuildTarget.Android },
                    new UnityEditor.Build.Content.BuildUsageTagGlobal(),
                    new UnityEditor.Build.Content.BuildUsageTagSet(),
                    new UnityEditor.Build.Content.BuildReferenceMap());

                Assert.NotNull(capturedWriteReq);
                using var reqDoc = System.Text.Json.JsonDocument.Parse(capturedWriteReq!);
                var vp = reqDoc.RootElement.GetProperty("validatedPatches");
                Assert.True(vp.TryGetProperty(prefabGuid, out var patchesEl), "Prefab with OnValidate must emit validatedPatches");
                Assert.Equal(1, patchesEl.GetArrayLength());
                Assert.Equal(103L, patchesEl[0].GetProperty("fileId").GetInt64());
                string fieldsYaml = patchesEl[0].GetProperty("fieldsYaml").GetString() ?? "";
                Assert.Contains("_particleSystems:", fieldsYaml);
                Assert.Contains("{fileID: 102}", fieldsYaml);
                Assert.DoesNotContain("{fileID: 0}", fieldsYaml);
                Assert.DoesNotContain("{fileID: 999999}", fieldsYaml);

                // Control: prefab without OnValidate emits no validatedPatches entry.
                Assert.False(vp.TryGetProperty(controlPrefabGuid, out _), "Control prefab without OnValidate must not emit validatedPatches");
            }
            finally
            {
                UnityEditor.Build.Content.ContentBuildInterface.ClearInspectCache();
                AssetDatabaseRuntime.InfoOverride = prevInfoLookup;
                SceneLoader.DocumentReader = prevDocReader;
                Native.CallOverride = prevNativeCall;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                if (System.IO.Directory.Exists(outDir)) System.IO.Directory.Delete(outDir, recursive: true);
            }
        }

        [Fact]
        public void ContentBuildInterface_WriteSceneSerializedFile_CollectsSceneOnValidatePatches_AndPreservesControl()
        {
            const string sceneGuid = "feed0000000000000000000000000003";
            const string scenePath = "Assets/Scenes/ValidatedBundleScene.unity";

            string sceneYaml = $@"%YAML 1.1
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
  m_Name: SceneRoot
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
--- !u!198 &102
ParticleSystem:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {ParticleCleanupOnValidateGuid}, type: 3}}
  _particleSystems:
  - {{fileID: 0}}
  - {{fileID: 102}}
  - {{fileID: 999999}}
--- !u!114 &104
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {PlainScriptGuid}, type: 3}}
  Value: 55
";

            using var _regVal = RegisterScript(ParticleCleanupOnValidateGuid, typeof(ParticleArrayCleanupBehaviour));
            using var _regPlain = RegisterScript(PlainScriptGuid, typeof(PlainBehaviour));

            var prevDocReader = SceneLoader.DocumentReader;
            var prevNativeCall = Native.CallOverride;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            string outDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-cbi-scene-onval-" + Guid.NewGuid().ToString("N"));
            string capturedWriteReq = null;

            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                SceneLoader.DocumentReader = path =>
                    string.Equals(path, scenePath, StringComparison.OrdinalIgnoreCase)
                        ? UnityYaml.Parse(sceneYaml)
                        : null;
                Native.CallOverride = (cmd, payload) =>
                {
                    if (cmd == "content-build-write-serialized")
                    {
                        capturedWriteReq = payload;
                        return "{\"resourceFiles\":[],\"serializedObjects\":[],\"externalFileReferences\":[]}";
                    }
                    if (cmd == "asset-guid")
                        return sceneGuid;
                    return "{}";
                };

                var writeParams = new UnityEditor.Build.Content.WriteSceneParameters
                {
                    scenePath = scenePath,
                    writeCommand = new UnityEditor.Build.Content.WriteCommand
                    {
                        fileName = "CAB-scene-onval-test.sharedAssets",
                        internalName = "archive:/CAB-scene-onval-test/CAB-scene-onval-test.sharedAssets",
                        serializeObjects = new List<UnityEditor.Build.Content.SerializationInfo>(),
                    },
                    settings = new UnityEditor.Build.Content.BuildSettings { target = BuildTarget.Android },
                    referenceMap = new UnityEditor.Build.Content.BuildReferenceMap(),
                };

                UnityEditor.Build.Content.ContentBuildInterface.WriteSceneSerializedFile(outDir, writeParams);

                Assert.NotNull(capturedWriteReq);
                using var reqDoc = System.Text.Json.JsonDocument.Parse(capturedWriteReq!);
                var svp = reqDoc.RootElement.GetProperty("sceneValidatedPatches");
                Assert.Equal(1, svp.GetArrayLength());
                Assert.Equal(103L, svp[0].GetProperty("fileId").GetInt64());
                string fieldsYaml = svp[0].GetProperty("fieldsYaml").GetString() ?? "";
                Assert.Contains("_particleSystems:", fieldsYaml);
                Assert.Contains("{fileID: 102}", fieldsYaml);
                Assert.DoesNotContain("{fileID: 0}", fieldsYaml);
                Assert.DoesNotContain("{fileID: 999999}", fieldsYaml);
            }
            finally
            {
                SceneLoader.DocumentReader = prevDocReader;
                Native.CallOverride = prevNativeCall;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                if (System.IO.Directory.Exists(outDir)) System.IO.Directory.Delete(outDir, recursive: true);
            }
        }

        [Serializable]
        public sealed class CyclicNode
        {
            public int id;
            public CyclicNode self;
            public List<CyclicNode> children = new();
        }

        public sealed class CyclicGraphOnValidateBehaviour : MonoBehaviour
        {
            public CyclicNode root;
            [SerializeField] private int _validatedCount;

            void OnValidate()
            {
                _validatedCount = 7;
            }
        }

        [Fact]
        public void Scene_OnValidate_WithCyclicSerializableGraph_SnapshotsWithoutStackOverflow()
        {
            const string cyclicGuid = "11112222333344445555666677778809";
            using var _reg = RegisterScript(cyclicGuid, typeof(CyclicGraphOnValidateBehaviour));
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;

            string sceneYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  m_Layer: 0
  m_Name: CyclicHost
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
  m_EditorHideFlags: 0
  m_Script: {{fileID: 11500000, guid: {cyclicGuid}, type: 3}}
  m_Name: 
  m_EditorClassIdentifier: 
  root:
    id: 3
    children: []
  _validatedCount: 0
";
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    UnityYaml.Parse(sceneYaml),
                    "scene",
                    "feed0000000000000000000000000009",
                    "Assets/Scenes/CyclicOnValidateScene.unity");

                Assert.Single(patches);
                Assert.Equal(102L, patches[0].FileId);
                Assert.Contains("_validatedCount: 7", patches[0].FieldsYaml);
                Assert.DoesNotContain("root:", patches[0].FieldsYaml);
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
