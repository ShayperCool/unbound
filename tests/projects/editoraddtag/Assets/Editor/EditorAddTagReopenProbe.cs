using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;

public static class EditorAddTagReopenProbe
{
    const string Output = "EDITOR_ADD_TAG_REOPEN_OUT";
    const string SettingsPath = "ProjectSettings/TagManager.asset";

    static readonly (string Key, string Name)[] Tags = {
        ("multilineHash", "Hash\n#Tail"),
        ("wrappedHash", new string('A', 76) + " #tail"),
        ("literalNull", "null"),
        ("literalTilde", "~"),
        ("supplementary", "Tag💎"),
        ("nonbreaking", "Tag\u00a0"),
    };

    [Serializable]
    struct Row { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void RecordEngine()
    {
        switch (Environment.GetEnvironmentVariable("EDITOR_ADD_TAG_REOPEN_ENGINE"))
        {
            case "write": Write(); break;
            case "read": Read(); break;
            case "layers": RecordLayerNames(); break;
            case "continuations-write": WriteContinuations(); break;
            case "continuations-read": ReadContinuations(); break;
            case "dash-write": WriteDashName(); break;
            case "dash-read": ReadDashName(); break;
            case "apostrophe-write": WriteApostropheName(); break;
            case "apostrophe-read": ReadApostropheName(); break;
            case "quoted-markers": RecordQuotedMarkers(); break;
            case "quoted-layout": RecordQuotedLayout(); break;
            case "trailing-separator": RecordTrailingSeparator(); break;
            case "untagged-settings": RecordUntaggedSettings(); break;
            case "tagged-boundary": RecordTaggedBoundary(); break;
            case "quoted-whitespace": RecordQuotedWhitespace(); break;
            case "layout-recovery": RecordLayoutRecovery(); break;
            case "quoted-padding": RecordQuotedPadding(); break;
            case "reset-rendering": RecordRenderingReset(); break;
            case "quoted-save-write": WriteQuotedLayout(); break;
            case "quoted-save-read": ReadQuotedLayout(); break;
            case "recovered-save-write": WriteRecoveredLayout(); break;
            case "recovered-save-read": ReadRecoveredLayout(); break;
            case "typed-save-write": WriteTypedLayout(); break;
            case "typed-save-read": ReadTypedLayout(); break;
            case "flow-edit": RecordFlowEdit(); break;
            case "flow-edit-wrapped": RecordWrappedFlowEdit(); break;
            case "flow-save-write": WriteFlowSettings(); break;
            case "flow-save-read": ReadFlowSettings(); break;
            case "padded-fields":
            case "flow-recovery":
            case "flow-tab-value":
            case "empty-layer-entries":
            case "first-tag":
            case "missing-tag-field":
            case "compact-rendering-name":
            case "compact-rendering-boundary":
            case "compact-rendering-dash-map":
            case "compact-rendering-padding":
            case "compact-rendering-comment":
            case "compact-rendering-blank":
            case "compact-rendering-block":
            case "compact-rendering-tab-header":
            case "compact-rendering-tab-field":
            case "compact-rendering-unicode-key":
            case "compact-rendering-head-child-map":
            case "compact-rendering-continued-child-map":
            case "compact-rendering-tab-space-key":
            case "compact-rendering-terminal-tail":
            case "compact-rendering-scalar-escape":
            case "compact-rendering-flow-map":
            case "compact-rendering-shallow-child":
            case "compact-rendering-nbsp-child":
            case "compact-rendering-quoted-flow-value":
            case "compact-rendering-quoted-child-outer-field":
            case "compact-rendering-opening-flow-quoted-field":
            case "compact-rendering-quoted-flow-sequence":
            case "compact-rendering-nested-quoted-flow-list":
            case "tabbed-tag-body":
            case "empty-sorting-map":
            case "tag-body-boundary":
            case "sorting-tab-field":
            case "tabbed-tag-hash":
            case "nested-rendering-item":
            case "sorting-map":
            case "sorting-map-values":
            case "block-sorting-maps":
            case "block-structured-names":
            case "quoted-sorting-fields":
            case "numeric-sorting-fields":
            case "block-collection-break":
            case "sorting-tab-name":
            case "sorting-item-padding":
            case "quoted-tab-key":
            case "tabbed-block-scalar":
            case "tabbed-block-scalar-body":
            case "tabbed-block-boundary":
            case "tabbed-block-compact-map":
            case "tabbed-block-eof-spaces":
            case "tabbed-block-quoted-separator":
            case "tabbed-block-terminal":
            case "tabbed-block-tab-marker":
            case "tabbed-block-utf8-header":
            case "tabbed-block-consecutive":
            case "tabbed-block-resumed-block":
            case "tabbed-block-resumed-flow":
            case "tabbed-block-resumed-quote":
            case "tabbed-block-resumed-bare":
            case "tabbed-block-resumed-zero":
            case "tabbed-block-resumed-header":
            case "flow-boundaries": RecordSettingsEdits(); break;
            case "sorting-default-removal": RecordSortingDefaultRemoval(); break;
        }
    }

