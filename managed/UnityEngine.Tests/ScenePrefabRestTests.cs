using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.SceneTemplate;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    public class ScenePrefabRestTests
    {
        [Fact]
        public void SceneTemplateAsset_DefaultsAndCloneableCheck()
        {
            var tpl = ScriptableObject.CreateInstance<SceneTemplateAsset>();
            Assert.False(tpl.isValid);
            Assert.NotNull(tpl.dependencies);
            Assert.Empty(tpl.dependencies);
            Assert.False(tpl.hasCloneableDependencies);
            Assert.Null(tpl.GetTemplateScenePath());
            Assert.False(SceneTemplateAsset.IsValidPipeline(null));
            Assert.Null(tpl.CreatePipeline());

            tpl.templateName = "My Template";
            tpl.description = "Desc";
            tpl.addToDefaults = true;
            tpl.dependencies = new[]
            {
                new DependencyInfo { instantiationMode = TemplateInstantiationMode.Reference },
                new DependencyInfo { instantiationMode = TemplateInstantiationMode.Clone },
            };
            Assert.True(tpl.hasCloneableDependencies);

            tpl.dependencies[1].instantiationMode = TemplateInstantiationMode.Reference;
            Assert.False(tpl.hasCloneableDependencies);
        }

        [Fact]
        public void SceneHierarchyHooks_CanSetNewParentAndCanMoveTransformToScene()
        {
            var prevSubScenes = SceneHierarchyHooks.provideSubScenes;
            Scene subScene = default;
            var root = new GameObject("HooksRoot");
            var child = new GameObject("HooksChild");
            child.transform.SetParent(root.transform);
            var other = new GameObject("HooksOther");
            try
            {
                SceneHierarchyHooks.provideSubScenes = null;
                Assert.Throws<ArgumentNullException>(() => SceneHierarchyHooks.CanSetNewParent(null, null));
                Assert.True(SceneHierarchyHooks.CanSetNewParent(root.transform, null));
                Assert.False(SceneHierarchyHooks.CanSetNewParent(root.transform, root.transform));
                Assert.False(SceneHierarchyHooks.CanSetNewParent(root.transform, child.transform));
                Assert.True(SceneHierarchyHooks.CanSetNewParent(child.transform, root.transform));
                Assert.True(SceneHierarchyHooks.CanSetNewParent(root.transform, other.transform));

                var active = SceneManager.GetActiveScene();
                Assert.Throws<ArgumentNullException>(() => SceneHierarchyHooks.CanMoveTransformToScene(null, active));
                Assert.Throws<ArgumentException>(() => SceneHierarchyHooks.CanMoveTransformToScene(root.transform, default));
                Assert.True(SceneHierarchyHooks.CanMoveTransformToScene(root.transform, active));

                subScene = SceneManagerInternal.NewEmpty(additive: true);
                var subObj = new GameObject("SubObj");
                SceneManager.MoveGameObjectToScene(subObj, subScene);
                SceneHierarchyHooks.provideSubScenes = () => new[]
                {
                    new SceneHierarchyHooks.SubSceneInfo { transform = child.transform, scene = subScene }
                };

                Assert.False(SceneHierarchyHooks.CanMoveTransformToScene(child.transform, subScene));
                Assert.False(SceneHierarchyHooks.CanMoveTransformToScene(root.transform, subScene));
                Assert.True(SceneHierarchyHooks.CanMoveTransformToScene(other.transform, subScene));

                Assert.False(SceneHierarchyHooks.CanSetNewParent(root.transform, subObj.transform));
                Assert.False(SceneHierarchyHooks.CanSetNewParent(child.transform, subObj.transform));
                Assert.True(SceneHierarchyHooks.CanSetNewParent(other.transform, subObj.transform));

                var log = new List<string>();
                Action<GenericMenu, GameObject> goH = (m, g) => log.Add("go:" + g.name);
                Action<GenericMenu, Scene> scH = (m, s) => log.Add("sc:" + s.IsValid());
                Action<GenericMenu, SceneHierarchyHooks.SubSceneInfo> subH = (m, info) => log.Add("sub:" + info.isValid);
                Action<GenericMenu> crH = m => log.Add("create");
                SceneHierarchyHooks.addItemsToGameObjectContextMenu += goH;
                SceneHierarchyHooks.addItemsToSceneHeaderContextMenu += scH;
                SceneHierarchyHooks.addItemsToSubSceneHeaderContextMenu += subH;
                SceneHierarchyHooks.addItemsToCreateMenu += crH;
                try
                {
                    var menu = new GenericMenu();
                    SceneHierarchyHooks.AddCustomGameObjectContextMenuItems(menu, root);
                    SceneHierarchyHooks.AddCustomSceneHeaderContextMenuItems(menu, active);
                    SceneHierarchyHooks.AddCustomSubSceneHeaderContextMenuItems(menu, new SceneHierarchyHooks.SubSceneInfo { transform = root.transform });
                    SceneHierarchyHooks.AddCustomItemsToCreateMenu(menu);
                    Assert.Equal(new[] { "go:HooksRoot", "sc:True", "sub:True", "create" }, log);
                }
                finally
                {
                    SceneHierarchyHooks.addItemsToGameObjectContextMenu -= goH;
                    SceneHierarchyHooks.addItemsToSceneHeaderContextMenu -= scH;
                    SceneHierarchyHooks.addItemsToSubSceneHeaderContextMenu -= subH;
                    SceneHierarchyHooks.addItemsToCreateMenu -= crH;
                }

                SceneHierarchyHooks.ReloadAllSceneHierarchies();
            }
            finally
            {
                SceneHierarchyHooks.provideSubScenes = prevSubScenes;
                if (subScene.IsValid()) EditorSceneManager.CloseScene(subScene, true);
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(other);
            }
        }

        [Fact]
        public void StageNavigationManager_And_OpenPrefabLifecycle()
        {
            var prevProject = ProjectInfo.ProjectPath;
            var project = Path.Combine(Path.GetTempPath(), "unbound-stage-test-" + Guid.NewGuid().ToString("N"));
            var guid = Guid.NewGuid().ToString("N");
            GameObject assetRoot = null;
            GameObject plain = null;
            try
            {
                Directory.CreateDirectory(Path.Combine(project, "Assets"));
                ProjectInfo.ProjectPath = project;
                const string pfPath = "Assets/StageUnit.prefab";
                var file = new LoadedFile { Path = pfPath, Guid = guid };
                using (ObjectRegistry.AsAssets())
                {
                    assetRoot = new GameObject("StageUnitRoot", bare: true) { m_IsPrefabAsset = true, IsPersistentAsset = true };
                    var t = (Transform)ComponentFactory.Create(typeof(Transform), assetRoot, deserializing: true);
                    t.IsPersistentAsset = true;
                    assetRoot.m_Transform = t;
                    assetRoot.m_Components.Add(t);
                    file.Objects[100] = assetRoot;
                    file.Objects[101] = t;
                }
                file.MainObject = assetRoot;
                file.Roots.Add(assetRoot);
                AssetDatabaseRuntime.AddLoaded(file);

                var snm = StageNavigationManager.instance;
                Assert.NotNull(snm);
                Assert.IsType<MainStage>(snm.currentStage);
                Assert.Same(snm.mainStage, snm.currentStage);
                Assert.Same(snm.mainStage, StageUtility.GetCurrentStage());
                Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());

                Assert.Throws<ArgumentNullException>(() => PrefabStageUtility.OpenPrefab(null));
                Assert.Throws<ArgumentNullException>(() => PrefabStageUtility.OpenPrefab(""));
                Assert.Throws<ArgumentException>(() => PrefabStageUtility.OpenPrefab("Assets/NotAPrefab.txt"));

                plain = new GameObject("NotPrefabInst");
                Assert.Throws<ArgumentException>(() => PrefabStageUtility.OpenPrefab(pfPath, plain));

                int openedEvents = 0, closingEvents = 0;
                Action<PrefabStage> onOpened = _ => openedEvents++;
                Action<PrefabStage> onClosing = _ => closingEvents++;
                PrefabStage.prefabStageOpened += onOpened;
                PrefabStage.prefabStageClosing += onClosing;
                try
                {
                    var stage = PrefabStageUtility.OpenPrefab(pfPath);
                    Assert.NotNull(stage);
                    Assert.Equal(1, openedEvents);
                    Assert.Equal(pfPath, stage.assetPath);
                    Assert.Equal(PrefabStage.Mode.InIsolation, stage.mode);
                    Assert.NotNull(stage.prefabContentsRoot);
                    Assert.True(stage.scene.IsValid());
                    Assert.Same(stage, PrefabStageUtility.GetCurrentPrefabStage());
                    Assert.Same(stage, PrefabStageUtility.GetPrefabStage(stage.prefabContentsRoot));
                    Assert.Same(stage, snm.currentStage);
                    Assert.Same(stage, StageUtility.GetCurrentStage());
                    Assert.Equal(stage.stageHandle, StageUtility.GetCurrentStageHandle());
                    Assert.Equal(stage.stageHandle, StageUtility.GetStageHandle(stage.scene));
                    Assert.True(stage.IsPartOfPrefabContents(stage.prefabContentsRoot));
                    Assert.False(stage.IsPartOfPrefabContents(plain));

                    // Re-opening same path/mode reuses the stage
                    var clamped = PrefabStageUtility.OpenPrefab(pfPath, null, PrefabStage.Mode.InContext);
                    Assert.Same(stage, clamped);
                    Assert.Equal(PrefabStage.Mode.InIsolation, clamped.mode);

                    StageUtility.GoToMainStage();
                    Assert.Equal(1, closingEvents);
                    Assert.IsType<MainStage>(snm.currentStage);
                    Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
                    Assert.Same(snm.mainStage, StageUtility.GetCurrentStage());
                }
                finally
                {
                    PrefabStage.prefabStageOpened -= onOpened;
                    PrefabStage.prefabStageClosing -= onClosing;
                    StageUtility.GoToMainStage();
                }
            }
            finally
            {
                if (plain != null) Object.DestroyImmediate(plain);
                if (assetRoot != null) Object.DestroyImmediate(assetRoot, true);
                AssetDatabaseRuntime.Invalidate(guid);
                ProjectInfo.ProjectPath = prevProject;
                try { Directory.Delete(project, true); } catch (IOException) { }
            }
        }
    }
}
