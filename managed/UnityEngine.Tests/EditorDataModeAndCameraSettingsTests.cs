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

                // TryChangeDataMode succeeds in automatic mode for supported modes and rejects unsupported.
                Assert.False(ctrl.TryChangeDataMode(DataMode.Mixed));
                Assert.True(ctrl.TryChangeDataMode(DataMode.Authoring));
                Assert.Equal(DataMode.Authoring, ctrl.dataMode);

                // Sticky mode blocks TryChangeDataMode and automatic recovery until SwitchToAutomatic.
                internalCtrl.SwitchToStickyDataMode(DataMode.Runtime);
                Assert.False(internalCtrl.isAutomatic);
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);
                Assert.True(events[^1].changedThroughUI);
                Assert.False(ctrl.TryChangeDataMode(DataMode.Authoring));

                ctrl.UpdateSupportedDataModes(new[] { DataMode.Authoring, DataMode.Runtime }, DataMode.Authoring);
                Assert.Equal(DataMode.Runtime, ctrl.dataMode);

                internalCtrl.SwitchToAutomatic();
                Assert.True(internalCtrl.isAutomatic);
                Assert.Equal(DataMode.Authoring, ctrl.dataMode);
                Assert.True(events[^1].changedThroughUI);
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
            var propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            try
            {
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

                // Clamping, rounding, copy ctor, and ResetCameraSettings controls.
                cs.easingDuration = 5f;
                Assert.Equal(2f, cs.easingDuration);
                cs.easingDuration = 0.01f;
                Assert.Equal(0.1f, cs.easingDuration);
                cs.SetSpeedMinMax(0.5f, 4.5f);
                cs.speed = 2.5f;
                Assert.Equal(0.5f, cs.speedNormalized, 4);
                var copy = new SceneView.CameraSettings(cs);
                Assert.Equal(cs.speed, copy.speed);
                Assert.Equal(cs.easingDuration, copy.easingDuration);
                scene.ResetCameraSettings();
                Assert.NotSame(cs, scene.cameraSettings);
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
                Object.DestroyImmediate(scene);
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesStubDefaultsAndEmitsNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.dataModeController");
            Unbound.Runtime.Stubs.Forget("UnityEditor.PropertyEditor.editorDragging");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.cameraSettings");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
            var scene = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Null(window.dataModeController);
                Assert.Null(propEditor.editorDragging);
                Assert.Null(scene.cameraSettings);

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.dataModeController", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.PropertyEditor.editorDragging", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.cameraSettings", StringComparison.Ordinal));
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
