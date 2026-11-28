using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public class DupCompRunner
{
    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    public static void RecordEdit()
    {
        RunEditProbe();
        EditorApplication.Exit(0);
    }

    [Test]
    public void EditModeProbe()
    {
        RunEditProbe();
    }

    static void RunEditProbe()
    {
        var directory = Environment.GetEnvironmentVariable("PREFAB_DUP_COMP_OUT");
        if (string.IsNullOrEmpty(directory)) return;

        var logs = new List<string>();
        Application.LogCallback onLog = (msg, stack, type) =>
            logs.Add(type + ":" + msg.Replace("\r", "").Replace("\n", "\\n"));
        Application.logMessageReceived += onLog;
        try
        {
            var rows = new List<(string K, string V)>();
            rows.Add(("editor.isPlaying", Application.isPlaying.ToString()));

            var scene = EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
            rows.Add(("edit.open.logs", string.Join("||", logs)));

            foreach (var path in new[] { "InstAddedEnd", "InstAddedMid", "InstAddedMidAfter", "InstAddedMidNonConflict", "VarInstOuterRemove" })
                DupCompProbe.InspectGameObject(rows, "edit." + path, GameObject.Find(path));

            var instEnd = GameObject.Find("InstAddedEnd");
            var added = PrefabUtility.GetAddedComponents(instEnd);
            var removed = PrefabUtility.GetRemovedComponents(instEnd);
            rows.Add(("edit.InstAddedEnd.added.count", added.Count.ToString(CultureInfo.InvariantCulture)));
            rows.Add(("edit.InstAddedEnd.added.types", string.Join(",", added.Select(a => a.instanceComponent.GetType().Name).OrderBy(s => s, StringComparer.Ordinal))));
            rows.Add(("edit.InstAddedEnd.removed.count", removed.Count.ToString(CultureInfo.InvariantCulture)));
            rows.Add(("edit.InstAddedEnd.removed.types", string.Join(",", removed.Select(r => r.assetComponent.GetType().Name).OrderBy(s => s, StringComparer.Ordinal))));

            // Save without edits: conflict-dropped source components must not be written into m_RemovedComponents.
            const string savedPath = "Assets/Scenes/ProbeSaved.unity";
            bool saved = EditorSceneManager.SaveScene(scene, savedPath, true);
            rows.Add(("edit.save.ok", saved.ToString().ToLowerInvariant()));
            var savedText = File.ReadAllText(savedPath);
            rows.Add(("edit.save.InstAddedEnd.removed_components", ExtractInstAddedEndRemovedComponents(savedText)));

            // Revert InstAddedEnd, explicitly destroy the restored BasePrefab DupDisallowed (fileID 100003), and save.
            PrefabUtility.RevertPrefabInstance(instEnd, InteractionMode.AutomatedAction);
            var restoredDis = instEnd.GetComponent<DupDisallowed>();
            rows.Add(("edit.after_revert.disallowed.label", restoredDis != null ? restoredDis.label : "null"));
            if (restoredDis != null) UnityEngine.Object.DestroyImmediate(restoredDis);
            const string revertedSavedPath = "Assets/Scenes/ProbeRevertedSaved.unity";
            bool revertedSaved = EditorSceneManager.SaveScene(scene, revertedSavedPath, true);
            rows.Add(("edit.revert_destroy_save.ok", revertedSaved.ToString().ToLowerInvariant()));
            var revertedText = File.ReadAllText(revertedSavedPath);
            var revertedRemoved = ExtractInstAddedEndRemovedComponents(revertedText);
            rows.Add(("edit.revert_destroy_save.InstAddedEnd.has_base_disallowed", revertedRemoved.Contains("fileID: 100003").ToString().ToLowerInvariant()));

            DupCompProbe.WriteValues(directory, rows);
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    static string ExtractInstAddedEndRemovedComponents(string yaml)
    {
        var docs = yaml.Split(new[] { "--- !u!" }, StringSplitOptions.None);
        foreach (var doc in docs)
        {
            if (!doc.StartsWith("1001 ", StringComparison.Ordinal)) continue;
            if (!doc.Contains("value: InstAddedEnd")) continue;
            var lines = doc.Split('\n');
            var items = new List<string>();
            bool inRemoved = false;
            foreach (var raw in lines)
            {
                var line = raw.TrimEnd('\r');
                if (line.TrimStart().StartsWith("m_RemovedComponents:", StringComparison.Ordinal))
                {
                    if (line.TrimEnd().EndsWith("[]", StringComparison.Ordinal)) return "[]";
                    inRemoved = true;
                    continue;
                }
                if (inRemoved)
                {
                    var trimmed = line.TrimStart();
                    if (trimmed.StartsWith("- ", StringComparison.Ordinal))
                        items.Add(trimmed.Substring(2).Trim());
                    else
                        break;
                }
            }
            return items.Count == 0 ? "[]" : string.Join(";", items);
        }
        return "not_found";
    }
}
