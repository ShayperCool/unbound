using System;
using System.Collections.Generic;
using System.Reflection;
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

            var pInfo = uc.GetProjectInfo();
            Assert.False(pInfo.valid);
            Assert.False(pInfo.projectBound);
            Assert.False(pInfo.buildAllowed);
            Assert.Equal(CoppaCompliance.CoppaUndefined, pInfo.COPPA);

            var uInfo = uc.GetUserInfo();
            Assert.False(uInfo.valid);
            Assert.Equal("anonymous", uInfo.userId);
            Assert.Equal("", uInfo.primaryOrg);

            var cInfo = uc.GetConnectInfo();
            Assert.True(cInfo.initialized);
            Assert.True(cInfo.ready);
            Assert.False(cInfo.loggedIn);
            Assert.False(cInfo.error);

            using (var coppa = new CoppaDrawer())
            {
                var ve = coppa.GetVisualElement();
                Assert.NotNull(ve);
                Assert.Equal(typeof(VisualElement), ve.GetType());
                Assert.Equal(1, ve.childCount);
                Assert.IsType<TemplateContainer>(ve[0]);
                coppa.Dispose();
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
                bind.Dispose();
            }
        }

        [Fact]
        public void AnalyticsSettingsEnabledRoundTripsOnMeasuredReleaseAndWarnsOnUnmeasured()
        {
            bool orig = AnalyticsSettings.enabled;
            try
            {
                AnalyticsSettings.enabled = false;
                Assert.False(AnalyticsSettings.enabled);
                if (Unbound.Runtime.Compat.EditorAnalyticsSettingsMeasured)
                {
                    AnalyticsSettings.enabled = true;
                    Assert.True(AnalyticsSettings.enabled);
                }
                else
                {
                    AnalyticsSettings.enabled = true;
                    Assert.False(AnalyticsSettings.enabled);
                }
            }
            finally
            {
                AnalyticsSettings.enabled = orig;
            }
        }
    }
}