    public static void Write() => EditorApplication.delayCall += () =>
    {
        foreach (var tag in Tags) InternalEditorUtility.AddTag(tag.Name);
        AssetDatabase.SaveAssets();
        Capture();
    };

    public static void Read() => EditorApplication.delayCall += Capture;

    public static void WriteQuotedLayout() => Write();
    public static void ReadQuotedLayout() => Read();
    public static void WriteRecoveredLayout() => Write();
    public static void ReadRecoveredLayout() => Read();
    public static void WriteTypedLayout() => Write();
    public static void ReadTypedLayout() => Read();
    public static void WriteFlowSettings() => Write();
    public static void ReadFlowSettings() => Read();

    static readonly string LongSortingName = new string('W', 76) + " #sort";
    static readonly string DashSortingName = new string('W', 69) + " xxxxxxx - Foreground";
    static readonly string ApostropheSortingName = new string('W', 69) + " xxxxxxx - '24 Foreground";

    public static void WriteContinuations() => EditorApplication.delayCall += () =>
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var live = InternalEditorUtility.tags;
        bool allLive = ReadTags(settings).All(live.Contains);
        SaveSortingName(settings, LongSortingName);
        CaptureContinuations(allLive);
    };

    public static void ReadContinuations() => EditorApplication.delayCall += () => CaptureContinuations();

    static SerializedProperty SortingName(SerializedObject settings) =>
        settings.FindProperty("m_SortingLayers").GetArrayElementAtIndex(1).FindPropertyRelative("name");

    static void SaveSortingName(SerializedObject settings, string name)
    {
        SortingName(settings).stringValue = name;
        settings.ApplyModifiedProperties();
        AssetDatabase.SaveAssets();
    }

