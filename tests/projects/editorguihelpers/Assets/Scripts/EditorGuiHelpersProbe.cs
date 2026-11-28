using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using Unity.Properties;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;

public sealed class ProbeTestShaderGUI : ShaderGUI
{
    public static MaterialProperty CallFind(string name, MaterialProperty[] props) => FindProperty(name, props);
    public static MaterialProperty CallFind(string name, MaterialProperty[] props, bool mandatory) => FindProperty(name, props, mandatory);
}

public abstract class ProbeAbstractShaderGUI : ShaderGUI { }

public sealed class ProbeCullingModel
{
    [CreateProperty]
    public bool flag;
}

/// <summary>
/// Records Unity 6000.0.71f1 Editor Play-mode behaviour of non-visual Editor GUI helpers:
/// ShaderGUI / ShaderGUIUtility, L10n GUIContent helpers, EditorGUIUtility icon/content/
/// LightenTexture/EditorLockTracker, SplitterState / SplitterGUILayout,
/// EditorGUIExt.FromToRect, and IMGUIContainer.cullingEnabled.
/// </summary>
public sealed class EditorGuiHelpersProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    int m_Phase;
    RenderTexture m_PanelRt;
    object m_HState, m_VState;
    MethodInfo m_BeginH, m_EndH, m_BeginV, m_EndV;
    Type m_SplitterType;
    readonly List<object> m_GuiAnswers = new List<object>();

    const BindingFlags AnyStatic = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    const BindingFlags AnyInst = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("EDITOR_GUI_HELPERS_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("EditorGuiHelpersProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<EditorGuiHelpersProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.InitSplitterReflection();
        probe.RecordOutsideGui();
    }

    void InitSplitterReflection()
    {
        m_SplitterType = typeof(EditorGUI).Assembly.GetType("UnityEditor.SplitterState");
        var layoutType = typeof(EditorGUI).Assembly.GetType("UnityEditor.SplitterGUILayout");
        m_BeginH = layoutType.GetMethod("BeginHorizontalSplit", AnyStatic, null, new[] { m_SplitterType, typeof(GUILayoutOption[]) }, null);
        m_EndH = layoutType.GetMethod("EndHorizontalSplit", AnyStatic);
        m_BeginV = layoutType.GetMethod("BeginVerticalSplit", AnyStatic, null, new[] { m_SplitterType, typeof(GUILayoutOption[]) }, null);
        m_EndV = layoutType.GetMethod("EndVerticalSplit", AnyStatic);
        m_HState = Activator.CreateInstance(m_SplitterType, new object[] { new float[] { 0.4f, 0.6f }, new int[] { 40, 40 }, null });
        m_VState = Activator.CreateInstance(m_SplitterType, new object[] { new float[] { 0.3f, 0.7f }, new int[] { 20, 20 }, null });
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;
        m_PanelRt = new RenderTexture(320, 180, 24, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var root = doc.rootVisualElement;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        root.Add(container);
        yield return null;
        yield return null;

        void SendTrigger()
        {
            var down = new Event { type = EventType.MouseDown, mousePosition = new Vector2(80, 50), button = 0, clickCount = 1 };
            using (var evt = MouseDownEvent.GetPooled(down))
            {
                evt.target = container;
                container.SendEvent(evt);
            }
        }

        // Phase 0: MouseDown at x=80 (40% of 200) hits horizontal splitter handle.
        m_Phase = 0;
        SendTrigger();
        yield return null;
        // Phase 1: MouseDrag to x=110 (+30).
        m_Phase = 1;
        SendTrigger();
        yield return null;
        // Phase 2: MouseUp at x=110 commits RealToRelativeSizes.
        m_Phase = 2;
        SendTrigger();
        yield return null;
        // Phase 3: Vertical split layout & child rects.
        m_Phase = 3;
        SendTrigger();
        yield return null;

        // IMGUIContainer.cullingEnabled ToSource DataBinding & same-value no-op check.
        var model = new ProbeCullingModel();
        container.dataSource = model;
        container.SetBinding(nameof(IMGUIContainer.cullingEnabled), new DataBinding
        {
            dataSourcePath = new PropertyPath(nameof(ProbeCullingModel.flag)),
            bindingMode = BindingMode.ToSource,
            updateTrigger = BindingUpdateTrigger.OnSourceChanged,
        });
        bool initVal = container.cullingEnabled;
        yield return null;
        container.cullingEnabled = true;
        yield return null;
        bool modelAfterTrue = model.flag;
        bool afterTrue = container.cullingEnabled;
        model.flag = false;
        container.cullingEnabled = true; // same value: should not notify
        yield return null;
        bool modelAfterSame = model.flag;
        model.flag = true;
        container.cullingEnabled = false;
        yield return null;
        bool modelAfterFalse = model.flag;
        Put("imguiContainer/culling", initVal, afterTrue, container.cullingEnabled, modelAfterTrue, modelAfterSame, modelAfterFalse);
        Finish();
    }

    void Finish()
    {
        m_Done = true;
        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    void Put(string key, params object[] values) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(values)).Append("}\n");

    static object Try(Func<object> read)
    {
        try { return read(); }
        catch (TargetInvocationException ex) { return FormatException(ex.InnerException); }
        catch (Exception ex) { return FormatException(ex); }
    }

    static string FormatException(Exception ex) =>
        ex is ArgumentException
            ? "throws ArgumentException: " + ex.Message
            : "throws " + ex.GetType().Name;

    static object[] R(Rect r) => new object[] { r.x, r.y, r.width, r.height };
    static object[] ContentVal(GUIContent c) => c == null
        ? null
        : new object[] { c.text, c.tooltip, c.image != null, c.image != null ? c.image.name : null };

    void RecordOutsideGui()
    {
        RecordShaderGui();
        RecordL10nAndIcons();
        RecordFromToRect();
        RecordLockTracker();
        RecordSplitterState();
    }

    void RecordShaderGui()
    {
        var sh1 = Shader.Find("Standard") ?? Shader.Find("Hidden/InternalErrorShader");
        var sh2 = Shader.Find("Unlit/Color") ?? Shader.Find("Sprites/Default") ?? sh1;
        var mat = new Material(sh1);
        var props = MaterialEditor.GetMaterialProperties(new UnityEngine.Object[] { mat });
        var firstProp = props.Length > 0 ? props[0] : null;
        var withNull = firstProp != null ? new[] { null, firstProp, null } : new MaterialProperty[] { null, null };

        var gui = new ProbeTestShaderGUI();
        var found = firstProp != null ? ProbeTestShaderGUI.CallFind(firstProp.name, withNull) : null;
        var optMissing = ProbeTestShaderGUI.CallFind("_DefinitelyMissingProp", withNull, false);
        var mandMissing = Try(() => ProbeTestShaderGUI.CallFind("_DefinitelyMissingProp", withNull));
        var mandExplicit = Try(() => ProbeTestShaderGUI.CallFind("_DefinitelyMissingProp", withNull, true));
        var nullArr = Try(() => ProbeTestShaderGUI.CallFind("_X", null, false));

        gui.OnClosed(mat);
        gui.AssignNewShaderToMaterial(mat, sh1, sh2);
        bool shaderSwitched = mat.shader == sh2;

        var utilType = typeof(ShaderGUI).Assembly.GetType("UnityEditor.ShaderGUIUtility");
        var createFn = utilType?.GetMethod("CreateShaderGUI", AnyStatic);
        var created = createFn?.Invoke(null, new object[] { nameof(ProbeTestShaderGUI) });
        var createdAbstract = Try(() => createFn?.Invoke(null, new object[] { nameof(ProbeAbstractShaderGUI) }));
        var createdNull = createFn?.Invoke(null, new object[] { null });
        var createdEmpty = createFn?.Invoke(null, new object[] { "" });
        var createdMissing = createFn?.Invoke(null, new object[] { "NoSuchShaderGUI_XYZ" });

        Put("shaderGui",
            firstProp != null && ReferenceEquals(found, firstProp),
            optMissing == null,
            mandMissing,
            mandExplicit,
            nullArr,
            shaderSwitched,
            created != null ? created.GetType().Name : "null",
            createdAbstract,
            createdNull == null,
            createdEmpty == null,
            createdMissing == null);

        UnityEngine.Object.DestroyImmediate(mat);
    }

    void RecordL10nAndIcons()
    {
        var tex = new Texture2D(4, 4) { name = "ProbeTex" };
        var loadIconFn = typeof(EditorGUIUtility).GetMethod("LoadIcon", AnyStatic, null, new[] { typeof(string) }, null);
        var loadReqFn = typeof(EditorGUIUtility).GetMethod("LoadIconRequired", AnyStatic, null, new[] { typeof(string) }, null);
        var findTexTypeFn = typeof(EditorGUIUtility).GetMethod("FindTexture", AnyStatic, null, new[] { typeof(Type) }, null);
        var trIconLightenFn = typeof(EditorGUIUtility).GetMethod("TrIconContent", AnyStatic, null, new[] { typeof(string), typeof(string), typeof(bool) }, null);
        var trIconGenericFn = typeof(EditorGUIUtility).GetMethods(AnyStatic)
            .FirstOrDefault(m => m.Name == "TrIconContent" && m.IsGenericMethodDefinition);
        var locDbType = typeof(EditorGUI).Assembly.GetType("UnityEditor.LocalizationDatabase");
        var enableLocProp = locDbType?.GetProperty("enableEditorLocalization", AnyStatic);

        var errLogs = new List<string>();
        Application.LogCallback cap = (msg, _, t) => { if (t == LogType.Error) errLogs.Add(msg); };
        Application.logMessageReceived += cap;
        bool origLoc = enableLocProp != null && (bool)enableLocProp.GetValue(null);
        try
        {
            var iconOk = (Texture2D)loadIconFn.Invoke(null, new object[] { "Transform Icon" });
            var iconReadable = (Texture2D)loadIconFn.Invoke(null, new object[] { "SyncSearch On" });
            var iconEdDef = (Texture2D)loadIconFn.Invoke(null, new object[] { "ProbeEdIcon" });
            var iconProj = (Texture2D)loadIconFn.Invoke(null, new object[] { "Assets/Icons/ProbeProjIcon.png" });
            var iconSubDark = (Texture2D)loadIconFn.Invoke(null, new object[] { "Assets/Icons/ProbeSubIcon.png" });
            var iconMiss = (Texture2D)loadIconFn.Invoke(null, new object[] { "__NoSuchIcon_Probe__" });
            int errAfterLoadIcon = errLogs.Count;
            var iconReqMiss = (Texture2D)loadReqFn.Invoke(null, new object[] { "__NoSuchIcon_ProbeReq__" });
            int errAfterLoadReq = errLogs.Count;
            string reqErrFirstLine = errLogs.Count > 0 ? errLogs[errLogs.Count - 1].Split('\n')[0] : "";
            var iconReqEmpty = (Texture2D)loadReqFn.Invoke(null, new object[] { "" });
            int errAfterLoadReqEmpty = errLogs.Count;
            var iconReqNull = (Texture2D)loadReqFn.Invoke(null, new object[] { null });
            int errAfterLoadReqNull = errLogs.Count;
            var iconContentProj = EditorGUIUtility.IconContent("Assets/Icons/ProbeProjIcon.png", "|ProjTip");
            var iconContentProjRepeat = EditorGUIUtility.IconContent("Assets/Icons/ProbeProjIcon.png");
            var iconContentEmpty = EditorGUIUtility.IconContent("");
            int errAfterIconContentEmpty = errLogs.Count;
            var iconContentEmptyRepeat = EditorGUIUtility.IconContent("");
            int errAfterIconContentEmptyRepeat = errLogs.Count;
            var iconContentNull = Try(() => EditorGUIUtility.IconContent((string)null));
            var iconContentGenericFn = typeof(EditorGUIUtility).GetMethods(AnyStatic)
                .FirstOrDefault(m => m.Name == "IconContent" && m.IsGenericMethodDefinition);
            var iconContentGen = (GUIContent)iconContentGenericFn.MakeGenericMethod(typeof(Transform)).Invoke(null, new object[] { "|GenIconTip" });

            var ftNull = Try(() => findTexTypeFn.Invoke(null, new object[] { null }));
            var ftTransform = (Texture2D)findTexTypeFn.Invoke(null, new object[] { typeof(Transform) });
            var ftTex2D = (Texture2D)findTexTypeFn.Invoke(null, new object[] { typeof(Texture2D) });
            var ftProbe = (Texture2D)findTexTypeFn.Invoke(null, new object[] { typeof(EditorGuiHelpersProbe) });

            var c1a = L10n.TextContent("ProbeLabelA", "TipA");
            var c1b = L10n.TextContent("ProbeLabelA", "TipA");
            var c2 = L10n.TextContent("ProbeLabelB", "TipB", tex);
            var c3 = L10n.TextContent("ProbeLabelC", "TipC", "Transform Icon");
            var c4 = L10n.TextContent("ProbeLabelD", tex);

            var wi1 = L10n.TextContentWithIcon("WI1", tex);
            var wi2 = L10n.TextContentWithIcon("WI2", "Transform Icon");
            var wi2Pipe = L10n.TextContentWithIcon("Label|Tip", "Transform Icon");
            var wi2Spaced = L10n.TextContentWithIcon(" Spaced | Tip2 ", "Transform Icon");
            var wi3 = L10n.TextContentWithIcon("WI3", "Tip3", "Transform Icon");
            var wi4 = L10n.TextContentWithIcon("WI4", "Tip4", tex);
            var wi5 = L10n.TextContentWithIcon("WI5", "Tip5", MessageType.Warning);
            var wi6 = L10n.TextContentWithIcon("WI6", MessageType.Error);
            var wi7 = L10n.TextContentWithIcon("WI7", MessageType.None);
            var ewi1 = EditorGUIUtility.TrTextContentWithIcon("EWI1", "ETip1", MessageType.Info);
            var ewi2 = EditorGUIUtility.TrTextContentWithIcon("EWI2", MessageType.Warning);

            var ic1a = L10n.IconContent("Transform Icon", "IconTip");
            var ic1b = L10n.IconContent("Transform Icon", "IconTip");
            var ic2 = L10n.IconContent(tex, "TexTip");
            var ic3 = L10n.IconContent(tex, null);
            var icLightThrow = Try(() => trIconLightenFn.Invoke(null, new object[] { "Transform Icon", "LightTip", true }));
            var icLightFalse = (GUIContent)trIconLightenFn.Invoke(null, new object[] { "Transform Icon", "LightTipFalse", false });
            var lightenFn = typeof(EditorGUIUtility).GetMethod("LightenTexture", AnyStatic, null, new[] { typeof(Texture2D) }, null);
            var lightenedBuiltIn = iconReadable != null ? Try(() => ((Texture2D)lightenFn.Invoke(null, new object[] { iconReadable })) != null) : "null";
            tex.SetPixel(0, 0, new Color(0.8f, 0.2f, 0.1f, 0.5f));
            tex.Apply();
            var lightened = (Texture2D)lightenFn.Invoke(null, new object[] { tex });
            var lightPixel = lightened != null ? new object[] { lightened.GetPixel(0, 0).r, lightened.GetPixel(0, 0).g, lightened.GetPixel(0, 0).b, lightened.GetPixel(0, 0).a } : null;
            var icGen = (GUIContent)trIconGenericFn.MakeGenericMethod(typeof(Transform)).Invoke(null, new object[] { "GenTip" });

            var tmp1 = L10n.TempContent("TempOne");
            string tmp1Text = tmp1.text;
            var tmp2 = L10n.TempContent("TempTwo");
            bool tmpReused = ReferenceEquals(tmp1, tmp2);
            var tmpArr1 = L10n.TempContent(new[] { "A", "B" });
            enableLocProp?.SetValue(null, false);
            var tmpArr2Off = L10n.TempContent(new[] { "X", "Y" }, new[] { "TX", "TY" });
            var locAsmOff = LocalizedProbeCaller.Record();
            enableLocProp?.SetValue(null, true);
            var tmpArr2On = L10n.TempContent(new[] { "X", "Y" }, new[] { "TX", "TY" });
            var locAsmOn = LocalizedProbeCaller.Record();
            var trArr2 = EditorGUIUtility.TrTempContent(new[] { "X", "Y" }, new[] { "TX", "TY" });

            Put("l10n/icons",
                EditorGUIUtility.isProSkin,
                iconOk != null, iconOk != null && iconOk.isReadable,
                iconReadable != null, iconReadable != null && iconReadable.isReadable, lightenedBuiltIn,
                iconEdDef != null ? iconEdDef.name : null,
                iconProj != null ? iconProj.name : null,
                iconSubDark != null ? iconSubDark.name : null,
                ContentVal(iconContentProj), ReferenceEquals(iconContentProj, iconContentProjRepeat),
                iconContentEmpty != null && iconContentEmpty.image == null, errAfterIconContentEmpty,
                ReferenceEquals(iconContentEmpty, iconContentEmptyRepeat), errAfterIconContentEmptyRepeat,
                iconContentNull, ContentVal(iconContentGen),
                iconMiss == null, errAfterLoadIcon,
                iconReqMiss == null, errAfterLoadReq, reqErrFirstLine,
                iconReqEmpty == null, errAfterLoadReqEmpty,
                iconReqNull == null, errAfterLoadReqNull,
                ftNull,
                ftTransform != null ? ftTransform.name : null,
                ftTex2D != null ? ftTex2D.name : null,
                ftProbe != null ? ftProbe.name : null,
                ContentVal(c1a), ReferenceEquals(c1a, c1b),
                ContentVal(c2), ContentVal(c3), ContentVal(c4),
                ContentVal(wi1), ContentVal(wi2), ContentVal(wi2Pipe), ContentVal(wi2Spaced), ContentVal(wi3), ContentVal(wi4),
                ContentVal(wi5), ContentVal(wi6), ContentVal(wi7),
                ContentVal(ewi1), ContentVal(ewi2),
                ContentVal(ic1a), ReferenceEquals(ic1a, ic1b),
                ContentVal(ic2), ContentVal(ic3),
                icLightThrow,
                ContentVal(icLightFalse),
                lightened != null && lightened != tex && lightened.hideFlags == HideFlags.HideAndDontSave,
                lightPixel,
                ContentVal(icGen),
                tmp1Text, tmp2.text, tmpReused,
                tmpArr1.Select(c => (object)ContentVal(c)).ToArray(),
                tmpArr2Off.Select(c => (object)ContentVal(c)).ToArray(),
                tmpArr2On.Select(c => (object)ContentVal(c)).ToArray(),
                locAsmOff,
                locAsmOn,
                trArr2.Select(c => (object)ContentVal(c)).ToArray());
        }
        finally
        {
            enableLocProp?.SetValue(null, origLoc);
            Application.logMessageReceived -= cap;
            UnityEngine.Object.DestroyImmediate(tex);
        }
    }

    void RecordFromToRect()
    {
        var extType = typeof(EditorGUI).Assembly.GetType("UnityEditor.EditorGUIExt");
        var fn = extType.GetMethod("FromToRect", AnyStatic);
        object Call(Vector2 a, Vector2 b) => R((Rect)fn.Invoke(null, new object[] { a, b }));
        Put("fromToRect",
            Call(new Vector2(10, 20), new Vector2(50, 80)),
            Call(new Vector2(50, 80), new Vector2(10, 20)),
            Call(new Vector2(50, 20), new Vector2(10, 80)),
            Call(new Vector2(10, 80), new Vector2(50, 20)),
            Call(new Vector2(10, 20), new Vector2(10, 20)),
            Call(new Vector2(-15, 5), new Vector2(-40, -10)));
    }

    void RecordLockTracker()
    {
        var trackerType = typeof(EditorGUIUtility).GetNestedType("EditorLockTracker", BindingFlags.NonPublic);
        var withActiveType = typeof(EditorGUIUtility).GetNestedType("EditorLockTrackerWithActiveEditorTracker", BindingFlags.NonPublic);

        var t = Activator.CreateInstance(trackerType, true);
        var isLockedProp = trackerType.GetProperty("isLocked", AnyInst);
        var evtField = trackerType.GetField("lockStateChanged", AnyInst);
        var addItemsFn = trackerType.GetMethod("AddItemsToMenu", AnyInst);

        var events = new List<bool>();
        var unityEvt = (UnityEngine.Events.UnityEvent<bool>)evtField.GetValue(t);
        unityEvt.AddListener(v => events.Add(v));

        bool initLocked = (bool)isLockedProp.GetValue(t);
        isLockedProp.SetValue(t, true);
        isLockedProp.SetValue(t, true); // no duplicate event
        isLockedProp.SetValue(t, false);

        var menu1 = new GenericMenu();
        addItemsFn.Invoke(t, new object[] { menu1, false });
        var menu2 = new GenericMenu();
        addItemsFn.Invoke(t, new object[] { menu2, true });

        var wt = Activator.CreateInstance(withActiveType, true);
        var wtIsLocked = withActiveType.GetProperty("isLocked", AnyInst);
        var wtTrackerProp = withActiveType.GetProperty("tracker", AnyInst);
        var wtEvt = (UnityEngine.Events.UnityEvent<bool>)evtField.GetValue(wt);
        var wtEvents = new List<bool>();
        wtEvt.AddListener(v => wtEvents.Add(v));

        var aet = ActiveEditorTracker.sharedTracker;
        bool origSharedLock = aet.isLocked;
        try
        {
            aet.isLocked = false;
            wtTrackerProp.SetValue(wt, aet);
            wtIsLocked.SetValue(wt, true);
            bool aetAfterSetTrue = aet.isLocked;
            aet.isLocked = false;
            bool readAfterAetFlip = (bool)wtIsLocked.GetValue(wt);
            Put("lockTracker",
                initLocked, events.ToArray(),
                menu1.GetItemCount(), menu2.GetItemCount(),
                aetAfterSetTrue, readAfterAetFlip, wtEvents.ToArray());
        }
        finally { aet.isLocked = origSharedLock; }
    }

    static object[] SplitterSnapshot(object s)
    {
        var t = s.GetType();
        return new object[]
        {
            t.GetMethod("IsValid", AnyInst).Invoke(s, null),
            ((float[])t.GetField("relativeSizes", AnyInst).GetValue(s)).Select(x => (object)x).ToArray(),
            ((float[])t.GetField("realSizes", AnyInst).GetValue(s)).Select(x => (object)x).ToArray(),
            ((float[])t.GetField("minSizes", AnyInst).GetValue(s)).Select(x => (object)x).ToArray(),
            ((float[])t.GetField("maxSizes", AnyInst).GetValue(s)).Select(x => (object)x).ToArray(),
            t.GetField("splitSize", AnyInst).GetValue(s),
            t.GetField("currentActiveSplitter", AnyInst).GetValue(s),
        };
    }

    void RecordSplitterState()
    {
        var st = typeof(EditorGUI).Assembly.GetType("UnityEditor.SplitterState");
        var s1 = Activator.CreateInstance(st, new object[] { new float[] { 1f, 3f } });
        var s2 = Activator.CreateInstance(st, new object[] { new int[] { 100, 200, 100 }, new int[] { 30, 40, 30 }, new int[] { 0, 250, 0 } });
        var s3 = Activator.CreateInstance(st, new object[] { new float[] { 0.2f, 0.5f, 0.3f }, new int[] { 50, 50, 50 }, new int[] { 150, 0, 0 }, 8 });
        var sAbs = st.GetMethod("FromAbsolute", AnyStatic).Invoke(null, new object[] { new float[] { 0f, 0f }, null, null });

        var relToReal = st.GetMethod("RelativeToRealSizes", AnyInst);
        var doSplit = st.GetMethod("DoSplitter", AnyInst);
        var realToRel = st.GetMethod("RealToRelativeSizes", AnyInst);

        relToReal.Invoke(s3, new object[] { 300f });
        var afterRelToReal = SplitterSnapshot(s3);

        // Normal drag +25 between pane 0 and pane 1
        doSplit.Invoke(s3, new object[] { 0, 1, 25f });
        var afterDrag = SplitterSnapshot(s3);

        // Clamp against minSize (pane 0 min=50, drag -100)
        doSplit.Invoke(s3, new object[] { 0, 1, -100f });
        var afterMinClamp = SplitterSnapshot(s3);

        // Clamp against maxSize (pane 0 max=150, drag +200)
        doSplit.Invoke(s3, new object[] { 0, 1, 200f });
        var afterMaxClamp = SplitterSnapshot(s3);

        realToRel.Invoke(s3, null);
        var afterRealToRel = SplitterSnapshot(s3);

        // Overflow borrowing when totalSpace < sum of minSizes
        var sSmall = st.GetMethod("FromRelative", AnyStatic, null, new[] { typeof(float[]), typeof(float[]), typeof(float[]) }, null)
            .Invoke(null, new object[] { new float[] { 0.5f, 0.5f }, new float[] { 80f, 80f }, null });
        relToReal.Invoke(sSmall, new object[] { 120f });

        Put("splitter/state",
            SplitterSnapshot(s1),
            SplitterSnapshot(s2),
            SplitterSnapshot(sAbs),
            afterRelToReal,
            afterDrag,
            afterMinClamp,
            afterMaxClamp,
            afterRealToRel,
            SplitterSnapshot(sSmall));
    }

    void RunInsideGui()
    {
        if (m_Done) return;

        if (m_Phase <= 2)
        {
            bool isEventPass = Event.current.type == EventType.MouseDown;
            var real = Event.current;
            Event scripted = null;
            if (isEventPass)
            {
                if (m_Phase == 0)
                    m_GuiAnswers.Add(SplitterSnapshot(m_HState));
                scripted = m_Phase switch
                {
                    0 => new Event { type = EventType.MouseDown, button = 0, clickCount = 1 },
                    1 => new Event { type = EventType.MouseDrag, button = 0 },
                    _ => new Event { type = EventType.MouseUp, button = 0 },
                };
            }

            Rect r0, r1;
            GUILayout.BeginArea(new Rect(0, 0, 200, 100));
            if (isEventPass)
            {
                Event.current = scripted;
                scripted.mousePosition = m_Phase == 0 ? new Vector2(80, 50) : new Vector2(110, 50);
            }
            try
            {
                m_BeginH.Invoke(null, new object[] { m_HState, new GUILayoutOption[] { GUILayout.Width(200), GUILayout.Height(100) } });
                GUILayout.Box("L", GUILayout.ExpandHeight(true));
                r0 = GUILayoutUtility.GetLastRect();
                GUILayout.Box("R", GUILayout.ExpandHeight(true));
                r1 = GUILayoutUtility.GetLastRect();
                m_EndH.Invoke(null, null);
            }
            finally
            {
                if (isEventPass) Event.current = real;
            }
            GUILayout.EndArea();

            if (isEventPass)
            {
                bool used = scripted.type == EventType.Used;
                int active = (int)m_SplitterType.GetField("currentActiveSplitter", AnyInst).GetValue(m_HState);
                int id = (int)m_SplitterType.GetField("ID", AnyInst).GetValue(m_HState);
                bool hotMatches = GUIUtility.hotControl == id;
                m_GuiAnswers.Add(new object[] { m_Phase, used, active, hotMatches, GUIUtility.hotControl == 0, R(r0), R(r1), SplitterSnapshot(m_HState) });
            }
        }
        else if (m_Phase == 3)
        {
            bool isEventPass = Event.current.type == EventType.MouseDown;
            GUILayout.BeginArea(new Rect(0, 0, 100, 100));
            m_BeginV.Invoke(null, new object[] { m_VState, new GUILayoutOption[] { GUILayout.Width(100), GUILayout.Height(100) } });
            GUILayout.Box("T", GUILayout.ExpandWidth(true));
            var v0 = GUILayoutUtility.GetLastRect();
            GUILayout.Box("B", GUILayout.ExpandWidth(true));
            var v1 = GUILayoutUtility.GetLastRect();
            m_EndV.Invoke(null, null);
            GUILayout.EndArea();
            if (isEventPass)
            {
                m_GuiAnswers.Add(new object[] { R(v0), R(v1), SplitterSnapshot(m_VState) });
                GUIUtility.hotControl = 0;
                Put("splitter/gui", m_GuiAnswers.ToArray());
                m_Phase = 4;
            }
        }
    }

    static string Json(object value) => value switch
    {
        null => "null",
        string text => "\"" + text.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"",
        bool flag => flag ? "true" : "false",
        float f => float.IsInfinity(f) || float.IsNaN(f) ? "\"" + f.ToString(CultureInfo.InvariantCulture) + "\"" : f.ToString("R", CultureInfo.InvariantCulture),
        IEnumerable items => "[" + string.Join(",", items.Cast<object>().Select(Json)) + "]",
        _ => Convert.ToString(value, CultureInfo.InvariantCulture),
    };
}
