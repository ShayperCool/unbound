using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Analytics;
using UnityEngine.CrashReportHandler;
using UnityEngine.UnityConsent;

[InitializeOnLoad]
public sealed class EditorServicesLifecycleEditHook : AssetPostprocessor
{
    const string TriggerAsset = "Assets/StartupTrigger.txt";
    static readonly string s_Mode = Environment.GetEnvironmentVariable("EDITORSERVICES_LIFECYCLE_MODE") ?? "";
    static readonly string s_OutDir = Environment.GetEnvironmentVariable("EDITORSERVICES_LIFECYCLE_OUT") ?? "";

    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved,
        string[] movedFrom, bool didDomainReload)
    {
        if (string.IsNullOrEmpty(s_OutDir) || s_Mode != "reload") return;
        if (EditorApplication.isPlaying || !didDomainReload || Array.IndexOf(imported, TriggerAsset) < 0) return;

        string marker = Path.Combine(s_OutDir, "edit_ran.txt");
        if (File.Exists(marker)) return;
        Directory.CreateDirectory(s_OutDir);
        File.WriteAllText(marker, "1");

        var rows = new List<string>();
        void Put(string key, object value)
        {
            string val = value is bool b
                ? (b ? "true" : "false")
                : "\"" + Escape(value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture)) + "\"";
            rows.Add("{\"k\":\"" + Escape(key) + "\",\"v\":" + val + "}");
        }

        Put("edit.installId.hasKeyBefore", PlayerPrefs.HasKey("unity_connect.installation_id"));
        Put("edit.installId", UnityEngine.Identifiers.Identifiers.installationId);
        Put("edit.installId.hasKeyAfter", PlayerPrefs.HasKey("unity_connect.installation_id"));

        EndUserConsent.consentStateChanged += state =>
            File.AppendAllText(Path.Combine(s_OutDir, "edit_events.txt"), "EDIT:" + state + "\n");
        EndUserConsent.SetConsentState(new ConsentState
        {
            AdsIntent = ConsentStatus.Granted,
            AnalyticsIntent = ConsentStatus.Denied,
        });
        // Control: mutate PlayerPrefs directly after EndUserConsent loaded/saved in Edit mode.
        PlayerPrefs.SetString("unity.end_user_consent", "{\"AdsIntent\":2,\"AnalyticsIntent\":2}");
        PlayerPrefs.Save();
        Put("edit.consent", EndUserConsent.GetConsentState());
        Put("edit.prefsAfterDirect", PlayerPrefs.GetString("unity.end_user_consent"));

        CrashReportHandler.enableCaptureExceptions = false;
        CrashReportHandler.logBufferSize = 23;
        CrashReportHandler.SetUserMetadata("edit.key", "edit.val");
        Put("edit.crash.enabled", CrashReportHandler.enableCaptureExceptions);
        Put("edit.crash.buffer", CrashReportHandler.logBufferSize);
        Put("edit.crash.meta", CrashReportHandler.GetUserMetadata("edit.key"));

        Analytics.EnableCustomEvent("edit_disabled_ev", false);
        Analytics.enabled = false;
        Analytics.limitUserTracking = true;
        Analytics.deviceStatsEnabled = false;
        Analytics.initializeOnStartup = false;
        PerformanceReporting.enabled = false;
        Put("edit.analytics.enabled", Analytics.enabled);
        Put("edit.analytics.limit", Analytics.limitUserTracking);
        Put("edit.analytics.devStats", Analytics.deviceStatsEnabled);
        Put("edit.analytics.initOnStartup", Analytics.initializeOnStartup);
        Put("edit.perf.enabled", PerformanceReporting.enabled);

        File.WriteAllLines(Path.Combine(s_OutDir, "edit_rows.jsonl"), rows);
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
}
