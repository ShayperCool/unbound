#pragma warning disable CS0618
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public sealed class EditorGuiRestData : ScriptableObject
{
    public string labelText = "hello";
    public int number = 42;
}

public sealed class ProbeGizmoBehaviour : MonoBehaviour
{
    void OnDrawGizmos() { }
}

public sealed class ProbePlainBehaviour : MonoBehaviour { }

public sealed class ProbePropertyDrawer : PropertyDrawer { }

public sealed class ProbeDecoratorDrawer : DecoratorDrawer { }

public sealed class EditorGuiRestProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    Camera m_Ortho, m_Perspective;
    RenderTexture m_PanelRt, m_OrthoRt, m_PerspRt;
    SerializedObject m_Serialized;
    GUIStyle m_BtnStyle;
    int m_GuiCycleSel = 0;
    int m_LayoutCycleSel = 0;
    Rect m_LayoutCycleRect;
    bool m_DelayedRecorded;
    bool m_DiamondRecorded;
    int m_ScriptStage = 0;

    static readonly Rect s_GuiCycleRect = new Rect(200, 100, 80, 20);
    static readonly GUIContent[] s_CycleOpts = { new GUIContent("A"), new GUIContent("B"), new GUIContent("C") };

    const BindingFlags StaticAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;

    static readonly MethodInfo s_IsGizmosAllowed = typeof(EditorGUIUtility).GetMethod("IsGizmosAllowedForObject", StaticAny, null, new[] { typeof(Object) }, null);
    static readonly MethodInfo s_GetMainPlayModeViewTargetSize = typeof(EditorWindow).Assembly.GetType("UnityEditor.PlayModeView")?.GetMethod("GetMainPlayModeViewTargetSize", StaticAny);
    static readonly MethodInfo s_DistanceToDiamond = typeof(HandleUtility).GetMethod("DistanceToDiamond", StaticAny, null, new[] { typeof(Vector3), typeof(Quaternion), typeof(float) }, null);
    static readonly MethodInfo s_DistanceToDiamondInternal = typeof(HandleUtility).GetMethod("DistanceToDiamondInternal", StaticAny, null, new[] { typeof(Vector3), typeof(Quaternion), typeof(float), typeof(Vector2) }, null);
    static readonly MethodInfo s_GuiCycleButton = typeof(EditorGUI).GetMethod("CycleButton", StaticAny, null, new[] { typeof(Rect), typeof(int), typeof(GUIContent[]), typeof(GUIStyle) }, null);
    static readonly MethodInfo s_LayoutCycleButton = typeof(EditorGUILayout).GetMethod("CycleButton", StaticAny, null, new[] { typeof(int), typeof(GUIContent[]), typeof(GUIStyle), typeof(GUILayoutOption[]) }, null);
    static readonly MethodInfo s_LayoutDelayedTextStyled = typeof(EditorGUILayout).GetMethod("DelayedTextField", StaticAny, null, new[] { typeof(SerializedProperty), typeof(GUIContent), typeof(GUIStyle), typeof(GUILayoutOption[]) }, null);
    static readonly PropertyInfo s_KnobSize = typeof(EditorStyles).GetProperty("knobSize", StaticAny);
    static readonly PropertyInfo s_MiniKnobSize = typeof(EditorStyles).GetProperty("miniKnobSize", StaticAny);
    static readonly PropertyInfo s_FrameBox = typeof(EditorStyles).GetProperty("frameBox", StaticAny);
    static readonly PropertyInfo s_FoldoutSelected = typeof(EditorStyles).GetProperty("foldoutSelected", StaticAny);
    static readonly PropertyInfo s_HelpBoxLabel = typeof(EditorStyles).GetProperty("helpBoxLabel", StaticAny);
    static readonly FieldInfo s_LayoutLastRect = typeof(EditorGUILayout).GetField("s_LastRect", StaticAny);
    static readonly MethodInfo s_SetGizmoEnabled = typeof(EditorWindow).Assembly.GetType("UnityEditor.AnnotationUtility")?.GetMethod("SetGizmoEnabled", StaticAny);
    static readonly PropertyInfo s_EnableSceneVisibility = typeof(SceneVisibilityManager).GetProperty("enableSceneVisibility", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("EDITOR_GUI_REST_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("EditorGuiRestProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<EditorGuiRestProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.m_Serialized = new SerializedObject(ScriptableObject.CreateInstance<EditorGuiRestData>());
        probe.m_BtnStyle = new GUIStyle { fixedWidth = 80f, fixedHeight = 20f };
        probe.MakeCameras();
        probe.RecordOutsideGui();
    }

    void MakeCameras()
    {
        m_OrthoRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "OrthoRT" };
        m_OrthoRt.Create();
        m_PerspRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "PerspRT" };
        m_PerspRt.Create();

        var ortho = new GameObject("OrthoCam").AddComponent<Camera>();
        ortho.transform.SetPositionAndRotation(new Vector3(0, 0, -10), Quaternion.identity);
        ortho.orthographic = true;
        ortho.orthographicSize = 5f;
        ortho.depth = -10;
        ortho.targetTexture = m_OrthoRt;
        m_Ortho = ortho;

        var persp = new GameObject("PerspCam").AddComponent<Camera>();
        persp.transform.SetPositionAndRotation(new Vector3(1, 2, -10), Quaternion.Euler(10, 20, 0));
        persp.fieldOfView = 60f;
        persp.nearClipPlane = 0.3f;
        persp.farClipPlane = 1000f;
        persp.depth = 0;
        persp.targetTexture = m_PerspRt;
        m_Perspective = persp;
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;
        m_PanelRt = new RenderTexture(320, 180, 24, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        doc.rootVisualElement.Add(container);

        yield return null;
        yield return null;

        // Stage 0: neutral pass records styles, DistanceToDiamond, IsGizmosAllowedForObject,
        // DelayedTextField, passive CycleButton, and captures m_LayoutCycleRect.
        m_ScriptStage = 0;
        SendNeutralTrigger(container);
        yield return null;

        // Stages 1..2: 3 clicks on EditorGUI.CycleButton (0 -> 1 -> 2 -> 0)
        for (int click = 0; click < 3; click++)
        {
            m_ScriptStage = 1; // GUI CycleButton MouseDown
            SendTrigger(container, true);
            yield return null;
            m_ScriptStage = 2; // GUI CycleButton MouseUp
            SendTrigger(container, false);
            yield return null;
        }

        // Stages 3..4: 3 clicks on EditorGUILayout.CycleButton (0 -> 1 -> 2 -> 0)
        if (m_LayoutCycleRect.width > 0)
        {
            for (int click = 0; click < 3; click++)
            {
                m_ScriptStage = 3; // Layout CycleButton MouseDown
                SendTrigger(container, true);
                yield return null;
                m_ScriptStage = 4; // Layout CycleButton MouseUp
                SendTrigger(container, false);
                yield return null;
            }
        }
        m_ScriptStage = 0;

        if (!m_DiamondRecorded)
            Put("error", "RunInsideGui never received MouseDown");

        Put("cycleButton.final", m_GuiCycleSel, m_LayoutCycleSel);
        Finish();
    }

    static void SendNeutralTrigger(IMGUIContainer container) => SendTrigger(container, true);

    static void SendTrigger(IMGUIContainer container, bool isDown)
    {
        var ev = new Event { type = isDown ? EventType.MouseDown : EventType.MouseUp, mousePosition = new Vector2(250, 150), button = 0, clickCount = 1 };
        if (isDown)
        {
            using (var evt = MouseDownEvent.GetPooled(ev))
            {
                evt.target = container;
                container.SendEvent(evt);
            }
        }
        else
        {
            using (var evt = MouseUpEvent.GetPooled(ev))
            {
                evt.target = container;
                container.SendEvent(evt);
            }
        }
    }

    void RecordOutsideGui()
    {
        // 1. Handles.GetMainGameViewSize & PlayModeView.GetMainPlayModeViewTargetSize
        var gvSize = Handles.GetMainGameViewSize();
        var pmSize = (Vector2)s_GetMainPlayModeViewTargetSize.Invoke(null, null);
        Put("gameViewSize.handles", V(gvSize));
        Put("gameViewSize.playModeView", V(pmSize));
        Put("gameViewSize.equal", gvSize == pmSize);

        // 3. Handles.SnapValue (float, Vector2, Vector3)
        bool prevSnap = EditorSnapSettings.snapEnabled;
        bool prevGrid = EditorSnapSettings.gridSnapEnabled;
        var prevTool = Tools.current;
        var prevPivotRot = Tools.pivotRotation;
        try
        {
            EditorSnapSettings.snapEnabled = false;
            EditorSnapSettings.gridSnapEnabled = false;
            Put("snapValue.off.float", Handles.SnapValue(1.3f, 0.5f));
            Put("snapValue.off.vec2", V(Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f))));
            Put("snapValue.off.vec3", V(Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f))));

            EditorSnapSettings.snapEnabled = true;
            EditorSnapSettings.gridSnapEnabled = false;
            Put("snapValue.on.floatPos", Handles.SnapValue(1.3f, 0.5f));
            Put("snapValue.on.floatNeg", Handles.SnapValue(-1.3f, 0.5f));
            Put("snapValue.on.floatMid", Handles.SnapValue(0.25f, 0.5f));
            Put("snapValue.on.floatZeroSnap", Handles.SnapValue(1.3f, 0f));
            Put("snapValue.on.vec2", V(Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f))));
            Put("snapValue.on.vec3", V(Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f))));
            Put("snapValue.on.vec3ZeroComp", V(Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 0f, 1f))));

            // Divergent control: Global + Move + gridSnapEnabled makes gridSnapActive = true
            // and incrementalSnapActive = false while snapEnabled = true.
            Tools.pivotRotation = PivotRotation.Global;
            Tools.current = Tool.Move;
            EditorSnapSettings.snapEnabled = true;
            EditorSnapSettings.gridSnapEnabled = true;
            Put("snapValue.gridActive.flags", EditorSnapSettings.gridSnapActive, EditorSnapSettings.incrementalSnapActive);
            Put("snapValue.gridActive.float", Handles.SnapValue(1.3f, 0.5f));
            Put("snapValue.gridActive.vec2", V(Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f))));
            Put("snapValue.gridActive.vec3", V(Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f))));
        }
        finally
        {
            EditorSnapSettings.snapEnabled = prevSnap;
            EditorSnapSettings.gridSnapEnabled = prevGrid;
            Tools.current = prevTool;
            Tools.pivotRotation = prevPivotRot;
        }

        // 4. PropertyDrawer / DecoratorDrawer / EditorGUI CanCacheInspectorGUI
        var prop = m_Serialized.FindProperty("labelText");
        var pd = new ProbePropertyDrawer();
        var dd = new ProbeDecoratorDrawer();
        Put("canCache.propertyDrawer", pd.CanCacheInspectorGUI(prop), pd.CanCacheInspectorGUI(null));
        Put("canCache.decoratorDrawer", dd.CanCacheInspectorGUI());
        Put("canCache.editorGui", EditorGUI.CanCacheInspectorGUI(prop), EditorGUI.CanCacheInspectorGUI(null));

        // 5. EditorStyles fonts (outside OnGUI)
        var stdF = EditorStyles.standardFont;
        var boldF = EditorStyles.boldFont;
        var miniF = EditorStyles.miniFont;
        var miniBoldF = EditorStyles.miniBoldFont;
        Put("styles.fonts",
            stdF != null ? stdF.name : "<null>",
            boldF != null ? boldF.name : "<null>",
            miniF != null ? miniF.name : "<null>",
            miniBoldF != null ? miniBoldF.name : "<null>",
            ReferenceEquals(boldF, miniBoldF),
            ReferenceEquals(stdF, boldF),
            ReferenceEquals(stdF, miniF));
        Put("styles.fonts.metrics",
            FontInfo(stdF),
            FontInfo(boldF),
            FontInfo(miniF),
            FontInfo(miniBoldF));
    }

    static object[] FontInfo(Font f) => f == null
        ? new object[] { "<null>" }
        : new object[] { f.name, f.fontSize, f.dynamic, f.lineHeight, f.fontNames };

    void RunInsideGui()
    {
        var realEv = Event.current;
        if (realEv == null) return;

        // Substitute MouseDown/MouseUp triggers (after Layout already ran for this SendEvent) with
        // the scripted mouse position so every control gets identical IDs across Layout/Down/Up.
        bool substituted = false;
        if (realEv.type == EventType.MouseDown || realEv.type == EventType.MouseUp)
        {
            EventType targetType = realEv.type;
            Vector2 targetPos = new Vector2(250, 150);
            if (m_ScriptStage == 1) { targetType = EventType.MouseDown; targetPos = s_GuiCycleRect.center; }
            else if (m_ScriptStage == 2) { targetType = EventType.MouseUp; targetPos = s_GuiCycleRect.center; }
            else if (m_ScriptStage == 3) { targetType = EventType.MouseDown; targetPos = m_LayoutCycleRect.center; }
            else if (m_ScriptStage == 4) { targetType = EventType.MouseUp; targetPos = m_LayoutCycleRect.center; }
            Event.current = new Event
            {
                type = targetType,
                mousePosition = targetPos,
                button = 0,
                clickCount = 1,
            };
            substituted = true;
        }

        try
        {
            var ev = Event.current;

            // DelayedTextField(SerializedProperty) overloads + EditorGUILayout.CycleButton
            var textProp = m_Serialized.FindProperty("labelText");
            bool prevChanged = GUI.changed;
            GUI.changed = false;
            EditorGUILayout.DelayedTextField(textProp);
            var r1 = (Rect)s_LayoutLastRect.GetValue(null);
            bool ch1 = GUI.changed;

            GUI.changed = false;
            EditorGUILayout.DelayedTextField(textProp, new GUIContent("Custom"));
            var r2 = (Rect)s_LayoutLastRect.GetValue(null);
            bool ch2 = GUI.changed;

            GUI.changed = false;
            s_LayoutDelayedTextStyled.Invoke(null, new object[] { textProp, new GUIContent("Styled"), EditorStyles.textField, new[] { GUILayout.Width(120f) } });
            var r3 = (Rect)s_LayoutLastRect.GetValue(null);
            bool ch3 = GUI.changed;
            GUI.changed = prevChanged;

            if (!m_DelayedRecorded && ev.type == EventType.MouseDown)
            {
                m_DelayedRecorded = true;
                Put("delayedText.overloads",
                    textProp.stringValue,
                    ch1, r1.height,
                    ch2, r2.height,
                    ch3, r3.width, r3.height);
            }

            // EditorGUILayout.CycleButton
            bool prevChLayout = GUI.changed;
            GUI.changed = false;
            int nextLayout = (int)s_LayoutCycleButton.Invoke(null, new object[] { m_LayoutCycleSel, s_CycleOpts, m_BtnStyle, new[] { GUILayout.Width(80f), GUILayout.Height(20f) } });
            bool chLayout = GUI.changed;
            if (ev.type == EventType.MouseDown && m_LayoutCycleRect.width <= 0f)
                m_LayoutCycleRect = GUILayoutUtility.GetLastRect();
            if (nextLayout != m_LayoutCycleSel)
            {
                Put("cycleButton.layoutClick." + m_LayoutCycleSel, nextLayout, chLayout);
                m_LayoutCycleSel = nextLayout;
            }
            GUI.changed = prevChLayout;

            // EditorGUI.CycleButton (active click target across passes)
            bool prevChGui = GUI.changed;
            GUI.changed = false;
            int nextGui = (int)s_GuiCycleButton.Invoke(null, new object[] { s_GuiCycleRect, m_GuiCycleSel, s_CycleOpts, m_BtnStyle });
            bool chGui = GUI.changed;
            if (nextGui != m_GuiCycleSel)
            {
                Put("cycleButton.guiClick." + m_GuiCycleSel, nextGui, chGui);
                m_GuiCycleSel = nextGui;
            }
            GUI.changed = prevChGui;

            // One-shot probes on first MouseDown (after GUILayout.EndArea)
            if (!m_DiamondRecorded && ev.type == EventType.MouseDown)
            {
                m_DiamondRecorded = true;
                Put("styles.knobSizes",
                    V((Vector2)s_KnobSize.GetValue(null)),
                    V((Vector2)s_MiniKnobSize.GetValue(null)));
                var heading = EditorStyles.structHeadingLabel;
                var miniTf = EditorStyles.miniTextField;
                var tg = EditorStyles.toggleGroup;
                var fb = (GUIStyle)s_FrameBox.GetValue(null);
                var fs = (GUIStyle)s_FoldoutSelected.GetValue(null);
                var hbl = (GUIStyle)s_HelpBoxLabel.GetValue(null);
                Put("styles.guiStyles",
                    heading != null ? heading.name : "<null>",
                    ReferenceEquals(heading, EditorStyles.label),
                    miniTf != null ? miniTf.name : "<null>",
                    tg != null ? tg.name : "<null>",
                    fb != null ? fb.name : "<null>",
                    fs != null ? fs.name : "<null>",
                    ReferenceEquals(fs, GUIStyle.none),
                    hbl != null ? hbl.name : "<null>",
                    hbl != null && hbl.normal.background == null && hbl.hover.background == null && hbl.active.background == null && hbl.focused.background == null,
                    hbl != null && hbl.onNormal.background == null && hbl.onHover.background == null && hbl.onActive.background == null && hbl.onFocused.background == null);
                if (hbl != null)
                {
                    hbl.fontSize = 20;
                    hbl.alignment = TextAnchor.LowerRight;
                    hbl.name = "Tmp";
                    var hbl2 = (GUIStyle)s_HelpBoxLabel.GetValue(null);
                    Put("styles.helpBoxLabel.mutated",
                        ReferenceEquals(hbl, hbl2),
                        hbl2.name,
                        hbl2.fontSize,
                        (int)hbl2.alignment);
                }

                // Passive out-of-range checks
                GUI.changed = false;
                int inRange = (int)s_GuiCycleButton.Invoke(null, new object[] { new Rect(200, 10, 80, 20), 1, s_CycleOpts, m_BtnStyle });
                bool inRangeChanged = GUI.changed;

                GUI.changed = false;
                int neg = (int)s_GuiCycleButton.Invoke(null, new object[] { new Rect(200, 10, 80, 20), -1, s_CycleOpts, m_BtnStyle });
                bool negChanged = GUI.changed;

                GUI.changed = false;
                int hi = (int)s_GuiCycleButton.Invoke(null, new object[] { new Rect(200, 10, 80, 20), 5, s_CycleOpts, m_BtnStyle });
                bool hiChanged = GUI.changed;

                Put("cycleButton.guiPassive", inRange, inRangeChanged, neg, negChanged, hi, hiChanged);
                Put("cycleButton.layoutOobNeg", Try(() => s_LayoutCycleButton.Invoke(null, new object[] { -1, s_CycleOpts, m_BtnStyle, Array.Empty<GUILayoutOption>() })));
                Put("cycleButton.layoutOobHi", Try(() => s_LayoutCycleButton.Invoke(null, new object[] { 5, s_CycleOpts, m_BtnStyle, Array.Empty<GUILayoutOption>() })));

                RecordDistanceToDiamond();
                RecordGizmosAllowed();
                Handles.SetCamera(null);
            }
        }
        finally
        {
            if (substituted)
                Event.current = realEv;
        }
    }

    void RecordDistanceToDiamond()
    {
        float DistInt(Vector3 p, Quaternion r, float s, Vector2 mp) =>
            (float)s_DistanceToDiamondInternal.Invoke(null, new object[] { p, r, s, mp });
        float Dist(Vector3 p, Quaternion r, float s) =>
            (float)s_DistanceToDiamond.Invoke(null, new object[] { p, r, s });

        var prevMatrix = Handles.matrix;
        var prevMouse = Event.current.mousePosition;
        try
        {
            Handles.SetCamera(m_Ortho);
            Handles.matrix = Matrix4x4.identity;
            var centerGui = HandleUtility.WorldToGUIPoint(Vector3.zero);
            Put("distanceToDiamond.ortho.center", DistInt(Vector3.zero, Quaternion.identity, 2f, centerGui));
            Put("distanceToDiamond.ortho.inside", DistInt(Vector3.zero, Quaternion.identity, 2f, centerGui + new Vector2(10f, 5f)));
            Put("distanceToDiamond.ortho.outX", DistInt(Vector3.zero, Quaternion.identity, 2f, centerGui + new Vector2(60f, 0f)));
            Put("distanceToDiamond.ortho.outDiag", DistInt(Vector3.zero, Quaternion.identity, 2f, centerGui + new Vector2(40f, 40f)));
            Put("distanceToDiamond.ortho.rot45", DistInt(Vector3.zero, Quaternion.Euler(0, 0, 45), 2f, centerGui + new Vector2(40f, 40f)));
            Put("distanceToDiamond.ortho.zeroSize", DistInt(Vector3.zero, Quaternion.identity, 0f, centerGui + new Vector2(20f, 0f)));
            Put("distanceToDiamond.ortho.negSize", DistInt(Vector3.zero, Quaternion.identity, -2f, centerGui + new Vector2(60f, 0f)));

            Event.current.mousePosition = centerGui + new Vector2(60f, 0f);
            Put("distanceToDiamond.ortho.fromEvent", Dist(Vector3.zero, Quaternion.identity, 2f));

            Handles.matrix = Matrix4x4.Translate(new Vector3(1f, 0.5f, 0f));
            Put("distanceToDiamond.ortho.translated", DistInt(Vector3.zero, Quaternion.identity, 2f, centerGui + new Vector2(60f, 0f)));

            Handles.SetCamera(m_Perspective);
            Handles.matrix = Matrix4x4.identity;
            var pCenter = HandleUtility.WorldToGUIPoint(new Vector3(0.5f, 0.25f, 0f));
            Put("distanceToDiamond.persp.center", DistInt(new Vector3(0.5f, 0.25f, 0f), Quaternion.Euler(15, 30, 0), 1.5f, pCenter));
            Put("distanceToDiamond.persp.out", DistInt(new Vector3(0.5f, 0.25f, 0f), Quaternion.Euler(15, 30, 0), 1.5f, pCenter + new Vector2(50f, -30f)));
        }
        finally
        {
            Handles.matrix = prevMatrix;
            Event.current.mousePosition = prevMouse;
        }
    }

    void RecordGizmosAllowed()
    {
        bool IsGizmoAllowed(Object o) => (bool)s_IsGizmosAllowed.Invoke(null, new object[] { o });

        var activeGo = new GameObject("ActiveGo");
        var inactiveGo = new GameObject("InactiveGo");
        inactiveGo.SetActive(false);
        var hideAndDontSaveGo = new GameObject("HideDontSaveGo") { hideFlags = HideFlags.HideAndDontSave };
        var dontSaveGo = new GameObject("DontSaveGo") { hideFlags = HideFlags.DontSave };
        var destroyedGo = new GameObject("DestroyedGo");
        Object.DestroyImmediate(destroyedGo);

        var gizmoBeh = activeGo.AddComponent<ProbeGizmoBehaviour>();
        var plainBeh = activeGo.AddComponent<ProbePlainBehaviour>();
        var inactiveGizmoBeh = inactiveGo.AddComponent<ProbeGizmoBehaviour>();
        var mf = activeGo.AddComponent<MeshFilter>();
        var mr = activeGo.AddComponent<MeshRenderer>();
        var light = activeGo.AddComponent<Light>();
        var so = ScriptableObject.CreateInstance<EditorGuiRestData>();
        var skinSo = ScriptableObject.CreateInstance<GUISkin>();
        var mat = new Material(Shader.Find("Standard"));
        var tex = new Texture2D(4, 4);
        var mesh = new Mesh();

        Handles.SetCamera(m_Ortho);
        try
        {
            Put("gizmosAllowed.null", Try(() => IsGizmoAllowed(null)));
            Put("gizmosAllowed.destroyed", Try(() => IsGizmoAllowed(destroyedGo)));
            Put("gizmosAllowed.activeGo", Try(() => IsGizmoAllowed(activeGo)));
            Put("gizmosAllowed.inactiveGo", Try(() => IsGizmoAllowed(inactiveGo)));
            Put("gizmosAllowed.hideAndDontSaveGo", Try(() => IsGizmoAllowed(hideAndDontSaveGo)));
            Put("gizmosAllowed.dontSaveGo", Try(() => IsGizmoAllowed(dontSaveGo)));
            Put("gizmosAllowed.transform", Try(() => IsGizmoAllowed(activeGo.transform)));
            Put("gizmosAllowed.inactiveTransform", Try(() => IsGizmoAllowed(inactiveGo.transform)));
            Put("gizmosAllowed.hideAndDontSaveTransform", Try(() => IsGizmoAllowed(hideAndDontSaveGo.transform)));
            Put("gizmosAllowed.dontSaveTransform", Try(() => IsGizmoAllowed(dontSaveGo.transform)));
            Put("gizmosAllowed.camera", Try(() => IsGizmoAllowed(m_Ortho)));
            Put("gizmosAllowed.light", Try(() => IsGizmoAllowed(light)));
            Put("gizmosAllowed.meshFilter", Try(() => IsGizmoAllowed(mf)));
            Put("gizmosAllowed.meshRenderer", Try(() => IsGizmoAllowed(mr)));
            Put("gizmosAllowed.gizmoBehaviour", Try(() => IsGizmoAllowed(gizmoBeh)));
            Put("gizmosAllowed.plainBehaviour", Try(() => IsGizmoAllowed(plainBeh)));
            Put("gizmosAllowed.inactiveGizmoBehaviour", Try(() => IsGizmoAllowed(inactiveGizmoBeh)));
            gizmoBeh.enabled = false;
            Put("gizmosAllowed.disabledGizmoBehaviour", Try(() => IsGizmoAllowed(gizmoBeh)));
            gizmoBeh.enabled = true;
            Put("gizmosAllowed.scriptableObject", Try(() => IsGizmoAllowed(so)));
            Put("gizmosAllowed.guiSkin", Try(() => IsGizmoAllowed(skinSo)));
            Put("gizmosAllowed.material", Try(() => IsGizmoAllowed(mat)));
            Put("gizmosAllowed.texture2D", Try(() => IsGizmoAllowed(tex)));
            Put("gizmosAllowed.mesh", Try(() => IsGizmoAllowed(mesh)));

            // Layer & sceneCullingMask controls:
            activeGo.layer = 5;
            m_Ortho.cullingMask = ~(1 << 5);
            Put("gizmosAllowed.culledLayer", Try(() => IsGizmoAllowed(gizmoBeh)));
            m_Ortho.cullingMask = -1;
            Put("gizmosAllowed.visibleLayer", Try(() => IsGizmoAllowed(gizmoBeh)));

            ulong prevOverride = m_Ortho.overrideSceneCullingMask;
            m_Ortho.overrideSceneCullingMask = 1UL << 50;
            Put("gizmosAllowed.sceneMaskMismatch.beh", Try(() => IsGizmoAllowed(gizmoBeh)));
            Put("gizmosAllowed.sceneMaskMismatch.go", Try(() => IsGizmoAllowed(activeGo)));
            Put("gizmosAllowed.sceneMaskMismatch.transform", Try(() => IsGizmoAllowed(activeGo.transform)));
            Put("gizmosAllowed.sceneMaskMismatch.light", Try(() => IsGizmoAllowed(light)));
            Put("gizmosAllowed.sceneMaskMismatch.mat", Try(() => IsGizmoAllowed(mat)));
            m_Ortho.overrideSceneCullingMask = prevOverride;

            SceneVisibilityManager.instance.Hide(activeGo, false);
            Put("gizmosAllowed.sceneVisHidden", Try(() => IsGizmoAllowed(gizmoBeh)));
            bool prevVisEnabled = (bool)s_EnableSceneVisibility.GetValue(SceneVisibilityManager.instance);
            s_EnableSceneVisibility.SetValue(SceneVisibilityManager.instance, false);
            Put("gizmosAllowed.sceneVisHiddenDisabled", Try(() => IsGizmoAllowed(gizmoBeh)));
            s_EnableSceneVisibility.SetValue(SceneVisibilityManager.instance, prevVisEnabled);
            SceneVisibilityManager.instance.Show(activeGo, false);
            Put("gizmosAllowed.sceneVisShown", Try(() => IsGizmoAllowed(gizmoBeh)));

            // Destroyed component
            var destroyedComp = activeGo.AddComponent<ProbePlainBehaviour>();
            Object.DestroyImmediate(destroyedComp);
            Put("gizmosAllowed.destroyedComponent", Try(() => IsGizmoAllowed(destroyedComp)));

            // AnnotationUtility gizmo toggle
            s_SetGizmoEnabled.Invoke(null, new object[] { 108, "", 0, false }); // Light classID 108
            Put("gizmosAllowed.annotationDisabledLight", Try(() => IsGizmoAllowed(light)));
            s_SetGizmoEnabled.Invoke(null, new object[] { 108, "", 1, false });

            // Camera.scene set to a preview scene (overrideSceneCullingMask == 0)
            var previewScene = EditorSceneManager.NewPreviewScene();
            var previewGo = new GameObject("PreviewGo");
            EditorSceneManager.MoveGameObjectToScene(previewGo, previewScene);
            var prevCamScene = m_Ortho.scene;
            try
            {
                m_Ortho.scene = previewScene;
                Put("gizmosAllowed.camPreviewScene.defaultGo", Try(() => IsGizmoAllowed(gizmoBeh)));
                Put("gizmosAllowed.camPreviewScene.previewGo", Try(() => IsGizmoAllowed(previewGo.transform)));
            }
            finally
            {
                m_Ortho.scene = prevCamScene;
                EditorSceneManager.ClosePreviewScene(previewScene);
            }
        }
        finally
        {
            Object.DestroyImmediate(activeGo);
            Object.DestroyImmediate(inactiveGo);
            Object.DestroyImmediate(hideAndDontSaveGo);
            Object.DestroyImmediate(dontSaveGo);
            Object.DestroyImmediate(so);
            Object.DestroyImmediate(skinSo);
            Object.DestroyImmediate(mat);
            Object.DestroyImmediate(tex);
            Object.DestroyImmediate(mesh);
        }
    }

    void Finish()
    {
        if (m_Done) return;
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
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(values.Length == 1 ? values[0] : values)).Append("}\n");

    static object Try(Func<object> read)
    {
        try { return read(); }
        catch (TargetInvocationException ex) { return "throws " + ex.InnerException.GetType().Name; }
        catch (Exception ex) { return "throws " + ex.GetType().Name; }
    }

    static object[] V(Vector2 v) => new object[] { v.x, v.y };
    static object[] V(Vector3 v) => new object[] { v.x, v.y, v.z };

    static string Json(object value)
    {
        if (value == null) return "null";
        if (value is bool b) return b ? "true" : "false";
        if (value is int i) return i.ToString(CultureInfo.InvariantCulture);
        if (value is float f)
        {
            if (float.IsNaN(f)) return "\"NaN\"";
            if (float.IsPositiveInfinity(f)) return "\"Infinity\"";
            if (float.IsNegativeInfinity(f)) return "\"-Infinity\"";
            return f.ToString("R", CultureInfo.InvariantCulture);
        }
        if (value is string s)
        {
            var sb = new StringBuilder(s.Length + 2);
            sb.Append('"');
            foreach (var c in s)
            {
                switch (c)
                {
                    case '\\': sb.Append("\\\\"); break;
                    case '"': sb.Append("\\\""); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default: sb.Append(c); break;
                }
            }
            sb.Append('"');
            return sb.ToString();
        }
        if (value is object[] arr)
        {
            var sb = new StringBuilder("[");
            for (int k = 0; k < arr.Length; k++)
            {
                if (k > 0) sb.Append(',');
                sb.Append(Json(arr[k]));
            }
            sb.Append(']');
            return sb.ToString();
        }
        return Json(value.ToString());
    }
}
