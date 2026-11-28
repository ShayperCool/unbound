using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

[CustomEditor(typeof(ProviderSettingsAsset)), CanEditMultipleObjects]
public sealed class ProviderSettingsEditor : Editor
{
    public static readonly List<string> Events = new List<string>();
    void OnEnable() => Events.Add("editor.enable");
    void OnDisable() => Events.Add("editor.disable");
}

static class ProviderProbe
{
    [SettingsProvider]
    static SettingsProvider Registered() =>
        AssetSettingsProvider.CreateProviderFromObject("Project/Probe Asset Settings", null);

    [Serializable] struct Row { public string k; public string v; }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Record()
    {
        string output = Environment.GetEnvironmentVariable("ASSET_SETTINGS_PROVIDER_OUT");
        if (string.IsNullOrEmpty(output)) return;
        var rows = new List<string>();
        void Add(string key, object value) =>
            rows.Add(JsonUtility.ToJson(new Row { k = key, v = value?.ToString() ?? "null" }));
        void Read(string key, Action action)
        {
            try { action(); Add(key, "ok"); }
            catch (Exception e) { Add(key, e.GetType().Name); }
        }
        var target = ScriptableObject.CreateInstance<ProviderSettingsAsset>();
        target.name = "settings";
        var events = ProviderSettingsEditor.Events;
        int creates = 0;
        var keywords = new List<string> { "one", "two", "one" };
        var provider = new AssetSettingsProvider("Project/Section\\Settings",
            new Func<Editor>(() => { creates++; events.Add("create"); return Editor.CreateEditor(target); }), keywords);
        keywords.Clear();
        Add("ctor.path", provider.settingsPath);
        Add("ctor.scope", provider.scope);
        Add("ctor.label", provider.label);
        Add("ctor.keywords", string.Join(",", provider.keywords.OrderBy(value => value)));
        Add("ctor.lazy", creates + "|" + (provider.settingsEditor == null));
        var root = new VisualElement();
        provider.activateHandler = (search, element) =>
            events.Add($"activate:{search}:{ReferenceEquals(root, element)}:{provider.settingsEditor.target.name}");
        provider.deactivateHandler = () => events.Add("deactivate:" + (provider.settingsEditor is null));
        provider.OnActivate("first", root);
        var old = provider.settingsEditor;
        Add("enable.firstTarget", ReferenceEquals(old.target, target));
        provider.OnActivate("second", root);
        Add("enable.replaced", (old == null) + "|" + (provider.settingsEditor != null) + "|" + creates);
        var held = provider.settingsEditor;
        provider.OnDeactivate();
        provider.OnDeactivate();
        Add("disable.destroyed", (held == null) + "|" + (provider.settingsEditor is null));
        Add("lifecycle.trace", string.Join(",", events));
        Add("disable.targetSurvived", target != null);
        var failingProvider = new AssetSettingsProvider("Project/Failure",
            new Func<Editor>(() => throw new InvalidOperationException("settings factory failed")));
        bool handled = false;
        failingProvider.activateHandler = (_, _) => handled = true;
        Read("enable.failure", () => failingProvider.OnActivate("", root));
        Add("enable.failureState", $"{failingProvider.settingsEditor == null}|{handled}");
        failingProvider.OnDeactivate();
        Add("service.registered", SettingsService.Exists("Project/Probe Asset Settings"));

        int getters = 0;
        var fromGetter = new AssetSettingsProvider("Project/Getter",
            new Func<Object>(() => { getters++; return target; }));
        Add("getter.lazy", getters);
        fromGetter.OnActivate("", root);
        Add("getter.target", getters + "|" + ReferenceEquals(fromGetter.settingsEditor.target, target));
        fromGetter.OnDeactivate();
        var empty = new AssetSettingsProvider("Project/Empty", (Func<Editor>)null);
        Read("null.creator", () => empty.OnActivate("", root));
        Add("null.creatorEmpty", empty.settingsEditor == null);
        AssetSettingsProvider nullGetter = null;
        Read("null.getter.construct", () => nullGetter = new AssetSettingsProvider("Project/Null", (Func<Object>)null));
        Read("null.getter", () => nullGetter.OnActivate("", root));
        Read("null.path", () => new AssetSettingsProvider(null, (Func<Editor>)null));

        void ReadTarget(string name, AssetSettingsProvider p)
        {
            Add(name + ".initial", p.settingsEditor == null);
            Read(name + ".activate", () => p.OnActivate("", root));
            var editor = p.settingsEditor;
            Add(name + ".targets", editor == null ? "" : string.Join(",", editor.targets.Select(x => x.name).OrderBy(x => x)));
            p.OnDeactivate();
        }
        ReadTarget("factories.object", AssetSettingsProvider.CreateProviderFromObject("Project/Object", target));
        ReadTarget("factories.nullObject", AssetSettingsProvider.CreateProviderFromObject("Project/Null object", null));
        ReadTarget("factories.missingAsset", AssetSettingsProvider.CreateProviderFromAssetPath("Project/Missing Asset", "Assets/Missing.asset"));
        ReadTarget("factories.missingResource", AssetSettingsProvider.CreateProviderFromResourcePath("Project/Missing resource", "Missing"));
        const string assetPath = "Assets/Resources/ProviderSettings.asset";
        var pendingAsset = AssetSettingsProvider.CreateProviderFromAssetPath("Project/Asset", assetPath);
        var pendingResource = AssetSettingsProvider.CreateProviderFromResourcePath("Project/Resource", "ProviderSettings");
        AssetDatabase.CreateFolder("Assets", "Resources");
        AssetDatabase.CreateAsset(target, assetPath);
        var child = ScriptableObject.CreateInstance<ProviderSettingsAsset>();
        child.name = "extra";
        AssetDatabase.AddObjectToAsset(child, target);
        AssetDatabase.SaveAssets();
        AssetDatabase.ImportAsset(assetPath, ImportAssetOptions.ForceSynchronousImport);
        ReadTarget("factories.asset", pendingAsset);
        ReadTarget("factories.resource", pendingResource);

        Directory.CreateDirectory(output);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
