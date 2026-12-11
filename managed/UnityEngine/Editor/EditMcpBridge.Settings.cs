using System;
using System.Collections.Generic;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;
using UnityEditor.Build;
using UnityEditorInternal;
using UnityEngine;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        // ── Section 6b: Project Settings ──────────────────────────────────────────────────────

        static JsonNode HandleProjectSettingsGet(JsonElement args)
        {
            string section = GetString(args, "section", "all")?.ToLowerInvariant() ?? "all";
            switch (section)
            {
                case "all":
                    return new JsonObject
                    {
                        ["buildScenes"] = BuildScenesJson(),
                        ["tags"] = TagsJson(),
                        ["layers"] = LayersJson(),
                        ["player"] = PlayerSettingsJson(),
                        ["editor"] = EditorSettingsJson(),
                    };
                case "buildscenes":
                    return new JsonObject { ["buildScenes"] = BuildScenesJson() };
                case "tags":
                    return new JsonObject { ["tags"] = TagsJson() };
                case "layers":
                    return new JsonObject { ["layers"] = LayersJson() };
                case "player":
                    return new JsonObject { ["player"] = PlayerSettingsJson() };
                case "editor":
                    return new JsonObject { ["editor"] = EditorSettingsJson() };
                case "asset":
                {
                    string assetName = RequireString(args, "assetName");
                    var obj = SettingsAssets.Singleton(assetName);
                    if (obj == null)
                        throw new McpError("not_found", $"ProjectSettings asset '{assetName}' was not found.");
                    var res = ReadSerializedProperties(obj, GetString(args, "propertyPath"));
                    res["assetName"] = assetName;
                    return res;
                }
                default:
                    throw new McpError("invalid_argument", $"Unknown project_settings section '{section}'. Expected all, buildScenes, tags, layers, player, editor, or asset.");
            }
        }

        static JsonNode HandleProjectSettingsSet(JsonElement args)
        {
            RequireEditMode("project_settings_set");
            string section = RequireString(args, "section").ToLowerInvariant();
            switch (section)
            {
                case "buildscenes":
                {
                    if (!TryProp(args, "values", out var valuesEl))
                        throw new McpError("invalid_argument", "Missing 'values' for buildScenes (expected array of {path, enabled?} or {scenes: [...]}).");
                    JsonElement listEl = valuesEl.ValueKind == JsonValueKind.Array
                        ? valuesEl
                        : (TryProp(valuesEl, "scenes", out var sc) && sc.ValueKind == JsonValueKind.Array
                            ? sc
                            : throw new McpError("type_mismatch", "buildScenes values must be an array or {scenes: [...]}."));
                    var scenes = new List<EditorBuildSettingsScene>();
                    foreach (var item in listEl.EnumerateArray())
                    {
                        if (item.ValueKind == JsonValueKind.String)
                        {
                            scenes.Add(new EditorBuildSettingsScene(item.GetString().Replace('\\', '/'), true));
                        }
                        else if (item.ValueKind == JsonValueKind.Object)
                        {
                            string p = RequireString(item, "path").Replace('\\', '/');
                            bool enabled = GetBool(item, "enabled") ?? true;
                            scenes.Add(new EditorBuildSettingsScene(p, enabled));
                        }
                        else
                        {
                            throw new McpError("type_mismatch", "Each build scene entry must be a path string or {path, enabled?}.");
                        }
                    }
                    EnsureEditorBuildSettingsExists();
                    EditorBuildSettings.scenes = scenes.ToArray();
                    SettingsAssets.Save();
                    return new JsonObject { ["buildScenes"] = BuildScenesJson() };
                }
                case "tags":
                {
                    if (!TryProp(args, "values", out var valuesEl) || valuesEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("invalid_argument", "Missing 'values' object for tags (supports add: [...], remove: [...]).");
                    EnsureTagManagerExists();
                    if (TryProp(valuesEl, "add", out var addEl) && addEl.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var item in addEl.EnumerateArray())
                            if (item.ValueKind == JsonValueKind.String && !string.IsNullOrEmpty(item.GetString()))
                                InternalEditorUtility.AddTag(item.GetString());
                    }
                    if (TryProp(valuesEl, "remove", out var remEl) && remEl.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var item in remEl.EnumerateArray())
                            if (item.ValueKind == JsonValueKind.String && !string.IsNullOrEmpty(item.GetString()))
                                InternalEditorUtility.RemoveTag(item.GetString());
                    }
                    SettingsAssets.Save();
                    return new JsonObject { ["tags"] = TagsJson() };
                }
                case "layers":
                {
                    if (!TryProp(args, "values", out var valuesEl) || valuesEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("invalid_argument", "Missing 'values' object mapping layer index (8..31) to name (e.g. {\"8\": \"Enemy\"}).");
                    EnsureTagManagerExists();
                    var tagManager = SettingsAssets.Singleton("TagManager");
                    if (tagManager == null)
                        throw new McpError("not_found", "TagManager settings asset could not be loaded.");
                    using (var so = new SerializedObject(tagManager))
                    {
                        so.Update();
                        var layersProp = so.FindProperty("layers");
                        if (layersProp == null || !layersProp.isArray)
                            throw new McpError("invalid_operation", "TagManager does not expose a 'layers' array.");
                        foreach (var kv in valuesEl.EnumerateObject())
                        {
                            if (!int.TryParse(kv.Name, out int layerIdx) || layerIdx < 0 || layerIdx > 31)
                                throw new McpError("invalid_argument", $"Invalid layer index '{kv.Name}'. Must be 0..31.");
                            if (layerIdx < 8)
                                throw new McpError("invalid_argument", $"Built-in layer index {layerIdx} cannot be renamed (user layers are 8..31).");
                            if (kv.Value.ValueKind != JsonValueKind.String && kv.Value.ValueKind != JsonValueKind.Null)
                                throw new McpError("type_mismatch", $"Layer {layerIdx} name must be a string or null.");
                            if (layersProp.arraySize <= layerIdx)
                                layersProp.arraySize = 32;
                            layersProp.GetArrayElementAtIndex(layerIdx).stringValue = kv.Value.ValueKind == JsonValueKind.Null ? "" : (kv.Value.GetString() ?? "");
                        }
                        so.ApplyModifiedProperties();
                    }
                    SettingsAssets.Save();
                    return new JsonObject { ["layers"] = LayersJson() };
                }
                case "player":
                {
                    if (!TryProp(args, "values", out var valuesEl) || valuesEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("invalid_argument", "Missing 'values' object for player settings.");
                    if (GetString(valuesEl, "productName") is string prod) PlayerSettings.productName = prod;
                    if (GetString(valuesEl, "companyName") is string comp) PlayerSettings.companyName = comp;
                    if (GetString(valuesEl, "bundleVersion") is string ver) PlayerSettings.bundleVersion = ver;
                    if (GetInt(valuesEl, "defaultScreenWidth") is int w && w > 0) PlayerSettings.defaultScreenWidth = w;
                    if (GetInt(valuesEl, "defaultScreenHeight") is int h && h > 0) PlayerSettings.defaultScreenHeight = h;
                    if (TryProp(valuesEl, "scriptingDefineSymbols", out var defsEl))
                    {
                        var target = ResolveNamedBuildTarget(GetString(valuesEl, "buildTarget", "Standalone"));
                        if (defsEl.ValueKind == JsonValueKind.String)
                            PlayerSettings.SetScriptingDefineSymbols(target, defsEl.GetString() ?? "");
                        else if (defsEl.ValueKind == JsonValueKind.Array)
                        {
                            var syms = new List<string>();
                            foreach (var s in defsEl.EnumerateArray())
                                if (s.ValueKind == JsonValueKind.String && !string.IsNullOrEmpty(s.GetString()))
                                    syms.Add(s.GetString());
                            PlayerSettings.SetScriptingDefineSymbols(target, string.Join(";", syms));
                        }
                        else
                        {
                            throw new McpError("type_mismatch", "'scriptingDefineSymbols' must be a semicolon-separated string or string array.");
                        }
                    }
                    SettingsAssets.Save();
                    return new JsonObject { ["player"] = PlayerSettingsJson() };
                }
                case "editor":
                {
                    if (!TryProp(args, "values", out var valuesEl) || valuesEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("invalid_argument", "Missing 'values' object for editor settings.");
                    if (GetBool(valuesEl, "enterPlayModeOptionsEnabled") is bool enabled)
                        EditorSettings.enterPlayModeOptionsEnabled = enabled;
                    if (TryProp(valuesEl, "enterPlayModeOptions", out var optsEl))
                    {
                        if (optsEl.ValueKind == JsonValueKind.Number && optsEl.TryGetInt32(out int raw))
                            EditorSettings.enterPlayModeOptions = (EnterPlayModeOptions)raw;
                        else if (optsEl.ValueKind == JsonValueKind.String && Enum.TryParse<EnterPlayModeOptions>(optsEl.GetString(), true, out var parsed))
                            EditorSettings.enterPlayModeOptions = parsed;
                        else
                            throw new McpError("type_mismatch", "'enterPlayModeOptions' must be an integer or EnterPlayModeOptions enum name.");
                    }
                    SettingsAssets.Save();
                    return new JsonObject { ["editor"] = EditorSettingsJson() };
                }
                case "asset":
                {
                    string assetName = RequireString(args, "assetName");
                    string propPath = RequireString(args, "propertyPath");
                    if (!TryProp(args, "value", out var valEl))
                        throw new McpError("invalid_argument", "Missing 'value' for project_settings asset edit.");
                    var obj = SettingsAssets.Singleton(assetName);
                    if (obj == null)
                        throw new McpError("not_found", $"ProjectSettings asset '{assetName}' was not found.");
                    var res = WriteSerializedProperty(obj, propPath, valEl, withUndo: true);
                    SettingsAssets.Save();
                    res["assetName"] = assetName;
                    return res;
                }
                default:
                    throw new McpError("invalid_argument", $"Unknown project_settings section '{section}'. Expected buildScenes, tags, layers, player, editor, or asset.");
            }
        }

        static JsonArray BuildScenesJson()
        {
            var arr = new JsonArray();
            var scenes = EditorBuildSettings.scenes;
            for (int i = 0; i < scenes.Length; i++)
            {
                arr.Add(new JsonObject
                {
                    ["index"] = i,
                    ["path"] = scenes[i].path ?? "",
                    ["guid"] = scenes[i].guid.ToString(),
                    ["enabled"] = scenes[i].enabled,
                });
            }
            return arr;
        }

        static JsonArray TagsJson()
        {
            var arr = new JsonArray();
            foreach (var tag in InternalEditorUtility.tags)
                arr.Add(tag);
            return arr;
        }

        static JsonArray LayersJson()
        {
            var arr = new JsonArray();
            for (int i = 0; i < 32; i++)
            {
                string name = LayerMask.LayerToName(i) ?? "";
                if (!string.IsNullOrEmpty(name))
                    arr.Add(new JsonObject { ["index"] = i, ["name"] = name });
            }
            return arr;
        }

        static JsonObject PlayerSettingsJson()
        {
            return new JsonObject
            {
                ["productName"] = PlayerSettings.productName ?? "",
                ["companyName"] = PlayerSettings.companyName ?? "",
                ["bundleVersion"] = PlayerSettings.bundleVersion ?? "",
                ["defaultScreenWidth"] = PlayerSettings.defaultScreenWidth,
                ["defaultScreenHeight"] = PlayerSettings.defaultScreenHeight,
                ["scriptingDefineSymbols"] = new JsonObject
                {
                    ["Standalone"] = PlayerSettings.GetScriptingDefineSymbols(NamedBuildTarget.Standalone) ?? "",
                    ["Android"] = PlayerSettings.GetScriptingDefineSymbols(NamedBuildTarget.Android) ?? "",
                    ["iOS"] = PlayerSettings.GetScriptingDefineSymbols(NamedBuildTarget.iOS) ?? "",
                    ["WebGL"] = PlayerSettings.GetScriptingDefineSymbols(NamedBuildTarget.WebGL) ?? "",
                },
            };
        }

        static JsonObject EditorSettingsJson()
        {
            return new JsonObject
            {
                ["enterPlayModeOptionsEnabled"] = EditorSettings.enterPlayModeOptionsEnabled,
                ["enterPlayModeOptions"] = EditorSettings.enterPlayModeOptions.ToString(),
                ["enterPlayModeOptionsValue"] = (int)EditorSettings.enterPlayModeOptions,
            };
        }

        static void EnsureEditorBuildSettingsExists()
        {
            if (ProjectInfo.ReadOnly || string.IsNullOrEmpty(ProjectInfo.ProjectPath)) return;
            var dir = System.IO.Path.Combine(ProjectInfo.ProjectPath, "ProjectSettings");
            var path = System.IO.Path.Combine(dir, "EditorBuildSettings.asset");
            if (System.IO.File.Exists(path)) return;
            System.IO.Directory.CreateDirectory(dir);
            const string content =
                "%YAML 1.1\n" +
                "%TAG !u! tag:unity3d.com,2011:\n" +
                "--- !u!1045 &1\n" +
                "EditorBuildSettings:\n" +
                "  m_ObjectHideFlags: 0\n" +
                "  serializedVersion: 2\n" +
                "  m_Scenes: []\n" +
                "  m_configObjects: {}\n" +
                "  m_UseUCBPForAssetBundles: 0\n";
            System.IO.File.WriteAllText(path, content);
        }

        static void EnsureTagManagerExists()
        {
            if (ProjectInfo.ReadOnly || string.IsNullOrEmpty(ProjectInfo.ProjectPath)) return;
            var dir = System.IO.Path.Combine(ProjectInfo.ProjectPath, "ProjectSettings");
            var path = System.IO.Path.Combine(dir, "TagManager.asset");
            if (System.IO.File.Exists(path)) return;
            System.IO.Directory.CreateDirectory(dir);
            var sb = new System.Text.StringBuilder();
            sb.Append("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  serializedVersion: 3\n  tags: []\n  layers:\n");
            string[] defaults = { "Default", "TransparentFX", "Ignore Raycast", "", "Water", "UI" };
            for (int i = 0; i < 32; i++)
            {
                string name = i < defaults.Length ? defaults[i] : "";
                sb.Append("  - ");
                sb.Append(name);
                sb.Append('\n');
            }
            sb.Append("  m_SortingLayers:\n  - name: Default\n    uniqueID: 0\n    locked: 0\n  m_RenderingLayers:\n  - Default\n");
            System.IO.File.WriteAllText(path, sb.ToString());
        }

        static NamedBuildTarget ResolveNamedBuildTarget(string name) => name?.ToLowerInvariant() switch
        {
            "android" => NamedBuildTarget.Android,
            "ios" => NamedBuildTarget.iOS,
            "webgl" => NamedBuildTarget.WebGL,
            "server" => NamedBuildTarget.Server,
            _ => NamedBuildTarget.Standalone,
        };
    }
}
