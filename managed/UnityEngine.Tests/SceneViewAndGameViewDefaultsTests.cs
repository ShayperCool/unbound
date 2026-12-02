using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class SceneViewAndGameViewDefaultsTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        [Fact]
        public void SceneViewCreationDefaultsValidationEventsAndCameraModesMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var prevBehavior = EditorSettings.defaultBehaviorMode;
            var prevTool = Tools.current;
            EditorSettings.defaultBehaviorMode = EditorBehaviorMode.Mode3D;
            var view = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Equal(true, typeof(SceneView).GetField("m_SceneLighting").GetValue(view));
#pragma warning disable CS0618
                Assert.Equal(DrawCameraMode.Textured, view.renderMode);
#pragma warning restore CS0618
                Assert.True(view.sceneLighting);
                Assert.True(view.drawGizmos);
                Assert.True(view.showGrid);
                Assert.False(view.in2DMode);
                Assert.False(view.orthographic);
                Assert.Equal(Vector3.zero, view.pivot);
                Assert.Equal(10f, view.size);
                Assert.Equal(20f, view.cameraDistance, 4);
                Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), view.rotation);

                var mode = view.cameraMode;
                Assert.Equal(DrawCameraMode.Textured, mode.drawMode);
                Assert.Equal("Shaded", mode.name);
                Assert.Equal("Shading Mode", mode.section);

                Assert.NotNull(view.sceneViewState);
                Assert.True(view.sceneViewState.fxEnabled);
                Assert.True(view.sceneViewState.showFog);
                Assert.True(view.sceneViewState.showSkybox);
                Assert.False(view.sceneViewState.alwaysRefresh);

                var container = Assert.IsType<IMGUIContainer>(view.cameraViewVisualElement);
                Assert.Equal("unity-scene-view-camera-rect", container.name);
                Assert.Equal(PickingMode.Position, container.pickingMode);
                Assert.False(container.requireMeasureFunction);
                Assert.Equal(Overflow.Hidden, container.style.overflow.value);
                Assert.Equal(1f, container.style.flexGrow.value);

                var viewport = view.cameraViewport;
                Assert.Equal(0f, viewport.x);
                Assert.Equal(0f, viewport.y);
                Assert.True(float.IsNaN(viewport.width));
                Assert.True(float.IsNaN(viewport.height));

                // Cloning a default 3D SceneView (where kDefaultRotation.w < 0) keeps m_Rotation settled (not animating) and preserves showGrid.
                Assert.Equal(new Quaternion(0f, 0f, 0f, 0f), view.lastSceneViewRotation);
                view.showGrid = false;
                var defaultClone = Object.Instantiate(view);
                try
                {
                    Assert.Equal(view.rotation, defaultClone.rotation);
                    Assert.False(defaultClone.m_Rotation.isAnimating);
                    Assert.False(defaultClone.showGrid);
                }
                finally
                {
                    Object.DestroyImmediate(defaultClone);
                }
                view.showGrid = true;

                // 3D rotation and pivot writes stick and match the backing Anim* fields.
                Assert.NotNull(view.m_Position);
                Assert.NotNull(view.m_Rotation);
                Assert.NotNull(view.m_Ortho);
                view.pivot = new Vector3(1f, 2f, 3f);
                Assert.Equal(new Vector3(1f, 2f, 3f), view.pivot);
                Assert.Equal(view.pivot, view.m_Position.value);
                var customRot = Quaternion.Euler(15f, 30f, 45f);
                view.rotation = customRot;
                Assert.Equal(customRot, view.rotation);
                Assert.Equal(customRot, view.m_Rotation.value);
                Assert.Equal(customRot, view.cameraTargetRotation);
                Assert.Equal(view.pivot + customRot * new Vector3(0f, 0f, -view.cameraDistance), view.cameraTargetPosition);

                // Cloning and JSON serialization preserve serialized Anim* view state.
                view.size = 25f;
                Assert.Equal(25f, view.targetSize);
                view.orthographic = true;
                var json = EditorJsonUtility.ToJson(view);
                Assert.Contains("m_Position", json, StringComparison.Ordinal);
                Assert.Contains("m_Rotation", json, StringComparison.Ordinal);
                Assert.Contains("m_Ortho", json, StringComparison.Ordinal);
                var clone = Object.Instantiate(view);
                try
                {
                    Assert.Equal(view.pivot, clone.pivot);
                    Assert.Equal(view.rotation, clone.rotation);
                    Assert.False(clone.m_Rotation.isAnimating);
                    Assert.Equal(25f, clone.size);
                    Assert.True(clone.orthographic);
                }
                finally
                {
                    Object.DestroyImmediate(clone);
                }
                view.orthographic = false;
                view.size = 10f;

                // 2D mode transitions orthographic/rotation, updates lastSceneViewRotation, logs warnings, and restores 3D state on exit.
                Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.On2DModeChange.tools");
                int mode2dCount = 0;
                view.modeChanged2D += _ => mode2dCount++;
                view.in2DMode = true;
                view.in2DMode = true; // idempotent write must not re-fire
                Assert.Equal(1, mode2dCount);
                Assert.True(view.orthographic);
                Assert.True(view.m_Ortho.value);
                Assert.Equal(Quaternion.identity, view.rotation);
                Assert.Equal(customRot, view.lastSceneViewRotation);
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.On2DModeChange.tools", StringComparison.Ordinal));
                view.rotation = Quaternion.Euler(10f, 20f, 30f);
                Assert.Contains(capture.Logs, e => e.Type == LogType.Warning && e.Message.Contains("SceneView rotation is fixed to identity when in 2D mode", StringComparison.Ordinal));

                // Cloning a 2D SceneView under Mode3D runs Awake()'s m_2DMode reset (restores kDefaultRotation on exiting 2D).
                var clone2D = Object.Instantiate(view);
                try
                {
                    Assert.True(clone2D.in2DMode);
                    Assert.True(clone2D.orthographic);
                    Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), clone2D.lastSceneViewRotation);
                    clone2D.in2DMode = false;
                    Assert.False(clone2D.orthographic);
                    Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), clone2D.rotation);
                }
                finally
                {
                    Object.DestroyImmediate(clone2D);
                }

                // Writing lastSceneViewRotation while in 2D controls the rotation restored on exit,
                // and cloning a settled 90-degree Euler rotation (where |q|^2 rounds to 0.99999994f) stays non-animating.
                var overrideRot = Quaternion.Euler(0f, 90f, 0f);
                view.lastSceneViewRotation = overrideRot;
                view.in2DMode = false;
                Assert.Equal(2, mode2dCount);
                Assert.False(view.orthographic);
                Assert.Equal(overrideRot, view.rotation);
                var euler90Clone = Object.Instantiate(view);
                try
                {
                    Assert.Equal(overrideRot, euler90Clone.rotation);
                    Assert.False(euler90Clone.m_Rotation.isAnimating);
                }
                finally
                {
                    Object.DestroyImmediate(euler90Clone);
                }

                // ValidateSceneSize, targetSize setter/diverged targets, and cameraDistance clamping + mid-fade cutoff.
                view.size = 0f;
                Assert.Equal(float.Epsilon, view.size);
                view.size = float.NaN;
                Assert.Equal(float.Epsilon, view.size);
                view.size = 5e34f;
                Assert.Equal(SceneView.k_MaxSceneViewSize, view.size);
                view.size = -5e34f;
                Assert.Equal(-SceneView.k_MaxSceneViewSize, view.size);
                view.size = 2e34f;
                Assert.Equal(SceneView.k_MaxSceneViewSize, view.cameraDistance);
                view.size = 10f;
                view.targetSize = 0f;
                Assert.Equal(float.Epsilon, view.targetSize);
                view.targetSize = float.NaN;
                Assert.Equal(float.Epsilon, view.targetSize);
                view.targetSize = 5e34f;
                Assert.Equal(SceneView.k_MaxSceneViewSize, view.targetSize);
                view.targetSize = 30f;
                Assert.Equal(30f, view.targetSize);
                Assert.Equal(10f, view.size); // settled start differs from new animation target

                // Diverged m_Position.target / m_Rotation.target are returned by cameraTargetRotation/cameraTargetPosition.
                var divergedPivot = new Vector3(10f, 20f, 30f);
                var divergedRot = Quaternion.Euler(30f, 45f, 0f);
                view.m_Position.target = divergedPivot;
                view.m_Rotation.target = divergedRot;
                Assert.Equal(divergedRot, view.cameraTargetRotation);
                Assert.NotEqual(view.rotation, view.cameraTargetRotation);
                Assert.Equal(divergedPivot + divergedRot * new Vector3(0f, 0f, -view.cameraDistance), view.cameraTargetPosition);
                view.pivot = Vector3.zero;
                view.rotation = overrideRot;

                // Mid-fade m_Ortho at faded=0.6f (fov=24f > kOrthoThresholdAngle=3f) stays on perspective branch.
                view.size = 10f;
                view.orthographic = false;
                view.m_Ortho.target = true;
                var lerpField = typeof(UnityEditor.AnimatedValues.BaseAnimValue<bool>).GetField("m_LerpPosition", BindingFlags.Instance | BindingFlags.NonPublic);
                lerpField.SetValue(view.m_Ortho, 1.0 - Math.Pow(0.4, 0.25));
                Assert.InRange(view.m_Ortho.faded, 0.59f, 0.61f);
                Assert.Equal(10f / Mathf.Sin(24f * 0.5f * Mathf.Deg2Rad), view.cameraDistance, 3);
                view.orthographic = false;

                view.size = 20f;
                Assert.Equal(40f, view.cameraDistance, 4);

                // Orthographic cameraDistance checks m_Camera.orthographic (Unity 6000.0): perspective camera yields clamped +Inf, orthographic camera yields size * 2f.
                view.orthographic = true;
                view.size = 7f;
                Assert.False(view.camera.orthographic);
                Assert.Equal(SceneView.k_MaxSceneViewSize, view.cameraDistance);
                view.camera.orthographic = true;
                Assert.Equal(14f, view.cameraDistance);
                view.camera.orthographic = false;

                // Boolean toggle events fire once per actual change and suppress no-op writes.
                int lightingCalls = 0, gizmoCalls = 0, gridCalls = 0;
                view.sceneLightingChanged += _ => lightingCalls++;
                view.drawGizmosChanged += _ => gizmoCalls++;
                view.gridVisibilityChanged += _ => gridCalls++;
                view.sceneLighting = false;
                view.sceneLighting = false;
                view.drawGizmos = false;
                view.drawGizmos = false;
                view.showGrid = false;
                view.showGrid = false;
                Assert.False(view.showGlobalGrid);
                view.showGlobalGrid = true;
                Assert.True(view.showGrid);
                Assert.Equal(1, lightingCalls);
                Assert.Equal(1, gizmoCalls);
                Assert.Equal(2, gridCalls);

                // renderMode setter (Normal -> Textured, Wireframe, UserDefined throws) and GetBuiltinCameraMode invalid throws.
