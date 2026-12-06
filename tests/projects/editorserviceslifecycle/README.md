# editorserviceslifecycle

Unity 6000.0.71f1 Editor Play-mode and Edit-to-Play domain-reload parity probe for:
- Fresh-session `EndUserConsent` (clean, malformed JSON, partial/wrong-type JSON, out-of-range integer enums, pre-seeded `unity_connect.installation_id`),
- `CrashReportHandler` metadata limits (1024-byte UTF-8 value limit, 64-entry cap including update/remove at capacity) and `m_CaptureEditorExceptions: 0` gating,
- Offline unbound legacy `Analytics` (properties, `ResumeInitialization`, `FlushEvents`, obsolete user methods, `CustomEvent` name/item/byte/rate limits, `EnableCustomEvent`/`IsCustomEventEnabled`, `RegisterEvent`/`SendEvent`/`EnableEvent`/`IsEventEnabled`/`SetEventEndPoint`/`SetEventPriority`, runtime disable, worker-thread checks),
- `PerformanceReporting` (`enabled`, `graphicsInitializationFinishTime`) and `PerformanceReportingSettings.enabled` (`perf-only` vs `crash-only` vs `legacy-enabled`),
- `AnalyticsSessionInfo` with legacy analytics enabled offline (`identityToken == userId`, no events),
- `AnalyticsSettings` and `EditorAnalyticsSessionInfo` reads,
- Edit-to-Play domain reload and Play-mode `SceneManager.LoadSceneAsync` persistence vs reset semantics.

All values compare with tolerance `0`.
