using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEditor.Analytics;
using UnityEngine;
using UnityEngine.Analytics;
using UnityEngine.CrashReportHandler;
using UnityEngine.SceneManagement;
using UnityEngine.UnityConsent;

public class EditorServicesLifecycleProbe : MonoBehaviour
{
    static readonly string s_Mode = Environment.GetEnvironmentVariable("EDITORSERVICES_LIFECYCLE_MODE") ?? "";
    static readonly string s_OutDir = Environment.GetEnvironmentVariable("EDITORSERVICES_LIFECYCLE_OUT") ?? "";
    const BindingFlags All = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static | BindingFlags.Instance;
    static readonly List<string> s_EarlySessionEvents = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
    static void SubscribeEarly()
    {
        if (string.IsNullOrEmpty(s_OutDir) || s_Mode != "legacy-enabled") return;
        AnalyticsSessionInfo.sessionStateChanged += (st, id, el, ch) => s_EarlySessionEvents.Add("state:" + st + ":" + ch);
        AnalyticsSessionInfo.identityTokenChanged += tok => s_EarlySessionEvents.Add("token:" + Shape(tok));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(s_OutDir)) return;
        var go = new GameObject("EditorServicesLifecycleProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<EditorServicesLifecycleProbe>();
    }

    static string Escape(string s)
    {
        var sb = new StringBuilder(s.Length);
        foreach (char c in s)
        {
            if (c == '"' || c == '\\') sb.Append('\\').Append(c);
            else if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
            else sb.Append(c);
        }
        return sb.ToString();
    }

    static string Try(Func<object> f)
    {
        try
        {
            var r = f();
            return r == null ? "<null>" : Convert.ToString(r, CultureInfo.InvariantCulture);
        }
        catch (Exception e)
        {
            while (e is TargetInvocationException && e.InnerException != null) e = e.InnerException;
            return e.GetType().Name + ":" + e.Message.Replace("\r", "");
        }
    }

    static string OnWorker(Func<object> f)
    {
        string res = null;
        var t = new Thread(() => res = Try(f));
        t.Start();
        t.Join();
        return res;
    }