#pragma warning disable CS0618
                view.renderMode = DrawCameraMode.Wireframe;
                Assert.Equal(DrawCameraMode.Wireframe, view.renderMode);
                Assert.Equal("Wireframe", view.cameraMode.name);
                view.renderMode = DrawCameraMode.Normal;
                Assert.Equal(DrawCameraMode.Textured, view.renderMode);
                Assert.Throws<ArgumentException>(() => view.renderMode = DrawCameraMode.UserDefined);
#pragma warning restore CS0618
                Assert.Throws<InvalidOperationException>(() => SceneView.GetBuiltinCameraMode(DrawCameraMode.BakedLightmapCulling));

                // AddCameraMode validation, duplicate rejection, and ClearUserDefinedCameraModes cleanup.
                Assert.Throws<ArgumentException>(() => SceneView.AddCameraMode("", "Section"));
                Assert.Throws<ArgumentException>(() => SceneView.AddCameraMode("Mode", ""));
                var custom = SceneView.AddCameraMode("TestCustomMode", "TestSection");
                try
                {
                    Assert.Contains(custom, SceneView.userDefinedModes);
                    Assert.Throws<InvalidOperationException>(() => SceneView.AddCameraMode("TestCustomMode", "TestSection"));
                    SceneView.CameraMode observed = default;
                    view.onCameraModeChanged += m => observed = m;
                    view.cameraMode = custom;
                    Assert.Equal(custom, view.cameraMode);
                    Assert.Equal(custom, observed);
                    Assert.Throws<ArgumentException>(() => view.cameraMode = new SceneView.CameraMode(DrawCameraMode.UserDefined, "Unregistered", "None"));

                    // Domain reload clears userDefinedModes so re-registering the same mode does not throw.
                    EditStartupDomainReload.ClearDomainState(null);
                    Assert.Empty(SceneView.userDefinedModes);
                    var reregistered = SceneView.AddCameraMode("TestCustomMode", "TestSection");
                    Assert.Equal(custom, reregistered);
                }
                finally
                {
                    SceneView.ClearUserDefinedCameraModes();
                }
                Assert.Empty(SceneView.userDefinedModes);
            }
            finally
            {
                Tools.current = prevTool;
                EditorSettings.defaultBehaviorMode = prevBehavior;
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(view);
            }
        }

        [Fact]
        public void SceneViewRespects2DDefaultBehaviorMode()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var project = Path.Combine(Path.GetTempPath(), "unbound-sceneview-2d-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            File.WriteAllText(
                Path.Combine(project, "ProjectSettings", "EditorSettings.asset"),
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!159 &1\nEditorSettings:\n  m_DefaultBehaviorMode: 1\n");
            var beforeProject = ProjectInfo.ProjectPath;
            var prevTool = Tools.current;
            SceneView view = null;
            try
            {
                Tools.current = Tool.Move;
                ProjectInfo.ProjectPath = project;
                SettingsAssets.Reset();
                Assert.Equal(EditorBehaviorMode.Mode2D, EditorSettings.defaultBehaviorMode);
                view = ScriptableObject.CreateInstance<SceneView>();
                Assert.True(view.in2DMode);
                Assert.True(view.orthographic);
                Assert.Equal(Quaternion.identity, view.rotation);
                Assert.Equal(Tool.Rect, Tools.current);

                // Leaving 2D mode on a 2D-default SceneView restores the default 3D rotation and perspective projection.
                view.in2DMode = false;
                Assert.False(view.in2DMode);
                Assert.False(view.orthographic);
                Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), view.rotation);
            }
            finally
            {
                if (view != null) Object.DestroyImmediate(view);
                Tools.current = prevTool;
                ProjectInfo.ProjectPath = beforeProject;
                SettingsAssets.Reset();
                if (Directory.Exists(project)) Directory.Delete(project, true);
            }
        }

        [Fact]
        public void GameViewLowResolutionMapsBuildTargetsToSizeGroupsAndCachesPerGroup()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevTarget = EditorUserBuildSettingsInfo.ActiveBuildTarget;
            var prevGroup = EditorUserBuildSettingsInfo.ActiveGroup;
            var prevPpp = GUIUtility.pixelsPerPoint;
            var game = ScriptableObject.CreateInstance<GameView>();
            GameView hiDpiGame = null;
            GameView subScaleGame = null;
            try
            {
                GUIUtility.pixelsPerPoint = 1f;
                EditorUserBuildSettingsInfo.SetTargetGroup("Standalone");
                Assert.True(game.forceLowResolutionAspectRatios);
                Assert.True(game.lowResolutionForAspectRatios);

                // WebGL maps to GameViewSizeGroupType.Standalone, sharing its default (true at 1x) and slot.
                EditorUserBuildSettingsInfo.SetTargetGroup("WebGL");
                Assert.True(game.lowResolutionForAspectRatios);
                game.lowResolutionForAspectRatios = false;
                Assert.False(game.lowResolutionForAspectRatios);
                EditorUserBuildSettingsInfo.SetTargetGroup("Standalone");
                Assert.False(game.lowResolutionForAspectRatios);

                // Mobile size groups (Android, iOS) default to false independently of Standalone.
                EditorUserBuildSettingsInfo.SetTargetGroup("Android");
                Assert.False(game.lowResolutionForAspectRatios);
                game.lowResolutionForAspectRatios = true;
                Assert.True(game.lowResolutionForAspectRatios);

                EditorUserBuildSettingsInfo.SetTargetGroup("iOS");
                Assert.False(game.lowResolutionForAspectRatios);

                // Cloning a GameView preserves serialized m_LowResolutionForAspectRatios across groups.
                EditorUserBuildSettingsInfo.SetTargetGroup("Standalone");
                var gameClone = Object.Instantiate(game);
                try
                {
                    Assert.False(gameClone.lowResolutionForAspectRatios);
                    EditorUserBuildSettingsInfo.SetTargetGroup("Android");
                    Assert.True(gameClone.lowResolutionForAspectRatios);
                }
                finally
                {
                    Object.DestroyImmediate(gameClone);
                }

                // HiDPI (2x): first access on Android eagerly populates Standalone as false even if DPI later drops to 1x.
                GUIUtility.pixelsPerPoint = 2f;
                EditorUserBuildSettingsInfo.SetTargetGroup("Android");
                hiDpiGame = ScriptableObject.CreateInstance<GameView>();
                Assert.False(hiDpiGame.forceLowResolutionAspectRatios);
                Assert.False(hiDpiGame.lowResolutionForAspectRatios);
                GUIUtility.pixelsPerPoint = 1f;
                EditorUserBuildSettingsInfo.SetTargetGroup("Standalone");
                Assert.False(hiDpiGame.lowResolutionForAspectRatios);

                // Sub-1x (0.5x): forceLowResolutionAspectRatios is false (not == 1f) while Standalone defaults to true (<= 1f).
                GUIUtility.pixelsPerPoint = 0.5f;
                subScaleGame = ScriptableObject.CreateInstance<GameView>();
                Assert.False(subScaleGame.forceLowResolutionAspectRatios);
                Assert.True(subScaleGame.lowResolutionForAspectRatios);

                // Deserializing a shorter m_LowResolutionForAspectRatios array preserves existing entries when resizing.
                GUIUtility.pixelsPerPoint = 1f;
                var partialGame = ScriptableObject.CreateInstance<GameView>();
                try
                {
                    JsonUtility.FromJsonOverwrite("{\"m_LowResolutionForAspectRatios\":[false,false,true,true]}", partialGame);
                    EditorUserBuildSettingsInfo.SetTargetGroup("Standalone");
                    Assert.False(partialGame.lowResolutionForAspectRatios);
                    EditorUserBuildSettingsInfo.SetTargetGroup("iOS");
                    Assert.True(partialGame.lowResolutionForAspectRatios);
                    EditorUserBuildSettingsInfo.SetTargetGroup("Android");
                    Assert.True(partialGame.lowResolutionForAspectRatios);
                }
                finally
                {
                    Object.DestroyImmediate(partialGame);
                }
            }
            finally
            {
                GUIUtility.pixelsPerPoint = prevPpp;
                EditorUserBuildSettingsInfo.ActiveBuildTarget = prevTarget;
                EditorUserBuildSettingsInfo.ActiveGroup = prevGroup;
                if (subScaleGame != null) Object.DestroyImmediate(subScaleGame);
                if (hiDpiGame != null) Object.DestroyImmediate(hiDpiGame);
                Object.DestroyImmediate(game);
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesStubDefaultsAndEmitsNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.Awake");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.size");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.sceneLighting");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.cameraViewport");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.lastSceneViewRotation");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.targetSize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.cameraTargetRotation");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.cameraTargetPosition");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.onCameraModeChanged");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.gridVisibilityChanged");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.ClearUserDefinedCameraModes");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GameView.lowResolutionForAspectRatios");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var scene = ScriptableObject.CreateInstance<SceneView>();
            var game = ScriptableObject.CreateInstance<GameView>();
            try
            {
                Assert.Equal(false, typeof(SceneView).GetField("m_SceneLighting").GetValue(scene));
                Assert.Null(scene.m_Position);
                Assert.Null(scene.m_Rotation);
                Assert.Null(scene.m_Ortho);
                Assert.Equal(0f, scene.size);
                Assert.False(scene.sceneLighting);
                Assert.Null(scene.sceneViewState);
                Assert.Equal(default(Rect), scene.cameraViewport);
                Assert.Equal(default(Quaternion), scene.lastSceneViewRotation);
                Assert.Equal(0f, scene.targetSize);
                Assert.Equal(default(Quaternion), scene.cameraTargetRotation);
                Assert.Equal(default(Vector3), scene.cameraTargetPosition);
                Assert.False(game.forceLowResolutionAspectRatios);
                Assert.False(game.lowResolutionForAspectRatios);

                Action<SceneView.CameraMode> modeHandler = _ => { };
                Action<bool> gridHandler = _ => { };
                scene.onCameraModeChanged += modeHandler;
                scene.gridVisibilityChanged += gridHandler;

                // Domain reload cleanup must not emit spurious Stubs.NotImplemented on unmeasured releases.
                EditStartupDomainReload.ClearDomainState(null);
                Assert.DoesNotContain(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.ClearUserDefinedCameraModes", StringComparison.Ordinal));

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.Awake", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.size", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.sceneLighting", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.cameraViewport", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.lastSceneViewRotation", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.targetSize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.cameraTargetRotation", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.cameraTargetPosition", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.onCameraModeChanged", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.gridVisibilityChanged", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GameView.lowResolutionForAspectRatios", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(game);
                Object.DestroyImmediate(scene);
            }
        }
    }
}
