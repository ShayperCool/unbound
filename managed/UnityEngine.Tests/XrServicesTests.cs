using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.Loader;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Analytics;
using UnityEditor.Connect;
using UnityEngine;
using UnityEngine.UIElements;
using UnityEngine.XR;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection(CollectibleContexts.Name)]
    public sealed class XrServicesTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new();
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, UnityEngine.Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void XrInputSubsystemAndInputTrackingMatchUnattachedEditorBehavior()
        {
#pragma warning disable 0618
            InputTracking.Recenter();
#pragma warning restore 0618

            var sub = new XRInputSubsystem();
            Assert.False(sub.running);
            Assert.Throws<NullReferenceException>(() => sub.GetTrackingOriginMode());
            Assert.Throws<NullReferenceException>(() => sub.GetSupportedTrackingOriginModes());
            Assert.Throws<NullReferenceException>(() => sub.TrySetTrackingOriginMode(TrackingOriginModeFlags.Device));
            Assert.Throws<NullReferenceException>(() => sub.TrySetTrackingOriginMode(TrackingOriginModeFlags.Floor));
            Assert.Throws<NullReferenceException>(() => sub.TryRecenter());
            Assert.Throws<NullReferenceException>(() => XRInputSubsystem.BindingsMarshaller.ConvertToNative(null));

            Assert.Throws<ArgumentNullException>(() => sub.TryGetInputDevices(null));
            var devices = new List<InputDevice> { default };
            Assert.Throws<NullReferenceException>(() => sub.TryGetInputDevices(devices));
            Assert.Empty(devices);

            Assert.Throws<ArgumentNullException>(() => sub.TryGetBoundaryPoints(null));
            var pts = new List<Vector3> { Vector3.one };
            Assert.Throws<NullReferenceException>(() => sub.TryGetBoundaryPoints(pts));

            Action<XRInputSubsystem> onOrigin = _ => { };
            Action<XRInputSubsystem> onBoundary = _ => { };
            sub.trackingOriginUpdated += onOrigin;
            sub.boundaryChanged += onBoundary;
            sub.trackingOriginUpdated -= onOrigin;
            sub.boundaryChanged -= onBoundary;
        }

        [Fact]
        public void UnityConnectAndConnectDrawersMatchUnauthenticatedEditorState()
        {
            // Standalone value/reference defaults keep Unity's raw field defaults.
            var rawUser = new UserInfo();
            Assert.True(rawUser.whitelisted);
            Assert.Null(rawUser.userId);
            Assert.Null(rawUser.organizationNames);
            var rawProj = default(UnityEditor.Connect.ProjectInfo);
            Assert.Null(rawProj.projectId);
            var rawConn = default(ConnectInfo);
            Assert.Null(rawConn.lastErrorMsg);

            using (TestRelease.Pin("6000.0.71f1"))
            {
                var uc = UnityConnect.instance;
                Assert.NotNull(uc);
                Assert.False(uc.loggedIn);
                Assert.False(uc.projectValid);
                Assert.False(uc.workingOffline);
                Assert.True(uc.canBuildWithUPID);
                Assert.False(uc.isUserInfoReady);
                Assert.False(UnityConnect.preferencesEnabled);
                Assert.False(UnityConnect.skipMissingUPID);
                Assert.Equal("production", uc.GetEnvironment());
                Assert.Equal("0.2", uc.GetAPIVersion());
                Assert.Equal("production", uc.configuration);
                Assert.Equal(0, uc.lastErrorCode);
                Assert.Equal("Unknown Unity Connect error (0). Please contact support at support@unity.com", uc.lastErrorMessage);
                Assert.Equal("anonymous", uc.GetUserId());
                Assert.Equal("anonymous", uc.GetUserName());
                Assert.Equal("anonymous", uc.GetUserDisplayName());
                Assert.Equal("", uc.GetAccessToken());
                Assert.Equal("", uc.GetProjectGUID());
                Assert.Equal("", uc.GetProjectName());
                Assert.Equal("", uc.GetOrganizationId());
                Assert.Equal("", uc.GetOrganizationName());
                Assert.Equal("", uc.GetOrganizationForeignKey());

                Assert.Equal("anonymous", CloudProjectSettings.userId);
                Assert.Equal("anonymous", CloudProjectSettings.userName);

                var pInfo = uc.GetProjectInfo();
                Assert.False(pInfo.valid);
                Assert.False(pInfo.projectBound);
                Assert.False(pInfo.buildAllowed);
                Assert.Equal(CoppaCompliance.CoppaUndefined, pInfo.COPPA);
                Assert.Equal("", pInfo.projectId);

                var uInfo = uc.GetUserInfo();
                Assert.False(uInfo.valid);
                Assert.False(uInfo.whitelisted);
                Assert.Equal("anonymous", uInfo.userId);
                Assert.Equal("", uInfo.primaryOrg);
                Assert.Empty(uInfo.organizationNames);

                var cInfo = uc.GetConnectInfo();
                Assert.True(cInfo.initialized);
                Assert.True(cInfo.ready);
                Assert.False(cInfo.loggedIn);
                Assert.False(cInfo.error);
                Assert.Equal("", cInfo.lastErrorMsg);
            }

            var prevDrawerLog = Debug.unityLogger.logHandler;
            var drawerCapture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = drawerCapture;
            try
            {
                Stubs.Forget("UnityEditor.Connect.CoppaDrawer");
                Stubs.Forget("UnityEditor.Connect.ProjectBindDrawer");
                using (var coppa = new CoppaDrawer())
                {
                    var ve = coppa.GetVisualElement();
                    Assert.NotNull(ve);
                    Assert.Equal(typeof(VisualElement), ve.GetType());
                    Assert.Equal(1, ve.childCount);
                    Assert.IsType<TemplateContainer>(ve[0]);
                    coppa.Dispose();
                    Assert.Null(coppa.GetVisualElement());
                    coppa.Dispose();
                }

                using (var bind = new ProjectBindDrawer())
                {
                    var ve = bind.GetVisualElement();
                    Assert.NotNull(ve);
                    Assert.Equal(typeof(VisualElement), ve.GetType());
                    Assert.Equal(1, ve.childCount);
                    Assert.IsType<TemplateContainer>(ve[0]);
                    bind.Dispose();
                    Assert.Null(bind.GetVisualElement());
                    bind.Dispose();
                }

                Assert.Contains(drawerCapture.Entries, e => e.Message.Contains("UnityEditor.Connect.CoppaDrawer", StringComparison.Ordinal));
                Assert.Contains(drawerCapture.Entries, e => e.Message.Contains("UnityEditor.Connect.ProjectBindDrawer", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevDrawerLog;
            }
        }

        [Fact]
        public void AnalyticsSettingsAndUnityConnectWarnOnUnmeasuredAndNotOnMeasured()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                using (TestRelease.Pin("6000.0.71f1"))
                {
                    Stubs.Forget("UnityEditor.Analytics.AnalyticsSettings.enabled");
                    Stubs.Forget("UnityEditor.Connect.UnityConnect.GetEnvironment");
                    Stubs.Forget("UnityEditor.Connect.UnityConnect.StateChanged");
                    bool orig = AnalyticsSettings.enabled;
                    try
                    {
                        AnalyticsSettings.enabled = false;
                        Assert.False(AnalyticsSettings.enabled);
                        AnalyticsSettings.enabled = true;
                        Assert.True(AnalyticsSettings.enabled);
                        Assert.Equal("production", UnityConnect.instance.GetEnvironment());
                        StateChangedDelegate noop = _ => { };
                        UnityConnect.instance.StateChanged += noop;
                        UnityConnect.instance.StateChanged -= noop;
                        Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("NotImplemented", StringComparison.Ordinal));
                    }
                    finally
                    {
                        AnalyticsSettings.enabled = orig;
                    }
                }

                capture.Entries.Clear();
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Stubs.Forget("UnityEditor.Analytics.AnalyticsSettings.enabled");
                    Stubs.Forget("UnityEditor.Connect.UnityConnect.GetEnvironment");
                    Stubs.Forget("UnityEditor.Connect.UnityConnect.StateChanged");
                    AnalyticsSettings.enabled = true;
                    Assert.False(AnalyticsSettings.enabled);
                    Assert.Null(UnityConnect.instance.GetEnvironment());
                    Assert.Equal("", CloudProjectSettings.userId);
                    StateChangedDelegate noop = _ => { };
                    UnityConnect.instance.StateChanged += noop;
                    UnityConnect.instance.StateChanged -= noop;
                    Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEditor.Analytics.AnalyticsSettings.enabled", StringComparison.Ordinal));
                    Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEditor.Connect.UnityConnect.GetEnvironment", StringComparison.Ordinal));
                    Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEditor.Connect.UnityConnect.StateChanged", StringComparison.Ordinal));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void AnalyticsSettingsSyncsWithUnityConnectSettingsSerializedObjectAndPlayModeRevert()
        {
            var prevProject = ProjectInfo.ProjectPath;
            var prevPlaying = EditorSession.IsPlaying;
            var prevLog = Debug.unityLogger.logHandler;
            var temp = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-ucsettings-" + Guid.NewGuid().ToString("N"));
            try
            {
                System.IO.Directory.CreateDirectory(System.IO.Path.Combine(temp, "ProjectSettings"));
                const string yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!310 &1\nUnityConnectSettings:\n  m_ObjectHideFlags: 0\n  m_Enabled: 0\n  UnityAnalyticsSettings:\n    m_Enabled: 0\n    m_TestMode: 0\n    m_InitializeOnStartup: 1\n    m_PackageRequiringCoreStatsPresent: 0\n";
                System.IO.File.WriteAllText(System.IO.Path.Combine(temp, "ProjectSettings", "UnityConnectSettings.asset"), yaml);
                ProjectInfo.ProjectPath = temp;
                EditorSession.IsPlaying = false;
                SettingsAssets.Reset();

                using (TestRelease.Pin("6000.0.71f1"))
                {
                    var file = SettingsAssets.AtPath("ProjectSettings/UnityConnectSettings.asset");
                    Assert.NotNull(file);
                    // Fresh session (before any AnalyticsSettings read/Ensure): SerializedObject edit must load
                    // disk defaults first and update only Configured, leaving CoreStatsRequested false.
                    var soCold = new SerializedObject(file.Object);
                    soCold.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = true;
                    Assert.True(soCold.ApplyModifiedProperties());
                    Assert.True(AnalyticsSettings.enabled);
                    Assert.False(AnalyticsSettings.hasCoreStatsInBuild);
                    Assert.False(AnalyticsSettings.deviceStatsEnabledInBuild);

                    // Reset cleanly for subsequent Edit/Play checks.
                    SettingsAssets.Reset();
                    file = SettingsAssets.AtPath("ProjectSettings/UnityConnectSettings.asset");
                    Assert.NotNull(file);

                    // No-op write in Edit mode does not dirty UnityConnectSettings.asset.
                    AnalyticsSettings.enabled = false;
                    Assert.False(file.Dirty);
                    Assert.False(EditorUtility.IsDirty(file.Object));

                    // SerializedObject edit -> ApplyModifiedProperties updates AnalyticsSettings.enabled
                    // without flipping CoreStatsRequested (hasCoreStatsInBuild / deviceStatsEnabledInBuild stay false).
                    var so = new SerializedObject(file.Object);
                    so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = true;
                    Assert.True(so.ApplyModifiedProperties());
                    Assert.True(AnalyticsSettings.enabled);
                    Assert.False(AnalyticsSettings.hasCoreStatsInBuild);
                    Assert.False(AnalyticsSettings.deviceStatsEnabledInBuild);

                    // Reset back to false via SerializedObject, then enter Play mode and verify loud notice + revert.
                    so.Update();
                    so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = false;
                    Assert.True(so.ApplyModifiedProperties());
                    Assert.False(AnalyticsSettings.enabled);
                    Assert.Null(file.PrePlayText);

                    var capture = new CapturingLogHandler();
                    Debug.unityLogger.logHandler = capture;
                    Stubs.Forget("UnityEditor.Analytics.AnalyticsSettings.enabled");
                    EditorSession.IsPlaying = true;
                    AnalyticsSettings.enabled = true;
                    Assert.True(AnalyticsSettings.enabled);
                    Assert.False(AnalyticsSettings.hasCoreStatsInBuild);
                    Assert.NotNull(file.PrePlayText);
                    Assert.Contains(capture.Entries, e => e.Message.Contains("AnalyticsSettings.enabled", StringComparison.Ordinal));
                    so.Update();
                    Assert.True(so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue);

                    EditorSession.IsPlaying = false;
                    SettingsAssets.RevertPlayModeEdits();
                    Assert.False(AnalyticsSettings.enabled);
                    so.Update();
                    Assert.False(so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue);
                }

                // Unmeasured release family does not run live EditorServiceSettings.Apply updates.
                SettingsAssets.Reset();
                EditorSession.IsPlaying = false;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var fileUnm = SettingsAssets.AtPath("ProjectSettings/UnityConnectSettings.asset");
                    Assert.NotNull(fileUnm);
                    var soUnm = new SerializedObject(fileUnm.Object);
                    soUnm.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = true;
                    Assert.True(soUnm.ApplyModifiedProperties());
                    Assert.False(EditorServiceSettings.Configured);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLog;
                EditorSession.IsPlaying = prevPlaying;
                ProjectInfo.ProjectPath = prevProject;
                SettingsAssets.Reset();
                try { System.IO.Directory.Delete(temp, true); } catch { }
            }
        }

        [Fact]
        public void UnityConnectRemoveDomainDelegatesStripsCollectibleContextSubscribers()
        {
            using (TestRelease.Pin("6000.0.71f1"))
            {
                var uc = UnityConnect.instance;
                var hostContext = AssemblyLoadContext.GetLoadContext(typeof(XrServicesTests).Assembly);
                StateChangedDelegate hostHandler = _ => { };
                uc.StateChanged += hostHandler;
                try
                {
                    // Stripping an unrelated collectible ALC keeps host subscribers intact; stripping the matching ALC removes them.
                    var otherAlc = new AssemblyLoadContext("other-connect-test", isCollectible: true);
                    try
                    {
                        UnityConnect.RemoveDomainDelegates(otherAlc);
                        var fi = typeof(UnityConnect).GetField("m_StateChanged", BindingFlags.Instance | BindingFlags.NonPublic);
                        var current = (Delegate)fi.GetValue(uc);
                        Assert.NotNull(current);
                        Assert.Contains(hostHandler, current.GetInvocationList());

                        UnityConnect.RemoveDomainDelegates(hostContext);
                        var after = (Delegate)fi.GetValue(uc);
                        Assert.True(after == null || !Array.Exists(after.GetInvocationList(), d => d.Equals(hostHandler)));
                    }
                    finally
                    {
                        otherAlc.Unload();
                    }
                }
                finally
                {
                    uc.StateChanged -= hostHandler;
                }
            }
        }
    }
}
