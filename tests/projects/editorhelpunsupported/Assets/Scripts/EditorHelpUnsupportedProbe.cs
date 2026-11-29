using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

[HelpURL("https://example.com/custom-help")]
public class HelpUrlScript : MonoBehaviour { }

[HelpURL("ManualTopicWithoutScheme")]
public class HelpTopicScript : MonoBehaviour { }

public class PlainHelpScript : MonoBehaviour { }

public class PlainHelpSO : ScriptableObject { }

public class DerivedRenderPipelineAsset : UnityEngine.Rendering.RenderPipelineAsset
{
    protected override UnityEngine.Rendering.RenderPipeline CreatePipeline() => null;
}

public class DerivedStyleSheet : UnityEngine.UIElements.StyleSheet { }

public class DestroyCheckSO : ScriptableObject
{
    public bool InOnDisable;
    public bool InOnDestroy;
    void OnDisable() => InOnDisable = Unsupported.IsDestroyScriptableObject(this);
    void OnDestroy() => InOnDestroy = Unsupported.IsDestroyScriptableObject(this);
}

public class OuterHelpClass
{
    public class InnerHelpClass
    {
        public class DeepHelpClass { }
    }
}

namespace UnityEngine.UI
{
    public class Image : MonoBehaviour { }
    public class DerivedImage : Image { }
}

namespace UnityEngine.Timeline
{
    public class SignalAsset : ScriptableObject { }
    public class DerivedSignal : SignalAsset { }
}