    static string Shape(string s) =>
        s == null ? "null" : s.Length == 0 ? "empty" : s.Length + (s.All(c => (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) ? " hex" : " other");

    IEnumerator Start()
    {
        var rows = new List<string>();
        var keys = new HashSet<string>(StringComparer.Ordinal);
        void Put(string key, object value)
        {
            if (!keys.Add(key)) throw new InvalidOperationException("duplicate key: " + key);
            string val = value is bool b
                ? (b ? "true" : "false")
                : "\"" + Escape(value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture)) + "\"";
            rows.Add("{\"k\":\"" + Escape(key) + "\",\"v\":" + val + "}");
        }
        void Check(string key, Func<object> f) => Put(key, Try(f));

        if (s_Mode == "fresh-clean")
        {
            Put("consent.beforeHasKey", PlayerPrefs.HasKey("unity.end_user_consent"));
            Put("install.beforeHasKey", PlayerPrefs.HasKey("unity_connect.installation_id"));
            Put("consent.get", EndUserConsent.GetConsentState());
            Put("consent.afterGetHasKey", PlayerPrefs.HasKey("unity.end_user_consent"));
            PlayerPrefs.SetString("unity.end_user_consent", "{\"AdsIntent\":1,\"AnalyticsIntent\":2}");
            Put("consent.afterDirectPrefs", EndUserConsent.GetConsentState());

            string installId = UnityEngine.Identifiers.Identifiers.installationId;
            Put("install.isValidGuid", Guid.TryParse(installId, out var g) && g != Guid.Empty);
            Put("install.matchesPrefs", installId == PlayerPrefs.GetString("unity_connect.installation_id"));

            Put("crash.enabled.init", CrashReportHandler.enableCaptureExceptions);
            Put("crash.buffer.init", CrashReportHandler.logBufferSize);
            Put("crash.missing", CrashReportHandler.GetUserMetadata("nope"));
            Check("crash.val1024bytes", () =>
            {
                string v = new string('\u03b1', 512);
                CrashReportHandler.SetUserMetadata("v1024", v);
                return CrashReportHandler.GetUserMetadata("v1024").Length;
            });
            Check("crash.val1026bytes", () => { CrashReportHandler.SetUserMetadata("v1026", new string('\u03b1', 513)); return "ok"; });
            Check("crash.val1025ascii", () => { CrashReportHandler.SetUserMetadata("v1025", new string('a', 1025)); return "ok"; });
            CrashReportHandler.SetUserMetadata("v1024", null);
            for (int i = 0; i < 64; i++) CrashReportHandler.SetUserMetadata("k" + i, "v" + i);
            Check("crash.entry65", () => { CrashReportHandler.SetUserMetadata("k64", "v64"); return "ok"; });
            Check("crash.updateAt64", () => { CrashReportHandler.SetUserMetadata("k0", "updated"); return CrashReportHandler.GetUserMetadata("k0"); });
            Check("crash.removeAt64", () => { CrashReportHandler.SetUserMetadata("k0", null); return CrashReportHandler.GetUserMetadata("k0"); });
            Put("crash.worker.set", OnWorker(() => { CrashReportHandler.SetUserMetadata("wk", "wv"); return "ok"; }));
            Put("crash.worker.get", OnWorker(() => CrashReportHandler.GetUserMetadata("k1")));

            Put("perf.enabled.init", PerformanceReporting.enabled);
            PerformanceReporting.enabled = true;
            Put("perf.enabled.afterTrue", PerformanceReporting.enabled);
            Put("perf.gfxTime", PerformanceReporting.graphicsInitializationFinishTime);
            Put("perf.worker.enabled", OnWorker(() => PerformanceReporting.enabled));
            Put("perf.worker.setEnabled", OnWorker(() => { PerformanceReporting.enabled = true; return "ok"; }));
            Put("perf.worker.gfxTime", OnWorker(() => PerformanceReporting.graphicsInitializationFinishTime));

            Put("analytics.enabled", Analytics.enabled);
            Put("analytics.devStats.init", Analytics.deviceStatsEnabled);
            Analytics.deviceStatsEnabled = true;
            Put("analytics.devStats.afterTrue", Analytics.deviceStatsEnabled);
            Put("analytics.limit.init", Analytics.limitUserTracking);
            Analytics.limitUserTracking = true;
            Put("analytics.limit.afterTrue", Analytics.limitUserTracking);
            Analytics.limitUserTracking = false;
            Put("analytics.limit.afterFalse", Analytics.limitUserTracking);
            Put("analytics.initOnStartup.init", Analytics.initializeOnStartup);
            Analytics.initializeOnStartup = false;
            Put("analytics.initOnStartup.afterFalse", Analytics.initializeOnStartup);
            Put("analytics.optedOut", Analytics.playerOptedOut);
            Put("analytics.eventUrl", Analytics.eventUrl);
            Put("analytics.configUrl", Analytics.configUrl);
            Put("analytics.dashboardUrl", Analytics.dashboardUrl);
            Put("analytics.resume", Analytics.ResumeInitialization());
            Put("analytics.flush", Analytics.FlushEvents());
            Check("analytics.setUserId.ok", () => typeof(Analytics).GetMethod("SetUserId", All).Invoke(null, new object[] { "u1" }));
            Check("analytics.setUserId.empty", () => typeof(Analytics).GetMethod("SetUserId", All).Invoke(null, new object[] { "" }));
            Check("analytics.setUserId.null", () => typeof(Analytics).GetMethod("SetUserId", All).Invoke(null, new object[] { null }));
            Check("analytics.setUserGender", () => typeof(Analytics).GetMethod("SetUserGender", All).Invoke(null, new object[] { Gender.Male }));
            Check("analytics.setUserBirthYear", () => typeof(Analytics).GetMethod("SetUserBirthYear", All).Invoke(null, new object[] { 1990 }));
            Check("analytics.enableCustom", () => Analytics.EnableCustomEvent("e", false));
            Check("analytics.enableCustom.empty", () => Analytics.EnableCustomEvent("", false));
            Check("analytics.isCustomEnabled", () => Analytics.IsCustomEventEnabled("e"));
            Check("analytics.isCustomEnabled.empty", () => Analytics.IsCustomEventEnabled(""));
            Check("analytics.registerEvent", () => Analytics.RegisterEvent("ev", 10, 5, "unity.test"));
            Check("analytics.registerEvent.empty", () => Analytics.RegisterEvent("", 10, 5, "unity.test"));
            Check("analytics.sendEvent", () => Analytics.SendEvent("ev", new Dictionary<string, object>()));
            Check("analytics.sendEvent.null", () => Analytics.SendEvent("ev", (IDictionary<string, object>)null));
            Check("analytics.enableEvent", () => Analytics.EnableEvent("ev", false));
            Check("analytics.isEventEnabled", () => Analytics.IsEventEnabled("ev"));
            Check("analytics.setEndPoint", () => Analytics.SetEventEndPoint("ev", "http://127.0.0.1:9"));
            Check("analytics.setEndPoint.null", () => Analytics.SetEventEndPoint("ev", null));
            Check("analytics.setPriority", () => Analytics.SetEventPriority("ev", AnalyticsEventPriority.NormalPriorityEvent));
            Put("analytics.worker.devStats", OnWorker(() => Analytics.deviceStatsEnabled));
            Put("analytics.worker.limit", OnWorker(() => Analytics.limitUserTracking));
            Put("analytics.worker.initOnStartup", OnWorker(() => Analytics.initializeOnStartup));
            Put("analytics.worker.optedOut", OnWorker(() => Analytics.playerOptedOut));
            Put("analytics.worker.eventUrl", OnWorker(() => Analytics.eventUrl));
            Put("analytics.worker.resume", OnWorker(() => Analytics.ResumeInitialization()));
            Put("analytics.worker.flush", OnWorker(() => Analytics.FlushEvents()));
            Put("analytics.worker.setUserId", OnWorker(() => typeof(Analytics).GetMethod("SetUserId", All).Invoke(null, new object[] { "u1" })));
            Put("analytics.worker.enableCustom", OnWorker(() => Analytics.EnableCustomEvent("e", false)));
            Put("analytics.worker.isCustomEnabled", OnWorker(() => Analytics.IsCustomEventEnabled("e")));
            Put("analytics.worker.registerEvent", OnWorker(() => Analytics.RegisterEvent("ev", 10, 5, "unity.test")));
            Put("analytics.worker.sendEvent", OnWorker(() => Analytics.SendEvent("ev", new Dictionary<string, object>())));
            Put("analytics.worker.enableEvent", OnWorker(() => Analytics.EnableEvent("ev", false)));
            Put("analytics.worker.isEventEnabled", OnWorker(() => Analytics.IsEventEnabled("ev")));
            Put("analytics.worker.setEndPoint", OnWorker(() => Analytics.SetEventEndPoint("ev", "http://127.0.0.1:9")));
            Put("analytics.worker.setPriority", OnWorker(() => Analytics.SetEventPriority("ev", AnalyticsEventPriority.NormalPriorityEvent)));

            Put("edSession.idNonZero", EditorAnalyticsSessionInfo.id != 0);
            Put("edSession.countNonNeg", EditorAnalyticsSessionInfo.sessionCount >= 0);
            Put("edSession.elapsedNonNeg", EditorAnalyticsSessionInfo.elapsedTime >= 0);
            Put("edSession.focusedNonNeg", EditorAnalyticsSessionInfo.focusedElapsedTime >= 0);
            Put("edSession.playbackNonNeg", EditorAnalyticsSessionInfo.playbackElapsedTime >= 0);
            Put("edSession.activeNonNeg", EditorAnalyticsSessionInfo.activeElapsedTime >= 0);
            Put("edSession.userIdShape", Shape(EditorAnalyticsSessionInfo.userId));
            Put("edSession.worker.id", OnWorker(() => EditorAnalyticsSessionInfo.id));

            Put("edSettings.enabled", AnalyticsSettings.enabled);
            Put("edSettings.testMode", AnalyticsSettings.testMode);
            Put("edSettings.initOnStartup", AnalyticsSettings.initializeOnStartup);
            Put("edSettings.pkgCoreStats", AnalyticsSettings.packageRequiringCoreStatsPresent);
            Put("edSettings.eventUrl", AnalyticsSettings.eventUrl);
            Put("edSettings.configUrl", AnalyticsSettings.configUrl);
            Put("edSettings.dashboardUrl", AnalyticsSettings.dashboardUrl);
            Put("edPerfSettings.enabled", PerformanceReportingSettings.enabled);
        }
        else if (s_Mode.StartsWith("consent-", StringComparison.Ordinal))
        {
            Put("prefs.beforeHasKey", PlayerPrefs.HasKey("unity.end_user_consent"));
            Put("prefs.before", PlayerPrefs.GetString("unity.end_user_consent", "<missing>"));
            Put("installId.beforeHasKey", PlayerPrefs.HasKey("unity_connect.installation_id"));
            var evs = new List<string>();
            EndUserConsent.consentStateChanged += st => evs.Add(st.ToString());
            Check("consent.firstGet", () => EndUserConsent.GetConsentState());
            Put("prefs.afterGetHasKey", PlayerPrefs.HasKey("unity.end_user_consent"));
            Put("prefs.afterGet", PlayerPrefs.GetString("unity.end_user_consent", "<missing>"));
            Check("consent.setDefault", () => { EndUserConsent.SetConsentState(new ConsentState()); return EndUserConsent.GetConsentState(); });
            Put("consent.eventsAfterDefault", string.Join("|", evs));
            Put("prefs.afterDefaultHasKey", PlayerPrefs.HasKey("unity.end_user_consent"));
            Put("prefs.afterDefault", PlayerPrefs.GetString("unity.end_user_consent", "<missing>"));
            evs.Clear();
            Check("consent.setGrantedDenied", () =>
            {
                EndUserConsent.SetConsentState(new ConsentState { AdsIntent = ConsentStatus.Granted, AnalyticsIntent = ConsentStatus.Denied });
                return EndUserConsent.GetConsentState();
            });
            Put("consent.eventsAfterGD", string.Join("|", evs));
            Put("prefs.afterGD", PlayerPrefs.GetString("unity.end_user_consent", "<missing>"));
            if (s_Mode == "consent-seeded")
            {
                Put("installId.val", UnityEngine.Identifiers.Identifiers.installationId);
                Put("installId.prefs", PlayerPrefs.GetString("unity_connect.installation_id", "<missing>"));
            }
            else
            {
                string id = UnityEngine.Identifiers.Identifiers.installationId;
                Put("installId.isValidGuid", Guid.TryParse(id, out var g) && g != Guid.Empty);
                Put("installId.matchesPrefs", id == PlayerPrefs.GetString("unity_connect.installation_id", ""));
            }
        }
        else if (s_Mode == "legacy-enabled")
        {
            yield return null;
            Put("crash.enabled.init", CrashReportHandler.enableCaptureExceptions);
            CrashReportHandler.enableCaptureExceptions = false;
            Put("crash.enabled.afterFalse", CrashReportHandler.enableCaptureExceptions);
            CrashReportHandler.enableCaptureExceptions = true;
            Put("crash.enabled.afterTrue", CrashReportHandler.enableCaptureExceptions);

            Put("perf.enabled.init", PerformanceReporting.enabled);
            PerformanceReporting.enabled = false;
            Put("perf.enabled.afterFalse", PerformanceReporting.enabled);
            PerformanceReporting.enabled = true;
            Put("perf.enabled.afterTrue", PerformanceReporting.enabled);
            Put("perf.gfxTime", PerformanceReporting.graphicsInitializationFinishTime);
            Put("edPerfSettings.enabled", PerformanceReportingSettings.enabled);

            Put("analytics.enabled.init", Analytics.enabled);
            Put("analytics.devStats.init", Analytics.deviceStatsEnabled);
            Analytics.deviceStatsEnabled = false;
            Put("analytics.devStats.afterFalse", Analytics.deviceStatsEnabled);
            Analytics.deviceStatsEnabled = true;
            Put("analytics.devStats.afterTrue", Analytics.deviceStatsEnabled);
            Put("analytics.limit.init", Analytics.limitUserTracking);
            Analytics.limitUserTracking = true;
            Put("analytics.limit.afterTrue", Analytics.limitUserTracking);
            Analytics.limitUserTracking = false;
            Put("analytics.initOnStartup.init", Analytics.initializeOnStartup);
            Put("analytics.optedOut", Analytics.playerOptedOut);
            Put("analytics.eventUrl", Analytics.eventUrl);
            Put("analytics.configUrl", Analytics.configUrl);
            Put("analytics.dashboardUrl", Analytics.dashboardUrl);
            Put("analytics.resume.enabled", Analytics.ResumeInitialization());
            Put("analytics.flush.enabled", Analytics.FlushEvents());

            // CustomEvent limits (keep total accepted events counted so we also verify the 100/hr cap cleanly).
            Put("analytics.name100", Analytics.CustomEvent(new string('n', 100)));           // #1
            Put("analytics.name101", Analytics.CustomEvent(new string('n', 101)));           // fail
            Put("analytics.nameUtf8_100", Analytics.CustomEvent(new string('\u03b1', 50)));  // #2
            Put("analytics.nameUtf8_102", Analytics.CustomEvent(new string('\u03b1', 51)));  // fail
            var d10 = new Dictionary<string, object>();
            for (int i = 0; i < 10; i++) d10["k" + i] = i;
            Put("analytics.params10", Analytics.CustomEvent("p10", d10));                    // #3
            var d11 = new Dictionary<string, object>(d10) { ["k10"] = 10 };
            Put("analytics.params11", Analytics.CustomEvent("p11", d11));                    // fail
            Put("analytics.data500str", Analytics.CustomEvent("d499", new Dictionary<string, object> { ["a"] = new string('x', 499) })); // #4
            Put("analytics.data501str", Analytics.CustomEvent("d500", new Dictionary<string, object> { ["a"] = new string('x', 500) })); // fail
            Put("analytics.data500int", Analytics.CustomEvent("dint", new Dictionary<string, object> { ["a"] = new string('x', 494), ["b"] = 1 })); // #5
            Put("analytics.data501int", Analytics.CustomEvent("dint2", new Dictionary<string, object> { ["a"] = new string('x', 495), ["b"] = 1 })); // fail

            // Per-custom-event enable/disable control.
            Put("analytics.isCustom.default", Analytics.IsCustomEventEnabled("tog"));
            Put("analytics.disableCustom", Analytics.EnableCustomEvent("tog", false));
            Put("analytics.isCustom.disabled", Analytics.IsCustomEventEnabled("tog"));
            Put("analytics.sendCustom.disabled", Analytics.CustomEvent("tog"));              // fail (disabled)
            Put("analytics.enableCustom", Analytics.EnableCustomEvent("tog", true));
            Put("analytics.isCustom.reenabled", Analytics.IsCustomEventEnabled("tog"));
            Put("analytics.sendCustom.reenabled", Analytics.CustomEvent("tog"));             // #6

            // Global 100/hr CustomEvent rate limit across distinct names; Transaction does not share it.
            int remainingOk = 0;
            AnalyticsResult firstRateFail = AnalyticsResult.Ok;
            for (int i = 0; i < 100; i++)
            {
                var r = Analytics.CustomEvent("distinct_" + i);
                if (r == AnalyticsResult.Ok) remainingOk++;
                else if (firstRateFail == AnalyticsResult.Ok) firstRateFail = r;
            }
            Put("analytics.remainingOkTo100", remainingOk); // 94 (6 + 94 = 100)
            Put("analytics.rateLimitResult", firstRateFail);
            Put("analytics.transactionAfterLimit", Analytics.Transaction("item", 1m, "USD"));

            // Registered events.
            Put("reg.unreg.isEnabled", Analytics.IsEventEnabled("ev_unreg"));
            Put("reg.unreg.send", Analytics.SendEvent("ev_unreg", new Dictionary<string, object>()));
            Put("reg.unreg.enable", Analytics.EnableEvent("ev_unreg", false));
            Put("reg.unreg.endPoint", Analytics.SetEventEndPoint("ev_unreg", "http://127.0.0.1:9"));
            Put("reg.unreg.priority", Analytics.SetEventPriority("ev_unreg", AnalyticsEventPriority.HighPriorityEvent));
            Put("reg.emptyVendor", Analytics.RegisterEvent("ev1", 10, 5, ""));
            Put("reg.badVendor", Analytics.RegisterEvent("ev1", 10, 5, "vendor"));
            Put("reg.unityVendor", Analytics.RegisterEvent("ev2", 10, 5, "unity.test"));
            Put("reg.unityVendorDup", Analytics.RegisterEvent("ev2", 10, 5, "unity.test"));
            Put("reg.unityVendorVer", Analytics.RegisterEvent("ev3", 2, 2, "unity.test", 2, "pfx"));
            Put("reg.ev2.isEnabled", Analytics.IsEventEnabled("ev2"));
            Put("reg.ev2.send", Analytics.SendEvent("ev2", new Dictionary<string, object> { ["a"] = 1 }));
            Put("reg.ev2.disable", Analytics.EnableEvent("ev2", false));
            Put("reg.ev2.isEnabledAfterFalse", Analytics.IsEventEnabled("ev2"));
            Put("reg.ev2.sendDisabled", Analytics.SendEvent("ev2", new Dictionary<string, object> { ["a"] = 1 }));
            Put("reg.ev2.reenable", Analytics.EnableEvent("ev2", true));
            Put("reg.ev2.endPoint", Analytics.SetEventEndPoint("ev2", "http://127.0.0.1:9"));
            Put("reg.ev2.priority", Analytics.SetEventPriority("ev2", AnalyticsEventPriority.HighPriorityEvent));
            Put("reg.ev3.wrongVer", Analytics.SendEvent("ev3", new Dictionary<string, object> { ["a"] = 1 }, 1, "pfx"));
            Put("reg.ev3.ok1", Analytics.SendEvent("ev3", new Dictionary<string, object> { ["a"] = 1 }, 2, "pfx"));
            Put("reg.ev3.ok2", Analytics.SendEvent("ev3", new Dictionary<string, object> { ["a"] = 1 }, 2, "pfx"));
            Put("reg.ev3.rateLimit", Analytics.SendEvent("ev3", new Dictionary<string, object> { ["a"] = 1 }, 2, "pfx"));

            // Runtime disable.
            Analytics.enabled = false;
            Put("analytics.disabled.resume", Analytics.ResumeInitialization());
            Put("analytics.disabled.flush", Analytics.FlushEvents());
            Put("analytics.disabled.isCustom", Analytics.IsCustomEventEnabled("tog"));
            Put("analytics.disabled.enableCustom", Analytics.EnableCustomEvent("tog", false));
            Put("analytics.disabled.register", Analytics.RegisterEvent("ev4", 10, 5, "unity.test"));
            Put("analytics.disabled.send", Analytics.SendEvent("ev2", new Dictionary<string, object>()));
            Put("analytics.disabled.enableEvent", Analytics.EnableEvent("ev2", false));
            Put("analytics.disabled.isEvent", Analytics.IsEventEnabled("ev2"));
            Put("analytics.disabled.endPoint", Analytics.SetEventEndPoint("ev2", "http://127.0.0.1:9"));
            Put("analytics.disabled.priority", Analytics.SetEventPriority("ev2", AnalyticsEventPriority.NormalPriorityEvent));
            Put("perf.enabled.whenAnalyticsFalse", PerformanceReporting.enabled);
            Put("analytics.devStats.whenAnalyticsFalse", Analytics.deviceStatsEnabled);

            // AnalyticsSessionInfo with legacy analytics enabled offline.
            Put("session.earlyEvents", string.Join("|", s_EarlySessionEvents));
            Put("session.state", AnalyticsSessionInfo.sessionState);
            Put("session.idPos", AnalyticsSessionInfo.sessionId > 0);
            Put("session.count", AnalyticsSessionInfo.sessionCount);
            Put("session.firstRun", AnalyticsSessionInfo.sessionFirstRun);
            Put("session.userIdShape", Shape(AnalyticsSessionInfo.userId));
            Put("session.tokenEqualsUser", AnalyticsSessionInfo.identityToken == AnalyticsSessionInfo.userId);
        }
        else if (s_Mode == "no-editor-capture")
        {
            Put("crash.enabled.init", CrashReportHandler.enableCaptureExceptions);
            CrashReportHandler.enableCaptureExceptions = true;
            Put("crash.enabled.afterTrue", CrashReportHandler.enableCaptureExceptions);
            Put("perf.enabled.init", PerformanceReporting.enabled);
            Put("edPerfSettings.enabled", PerformanceReportingSettings.enabled);
            Put("analytics.initOnStartup", Analytics.initializeOnStartup);
            Put("edSettings.initOnStartup", AnalyticsSettings.initializeOnStartup);
            Put("analytics.enabled", Analytics.enabled);
            Put("analytics.eventBeforeResume", Analytics.CustomEvent("probe1"));
            Put("analytics.resume", Analytics.ResumeInitialization());
            Put("analytics.eventAfterResume", Analytics.CustomEvent("probe2"));
            Put("analytics.flush", Analytics.FlushEvents());
        }
        else if (s_Mode == "perf-only" || s_Mode == "crash-only")
        {
            Put("perf.enabled.init", PerformanceReporting.enabled);
            PerformanceReporting.enabled = false;
            Put("perf.enabled.afterFalse", PerformanceReporting.enabled);
            PerformanceReporting.enabled = true;
            Put("perf.enabled.afterTrue", PerformanceReporting.enabled);
            Put("edPerfSettings.enabled", PerformanceReportingSettings.enabled);
            Put("analytics.enabled", Analytics.enabled);
            Put("analytics.devStats.init", Analytics.deviceStatsEnabled);
            Analytics.deviceStatsEnabled = false;
            Put("analytics.devStats.afterFalse", Analytics.deviceStatsEnabled);
            Analytics.deviceStatsEnabled = true;
            Put("analytics.devStats.afterTrue", Analytics.deviceStatsEnabled);
            Put("crash.enabled", CrashReportHandler.enableCaptureExceptions);
        }
        else if (s_Mode == "reload")
        {
            string editRowsPath = Path.Combine(s_OutDir, "edit_rows.jsonl");
            if (File.Exists(editRowsPath))
                rows.AddRange(File.ReadAllLines(editRowsPath));
            Put("play.editRan", File.Exists(editRowsPath));
            Put("play.consent.initial", EndUserConsent.GetConsentState());
            Put("play.prefs.initial", PlayerPrefs.GetString("unity.end_user_consent"));
            var playEvents = new List<string>();
            EndUserConsent.consentStateChanged += st => playEvents.Add("PLAY:" + st);
            EndUserConsent.SetConsentState(new ConsentState { AdsIntent = ConsentStatus.Denied, AnalyticsIntent = ConsentStatus.Granted });
            Put("play.consent.afterSet", EndUserConsent.GetConsentState());
            Put("play.editEventsAfterSet", File.Exists(Path.Combine(s_OutDir, "edit_events.txt"))
                ? File.ReadAllText(Path.Combine(s_OutDir, "edit_events.txt")).Trim().Replace("\n", "|")
                : "<none>");
            Put("play.playEventsAfterSet", string.Join("|", playEvents));

            string installId = UnityEngine.Identifiers.Identifiers.installationId;
            Put("play.installId.isValidGuid", Guid.TryParse(installId, out var ig) && ig != Guid.Empty);
            Put("play.crash.enabled", CrashReportHandler.enableCaptureExceptions);
            Put("play.crash.buffer", CrashReportHandler.logBufferSize);
            Put("play.crash.metaEdit", CrashReportHandler.GetUserMetadata("edit.key"));

            Put("play.analytics.enabled", Analytics.enabled);
            Put("play.analytics.limit", Analytics.limitUserTracking);
            Put("play.analytics.devStats", Analytics.deviceStatsEnabled);
            Put("play.analytics.initOnStartup", Analytics.initializeOnStartup);
            Put("play.perf.enabled", PerformanceReporting.enabled);

            // Mutate in Play mode before reloading the scene.
            CrashReportHandler.enableCaptureExceptions = false;
            CrashReportHandler.logBufferSize = 37;
            CrashReportHandler.SetUserMetadata("play.key", "play.val");
            Analytics.enabled = true;
            Put("play.analytics.editBlocked", Analytics.IsCustomEventEnabled("edit_disabled_ev"));
            Analytics.EnableCustomEvent("play_disabled_ev", false);
            long sessionIdBefore = AnalyticsSessionInfo.sessionId;
            AnalyticsSessionInfo.customUserId = "reload-user";
            AnalyticsSessionInfo.customDeviceId = "reload-dev";

            var op = SceneManager.LoadSceneAsync(SceneManager.GetActiveScene().buildIndex, LoadSceneMode.Single);
            while (!op.isDone) yield return null;
            yield return null;

            Put("afterScene.consent", EndUserConsent.GetConsentState());
            Put("afterScene.installIdSame", UnityEngine.Identifiers.Identifiers.installationId == installId);
            Put("afterScene.crash.enabled", CrashReportHandler.enableCaptureExceptions);
            Put("afterScene.crash.buffer", CrashReportHandler.logBufferSize);
            Put("afterScene.crash.metaEdit", CrashReportHandler.GetUserMetadata("edit.key"));
            Put("afterScene.crash.metaPlay", CrashReportHandler.GetUserMetadata("play.key"));
            Put("afterScene.analytics.enabled", Analytics.enabled);
            Put("afterScene.analytics.limit", Analytics.limitUserTracking);
            Put("afterScene.analytics.devStats", Analytics.deviceStatsEnabled);
            Put("afterScene.analytics.initOnStartup", Analytics.initializeOnStartup);
            Put("afterScene.analytics.editBlocked", Analytics.IsCustomEventEnabled("edit_disabled_ev"));
            Put("afterScene.analytics.playBlocked", Analytics.IsCustomEventEnabled("play_disabled_ev"));
            Put("afterScene.perf.enabled", PerformanceReporting.enabled);
            Put("afterScene.session.state", AnalyticsSessionInfo.sessionState);
            Put("afterScene.session.idSame", AnalyticsSessionInfo.sessionId == sessionIdBefore);
            Put("afterScene.session.count", AnalyticsSessionInfo.sessionCount);
            Put("afterScene.session.customUser", AnalyticsSessionInfo.customUserId);
            Put("afterScene.session.customDevice", AnalyticsSessionInfo.customDeviceId);
        }

        Put("complete", true);
        File.WriteAllLines(Path.Combine(s_OutDir, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
