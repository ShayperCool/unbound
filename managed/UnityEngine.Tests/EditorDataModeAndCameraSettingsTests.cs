using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditorDataModeAndCameraSettingsTests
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
        public void DataModeControllerDefaultsSanitizationAndStickyTransitionsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var window = ScriptableObject.CreateInstance<EditorWindow>();
            try
            {
                var ctrl = window.dataModeController;
                Assert.NotNull(ctrl);
                Assert.Same(ctrl, window.dataModeController);
                Assert.Equal(DataMode.Disabled, ctrl.dataMode);

                var internalCtrl = window.GetDataModeController_Internal();
                Assert.Same(ctrl, internalCtrl);
                Assert.True(internalCtrl.isAutomatic);
                Assert.Equal(DataMode.Disabled, internalCtrl.preferredDataMode);
                Assert.Empty(internalCtrl.supportedDataModes);
                Assert.False(internalCtrl.ShouldDrawDataModesSwitch());

                var events = new List<DataModeChangeEventArgs>();
                ctrl.dataModeChanged += e => events.Add(e);

                // Null supported list throws ArgumentNullException.
                Assert.Throws<ArgumentNullException>(() => ctrl.UpdateSupportedDataModes(null, DataMode.Authoring));

                // Sanitization strips Disabled, deduplicates, sorts, and activates preferred mode.
                ctrl.UpdateSupportedDataModes(
                    new[] { DataMode.Runtime, DataMode.Disabled, DataMode.Authoring, DataMode.Runtime },
                    DataMode.Runtime);
                Assert.Equal(new[] { DataMode.Authoring, DataMode.Runtime }, internalCtrl.supportedDataModes);
                Assert.Equal(DataMode.Runtime, internalCtrl.preferredDataMode);
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);
                Assert.True(internalCtrl.ShouldDrawDataModesSwitch());
                var firstEvt = Assert.Single(events);
                Assert.Equal(DataMode.Runtime, firstEvt.nextDataMode);
                Assert.False(firstEvt.changedThroughUI);

                // Unsupported preferred mode falls back to first sanitized supported mode.
                ctrl.UpdateSupportedDataModes(new[] { DataMode.Runtime, DataMode.Authoring }, DataMode.Mixed);
                Assert.Equal(DataMode.Authoring, internalCtrl.preferredDataMode);
                Assert.Equal(DataMode.Authoring, ctrl.dataMode);

                // TryChangeDataMode succeeds in automatic mode for supported modes and rejects unsupported.
                Assert.False(ctrl.TryChangeDataMode(DataMode.Mixed));
                Assert.True(ctrl.TryChangeDataMode(DataMode.Runtime));
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);

                // Sticky mode with unsupported mode falls back to preferredDataMode and fires changedThroughUI=true.
                int beforeSticky = events.Count;
                internalCtrl.SwitchToStickyDataMode(DataMode.Mixed);
                Assert.False(internalCtrl.isAutomatic);
                Assert.Equal(DataMode.Authoring, ctrl.dataMode);
                Assert.Equal(beforeSticky + 1, events.Count);
                Assert.True(events[^1].changedThroughUI);
                Assert.False(ctrl.TryChangeDataMode(DataMode.Runtime));

                // Sticky mode blocks automatic recovery on UpdateSupportedDataModes until SwitchToAutomatic.
                internalCtrl.SwitchToStickyDataMode(DataMode.Runtime);
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);
                ctrl.UpdateSupportedDataModes(new[] { DataMode.Authoring, DataMode.Runtime }, DataMode.Authoring);
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);

                internalCtrl.SwitchToAutomatic();
                Assert.True(internalCtrl.isAutomatic);
                Assert.Equal(DataMode.Authoring, ctrl.dataMode);
                Assert.True(events[^1].changedThroughUI);

                // Empty or Disabled-only list resets preferred/active mode to Disabled.
                ctrl.UpdateSupportedDataModes(new[] { DataMode.Disabled }, DataMode.Authoring);
                Assert.Empty(internalCtrl.supportedDataModes);
                Assert.Equal(DataMode.Disabled, internalCtrl.preferredDataMode);
                Assert.Equal(DataMode.Disabled, ctrl.dataMode);
                Assert.False(internalCtrl.ShouldDrawDataModesSwitch());
            }
            finally
            {
                Object.DestroyImmediate(window);
            }
        }

        [Fact]
        public void SceneViewCameraSettingsAndPropertyEditorDraggingMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var scene = ScriptableObject.CreateInstance<SceneView>();
            var bareScene = (SceneView)ScriptableObject.CreateInstanceWithoutCallbacks(typeof(SceneView));
            var propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            try
            {
                // Creation-time initialization: CreateInstance populates cameraSettings; bare instance stays null; setting null stays null.
                Assert.Null(bareScene.cameraSettings);
                var cs = scene.cameraSettings;
                Assert.NotNull(cs);
                Assert.Equal(1f, cs.speed);
                Assert.Equal(0.5f, cs.speedNormalized);
                Assert.Equal(0.01f, cs.speedMin);
                Assert.Equal(2f, cs.speedMax);
                Assert.True(cs.easingEnabled);
                Assert.Equal(0.4f, cs.easingDuration);
                Assert.True(cs.accelerationEnabled);
                Assert.Equal(60f, cs.fieldOfView);
                Assert.Equal(0.03f, cs.nearClip);
                Assert.Equal(10000f, cs.farClip);
                Assert.True(cs.dynamicClip);
                Assert.False(cs.occlusionCulling);

                // Clamping, rounding, speedMin/speedMax/SetSpeedMinMax boundaries, RoundSpeed, SetClipPlanes, copy ctor, setter, Reset.
                cs.easingDuration = 5f;
                Assert.Equal(2f, cs.easingDuration);
                cs.easingDuration = 0.01f;
                Assert.Equal(0.1f, cs.easingDuration);

                // speedNormalized clamping (< 0 and > 1).
                cs.speedNormalized = -2f;
                Assert.Equal(0f, cs.speedNormalized);
                Assert.Equal(cs.speedMin, cs.speed);
                cs.speedNormalized = 3f;
                Assert.Equal(1f, cs.speedNormalized);
                Assert.Equal(cs.speedMax, cs.speed);

                // SetSpeedMinMax boundaries: minRange tiers, kAbsoluteSpeedMin/Max, inverted max < min + minRange.
                cs.SetSpeedMinMax(0.00001f, 0.00001f); // clamped to kAbsoluteSpeedMin (0.0001f), minRange=0.0001f -> max=0.0002f
                Assert.Equal(SceneView.CameraSettings.kAbsoluteSpeedMin, cs.speedMin);
                Assert.Equal(0.0002f, cs.speedMax, 6);
                Assert.Equal(0.0001f, cs.RoundSpeedToNearestSignificantDecimal(0.00005f));
                Assert.Equal(0.0002f, cs.RoundSpeedToNearestSignificantDecimal(0.0005f));
                Assert.Equal(0.0001f, cs.RoundSpeedToNearestSignificantDecimal(0.00014f), 5);

                cs.SetSpeedMinMax(0.05f, 0.05f); // min < 0.1 -> minRange=0.01f -> max=0.06f
                Assert.Equal(0.05f, cs.speedMin);
                Assert.Equal(0.06f, cs.speedMax, 5);
                Assert.Equal(0.055f, cs.RoundSpeedToNearestSignificantDecimal(0.0554f), 4);

                cs.speedMin = 0.5f;
                cs.speedMax = 4.5f;
                Assert.Equal(0.5f, cs.speedMin);
                Assert.Equal(4.5f, cs.speedMax);
                cs.speed = 2.5f;
                Assert.Equal(0.5f, cs.speedNormalized, 4);
                Assert.Equal(2.3f, cs.RoundSpeedToNearestSignificantDecimal(2.34f), 3);

                cs.SetSpeedMinMax(20000f, 50000f); // min clamped to 10000 - 1 = 9999, max clamped to 10000
                Assert.Equal(9999f, cs.speedMin);
                Assert.Equal(SceneView.CameraSettings.kAbsoluteSpeedMax, cs.speedMax);

                // SetClipPlanes clamping.
                cs.SetClipPlanes(-1f, 0f);
                Assert.Equal(SceneView.k_MinCameraNearClip, cs.nearClip);
                Assert.Equal(float.Epsilon, cs.farClip);
                cs.SetClipPlanes(0.25f, float.MaxValue);
                Assert.Equal(0.25f, cs.nearClip);
                Assert.Equal(SceneView.k_MaxCameraFarClip, cs.farClip);

                var copy = new SceneView.CameraSettings(cs);
                Assert.Equal(cs.speed, copy.speed);
                Assert.Equal(cs.easingDuration, copy.easingDuration);
                Assert.Equal(cs.nearClip, copy.nearClip);

                // Setting cameraSettings to null must stay null (not lazily reallocate), and custom instances stick.
                scene.cameraSettings = null;
                Assert.Null(scene.cameraSettings);
                scene.cameraSettings = copy;
                Assert.Same(copy, scene.cameraSettings);

                scene.ResetCameraSettings();
                Assert.NotSame(copy, scene.cameraSettings);
                Assert.Equal(1f, scene.cameraSettings.speed);
                Assert.Equal(0.4f, scene.cameraSettings.easingDuration);

                Assert.NotNull(propEditor.editorDragging);
                Assert.Same(propEditor.editorDragging, propEditor.editorDragging);
                Assert.NotNull(inspector.editorDragging);
                Assert.NotSame(propEditor.editorDragging, inspector.editorDragging);
            }
            finally
            {
                Object.DestroyImmediate(inspector);
                Object.DestroyImmediate(propEditor);
                Object.DestroyImmediate(bareScene);
                Object.DestroyImmediate(scene);
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesStubDefaultsAndEmitsNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.dataModeController");
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.GetDataModeController_Internal");
            Unbound.Runtime.Stubs.Forget("UnityEditor.PropertyEditor.editorDragging");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.cameraSettings");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.ResetCameraSettings");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.CameraSettings.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.CameraSettings.speed");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DataModeController.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorDragging.ctor");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
            var scene = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Null(window.dataModeController);
                Assert.Null(window.GetDataModeController_Internal());
                Assert.Null(propEditor.editorDragging);
                Assert.Null(scene.cameraSettings);
                scene.cameraSettings = new SceneView.CameraSettings();
                scene.ResetCameraSettings();
                var unmeasuredCs = new SceneView.CameraSettings();
                Assert.Equal(0f, unmeasuredCs.speed);
                _ = new DataModeController();
                _ = new EditorDragging(null);

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.dataModeController", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.GetDataModeController_Internal", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.PropertyEditor.editorDragging", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.cameraSettings", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.ResetCameraSettings", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.CameraSettings.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.CameraSettings.speed", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DataModeController.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorDragging.ctor", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(scene);
                Object.DestroyImmediate(propEditor);
                Object.DestroyImmediate(window);
            }
        }
    }
}
