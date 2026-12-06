using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Analytics;
using UnityEngine.Analytics;
using UnityEngine.CrashReportHandler;
using UnityEngine.UnityConsent;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditorServicesLifecycleTests : IDisposable
    {
        static readonly FieldInfo MainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo PrefsValues = typeof(PlayerPrefs).GetField("s_Values", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo PrefsDirty = typeof(PlayerPrefs).GetField("s_Dirty", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo ConsentLoaded = typeof(EndUserConsent).GetField("s_Loaded", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo ConsentStateField = typeof(EndUserConsent).GetField("s_State", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo IdentifiersId = typeof(UnityEngine.Identifiers.Identifiers).GetField("s_Id", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo CrashMeta = typeof(CrashReportHandler.CrashReportHandler).GetField("s_Metadata", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo CrashCapture = typeof(CrashReportHandler.CrashReportHandler).GetField("s_Capture", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo CrashBuffer = typeof(CrashReportHandler.CrashReportHandler).GetField("s_LogBuffer", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo SettingsLoaded = typeof(EditorServiceSettings).GetField("s_Loaded", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsRuntimeEnabled = typeof(UnityEngine.Analytics.Analytics).GetField("s_RuntimeEnabled", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsDeviceStats = typeof(UnityEngine.Analytics.Analytics).GetField("s_DeviceStatsEnabled", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsLimitTracking = typeof(UnityEngine.Analytics.Analytics).GetField("s_LimitUserTracking", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsInitOnStartup = typeof(UnityEngine.Analytics.Analytics).GetField("s_InitializeOnStartup", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsDisabledCustom = typeof(UnityEngine.Analytics.Analytics).GetField("s_DisabledCustomEvents", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsCustomTimestamps = typeof(UnityEngine.Analytics.Analytics).GetField("s_CustomEventTimestampsMs", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo AnalyticsRegisteredEvents = typeof(UnityEngine.Analytics.Analytics).GetField("s_RegisteredEvents", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo PerfRuntimeEnabled = typeof(PerformanceReporting).GetField("s_RuntimeEnabled", BindingFlags.Static | BindingFlags.NonPublic);

        readonly object m_PrevMainThread = MainThread.GetValue(null);
        readonly string m_PrevPrefs = ProjectInfo.PlayerPrefsPath;
        readonly bool m_PrevPlaying = EditorSession.IsPlaying;
        readonly string m_Prefs = Path.Combine(Path.GetTempPath(), "unbound-eslife-" + Guid.NewGuid().ToString("N"), "prefs");

        public EditorServicesLifecycleTests()
        {
            MainThread.SetValue(null, Environment.CurrentManagedThreadId);
            ProjectInfo.PlayerPrefsPath = m_Prefs;
            PrefsValues.SetValue(null, null);
            PrefsDirty.SetValue(null, false);
            ResetAllServiceState();
            PlayerPrefs.DeleteAll();
            PlayerPrefs.DeleteKey(EndUserConsent.PreferenceKey);
            PlayerPrefs.DeleteKey(UnityEngine.Identifiers.Identifiers.PreferenceKey);
        }

        public void Dispose()
        {
            ResetAllServiceState();
            PrefsValues.SetValue(null, null);
            PrefsDirty.SetValue(null, false);
            EditorSession.IsPlaying = m_PrevPlaying;
            ProjectInfo.PlayerPrefsPath = m_PrevPrefs;
            MainThread.SetValue(null, m_PrevMainThread);
            var prefsDir = Path.GetDirectoryName(m_Prefs);
            if (!string.IsNullOrEmpty(prefsDir) && Directory.Exists(prefsDir))
                Directory.Delete(prefsDir, true);
        }

        static void ResetAllServiceState()
        {
            ConsentLoaded.SetValue(null, false);
            ConsentStateField.SetValue(null, default(ConsentState));
            IdentifiersId.SetValue(null, null);
            ((Dictionary<string, string>)CrashMeta.GetValue(null)).Clear();
            CrashCapture.SetValue(null, null);
            CrashBuffer.SetValue(null, null);
            EditorServiceSettings.Reset();
            SettingsLoaded.SetValue(null, true);
            AnalyticsRuntimeEnabled.SetValue(null, true);
            AnalyticsDeviceStats.SetValue(null, true);
            AnalyticsLimitTracking.SetValue(null, false);
            AnalyticsInitOnStartup.SetValue(null, null);
            ((HashSet<string>)AnalyticsDisabledCustom.GetValue(null)).Clear();
            ((Queue<long>)AnalyticsCustomTimestamps.GetValue(null)).Clear();
            ((System.Collections.IDictionary)AnalyticsRegisteredEvents.GetValue(null)).Clear();
            PerfRuntimeEnabled.SetValue(null, true);
        }

        static int Hits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        static Exception OnWorker(Action action)
        {
            Exception failure = null;
            var t = new Thread(() =>
            {
                try { action(); }
                catch (Exception e) { failure = e; }
            });
            t.Start();
            Assert.True(t.Join(TimeSpan.FromSeconds(30)));
            return failure;
        }

        [Fact]
        public void EndUserConsentToleratesMalformedPartialAndOutOfRangeFreshPrefs()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);

            // Malformed JSON: returns Unspecified without throwing or overwriting prefs.
            PlayerPrefs.SetString(EndUserConsent.PreferenceKey, "not-valid-json{");
            var state = EndUserConsent.GetConsentState();
            Assert.Equal(ConsentStatus.Unspecified, state.AdsIntent);
            Assert.Equal(ConsentStatus.Unspecified, state.AnalyticsIntent);
            Assert.Equal("not-valid-json{", PlayerPrefs.GetString(EndUserConsent.PreferenceKey));

            // Setting equal default state is a no-op (no event, prefs untouched).
            int notifications = 0;
            Action<ConsentState> handler = _ => notifications++;
            EndUserConsent.consentStateChanged += handler;
            try
            {
                EndUserConsent.SetConsentState(new ConsentState());
                Assert.Equal(0, notifications);
                Assert.Equal("not-valid-json{", PlayerPrefs.GetString(EndUserConsent.PreferenceKey));
            }
            finally { EndUserConsent.consentStateChanged -= handler; }

            // Partial / wrong-type JSON: valid int field parsed, invalid field defaults to Unspecified.
            ConsentLoaded.SetValue(null, false);
            PlayerPrefs.SetString(EndUserConsent.PreferenceKey, "{\"AdsIntent\":1,\"AnalyticsIntent\":\"bad\"}");
            state = EndUserConsent.GetConsentState();
            Assert.Equal(ConsentStatus.Granted, state.AdsIntent);
            Assert.Equal(ConsentStatus.Unspecified, state.AnalyticsIntent);

            // Out-of-range integer enum values preserved verbatim.
            ConsentLoaded.SetValue(null, false);
            PlayerPrefs.SetString(EndUserConsent.PreferenceKey, "{\"AdsIntent\":99,\"AnalyticsIntent\":-5}");
            state = EndUserConsent.GetConsentState();
            Assert.Equal((ConsentStatus)99, state.AdsIntent);
            Assert.Equal((ConsentStatus)(-5), state.AnalyticsIntent);

            // Unmeasured release keeps the prior JsonUtility path (throws on malformed JSON).
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                ConsentLoaded.SetValue(null, false);
                PlayerPrefs.SetString(EndUserConsent.PreferenceKey, "not-valid-json{");
                Assert.Throws<ArgumentException>(() => EndUserConsent.GetConsentState());
            }
        }

        [Fact]
        public void IdentifiersIsEmptyInEditModeAndInitializedOnPlayStart()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);
            EditorSession.IsPlaying = false;
            Assert.Equal("", UnityEngine.Identifiers.Identifiers.installationId);
            Assert.False(PlayerPrefs.HasKey(UnityEngine.Identifiers.Identifiers.PreferenceKey));

            EditorSession.IsPlaying = true;
            UnityEngine.Identifiers.Identifiers.BeginPlayMode();
            Assert.True(PlayerPrefs.HasKey(UnityEngine.Identifiers.Identifiers.PreferenceKey));
            string id = UnityEngine.Identifiers.Identifiers.installationId;
            Assert.True(Guid.TryParse(id, out var parsed) && parsed != Guid.Empty);
            Assert.Equal(id, PlayerPrefs.GetString(UnityEngine.Identifiers.Identifiers.PreferenceKey));

            // Pre-seeded installation ID is preserved verbatim.
            IdentifiersId.SetValue(null, null);
            PlayerPrefs.SetString(UnityEngine.Identifiers.Identifiers.PreferenceKey, "preseeded-custom-id");
            UnityEngine.Identifiers.Identifiers.BeginPlayMode();
            Assert.Equal("preseeded-custom-id", UnityEngine.Identifiers.Identifiers.installationId);
        }

        [Fact]
        public void CrashReportHandlerEnforcesLimitsCaptureEditorFlagAndPlayReset()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);
            EditorServiceSettings.CaptureExceptions = true;
            EditorServiceSettings.CaptureEditorExceptions = false;
            Assert.False(CrashReportHandler.CrashReportHandler.enableCaptureExceptions);
            CrashReportHandler.CrashReportHandler.enableCaptureExceptions = true;
            Assert.False(CrashReportHandler.CrashReportHandler.enableCaptureExceptions);

            // Enabling CaptureEditorExceptions allows toggle; BeginPlayMode resets capture & buffer while keeping metadata.
            EditorServiceSettings.CaptureEditorExceptions = true;
            CrashReportHandler.CrashReportHandler.BeginPlayMode();
            Assert.True(CrashReportHandler.CrashReportHandler.enableCaptureExceptions);
            CrashReportHandler.CrashReportHandler.enableCaptureExceptions = false;
            CrashReportHandler.CrashReportHandler.logBufferSize = 23;
            CrashReportHandler.CrashReportHandler.SetUserMetadata("edit.key", "edit.val");
            CrashReportHandler.CrashReportHandler.BeginPlayMode();
            Assert.True(CrashReportHandler.CrashReportHandler.enableCaptureExceptions);
            Assert.Equal(10u, CrashReportHandler.CrashReportHandler.logBufferSize);
            Assert.Equal("edit.val", CrashReportHandler.CrashReportHandler.GetUserMetadata("edit.key"));

            // 1024-byte UTF-8 value limit.
            string maxUtf8 = new string('\u03b1', 512); // 1024 UTF-8 bytes
            CrashReportHandler.CrashReportHandler.SetUserMetadata("v1024", maxUtf8);
            Assert.Equal(512, CrashReportHandler.CrashReportHandler.GetUserMetadata("v1024").Length);
            Assert.Equal("Length of 'value' must be less than or equal to 1024",
                Assert.Throws<ArgumentException>(() => CrashReportHandler.CrashReportHandler.SetUserMetadata("v1026", new string('\u03b1', 513))).Message);

            // 64-entry cap rejects new, update, and null removal once at 64 entries.
            ((Dictionary<string, string>)CrashMeta.GetValue(null)).Clear();
            for (int i = 0; i < 64; i++)
                CrashReportHandler.CrashReportHandler.SetUserMetadata("k" + i, "v" + i);
            Assert.Equal("Number of metadata entries may not exceed 64",
                Assert.Throws<ArgumentException>(() => CrashReportHandler.CrashReportHandler.SetUserMetadata("k64", "v64")).Message);
            Assert.Equal("Number of metadata entries may not exceed 64",
                Assert.Throws<ArgumentException>(() => CrashReportHandler.CrashReportHandler.SetUserMetadata("k0", "upd")).Message);
            Assert.Equal("Number of metadata entries may not exceed 64",
                Assert.Throws<ArgumentException>(() => CrashReportHandler.CrashReportHandler.SetUserMetadata("k0", null)).Message);
        }

        [Fact]
        public void OfflineLegacyAnalyticsLimitsEventsAndPerformanceReporting()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);
            EditorServiceSettings.Configured = true;
            EditorServiceSettings.CoreStatsRequested = true;
            EditorServiceSettings.PerformanceReportingEnabled = false;
            EditorServiceSettings.EventUrl = "http://127.0.0.1:9";
            EditorServiceSettings.ConfigUrl = "http://127.0.0.1:9";
            EditorServiceSettings.DashboardUrl = "http://127.0.0.1:9";

            // PerformanceReporting is active when either Analytics or PerformanceReporting is enabled.
            Assert.True(PerformanceReporting.enabled);
            PerformanceReporting.enabled = false;
            Assert.False(PerformanceReporting.enabled);
            PerformanceReporting.enabled = true;
            Assert.True(PerformanceReporting.enabled);
            Assert.Equal(0L, PerformanceReporting.graphicsInitializationFinishTime);

            // CustomEvent limits.
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.CustomEvent(new string('n', 100)));
            Assert.Equal(AnalyticsResult.SizeLimitReached, UnityEngine.Analytics.Analytics.CustomEvent(new string('n', 101)));
            Assert.Equal(AnalyticsResult.SizeLimitReached, UnityEngine.Analytics.Analytics.CustomEvent(new string('\u03b1', 51)));
            var d10 = new Dictionary<string, object>();
            for (int i = 0; i < 10; i++) d10["k" + i] = i;
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.CustomEvent("p10", d10));
            d10["k10"] = 10;
            Assert.Equal(AnalyticsResult.TooManyItems, UnityEngine.Analytics.Analytics.CustomEvent("p11", d10));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.CustomEvent("b500", new Dictionary<string, object> { ["a"] = new string('x', 494), ["b"] = 1 }));
            Assert.Equal(AnalyticsResult.SizeLimitReached, UnityEngine.Analytics.Analytics.CustomEvent("b501", new Dictionary<string, object> { ["a"] = new string('x', 495), ["b"] = 1 }));

            // Per-custom-event disable.
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.IsCustomEventEnabled("tog"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.EnableCustomEvent("tog", false));
            Assert.Equal(AnalyticsResult.AnalyticsDisabled, UnityEngine.Analytics.Analytics.IsCustomEventEnabled("tog"));
            Assert.Equal(AnalyticsResult.AnalyticsDisabled, UnityEngine.Analytics.Analytics.CustomEvent("tog"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.EnableCustomEvent("tog", true));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.CustomEvent("tog"));

            // Registered events & per-event rate limit.
            Assert.Equal(AnalyticsResult.InvalidData, UnityEngine.Analytics.Analytics.RegisterEvent("ev1", 10, 5, "vendor"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.RegisterEvent("ev2", 2, 2, "unity.test", 2, "pfx"));
            Assert.Equal(AnalyticsResult.AnalyticsDisabled, UnityEngine.Analytics.Analytics.SendEvent("ev2", new Dictionary<string, object>(), 1, "pfx"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.SendEvent("ev2", new Dictionary<string, object>(), 2, "pfx"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.SendEvent("ev2", new Dictionary<string, object>(), 2, "pfx"));
            Assert.Equal(AnalyticsResult.TooManyRequests, UnityEngine.Analytics.Analytics.SendEvent("ev2", new Dictionary<string, object>(), 2, "pfx"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.SetEventEndPoint("ev2", "http://127.0.0.1:9", 2, "pfx"));
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.SetEventPriority("ev2", AnalyticsEventPriority.HighPriorityEvent, 2, "pfx"));

            // Obsolete(error: true) methods (reached via reflection, thread-safe).
            var setUserId = typeof(UnityEngine.Analytics.Analytics).GetMethod("SetUserId", BindingFlags.Public | BindingFlags.Static);
            var setUserGender = typeof(UnityEngine.Analytics.Analytics).GetMethod("SetUserGender", BindingFlags.Public | BindingFlags.Static);
            var setUserBirthYear = typeof(UnityEngine.Analytics.Analytics).GetMethod("SetUserBirthYear", BindingFlags.Public | BindingFlags.Static);
            Assert.Equal(AnalyticsResult.InvalidData, setUserId.Invoke(null, new object[] { "u1" }));
            Assert.IsType<ArgumentException>(Assert.Throws<TargetInvocationException>(() => setUserId.Invoke(null, new object[] { "" })).InnerException);
            Assert.Equal(AnalyticsResult.InvalidData, setUserGender.Invoke(null, new object[] { Gender.Female }));
            Assert.Equal(AnalyticsResult.InvalidData, setUserBirthYear.Invoke(null, new object[] { 1990 }));
            Assert.Null(OnWorker(() => Assert.Equal(AnalyticsResult.InvalidData, setUserId.Invoke(null, new object[] { "u1" }))));

            // Thread-safe vs main-thread checks.
            Assert.Null(OnWorker(() => UnityEngine.Analytics.Analytics.SendEvent("ev2", new Dictionary<string, object>(), 2, "pfx")));
            Assert.StartsWith("FlushArchivedEvents can only be called from the main thread.",
                OnWorker(() => UnityEngine.Analytics.Analytics.FlushEvents()).Message);
            Assert.StartsWith("get_enabled can only be called from the main thread.",
                OnWorker(() => _ = PerformanceReporting.enabled).Message);

            // Runtime disable keeps FlushEvents == Ok and PerformanceReporting/deviceStats unaffected.
            UnityEngine.Analytics.Analytics.enabled = false;
            Assert.Equal(AnalyticsResult.AnalyticsDisabled, UnityEngine.Analytics.Analytics.ResumeInitialization());
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.FlushEvents());
            Assert.True(PerformanceReporting.enabled);
            Assert.True(UnityEngine.Analytics.Analytics.deviceStatsEnabled);

            // EditorAnalyticsSessionInfo & Editor settings.
            Assert.NotEqual(0L, EditorAnalyticsSessionInfo.id);
            Assert.Matches("^[0-9a-f]{32}$", EditorAnalyticsSessionInfo.userId);
            Assert.StartsWith("get_id can only be called from the main thread.",
                OnWorker(() => _ = EditorAnalyticsSessionInfo.id).Message);
            Assert.Equal("http://127.0.0.1:9", AnalyticsSettings.eventUrl);
            Assert.False(PerformanceReportingSettings.enabled);
        }

        [Fact]
        public void UnmeasuredReleaseFamilyReportsStubsForNewlyMeasuredApis()
        {
            using var unmeasured = TestRelease.Pin(TestRelease.Unmeasured);
            int beforeResume = Hits("UnityEngine.Analytics.Analytics.ResumeInitialization");
            _ = UnityEngine.Analytics.Analytics.ResumeInitialization();
            Assert.Equal(beforeResume + 1, Hits("UnityEngine.Analytics.Analytics.ResumeInitialization"));

            int beforePerf = Hits("UnityEngine.Analytics.PerformanceReporting.enabled");
            Assert.False(PerformanceReporting.enabled);
            Assert.Equal(beforePerf + 1, Hits("UnityEngine.Analytics.PerformanceReporting.enabled"));

            int beforeEdSess = Hits("UnityEditor.EditorAnalyticsSessionInfo.id");
            Assert.Equal(0L, EditorAnalyticsSessionInfo.id);
            Assert.Equal(beforeEdSess + 1, Hits("UnityEditor.EditorAnalyticsSessionInfo.id"));

            int beforePerfSettings = Hits("UnityEditor.Analytics.PerformanceReportingSettings.enabled");
            Assert.False(PerformanceReportingSettings.enabled);
            Assert.Equal(beforePerfSettings + 1, Hits("UnityEditor.Analytics.PerformanceReportingSettings.enabled"));
        }

        struct CountingStruct
        {
            public int[] Calls;
            public override string ToString()
            {
                Calls[0]++;
                return "counted";
            }
        }

        [Fact]
        public void CustomEventFormatsStructOnceAndNegativeMaxPerHourDoesNotGrowQueue()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);
            EditorServiceSettings.Configured = true;
            var counter = new int[1];
            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.CustomEvent("structEv",
                new Dictionary<string, object> { ["s"] = new CountingStruct { Calls = counter }, ["c"] = '\u03b1' }));
            Assert.Equal(1, counter[0]);

            Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.RegisterEvent("unlimited", -1, 10, "unity.test"));
            for (int i = 0; i < 20; i++)
                Assert.Equal(AnalyticsResult.Ok, UnityEngine.Analytics.Analytics.SendEvent("unlimited", new Dictionary<string, object>()));
            var regDict = (System.Collections.IDictionary)AnalyticsRegisteredEvents.GetValue(null);
            var entry = regDict[("unlimited", 1, "")];
            var timestamps = (Queue<long>)entry.GetType().GetField("TimestampsMs", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(entry);
            Assert.Empty(timestamps);
        }

        [Fact]
        public void EditorAnalyticsSettingsColdNoOpReadsMutationsAndYamlEscaping()
        {
            var prevProject = ProjectInfo.ProjectPath;
            var temp = Path.Combine(Path.GetTempPath(), "unbound-escfg-" + Guid.NewGuid().ToString("N"));
            try
            {
                Directory.CreateDirectory(Path.Combine(temp, "ProjectSettings"));
                const string yaml =
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!310 &1\nUnityConnectSettings:\n" +
                    "  m_ObjectHideFlags: 0\n  m_Enabled: 1\n  m_EventUrl: http://127.0.0.1:9/ev\n" +
                    "  m_ConfigUrl: http://127.0.0.1:9/cfg\n  m_DashboardUrl: http://127.0.0.1:9/dash\n" +
                    "  UnityAnalyticsSettings:\n    m_Enabled: 1\n    m_TestMode: 1\n" +
                    "    m_InitializeOnStartup: 0\n    m_PackageRequiringCoreStatsPresent: 1\n" +
                    "  PerformanceReportingSettings:\n    m_Enabled: 1\n";
                string assetPath = Path.Combine(temp, "ProjectSettings", "UnityConnectSettings.asset");
                File.WriteAllText(assetPath, yaml);
                ProjectInfo.ProjectPath = temp;
                EditorSession.IsPlaying = true;
                SettingsAssets.Reset();

                using var measured = TestRelease.Pin(TestRelease.Measured);
                var file = SettingsAssets.AtPath("ProjectSettings/UnityConnectSettings.asset");
                Assert.NotNull(file);

                // Cold no-op writes on non-default disk values must neither warn nor dirty the asset.
                int ignoredBefore = Hits("UnityEditor.Analytics.AnalyticsSettings.enabled")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.testMode")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.initializeOnStartup")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.packageRequiringCoreStatsPresent")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.eventUrl")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.configUrl")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.dashboardUrl")
                    + Hits("UnityEditor.Analytics.PerformanceReportingSettings.enabled");

                AnalyticsSettings.enabled = true;
                AnalyticsSettings.testMode = true;
                AnalyticsSettings.initializeOnStartup = false;
                AnalyticsSettings.packageRequiringCoreStatsPresent = true;
                AnalyticsSettings.eventUrl = "http://127.0.0.1:9/ev";
                AnalyticsSettings.configUrl = "http://127.0.0.1:9/cfg";
                AnalyticsSettings.dashboardUrl = "http://127.0.0.1:9/dash";
                PerformanceReportingSettings.enabled = true;

                Assert.False(file.Dirty);
                int ignoredAfter = Hits("UnityEditor.Analytics.AnalyticsSettings.enabled")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.testMode")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.initializeOnStartup")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.packageRequiringCoreStatsPresent")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.eventUrl")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.configUrl")
                    + Hits("UnityEditor.Analytics.AnalyticsSettings.dashboardUrl")
                    + Hits("UnityEditor.Analytics.PerformanceReportingSettings.enabled");
                Assert.Equal(ignoredBefore, ignoredAfter);

                // Positive non-default reads.
                Assert.True(AnalyticsSettings.enabled);
                Assert.True(AnalyticsSettings.testMode);
                Assert.False(AnalyticsSettings.initializeOnStartup);
                Assert.True(AnalyticsSettings.packageRequiringCoreStatsPresent);
                Assert.True(PerformanceReportingSettings.enabled);
                Assert.Equal("http://127.0.0.1:9/ev", AnalyticsSettings.eventUrl);
                Assert.Equal("http://127.0.0.1:9/cfg", AnalyticsSettings.configUrl);
                Assert.Equal("http://127.0.0.1:9/dash", AnalyticsSettings.dashboardUrl);

                // Live mutations in Edit mode including YAML-special characters round-trip cleanly.
                EditorSession.IsPlaying = false;
                const string specialUrl = "http://127.0.0.1:9/a: b #frag \"q\" ";
                AnalyticsSettings.testMode = false;
                AnalyticsSettings.initializeOnStartup = true;
                AnalyticsSettings.packageRequiringCoreStatsPresent = false;
                PerformanceReportingSettings.enabled = false;
                AnalyticsSettings.eventUrl = specialUrl;
                AnalyticsSettings.configUrl = "http://127.0.0.1:9/cfg2";
                AnalyticsSettings.dashboardUrl = "http://127.0.0.1:9/dash2";
                Assert.True(file.Dirty);

                // Reparse written YAML to confirm valid escaping and exact values.
                var parsed = UnityYamlText.Parse(UnityYamlText.Write(file.Documents));
                var body = Assert.Single(parsed).Body.ToNode();
                Assert.Equal(specialUrl, body.Str("m_EventUrl"));
                Assert.Equal("http://127.0.0.1:9/cfg2", body.Str("m_ConfigUrl"));
                Assert.Equal("http://127.0.0.1:9/dash2", body.Str("m_DashboardUrl"));
                Assert.False(body.Get("UnityAnalyticsSettings").Bool("m_TestMode"));
                Assert.True(body.Get("UnityAnalyticsSettings").Bool("m_InitializeOnStartup"));
                Assert.False(body.Get("UnityAnalyticsSettings").Bool("m_PackageRequiringCoreStatsPresent"));
                Assert.False(body.Get("PerformanceReportingSettings").Bool("m_Enabled"));
            }
            finally
            {
                SettingsAssets.Reset();
                ProjectInfo.ProjectPath = prevProject;
                if (Directory.Exists(temp)) Directory.Delete(temp, true);
            }
        }
    }
}