    static void CaptureContinuations(bool? liveBeforeWrite = null)
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var serialized = ReadTags(settings);
        var liveTags = InternalEditorUtility.tags;
        Finish(new[] {
            Encode("tags.serialized", string.Join("|", serialized)),
            Encode("tags.allLive", (liveBeforeWrite ?? serialized.All(liveTags.Contains)).ToString()),
            Encode("sorting.name", SortingLayer.IDToName(42) + "|" + SortingLayer.NameToID(LongSortingName) + "|" + SortingName(settings).stringValue),
            Encode("sorting.lines", SavedSortingLines()),
        });
    }

    public static void WriteDashName() => WriteWrappedSortingName(DashSortingName);
    public static void ReadDashName() => EditorApplication.delayCall += () => CaptureWrappedSortingName(DashSortingName);
    public static void WriteApostropheName() => WriteWrappedSortingName(ApostropheSortingName);
    public static void ReadApostropheName() => EditorApplication.delayCall += () => CaptureWrappedSortingName(ApostropheSortingName);

    static void WriteWrappedSortingName(string name) => EditorApplication.delayCall += () =>
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        SaveSortingName(settings, name);
        CaptureWrappedSortingName(name);
    };

    static void CaptureWrappedSortingName(string name)
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var sorting = settings.FindProperty("m_SortingLayers").GetArrayElementAtIndex(1);
        var rendering = settings.FindProperty("m_RenderingLayers");
        var renderingNames = Enumerable.Range(0, rendering.arraySize).Select(i => rendering.GetArrayElementAtIndex(i).stringValue);
        Finish(new[] {
            Encode("sorting.serialized", sorting.FindPropertyRelative("name").stringValue + "|" + sorting.FindPropertyRelative("uniqueID").longValue),
            Encode("sorting.live", SortingLayer.IDToName(42) + "|" + SortingLayer.NameToID(name)),
            Encode("sorting.lines", SavedSortingLines()),
            Encode("rendering.serialized", string.Join("|", renderingNames)),
        });
    }

    static string SavedSortingLines()
    {
        var lines = File.ReadAllLines(SettingsPath);
        int sorting = Array.FindIndex(lines, line => line.StartsWith("  - name: WWWW", StringComparison.Ordinal));
        return sorting < 0 ? "" : string.Join("\n", lines.Skip(sorting).Take(2));
    }

    public static void RecordLayerNames() => EditorApplication.delayCall += () =>
    {
        try
        {
            using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
            var ordinary = settings.FindProperty("layers").GetArrayElementAtIndex(8);
            var sorting = SortingName(settings);
            var rendering = settings.FindProperty("m_RenderingLayers").GetArrayElementAtIndex(1);
            Finish(new[] {
                Encode("layer", LayerMask.NameToLayer("null") + "|" + LayerMask.LayerToName(8) + "|" + ordinary.stringValue),
                Encode("sorting", SortingLayer.NameToID("null") + "|" + SortingLayer.IDToName(42) + "|" + sorting.stringValue),
                Encode("rendering", RenderingLayerMask.NameToRenderingLayer("~") + "|" + RenderingLayerMask.RenderingLayerToName(1) + "|" + rendering.stringValue),
            });
        }
        catch (Exception error)
        {
            Debug.LogException(error);
            EditorApplication.Exit(1);
        }
    };

    public static void RecordQuotedMarkers() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "A %B", "With --- B", "Double %Tail", "Following" });

    public static void RecordQuotedLayout() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] {
            "Escaped%Tail", "Padded --- Tail", "Literal --- !u!literal",
            "Numeric --- !u!78 literal", "Anchor --- !u!78 &bad", "Other --- &2 !u!78",
            "Comment --- # text", "Following",
        });

    public static void RecordTrailingSeparator() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "Ordinary" });

    public static void RecordUntaggedSettings() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "Ordinary", "Second" });

    public static void RecordTaggedBoundary() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "Lead ", "Following" });

    public static void RecordQuotedWhitespace() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] {
            "TrailingTab\t End", "TrailingWide\u00a0 End", "LeadingTab End", "LeadingWide \u00a0End",
            "JoinedTabEnd", "JoinedWide\u00a0End", "EscapedTab\t End", "TwoSlashes\\ End",
            "SingleTrailingTab\t End", "SingleTrailingWide\u00a0 End",
            "SingleLeadingTab End", "SingleLeadingWide \u00a0End",
        });

    public static void RecordLayoutRecovery() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "Ordinary" });

    public static void RecordQuotedPadding() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] {
            "NoEscape   Tail", "Left   Right", "# Comment", "Tail  \t   End", "Plain   Single",
            "Double", "Second", "NoGap", "#Joined", "Padding only", "Following",
        });

    public static void RecordRenderingReset() => EditorApplication.delayCall += () =>
        CaptureTagSettings(new[] { "Ordinary" }, resetRendering: true);

    public static void RecordFlowEdit() => EditorApplication.delayCall += CaptureFlowEdit;
    public static void RecordWrappedFlowEdit() => EditorApplication.delayCall += CaptureFlowEdit;

    static void CaptureFlowEdit()
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        string RenderState()
        {
            var layers = settings.FindProperty("m_RenderingLayers");
            var serialized = Enumerable.Range(0, layers.arraySize).Select(i => layers.GetArrayElementAtIndex(i).stringValue);
            var live = Enumerable.Range(0, 3).Select(RenderingLayerMask.RenderingLayerToName);
            return string.Join("|", serialized) + "/" + string.Join("|", live);
        }
        var sorting = settings.FindProperty("m_SortingLayers");
        var entries = Enumerable.Range(0, sorting.arraySize).Select(i => sorting.GetArrayElementAtIndex(i));
        var rows = new List<string> {
            Encode("tags.initial", string.Join("|", ReadTags(settings))),
            Encode("tags.live", string.Join("|", new[] { "Ordinary", "Second Tail", "Following" }.Select(InternalEditorUtility.tags.Contains))),
            Encode("sorting.serialized", string.Join("|", entries.Select(entry =>
                entry.FindPropertyRelative("name").stringValue + ":" + entry.FindPropertyRelative("uniqueID").longValue))),
            Encode("sorting.live", SortingLayer.IDToName(42) + "|" + SortingLayer.IDToName(77)),
            Encode("render.initial", RenderState()),
        };
        settings.FindProperty("layers").GetArrayElementAtIndex(8).stringValue = "Flow Layer";
        settings.ApplyModifiedProperties();
        settings.Update();
        rows.Add(Encode("edit.layer", LayerMask.LayerToName(8)));
        rows.Add(Encode("render.afterLayer", RenderState()));
        settings.FindProperty("m_RenderingLayers").GetArrayElementAtIndex(0).stringValue = "Reassigned";
        settings.ApplyModifiedProperties();
        settings.Update();
        rows.Add(Encode("render.afterSlotZero", RenderState()));
        InternalEditorUtility.AddTag("Added after flow edit");
        settings.Update();
        rows.Add(Encode("tags.after", string.Join("|", ReadTags(settings))));
        Finish(rows);
    }

    static void CaptureTagSettings(string[] expected, bool resetRendering = false)
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        if (resetRendering)
        {
            settings.FindProperty("m_RenderingLayers").arraySize = 0;
            settings.ApplyModifiedProperties();
            settings.Update();
        }
        var live = InternalEditorUtility.tags;
        var sortingLayers = settings.FindProperty("m_SortingLayers");
        var sorting = sortingLayers.arraySize > 1 ? sortingLayers.GetArrayElementAtIndex(1) : null;
        var rendering = settings.FindProperty("m_RenderingLayers");
        var renderingNames = Enumerable.Range(0, rendering.arraySize).Select(i => rendering.GetArrayElementAtIndex(i).stringValue);
        Finish(new[] {
            Encode("tags.serialized", string.Join("|", ReadTags(settings))),
            Encode("tags.live", string.Join("|", expected.Select(live.Contains))),
            Encode("sorting.serialized", sorting == null ? "<missing>" : sorting.FindPropertyRelative("name").stringValue + "|" + sorting.FindPropertyRelative("uniqueID").longValue),
            Encode("sorting.live", SortingLayer.IDToName(42) + "|" + SortingLayer.NameToID("null")),
            Encode("rendering.serialized", string.Join("|", renderingNames)),
            Encode("rendering.live", RenderingLayerMask.RenderingLayerToName(1) + "|" + RenderingLayerMask.NameToRenderingLayer("~")),
        });
    }

    public static void RecordSettingsEdits() => EditorApplication.delayCall += () => CaptureSettingsEdits(false);

    public static void RecordSortingDefaultRemoval() => EditorApplication.delayCall += () => CaptureSettingsEdits(true);

    static void CaptureSettingsEdits(bool removeDefaultSortingLayer)
    {
        var target = AssetDatabase.LoadMainAssetAtPath(SettingsPath);
        var rows = new List<string>();
        using var settings = new SerializedObject(target);

        void Observe(string phase)
        {
            settings.Update();
            var tags = InternalEditorUtility.tags;
            var ordinary = settings.FindProperty("layers");
            var rendering = settings.FindProperty("m_RenderingLayers");
            var sorting = settings.FindProperty("m_SortingLayers");
            rows.Add(Encode(phase + ".tags", string.Join("|", ReadTags(settings)) + "|"
                + tags.Contains("Ordinary") + "|" + tags.Contains("Added after unrelated edit")));
            rows.Add(Encode(phase + ".layers.live", string.Join("|", Enumerable.Range(0, 9).Select(LayerMask.LayerToName))));
            rows.Add(Encode(phase + ".layers.serialized", string.Join("|", Enumerable.Range(0, 9)
                .Select(i => ordinary.GetArrayElementAtIndex(i).stringValue))));
            rows.Add(Encode(phase + ".rendering.live", string.Join("|", RenderingLayerMask.GetDefinedRenderingLayerNames())));
            rows.Add(Encode(phase + ".rendering.serialized", string.Join("|", Enumerable.Range(0, rendering.arraySize)
                .Select(i => rendering.GetArrayElementAtIndex(i).stringValue))));
            rows.Add(Encode(phase + ".sorting.live", string.Join("|", SortingLayer.layers.Select(layer => layer.name + ":" + layer.id))));
            rows.Add(Encode(phase + ".sorting.serialized", string.Join("|", Enumerable.Range(0, sorting.arraySize).Select(i =>
            {
                var layer = sorting.GetArrayElementAtIndex(i);
                return layer.FindPropertyRelative("name").stringValue + ":" + layer.FindPropertyRelative("uniqueID").longValue;
            }))));
        }

        Observe("before");
        if (removeDefaultSortingLayer)
            settings.FindProperty("m_SortingLayers").DeleteArrayElementAtIndex(0);
        var layers = settings.FindProperty("layers");
        layers.GetArrayElementAtIndex(1).stringValue = "Reassigned built-in";
        layers.GetArrayElementAtIndex(8).stringValue = "Changed user layer";
        settings.ApplyModifiedProperties();
        Observe("applied");
        InternalEditorUtility.AddTag("Added after unrelated edit");
        AssetDatabase.SaveAssets();
        Observe("saved");
        rows.Add(Encode("settingsBytes", Convert.ToBase64String(File.ReadAllBytes(SettingsPath))));
        Finish(rows);
    }

    static void Capture()
    {
        var tags = InternalEditorUtility.tags;
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var serialized = ReadTags(settings);
        var rows = Tags.Select(tag => Encode(tag.Key, tags.Contains(tag.Name) + "|" + serialized.Contains(tag.Name))).ToList();
        rows.Add(Encode("settingsBytes", Convert.ToBase64String(File.ReadAllBytes(SettingsPath))));
        Finish(rows);
    }

    static string[] ReadTags(SerializedObject settings)
    {
        var stored = settings.FindProperty("tags");
        return Enumerable.Range(0, stored.arraySize).Select(i => stored.GetArrayElementAtIndex(i).stringValue).ToArray();
    }

    static void Finish(IEnumerable<string> rows)
    {
        File.WriteAllLines(Path.Combine(Environment.GetEnvironmentVariable(Output), "values.jsonl"),
            rows.Append("{\"k\":\"complete\",\"v\":true}"));
        EditorApplication.Exit(0);
    }

    static string Encode(string key, string value) => JsonUtility.ToJson(new Row { k = key, v = value });
}