/// <summary>
/// Records UnityEditor.Help, UnityEditor.Unsupported non-GUI helpers, and
/// UnityEditor.AssetPreview.GetMiniTypeThumbnail against the Unity 6000.0.71f1 Editor.
/// </summary>
public static class EditorHelpUnsupportedProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORHELPUNSUPPORTED_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("fatal", e.GetType().Name + ": " + e.Message); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordHelp();
        RecordUnsupported();
        RecordAssetPreview();
    }

    static void RecordHelp()
    {
        var go = new GameObject("HelpTarget");
        var cam = go.AddComponent<Camera>();
        var helpUrlComp = go.AddComponent<HelpUrlScript>();
        var helpTopicComp = go.AddComponent<HelpTopicScript>();
        var plainComp = go.AddComponent<PlainHelpScript>();
        var plainSo = ScriptableObject.CreateInstance<PlainHelpSO>();
        var folder = AssetDatabase.LoadAssetAtPath<UnityEngine.Object>("Assets/Scripts");
        var txt = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/SampleText.txt");
        var scriptAsset = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Scripts/EditorHelpUnsupportedProbe.cs");

        var hasHelp2 = typeof(Help).GetMethod("HasHelpForObject", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(UnityEngine.Object), typeof(bool) }, null);
        var getUrl2 = typeof(Help).GetMethod("GetHelpURLForObject", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(UnityEngine.Object), typeof(bool) }, null);
        var getNice1 = typeof(Help).GetMethod("GetNiceHelpNameForObject", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(UnityEngine.Object) }, null);
        var getNice2 = typeof(Help).GetMethod("GetNiceHelpNameForObject", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(UnityEngine.Object), typeof(bool) }, null);
        var fileNameForObj = typeof(Help).GetMethod("HelpFileNameForObject", BindingFlags.Static | BindingFlags.NonPublic);
        var findNamed = typeof(Help).GetMethod("FindHelpNamed", BindingFlags.Static | BindingFlags.NonPublic);
        var translateUri = typeof(Help).GetMethod("TranslateURIForRedirection", BindingFlags.Static | BindingFlags.NonPublic);
        var getRelNotes = typeof(Help).GetMethod("GetReleaseNotesUrl", BindingFlags.Static | BindingFlags.NonPublic);
        var clearCache = typeof(Help).GetMethod("ClearCache", BindingFlags.Static | BindingFlags.NonPublic);
        var baseUrlProp = typeof(Help).GetProperty("baseDocumentationUrl", BindingFlags.Static | BindingFlags.NonPublic);
        var serverProp = typeof(Help).GetProperty("docRedirectionServer", BindingFlags.Static | BindingFlags.NonPublic);

        try
        {
            Row("help.server.init", serverProp.GetValue(null));
            Row("help.baseUrl.init", baseUrlProp.GetValue(null));

            var objs = new (string tag, UnityEngine.Object obj)[]
            {
                ("null", null),
                ("go", go),
                ("transform", go.transform),
                ("camera", cam),
                ("helpurl", helpUrlComp),
                ("helptopic", helpTopicComp),
                ("plain_mb", plainComp),
                ("plain_so", plainSo),
                ("folder", folder),
                ("textasset", txt),
                ("monoscript", scriptAsset),
            };
            foreach (var (tag, o) in objs)
            {
                Row("help.has1." + tag, Help.HasHelpForObject(o));
                Row("help.has2_false." + tag, hasHelp2.Invoke(null, new object[] { o, false }));
                Row("help.url1." + tag, Help.GetHelpURLForObject(o));
                Row("help.url2_false." + tag, getUrl2.Invoke(null, new object[] { o, false }));
                if (o != null)
                {
                    Row("help.fname." + tag, fileNameForObj.Invoke(null, new object[] { o }));
                    Row("help.nice1." + tag, getNice1.Invoke(null, new object[] { o }));
                    Row("help.nice2_false." + tag, getNice2.Invoke(null, new object[] { o, false }));
                }
            }

            Row("help.find.http", findNamed.Invoke(null, new object[] { "https://example.com/a" }));
            Row("help.find.topic", findNamed.Invoke(null, new object[] { "class-Transform" }));
            Row("help.find.unity_uri", findNamed.Invoke(null, new object[] { "file:///unity/ScriptReference/MonoBehaviour.html" }));
            Row("help.find.manual_idx", findNamed.Invoke(null, new object[] { "file:///unity/Manual/index.html" }));
            Row("help.find.api_idx", findNamed.Invoke(null, new object[] { "file:///unity/ScriptReference/index.html" }));
            Row("help.translate.manual", translateUri.Invoke(null, new object[] { baseUrlProp.GetValue(null) + "/Manual/index.html" }));
            Row("help.translate.api", translateUri.Invoke(null, new object[] { baseUrlProp.GetValue(null) + "/ScriptReference/index.html" }));
            Row("help.translate.other", translateUri.Invoke(null, new object[] { "https://example.com/x" }));

            Row("help.relnotes.final", getRelNotes.Invoke(null, new object[] { "6000.0.71", "6000.0.71f1" }));
            Row("help.relnotes.alpha", getRelNotes.Invoke(null, new object[] { "6000.1.0", "6000.1.0a5.1234" }));
            Row("help.relnotes.beta", getRelNotes.Invoke(null, new object[] { "6000.1.0", "6000.1.0b2.99" }));
            Row("help.relnotes.beta_plain", getRelNotes.Invoke(null, new object[] { "6000.1.0", "6000.1.0b2" }));

            clearCache.Invoke(null, null);
            Row("help.clearCache.ok", true);
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(plainSo);
            UnityEngine.Object.DestroyImmediate(go);
        }
    }

    static void RecordUnsupported()
    {
        Row("unsup.isSource0", Unsupported.IsSourceBuild());
        Row("unsup.isSourceT", Unsupported.IsSourceBuild(true));
        Row("unsup.isSourceF", Unsupported.IsSourceBuild(false));
        Row("unsup.isBleeding", Unsupported.IsBleedingEdgeBuild());
        Row("unsup.isRelease", Unsupported.IsNativeCodeBuiltInReleaseMode());

        var savedReg = Unsupported.IsRegistryValidationDisabled;
        Unsupported.IsRegistryValidationDisabled = true;
        Row("unsup.regVal.after_set_true", Unsupported.IsRegistryValidationDisabled);
        Unsupported.IsRegistryValidationDisabled = savedReg;

        var so = ScriptableObject.CreateInstance<DestroyCheckSO>();
        Row("unsup.isDestroySO.live", Unsupported.IsDestroyScriptableObject(so));
        UnityEngine.Object.DestroyImmediate(so);
        Row("unsup.isDestroySO.onDisable", so.InOnDisable);
        Row("unsup.isDestroySO.onDestroy", so.InOnDestroy);

        var rs1 = Unsupported.GetRenderSettings();
        var rs2 = Unsupported.GetRenderSettings();
        Row("unsup.renderSettings.type", rs1 == null ? "<null>" : rs1.GetType().Name);
        Row("unsup.renderSettings.name", rs1 == null ? "<null>" : rs1.name);
        Row("unsup.renderSettings.hideFlags", rs1 == null ? "<null>" : rs1.hideFlags.ToString());
        Row("unsup.renderSettings.isPersistent", rs1 != null && EditorUtility.IsPersistent(rs1));
        Row("unsup.renderSettings.refEq", ReferenceEquals(rs1, rs2));

        foreach (var (tag, name) in new (string, string)[]
        {
            ("null", null),
            ("empty", ""),
            ("transform", "UnityEngine.Transform"),
            ("editor", "UnityEditor.Editor"),
            ("script", "PlainHelpScript"),
            ("system", "System.Int32"),
            ("nested_slash", "OuterHelpClass/InnerHelpClass"),
            ("nested_plus", "OuterHelpClass+InnerHelpClass"),
            ("nested_deep", "OuterHelpClass/InnerHelpClass/DeepHelpClass"),
            ("asm_qual", "UnityEngine.Transform, UnityEngine.CoreModule"),
            ("unknown", "No.Such.Type.Anywhere"),
        })
        {
            var t = Unsupported.GetTypeFromFullName(name);
            Row("unsup.type." + tag, t == null ? "<null>" : t.FullName);
        }

        var makeNice = typeof(Unsupported).GetMethod("MakeNiceVector3", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (var (tag, v) in new (string, Vector3)[]
        {
            ("zero", Vector3.zero),
            ("neg_zero", new Vector3(-0f, -0f, -0f)),
            ("exact", new Vector3(1f, -2.5f, 3.25f)),
            ("tiny_err", new Vector3(1.0000001f, 0.30000001f, 89.99999f)),
            ("small", new Vector3(1e-7f, -1e-6f, 1e-4f)),
            ("thresh", new Vector3(1e-5f, 5e-5f, 9.9e-5f)),
            ("near_int", new Vector3(1.00001f, 1.0001f, 1.500001f)),
            ("near_big", new Vector3(89.9999f, 89.9995f, 1000.0001f)),
            ("frac", new Vector3(0.12345678f, 12.345678f, 1234.5678f)),
            ("large", new Vector3(123456.78f, -9999.999f, 0.9999999f)),
            ("special", new Vector3(float.NaN, float.PositiveInfinity, float.NegativeInfinity)),
        })
        {
            var res = (Vector3)makeNice.Invoke(null, new object[] { v });
            Row("unsup.nice3." + tag, FmtRaw(res));
        }

        // Hidden files
        var dirTmp = "Assets/TmpHiddenProbeDir";
        Directory.CreateDirectory(dirTmp);
        var normalFile = Path.Combine(dirTmp, "normal.txt");
        var dotFile = Path.Combine(dirTmp, ".dotfile");
        var tildeFile = Path.Combine(dirTmp, "backup.txt~");
        File.WriteAllText(normalFile, "a");
        File.WriteAllText(dotFile, "b");
        File.WriteAllText(tildeFile, "c");
        try
        {
            Row("unsup.hidden.normal", Unsupported.IsHiddenFile(normalFile));
            Row("unsup.hidden.dot", Unsupported.IsHiddenFile(dotFile));
            Row("unsup.hidden.tilde", Unsupported.IsHiddenFile(tildeFile));
            Row("unsup.hidden.meta", Unsupported.IsHiddenFile("Assets/SampleText.txt.meta"));
            Row("unsup.hidden.missing", Unsupported.IsHiddenFile("Assets/NoSuchFileXYZ.txt"));
            Row("unsup.hidden.missing_dot", Unsupported.IsHiddenFile("Assets/.nosuchdot"));
            Row("unsup.hidden.empty", Unsupported.IsHiddenFile(""));
            Row("unsup.hidden.null", CatchTypeOnly(() => Unsupported.IsHiddenFile(null)));

            bool osFlagMatches = true;
            if (Application.platform == RuntimePlatform.OSXEditor)
            {
                var flagHiddenFile = Path.Combine(dirTmp, "flag_hidden.txt");
                File.WriteAllText(flagHiddenFile, "h");
                var psi = new System.Diagnostics.ProcessStartInfo("/usr/bin/chflags")
                {
                    UseShellExecute = false,
                };
                psi.ArgumentList.Add("hidden");
                psi.ArgumentList.Add(flagHiddenFile);
                using (var proc = System.Diagnostics.Process.Start(psi))
                    proc.WaitForExit();
                osFlagMatches = Unsupported.IsHiddenFile(flagHiddenFile)
                    && Unsupported.IsHiddenFile(Path.GetFullPath(flagHiddenFile))
                    && !Unsupported.IsHiddenFile(normalFile);
            }
            Row("unsup.hidden.os_flag_matches", osFlagMatches);
        }
        finally
        {
            if (Directory.Exists(dirTmp)) Directory.Delete(dirTmp, true);
        }

        // Local file identifier
        var txt = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/SampleText.txt");
        var rtGo = new GameObject("NonPersistentGO");
        try
        {
            Row("unsup.localid.null", CatchTypeOnly(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(null)));
            Row("unsup.localid.rt", Catch(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(rtGo)));
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(txt, out _, out long expectedId);
            var gotUlong = Unsupported.GetLocalIdentifierInFileForPersistentObject(txt);
            Row("unsup.localid.txt_matches", gotUlong == (ulong)expectedId && gotUlong != 0);
#pragma warning disable 618
            Row("unsup.localid_int.txt_matches", Unsupported.GetLocalIdentifierInFile(txt.GetInstanceID()) == (int)expectedId);
            Row("unsup.localid_int.rt", Unsupported.GetLocalIdentifierInFile(rtGo.GetInstanceID()));
            Row("unsup.localid_int.zero", Unsupported.GetLocalIdentifierInFile(0));
#pragma warning restore 618
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(rtGo);
        }

        // RenderSettings / QualitySettings temporary toggles
        var savedFog = RenderSettings.fog;
        var savedDist = QualitySettings.shadowDistance;
        try
        {
            Unsupported.SetRenderSettingsUseFogNoDirty(!savedFog);
            Row("unsup.fog_toggled", RenderSettings.fog == !savedFog);
            Unsupported.SetRenderSettingsUseFogNoDirty(savedFog);
            Row("unsup.fog_restored", RenderSettings.fog == savedFog);

            Unsupported.SetQualitySettingsShadowDistanceTemporarily(123.5f);
            Row("unsup.shadow_dist_set", QualitySettings.shadowDistance);
            Unsupported.SetQualitySettingsShadowDistanceTemporarily(savedDist);
            Row("unsup.shadow_dist_restored", QualitySettings.shadowDistance == savedDist);
        }
        finally
        {
            Unsupported.SetRenderSettingsUseFogNoDirty(savedFog);
            Unsupported.SetQualitySettingsShadowDistanceTemporarily(savedDist);
        }

        // ResolveSymlinks on ordinary paths
        Row("unsup.symlink.normal", Unsupported.ResolveSymlinks("Assets/SampleText.txt"));
        Row("unsup.symlink.empty", Unsupported.ResolveSymlinks(""));
    }

    static void RecordAssetPreview()
    {
        foreach (var (tag, t) in new (string, Type)[]
        {
            ("null", null),
            ("go", typeof(GameObject)),
            ("transform", typeof(Transform)),
            ("camera", typeof(Camera)),
            ("tex2d", typeof(Texture2D)),
            ("obj", typeof(UnityEngine.Object)),
            ("comp", typeof(Component)),
            ("beh", typeof(Behaviour)),
            ("so", typeof(ScriptableObject)),
            ("guiskin", typeof(GUISkin)),
            ("uidocument", typeof(UnityEngine.UIElements.UIDocument)),
            ("stylesheet", typeof(UnityEngine.UIElements.StyleSheet)),
            ("themestylesheet", typeof(UnityEngine.UIElements.ThemeStyleSheet)),
            ("derived_stylesheet", typeof(DerivedStyleSheet)),
            ("vta", typeof(UnityEngine.UIElements.VisualTreeAsset)),
            ("panelsettings", typeof(UnityEngine.UIElements.PanelSettings)),
            ("buildprofile", typeof(UnityEditor.Build.Profile.BuildProfile)),
            ("scriptablewizard", typeof(ScriptableWizard)),
            ("rpasset", typeof(UnityEngine.Rendering.RenderPipelineAsset)),
            ("derived_rpasset", typeof(DerivedRenderPipelineAsset)),
            ("material", typeof(Material)),
            ("audioclip", typeof(AudioClip)),
            ("default_asset", typeof(DefaultAsset)),
            ("monoscript", typeof(MonoScript)),
            ("mb", typeof(MonoBehaviour)),
            ("script_mb", typeof(PlainHelpScript)),
            ("script_so", typeof(PlainHelpSO)),
            ("ns_image", typeof(UnityEngine.UI.Image)),
            ("ns_derived_image", typeof(UnityEngine.UI.DerivedImage)),
            ("ns_signal", typeof(UnityEngine.Timeline.SignalAsset)),
            ("ns_derived_signal", typeof(UnityEngine.Timeline.DerivedSignal)),
            ("int", typeof(int)),
        })
        {
            var tex = AssetPreview.GetMiniTypeThumbnail(t);
            Row("ap.miniType." + tag, tex == null ? "<null>" : tex.name);
        }

        var fromType = typeof(AssetPreview).GetMethod("GetMiniTypeThumbnailFromType", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (var (tag, t) in new (string, Type)[]
        {
            ("null", null),
            ("camera", typeof(Camera)),
            ("ns_image", typeof(UnityEngine.UI.Image)),
            ("ns_signal", typeof(UnityEngine.Timeline.SignalAsset)),
            ("int", typeof(int)),
        })
        {
            var tex = (Texture2D)fromType.Invoke(null, new object[] { t });
            Row("ap.miniFromType." + tag, tex == null ? "<null>" : tex.name);
        }
    }

    static string CatchTypeOnly(Func<object> fn)
    {
        try { var v = fn(); return "ok:" + (v == null ? "<null>" : v.ToString()); }
        catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception e) { return "ex:" + e.GetType().Name; }
    }

    static string Catch(Func<object> fn)
    {
        try { var v = fn(); return "ok:" + (v == null ? "<null>" : v.ToString()); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ex:" + e.GetType().Name + ":" + e.Message.Replace("\r\n", "\n"); }
        catch (Exception e) { return "ex:" + e.GetType().Name + ":" + e.Message.Replace("\r\n", "\n"); }
    }

    static string FmtRaw(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R},{2:R})", v.x, v.y, v.z);

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"")
            .Append(Escape(value?.ToString() ?? "<null>")).Append("\"}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r");
}
