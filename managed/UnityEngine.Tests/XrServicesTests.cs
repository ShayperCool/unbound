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
                    bool orig = AnalyticsSettings.enabled;
                    try
                    {
                        AnalyticsSettings.enabled = false;
                        Assert.False(AnalyticsSettings.enabled);
                        AnalyticsSettings.enabled = true;
                        Assert.True(AnalyticsSettings.enabled);
                        Assert.Equal("production", UnityConnect.instance.GetEnvironment());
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
                    AnalyticsSettings.enabled = true;
                    Assert.False(AnalyticsSettings.enabled);
                    Assert.Null(UnityConnect.instance.GetEnvironment());
                    Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEditor.Analytics.AnalyticsSettings.enabled", StringComparison.Ordinal));
                    Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEditor.Connect.UnityConnect.GetEnvironment", StringComparison.Ordinal));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void UnityConnectRemoveDomainDelegatesStripsCollectibleContextSubscribers()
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
                    var fi = typeof(UnityConnect).GetField("StateChanged", BindingFlags.Instance | BindingFlags.NonPublic);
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
