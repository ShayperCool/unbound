#pragma warning disable CS0618
using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.AnimatedValues;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public sealed class SceneViewHelpersData : ScriptableObject
{
    public float amount = 3.25f;
}

public sealed class ProbeAuxWindow : EditorWindow
{
    public int BackingScaleCalls;
    public int FocusCalls;

    void OnFocus() => FocusCalls++;

    protected override void OnBackingScaleFactorChanged()
    {
        BackingScaleCalls++;
        base.OnBackingScaleFactorChanged();
    }

    public void InvokeBackingScaleFactorChanged() => OnBackingScaleFactorChanged();
}

public sealed class ProbeModeWindow : EditorWindow
{
    public int CreateGuiCalls;
    void CreateGUI() => CreateGuiCalls++;
}

namespace ProbeNs
{
    public sealed class NamespacedAuxWindow : EditorWindow { }
}

public sealed class SceneViewHelpersProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    RenderTexture m_PanelRt;
    SerializedObject m_Serialized;
    GUIStyle m_BtnStyle;
    int m_GuiStage;
    Rect m_LayoutIconBtnRect;
    bool m_GuiPass1Recorded;
    bool m_GuiIconDownHit, m_GuiIconUpHit, m_GuiIconMissUp, m_GuiIconDownMiss, m_GuiIconUpNoDown, m_GuiIconHotZeroAfterUp;
    bool m_GuiIconRightDownHit, m_GuiIconRightHotMatched, m_GuiIconDragHit, m_GuiIconDragHotMatched, m_GuiIconDragMiss;
    int m_GuiIconRightEvAfter, m_GuiIconDragEvAfter;
    bool m_LayoutIconDownHit, m_LayoutIconUpHit;
    int m_GuiIconHotAfterDown, m_LayoutIconHotAfterDown;
    bool m_GuiIconIdMatchedHot, m_LayoutIconIdMatchedHot;
    int m_GuiIconEvAfterDown, m_StagesMask;

    static readonly Rect s_GuiIconRect = new Rect(200, 100, 80, 20);

    const BindingFlags StaticAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    const BindingFlags InstanceAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    static readonly MethodInfo s_GetLastActiveSceneViewCamera = typeof(SceneView).GetMethod("GetLastActiveSceneViewCamera", StaticAny);
    static readonly MethodInfo s_SetSceneViewFiltering = typeof(SceneView).GetMethod("SetSceneViewFiltering", InstanceAny, null, new[] { typeof(bool) }, null);
    static readonly MethodInfo s_AddCursorRect = typeof(SceneView).GetMethod("AddCursorRect", StaticAny, null, new[] { typeof(Rect), typeof(MouseCursor) }, null);
    static readonly FieldInfo s_SvPosition = typeof(SceneView).GetField("m_Position", InstanceAny);
    static readonly FieldInfo s_SvRotation = typeof(SceneView).GetField("m_Rotation", InstanceAny);
    static readonly FieldInfo s_SvOrtho = typeof(SceneView).GetField("m_Ortho", InstanceAny);
    static readonly PropertyInfo s_SvTargetSize = typeof(SceneView).GetProperty("targetSize", InstanceAny);
    static readonly PropertyInfo s_SvCameraTargetPosition = typeof(SceneView).GetProperty("cameraTargetPosition", InstanceAny);

    static readonly Type s_PlayModeViewType = typeof(EditorWindow).Assembly.GetType("UnityEditor.PlayModeView");
    static readonly MethodInfo s_PlayModeViewRepaintAll = s_PlayModeViewType?.GetMethod("RepaintAll", StaticAny);

    static readonly Type s_InspectorWindowType = typeof(EditorWindow).Assembly.GetType("UnityEditor.InspectorWindow");
    static readonly MethodInfo s_RefreshInspectors = s_InspectorWindowType?.GetMethod("RefreshInspectors", StaticAny);
    static readonly PropertyInfo s_InspectorIsLocked = s_InspectorWindowType?.GetProperty("isLocked", InstanceAny);
    static readonly FieldInfo s_PropertyEditorTracker = typeof(EditorWindow).Assembly.GetType("UnityEditor.PropertyEditor")?.GetField("m_Tracker", InstanceAny);
    static readonly MethodInfo s_GetObjectsLockedByThisTracker = typeof(ActiveEditorTracker).GetMethod("GetObjectsLockedByThisTracker", InstanceAny, null, new[] { typeof(System.Collections.Generic.List<Object>) }, null);

    static readonly MethodInfo s_RepaintImmediately = typeof(EditorWindow).GetMethod("RepaintImmediately", InstanceAny, null, Type.EmptyTypes, null);
    static readonly PropertyInfo s_BaseRootVisualElement = typeof(EditorWindow).GetProperty("baseRootVisualElement", InstanceAny);
    static readonly MethodInfo s_OnResized = typeof(EditorWindow).GetMethod("OnResized", InstanceAny, null, Type.EmptyTypes, null);
    static readonly MethodInfo s_DisableViewDataPersistence = typeof(EditorWindow).GetMethod("DisableViewDataPersistence", InstanceAny, null, Type.EmptyTypes, null);
    static readonly MethodInfo s_ShowTooltip = typeof(EditorWindow).GetMethod("ShowTooltip", InstanceAny, null, Type.EmptyTypes, null);
    static readonly Type s_ShowModeType = typeof(EditorWindow).Assembly.GetType("UnityEditor.ShowMode");
    static readonly MethodInfo s_ShowWithMode = s_ShowModeType != null ? typeof(EditorWindow).GetMethod("ShowWithMode", InstanceAny, null, new[] { s_ShowModeType }, null) : null;
    static readonly MethodInfo s_ShowPopupWithMode = s_ShowModeType != null ? typeof(EditorWindow).GetMethod("ShowPopupWithMode", InstanceAny, null, new[] { s_ShowModeType, typeof(bool) }, null) : null;
    static readonly MethodInfo s_GetWindowDontShow = FindGenericMethod(typeof(EditorWindow), "GetWindowDontShow", StaticAny, 1, 0);

    static readonly MethodInfo s_SetMouseTooltip = typeof(GUIStyle).GetMethod("SetMouseTooltip", StaticAny, null, new[] { typeof(string), typeof(Rect) }, null);
    static readonly PropertyInfo s_GuiMouseTooltip = typeof(GUI).GetProperty("mouseTooltip", StaticAny);
    static readonly PropertyInfo s_EditorScreenPointOffset = typeof(GUIUtility).GetProperty("s_EditorScreenPointOffset", StaticAny);
    static readonly MethodInfo s_LayoutPowerSliderStr = typeof(EditorGUILayout).GetMethod("PowerSlider", StaticAny, null, new[] { typeof(string), typeof(float), typeof(float), typeof(float), typeof(float), typeof(GUILayoutOption[]) }, null);
    static readonly MethodInfo s_LayoutPowerSliderContent = typeof(EditorGUILayout).GetMethod("PowerSlider", StaticAny, null, new[] { typeof(GUIContent), typeof(float), typeof(float), typeof(float), typeof(float), typeof(GUILayoutOption[]) }, null);
    static readonly MethodInfo s_GuiIconButton = typeof(EditorGUI).GetMethod("IconButton", StaticAny, null, new[] { typeof(int), typeof(Rect), typeof(GUIContent), typeof(GUIStyle) }, null);
    static readonly MethodInfo s_LayoutIconButton = typeof(EditorGUILayout).GetMethod("IconButton", StaticAny, null, new[] { typeof(int), typeof(GUIContent), typeof(GUIStyle), typeof(GUILayoutOption[]) }, null);
    static readonly FieldInfo s_LayoutLastRect = typeof(EditorGUILayout).GetField("s_LastRect", StaticAny);

    static MethodInfo FindGenericMethod(Type type, string name, BindingFlags flags, int genericArgCount, int paramCount)
    {
        foreach (var m in type.GetMethods(flags))
        {
            if (m.Name == name && m.IsGenericMethodDefinition && m.GetGenericArguments().Length == genericArgCount && m.GetParameters().Length == paramCount)
                return m;
        }
        return null;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("SCENEVIEW_HELPERS_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("SceneViewHelpersProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<SceneViewHelpersProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.m_Serialized = new SerializedObject(ScriptableObject.CreateInstance<SceneViewHelpersData>());
        probe.m_BtnStyle = new GUIStyle { fixedWidth = 80f, fixedHeight = 20f };
        probe.RecordOutsideGui();
    }

    System.Collections.IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;
        var doc = GetComponent<UIDocument>();
        if (doc == null || doc.panelSettings == null) yield break;
        m_PanelRt = new RenderTexture(320, 180, 0, RenderTextureFormat.ARGB32);
        m_PanelRt.Create();
        doc.panelSettings.targetTexture = m_PanelRt;
        var root = doc.rootVisualElement;
        if (root == null) yield break;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        root.Add(container);

        yield return null;
        yield return null;

        m_GuiStage = 1;
        SendMouse(container, EventType.MouseDown, new Vector2(10, 10));
        yield return null;

        m_GuiStage = 2;
        SendMouse(container, EventType.MouseDown, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 3;
        SendMouse(container, EventType.MouseUp, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 4;
        SendMouse(container, EventType.MouseDown, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 5;
        SendMouse(container, EventType.MouseUp, new Vector2(5, 5));
        yield return null;

        m_GuiStage = 6;
        var hitPos = m_LayoutIconBtnRect.width > 0 ? m_LayoutIconBtnRect.center : new Vector2(40, 10);
        SendMouse(container, EventType.MouseDown, hitPos);
        yield return null;

        m_GuiStage = 7;
        SendMouse(container, EventType.MouseUp, hitPos);
        yield return null;

        m_GuiStage = 8;
        SendMouse(container, EventType.MouseDown, new Vector2(5, 5));
        yield return null;

        m_GuiStage = 9;
        SendMouse(container, EventType.MouseUp, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 10;
        SendMouse(container, EventType.MouseDown, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 11;
        SendMouse(container, EventType.MouseUp, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 12;
        SendMouse(container, EventType.MouseDown, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 13;
        SendMouse(container, EventType.MouseUp, s_GuiIconRect.center);
        yield return null;

        m_GuiStage = 14;
        SendMouse(container, EventType.MouseDown, new Vector2(5, 5));
        yield return null;

        Put("editorGui.iconButton.stagesMask", m_StagesMask);
        Put("editorGui.iconButton.downHit", m_GuiIconDownHit);
        Put("editorGui.iconButton.hotNonZero", m_GuiIconHotAfterDown != 0);
        Put("editorGui.iconButton.hotSetOnDown", m_GuiIconIdMatchedHot);
        Put("editorGui.iconButton.evAfterDown", m_GuiIconEvAfterDown);
        Put("editorGui.iconButton.upHit", m_GuiIconUpHit);
        Put("editorGui.iconButton.hotZeroAfterUp", m_GuiIconHotZeroAfterUp);
        Put("editorGui.iconButton.missUp", m_GuiIconMissUp);
        Put("editorGui.iconButton.downMiss", m_GuiIconDownMiss);
        Put("editorGui.iconButton.upWithoutDown", m_GuiIconUpNoDown);
        Put("editorGui.iconButton.rightDownHit", m_GuiIconRightDownHit);
        Put("editorGui.iconButton.rightHotSet", m_GuiIconRightHotMatched);
        Put("editorGui.iconButton.rightEvAfter", m_GuiIconRightEvAfter);
        Put("editorGui.iconButton.dragHit", m_GuiIconDragHit);
        Put("editorGui.iconButton.dragHotSet", m_GuiIconDragHotMatched);
        Put("editorGui.iconButton.dragEvAfter", m_GuiIconDragEvAfter);
        Put("editorGui.iconButton.dragMiss", m_GuiIconDragMiss);
        Put("editorGuiLayout.iconButton.rectPositive", m_LayoutIconBtnRect.width > 0f && m_LayoutIconBtnRect.height > 0f);
        Put("editorGuiLayout.iconButton.downHit", m_LayoutIconDownHit);
        Put("editorGuiLayout.iconButton.hotNonZero", m_LayoutIconHotAfterDown != 0);
        Put("editorGuiLayout.iconButton.hotSetOnDown", m_LayoutIconIdMatchedHot);
        Put("editorGuiLayout.iconButton.upHit", m_LayoutIconUpHit);
        Finish();
    }

    static void SendMouse(IMGUIContainer container, EventType type, Vector2 pos)
    {
        if (type == EventType.MouseDown)
        {
            using (var ev = MouseDownEvent.GetPooled(new Event { type = EventType.MouseDown, button = 0, mousePosition = pos }))
            {
                ev.target = container;
                container.SendEvent(ev);
            }
        }
        else
        {
            using (var ev = MouseUpEvent.GetPooled(new Event { type = EventType.MouseUp, button = 0, mousePosition = pos }))
            {
                ev.target = container;
                container.SendEvent(ev);
            }
        }
    }

    void RunInsideGui()
    {
        var origEv = Event.current;
        if (origEv == null) return;

        bool substituted = false;
        if (origEv.type != EventType.Layout && m_GuiStage >= 2 && m_GuiStage <= 14)
        {
            EventType targetType;
            int targetBtn = 0;
            if (m_GuiStage == 12 || m_GuiStage == 14) targetType = EventType.MouseDrag;
            else if (m_GuiStage == 2 || m_GuiStage == 4 || m_GuiStage == 6 || m_GuiStage == 8 || m_GuiStage == 10) targetType = EventType.MouseDown;
            else targetType = EventType.MouseUp;
            if (m_GuiStage == 10 || m_GuiStage == 11) targetBtn = 1;

            Vector2 targetPos;
            if (m_GuiStage == 2 || m_GuiStage == 3 || m_GuiStage == 4 || m_GuiStage == 9 || m_GuiStage == 10 || m_GuiStage == 11 || m_GuiStage == 12 || m_GuiStage == 13)
                targetPos = s_GuiIconRect.center;
            else if (m_GuiStage == 5 || m_GuiStage == 8 || m_GuiStage == 14)
                targetPos = new Vector2(5f, 5f);
            else
                targetPos = m_LayoutIconBtnRect.width > 0f ? m_LayoutIconBtnRect.center : new Vector2(40f, 10f);
            Event.current = new Event
            {
                type = targetType,
                mousePosition = targetPos,
                button = targetBtn,
                clickCount = 1,
            };
            substituted = true;
        }

        try
        {
            var ev = Event.current;
            if (ev.type != EventType.Layout)
                m_StagesMask |= 1 << m_GuiStage;

            // Call GUILayout controls on EVERY pass (Layout + MouseDown + MouseUp) so layout groups match.
            GUI.changed = false;
            float psStr = s_LayoutPowerSliderStr != null
                ? (float)s_LayoutPowerSliderStr.Invoke(null, new object[] { "Pow", 2.5f, 0f, 10f, 2f, Array.Empty<GUILayoutOption>() })
                : float.NaN;
            bool psStrChanged = GUI.changed;

            GUI.changed = false;
            float psContent = s_LayoutPowerSliderContent != null
                ? (float)s_LayoutPowerSliderContent.Invoke(null, new object[] { new GUIContent("PowC"), 4.25f, 0f, 10f, 3f, Array.Empty<GUILayoutOption>() })
                : float.NaN;
            bool psContentChanged = GUI.changed;

            var amountProp = m_Serialized.FindProperty("amount");
            GUI.changed = false;
            EditorGUILayout.DelayedFloatField(amountProp);
            var lastRect1 = s_LayoutLastRect != null ? (Rect)s_LayoutLastRect.GetValue(null) : Rect.zero;
            bool df1Changed = GUI.changed;

            GUI.changed = false;
            EditorGUILayout.DelayedFloatField(amountProp, new GUIContent("Amt"));
            var lastRect2 = s_LayoutLastRect != null ? (Rect)s_LayoutLastRect.GetValue(null) : Rect.zero;
            bool df2Changed = GUI.changed;

            if (!m_GuiPass1Recorded && ev.type == EventType.MouseDown)
            {
                m_GuiPass1Recorded = true;
                RecordInsideGuiControls(psStr, psStrChanged, psContent, psContentChanged, amountProp.floatValue, df1Changed, lastRect1, df2Changed, lastRect2);
            }

            // Drive IconButton across separate Layout/MouseDown/MouseUp passes so control IDs align.
            int guiIconId = GUIUtility.GetControlID(FocusType.Passive);
            bool guiClicked = s_GuiIconButton != null && (bool)s_GuiIconButton.Invoke(null, new object[]
            {
                guiIconId, s_GuiIconRect, new GUIContent("G"), m_BtnStyle
            });
            if (m_GuiStage == 2 && (ev.type == EventType.MouseDown || ev.type == EventType.Used))
            {
                m_GuiIconDownHit = guiClicked;
                m_GuiIconHotAfterDown = GUIUtility.hotControl;
                m_GuiIconIdMatchedHot = GUIUtility.hotControl == guiIconId;
                m_GuiIconEvAfterDown = (int)ev.type;
            }
            if (m_GuiStage == 3 && (ev.type == EventType.MouseUp || ev.type == EventType.Used))
            {
                m_GuiIconUpHit = guiClicked;
                m_GuiIconHotZeroAfterUp = GUIUtility.hotControl == 0;
            }
            if (m_GuiStage == 5 && (ev.type == EventType.MouseUp || ev.type == EventType.Used)) m_GuiIconMissUp = guiClicked;
            if (m_GuiStage == 8 && (ev.type == EventType.MouseDown || ev.type == EventType.Used)) m_GuiIconDownMiss = guiClicked;
            if (m_GuiStage == 9 && (ev.type == EventType.MouseUp || ev.type == EventType.Used)) m_GuiIconUpNoDown = guiClicked;
            if (m_GuiStage == 10 && (ev.type == EventType.MouseDown || ev.type == EventType.Used))
            {
                m_GuiIconRightDownHit = guiClicked;
                m_GuiIconRightHotMatched = GUIUtility.hotControl == guiIconId;
                m_GuiIconRightEvAfter = (int)ev.type;
            }
            if (m_GuiStage == 12 && (ev.type == EventType.MouseDrag || ev.type == EventType.Used))
            {
                m_GuiIconDragHit = guiClicked;
                m_GuiIconDragHotMatched = GUIUtility.hotControl == guiIconId;
                m_GuiIconDragEvAfter = (int)ev.type;
            }
            if (m_GuiStage == 14 && (ev.type == EventType.MouseDrag || ev.type == EventType.Used)) m_GuiIconDragMiss = guiClicked;

            int layoutIconId = GUIUtility.GetControlID(FocusType.Passive);
            bool layoutClicked = s_LayoutIconButton != null && (bool)s_LayoutIconButton.Invoke(null, new object[]
            {
                layoutIconId, new GUIContent("L"), m_BtnStyle, new[] { GUILayout.Width(80f), GUILayout.Height(20f) }
            });
            if (ev.type != EventType.Layout && m_LayoutIconBtnRect.width <= 0f)
            {
                var r = GUILayoutUtility.GetLastRect();
                if (r.width > 0f && r.height > 0f) m_LayoutIconBtnRect = r;
            }
            if (m_GuiStage == 6 && (ev.type == EventType.MouseDown || ev.type == EventType.Used))
            {
                m_LayoutIconDownHit = layoutClicked;
                m_LayoutIconHotAfterDown = GUIUtility.hotControl;
                m_LayoutIconIdMatchedHot = GUIUtility.hotControl == layoutIconId;
            }
            if (m_GuiStage == 7 && (ev.type == EventType.MouseUp || ev.type == EventType.Used)) m_LayoutIconUpHit = layoutClicked;
        }
        finally
        {
            if (substituted) Event.current = origEv;
        }
    }

    void RecordInsideGuiControls(
        float psStr, bool psStrChanged,
        float psContent, bool psContentChanged,
        float amountVal, bool df1Changed, Rect lastRect1, bool df2Changed, Rect lastRect2)
    {
        var ev = Event.current;
        var savedType = ev.type;
        var savedMouse = ev.mousePosition;

        // 1. GUIStyle.SetMouseTooltip
        GUI.tooltip = "";
        ev.mousePosition = new Vector2(20f, 20f);
        ev.type = EventType.Layout;
        s_SetMouseTooltip?.Invoke(null, new object[] { "layoutTip", new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.layout", GUI.tooltip);

        GUI.tooltip = "";
        ev.type = EventType.MouseDown;
        s_SetMouseTooltip?.Invoke(null, new object[] { "mdTip", new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.mouseDown", GUI.tooltip);

        GUI.tooltip = "";
        ev.type = EventType.Repaint;
        s_SetMouseTooltip?.Invoke(null, new object[] { "hitTip", new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.repaintHit", GUI.tooltip);
        Put("guiStyle.setMouseTooltip.repaintHitMouseTooltip", s_GuiMouseTooltip?.GetValue(null) as string ?? "null");

        GUI.tooltip = "";
        ev.mousePosition = new Vector2(100f, 100f);
        s_SetMouseTooltip?.Invoke(null, new object[] { "missTip", new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.repaintMiss", GUI.tooltip);

        GUI.tooltip = "";
        s_SetMouseTooltip?.Invoke(null, new object[] { "zeroRectTip", Rect.zero });
        Put("guiStyle.setMouseTooltip.zeroRect", GUI.tooltip);

        GUI.tooltip = "prevTip";
        ev.mousePosition = new Vector2(20f, 20f);
        s_SetMouseTooltip?.Invoke(null, new object[] { "", new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.emptyKeepsPrev", GUI.tooltip);

        GUI.tooltip = "prevTip";
        s_SetMouseTooltip?.Invoke(null, new object[] { null, new Rect(0, 0, 50, 50) });
        Put("guiStyle.setMouseTooltip.nullKeepsPrev", GUI.tooltip);

        GUI.tooltip = "";
        ev.type = savedType;
        ev.mousePosition = savedMouse;

        // 2. GUIUtility.s_EditorScreenPointOffset
        var origOffset = s_EditorScreenPointOffset != null ? (Vector2)s_EditorScreenPointOffset.GetValue(null) : Vector2.zero;
        Put("guiUtility.screenOffset.default", V(origOffset));
        var ptBefore = GUIUtility.GUIToScreenPoint(new Vector2(10f, 20f));
        s_EditorScreenPointOffset?.SetValue(null, new Vector2(15f, 25f));
        var offsetRead = s_EditorScreenPointOffset != null ? (Vector2)s_EditorScreenPointOffset.GetValue(null) : Vector2.zero;
        var ptAfter = GUIUtility.GUIToScreenPoint(new Vector2(10f, 20f));
        var roundtrip = GUIUtility.ScreenToGUIPoint(ptAfter);
        s_EditorScreenPointOffset?.SetValue(null, origOffset);
        Put("guiUtility.screenOffset.readBack", V(offsetRead));
        Put("guiUtility.screenOffset.guiToScreenDelta", V(ptAfter - ptBefore));
        Put("guiUtility.screenOffset.roundtrip", V(roundtrip));

        // 3. SceneView.AddCursorRect inside GUI across MouseDown, Repaint, MouseMove
        Put("sceneView.addCursorRect.inGui", Catch(() => s_AddCursorRect?.Invoke(null, new object[] { new Rect(0, 0, 20, 20), MouseCursor.Link })));
        ev.type = EventType.Repaint;
        Put("sceneView.addCursorRect.repaint", Catch(() => s_AddCursorRect?.Invoke(null, new object[] { new Rect(0, 0, 20, 20), MouseCursor.Link })));
        ev.type = EventType.MouseMove;
        Put("sceneView.addCursorRect.mouseMove", Catch(() => s_AddCursorRect?.Invoke(null, new object[] { new Rect(0, 0, 20, 20), MouseCursor.Link })));
        ev.type = savedType;

        // 4. EditorGUILayout.PowerSlider (string & GUIContent)
        Put("editorGuiLayout.powerSlider.stringValue", psStr);
        Put("editorGuiLayout.powerSlider.stringChanged", psStrChanged);
        Put("editorGuiLayout.powerSlider.contentValue", psContent);
        Put("editorGuiLayout.powerSlider.contentChanged", psContentChanged);

        // 5. EditorGUILayout.DelayedFloatField (SerializedProperty overloads)
        Put("editorGuiLayout.delayedFloat.prop.value", amountVal);
        Put("editorGuiLayout.delayedFloat.prop.changed", df1Changed);
        Put("editorGuiLayout.delayedFloat.prop.hasHeight", lastRect1.height > 0f);
        Put("editorGuiLayout.delayedFloat.propLabel.value", amountVal);
        Put("editorGuiLayout.delayedFloat.propLabel.changed", df2Changed);
        Put("editorGuiLayout.delayedFloat.propLabel.hasHeight", lastRect2.height > 0f);
    }

    void RecordOutsideGui()
    {
        RecordSceneViewCameraAndLifecycle();
        RecordSceneViewFilteringAndColors();
        RecordSceneViewCameraModeValidation();
        RecordSceneViewMathAndNavigation();
        RecordSceneViewMoveAndAlign();
        RecordWindowAndInspectorHelpers();
        RecordOutsideGuiErrors();
    }

    void RecordSceneViewCameraAndLifecycle()
    {
        var lastCamBefore = s_GetLastActiveSceneViewCamera?.Invoke(null, null) as Camera;
        Put("sceneView.lastActiveCam.before", lastCamBefore == null ? "null" : lastCamBefore.name);
        Put("sceneView.sceneViews.before", SceneView.sceneViews.Count);
        Put("sceneView.allCameras.before", SceneView.GetAllSceneCameras().Length);

        int createLastActiveChanges = 0;
        Action<SceneView, SceneView> onCreateLastChanged = (oldSv, newSv) => createLastActiveChanges++;
        SceneView.lastActiveSceneViewChanged += onCreateLastChanged;
        SceneView sv;
        try
        {
            sv = ScriptableObject.CreateInstance<SceneView>();
            Put("sceneView.lastActiveChanged.onCreate", createLastActiveChanges);
            var cam = sv.camera;
            Put("sceneView.camera.notNull", cam != null);
            if (cam != null)
            {
                Put("sceneView.camera.name", cam.name);
                Put("sceneView.camera.hideFlags", (int)cam.hideFlags);
                Put("sceneView.camera.goName", cam.gameObject.name);
                Put("sceneView.camera.goHideFlags", (int)cam.gameObject.hideFlags);
                Put("sceneView.camera.goSceneValid", cam.gameObject.scene.IsValid());
                Put("sceneView.camera.cameraType", (int)cam.cameraType);
                Put("sceneView.camera.enabled", cam.enabled);
                Put("sceneView.camera.orthographic", cam.orthographic);
                Put("sceneView.camera.fov", cam.fieldOfView);
                Put("sceneView.camera.nearClip", cam.nearClipPlane);
                Put("sceneView.camera.farClip", cam.farClipPlane);
                Put("sceneView.camera.cullingMask", cam.cullingMask);
            }
            Put("sceneView.sceneViews.afterCreate", SceneView.sceneViews.Count);
            Put("sceneView.allCameras.afterCreate", SceneView.GetAllSceneCameras().Length);
            var lastCamDuring = s_GetLastActiveSceneViewCamera?.Invoke(null, null) as Camera;
            Put("sceneView.lastActiveCam.during", ReferenceEquals(lastCamDuring, cam));
            Put("sceneView.lastActiveChanged.afterFirstRead", createLastActiveChanges);
            Put("sceneView.lastActive.afterCreate", ReferenceEquals(SceneView.lastActiveSceneView, sv));
        }
        finally
        {
            SceneView.lastActiveSceneViewChanged -= onCreateLastChanged;
        }

        var sv2 = ScriptableObject.CreateInstance<SceneView>();
        Put("sceneView.sceneViews.twoCreated", SceneView.sceneViews.Count);
        Put("sceneView.lastActive.afterSecond", ReferenceEquals(SceneView.lastActiveSceneView, sv) ? "sv1" : (ReferenceEquals(SceneView.lastActiveSceneView, sv2) ? "sv2" : "other"));

        // Verify lastActiveSceneViewChanged fires on destroy transitions, direct OnDestroy leaves camera/list intact, and OnDisable destroys camera
        int lastActiveChanges = 0;
        Action<SceneView, SceneView> onLastChanged = (oldSv, newSv) => lastActiveChanges++;
        SceneView.lastActiveSceneViewChanged += onLastChanged;
        try
        {
            var cam1 = sv.camera;
            DestroyImmediate(sv);
            Put("sceneView.camera.destroyedWithSv", cam1 == null);
            Put("sceneView.sceneViews.afterFirstDestroy", SceneView.sceneViews.Count);
            Put("sceneView.lastActive.afterFirstDestroy", ReferenceEquals(SceneView.lastActiveSceneView, sv2) ? "sv2" : (SceneView.lastActiveSceneView == null ? "null" : "other"));

            var cam2 = sv2.camera;
            sv2.OnDestroy();
            Put("sceneView.onDestroy.keepsCamera", cam2 != null);
            Put("sceneView.onDestroy.keepsSceneViewsCount", SceneView.sceneViews.Count);

            sv2.OnDisable();
            Put("sceneView.onDisable.destroysCamera", cam2 == null);
            Put("sceneView.onDisable.sceneViewsCount", SceneView.sceneViews.Count);
            Put("sceneView.onDisable.lastActive", SceneView.lastActiveSceneView == null ? "null" : "set");
            Put("sceneView.lastActiveChanged.count", lastActiveChanges);

            DestroyImmediate(sv2);
            Put("sceneView.sceneViews.afterBothDestroy", SceneView.sceneViews.Count);
            Put("sceneView.lastActive.afterBothDestroy", SceneView.lastActiveSceneView == null ? "null" : "set");
        }
        finally
        {
            SceneView.lastActiveSceneViewChanged -= onLastChanged;
        }
    }

    void RecordSceneViewFilteringAndColors()
    {
        Put("sceneView.selectedOutlineColor", V(SceneView.selectedOutlineColor));
        var sv = ScriptableObject.CreateInstance<SceneView>();
        Put("sceneView.filtering.default", sv.isUsingSceneFiltering);
        s_SetSceneViewFiltering?.Invoke(sv, new object[] { true });
        Put("sceneView.filtering.afterTrue", sv.isUsingSceneFiltering);
        s_SetSceneViewFiltering?.Invoke(sv, new object[] { false });
        Put("sceneView.filtering.afterFalse", sv.isUsingSceneFiltering);
        DestroyImmediate(sv);
    }

    void RecordSceneViewCameraModeValidation()
    {
        var sv = ScriptableObject.CreateInstance<SceneView>();
        var shaded = SceneView.GetBuiltinCameraMode(DrawCameraMode.Textured);
        var wire = SceneView.GetBuiltinCameraMode(DrawCameraMode.Wireframe);
        var texturedWire = SceneView.GetBuiltinCameraMode(DrawCameraMode.TexturedWire);
        var deferredDiffuse = SceneView.GetBuiltinCameraMode(DrawCameraMode.DeferredDiffuse);
        Put("sceneView.drawMode.enabledDefaultShaded", sv.IsCameraDrawModeEnabled(shaded));
        Put("sceneView.drawMode.enabledDefaultWire", sv.IsCameraDrawModeEnabled(wire));
        Put("sceneView.drawMode.enabledDefaultTexturedWire", sv.IsCameraDrawModeEnabled(texturedWire));
        Put("sceneView.drawMode.enabledDefaultDeferredDiffuse", sv.IsCameraDrawModeEnabled(deferredDiffuse));

        int callsA = 0, callsB = 0;
        Func<SceneView.CameraMode, bool> allowAll = mode => { callsA++; return true; };
        Func<SceneView.CameraMode, bool> blockWire = mode => { callsB++; return mode.drawMode != DrawCameraMode.Wireframe; };
        sv.onValidateCameraMode += blockWire;
        sv.onValidateCameraMode += allowAll;
        bool enShaded = sv.IsCameraDrawModeEnabled(shaded);
        bool enWire = sv.IsCameraDrawModeEnabled(wire);
        Put("sceneView.validateMode.enabledShaded", enShaded);
        Put("sceneView.validateMode.enabledWire", enWire);
        Put("sceneView.validateMode.callsA", callsA);
        Put("sceneView.validateMode.callsB", callsB);

        sv.onValidateCameraMode -= blockWire;
        callsA = 0; callsB = 0;
        bool enWireAfterUnsub = sv.IsCameraDrawModeEnabled(wire);
        Put("sceneView.validateMode.enabledWireAfterUnsub", enWireAfterUnsub);
        Put("sceneView.validateMode.callsAAfterUnsub", callsA);
        Put("sceneView.validateMode.callsBAfterUnsub", callsB);
        sv.onValidateCameraMode -= allowAll;

        sv.OnDisable();
        Put("sceneView.drawMode.destroyedCameraShaded", Catch(() => sv.IsCameraDrawModeEnabled(shaded)));
        Put("sceneView.drawMode.destroyedCameraWire", Catch(() => sv.IsCameraDrawModeEnabled(wire)));
        DestroyImmediate(sv);
    }

    void RecordSceneViewMathAndNavigation()
    {
        var sv = ScriptableObject.CreateInstance<SceneView>();

        // FixNegativeSize: positive unchanged
        sv.pivot = new Vector3(1f, 2f, 3f);
        sv.rotation = Quaternion.Euler(15f, 45f, 0f);
        sv.size = 10f;
        sv.FixNegativeSize();
        Put("sceneView.fixNeg.pos.pivot", V(sv.pivot));
        Put("sceneView.fixNeg.pos.rot", V(sv.rotation));
        Put("sceneView.fixNeg.pos.size", sv.size);

        // FixNegativeSize: negative size in perspective (default 60 deg fov)
        sv.orthographic = false;
        sv.pivot = new Vector3(1f, 2f, 3f);
        sv.rotation = Quaternion.Euler(15f, 45f, 0f);
        sv.size = -12f;
        sv.FixNegativeSize();
        Put("sceneView.fixNeg.neg.pivot", V(sv.pivot));
        Put("sceneView.fixNeg.neg.rot", V(sv.rotation));
        Put("sceneView.fixNeg.neg.size", sv.size);

        // FixNegativeSize: negative size in orthographic
        sv.orthographic = true;
        sv.pivot = new Vector3(1f, 2f, 3f);
        sv.rotation = Quaternion.Euler(15f, 45f, 0f);
        sv.size = -12f;
        sv.FixNegativeSize();
        Put("sceneView.fixNeg.ortho.pivot", V(sv.pivot));
        Put("sceneView.fixNeg.ortho.size", sv.size);

        // FixNegativeSize: negative size with 90 deg cameraSettings.fieldOfView
        sv.orthographic = false;
        sv.cameraSettings.fieldOfView = 90f;
        sv.pivot = new Vector3(1f, 2f, 3f);
        sv.rotation = Quaternion.Euler(15f, 45f, 0f);
        sv.size = -12f;
        sv.FixNegativeSize();
        Put("sceneView.fixNeg.fov90.pivot", V(sv.pivot));
        Put("sceneView.fixNeg.fov90.size", sv.size);

        // FixNegativeSize: divergent control — orthographic + 90 deg FOV still uses perspectiveFov
        sv.orthographic = true;
        sv.cameraSettings.fieldOfView = 90f;
        sv.pivot = new Vector3(1f, 2f, 3f);
        sv.rotation = Quaternion.Euler(15f, 45f, 0f);
        sv.size = -12f;
        sv.FixNegativeSize();
        Put("sceneView.fixNeg.orthoFov90.pivot", V(sv.pivot));
        Put("sceneView.fixNeg.orthoFov90.size", sv.size);

        // cameraDistance controls: perspective 60, perspective 90, ortho (camera.orthographic false vs true)
        sv.cameraSettings.fieldOfView = 60f;
        sv.orthographic = false;
        sv.camera.orthographic = false;
        sv.size = 10f;
        Put("sceneView.cameraDistance.persp60", sv.cameraDistance);
        sv.cameraSettings.fieldOfView = 90f;
        Put("sceneView.cameraDistance.persp90", sv.cameraDistance);
        sv.cameraSettings.fieldOfView = 60f;
        sv.orthographic = true;
        sv.camera.orthographic = false;
        Put("sceneView.cameraDistance.orthoCamFalse", sv.cameraDistance);
        sv.camera.orthographic = true;
        Put("sceneView.cameraDistance.orthoCamTrue", sv.cameraDistance);
        sv.camera.orthographic = false;

        // LookAt overloads
        sv.in2DMode = false;
        sv.orthographic = false;
        sv.pivot = Vector3.zero;
        sv.rotation = Quaternion.identity;
        sv.size = 10f;

        sv.LookAt(new Vector3(4f, 5f, 6f));
        Put("sceneView.lookAt1.pivot", V(sv.pivot));
        Put("sceneView.lookAt1.target", V(GetAnimVec3Target(sv)));
        Put("sceneView.lookAt1.size", sv.size);

        // Divergent controls: LookAt/LookAtDirect fix negative current size and Mathf.Abs(newSize)
        sv.size = -12f;
        sv.LookAt(new Vector3(4f, 5f, 6f));
        Put("sceneView.lookAt1.fixesNegSize", sv.size);
        sv.LookAt(Vector3.zero, Quaternion.identity, -15f, false, true);
        Put("sceneView.lookAt5.negNewSize", sv.size);
        sv.LookAtDirect(Vector3.zero, Quaternion.identity, -17f);
        Put("sceneView.lookAtDirect3.negNewSize", sv.size);
        sv.pivot = Vector3.zero;
        sv.rotation = Quaternion.identity;
        sv.size = 10f;

        var rotA = Quaternion.Euler(20f, 30f, 0f);
        sv.LookAt(new Vector3(7f, 8f, 9f), rotA);
        Put("sceneView.lookAt2.target", V(GetAnimVec3Target(sv)));
        Put("sceneView.lookAt2.rotTarget", V(GetAnimQuatTarget(sv)));

        sv.LookAt(new Vector3(1f, 2f, 3f), rotA, 25f);
        Put("sceneView.lookAt3.targetSize", GetTargetSize(sv));

        sv.LookAt(new Vector3(2f, 3f, 4f), rotA, 15f, true);
        Put("sceneView.lookAt4.orthoTarget", GetAnimBoolTarget(sv));
        Put("sceneView.lookAt4.targetSize", GetTargetSize(sv));

        var rotB = Quaternion.Euler(35f, -60f, 0f);
        sv.LookAt(new Vector3(10f, 20f, 30f), rotB, 18f, false, true);
        Put("sceneView.lookAt5.instant.pivot", V(sv.pivot));
        Put("sceneView.lookAt5.instant.rot", V(sv.rotation));
        Put("sceneView.lookAt5.instant.size", sv.size);
        Put("sceneView.lookAt5.instant.ortho", sv.orthographic);

        sv.LookAt(new Vector3(50f, 60f, 70f), rotA, 40f, true, false);
        Put("sceneView.lookAt5.anim.pivot", V(sv.pivot));
        Put("sceneView.lookAt5.anim.pivotTarget", V(GetAnimVec3Target(sv)));
        Put("sceneView.lookAt5.anim.size", sv.size);
        Put("sceneView.lookAt5.anim.targetSize", GetTargetSize(sv));
        Put("sceneView.lookAt5.anim.ortho", sv.orthographic);
        Put("sceneView.lookAt5.anim.orthoTarget", GetAnimBoolTarget(sv));

        // LookAt in 2D mode
        sv.in2DMode = true;
        sv.LookAt(new Vector3(3f, 4f, 5f), rotB, 14f, false, true);
        Put("sceneView.lookAt2D.pivot", V(sv.pivot));
        Put("sceneView.lookAt2D.rot", V(sv.rotation));
        Put("sceneView.lookAt2D.size", sv.size);
        Put("sceneView.lookAt2D.ortho", sv.orthographic);
        sv.in2DMode = false;

        // LookAtDirect overloads
        var rotC = Quaternion.Euler(10f, 90f, 0f);
        sv.LookAtDirect(new Vector3(-3f, 6f, -9f), rotC);
        Put("sceneView.lookAtDirect2.pivot", V(sv.pivot));
        Put("sceneView.lookAtDirect2.rot", V(sv.rotation));
        Put("sceneView.lookAtDirect2.size", sv.size);

        sv.LookAtDirect(new Vector3(8f, -2f, 4f), rotA, 22f);
        Put("sceneView.lookAtDirect3.pivot", V(sv.pivot));
        Put("sceneView.lookAtDirect3.rot", V(sv.rotation));
        Put("sceneView.lookAtDirect3.size", sv.size);

        // Frame(Bounds, bool)
        sv.orthographic = false;
        sv.rotation = Quaternion.identity;
        bool framedPersp = sv.Frame(new Bounds(new Vector3(5f, 6f, 7f), new Vector3(4f, 6f, 8f)), true);
        Put("sceneView.frame.persp.ret", framedPersp);
        Put("sceneView.frame.persp.pivot", V(sv.pivot));
        Put("sceneView.frame.persp.size", sv.size);

        sv.orthographic = true;
        bool framedOrtho = sv.Frame(new Bounds(new Vector3(5f, 6f, 7f), new Vector3(4f, 6f, 8f)), true);
        Put("sceneView.frame.ortho.ret", framedOrtho);
        Put("sceneView.frame.ortho.pivot", V(sv.pivot));
        Put("sceneView.frame.ortho.size", sv.size);

        sv.orthographic = false;
        bool framedZero = sv.Frame(new Bounds(new Vector3(1f, 2f, 3f), Vector3.zero), true);
        Put("sceneView.frame.zero.ret", framedZero);
        Put("sceneView.frame.zero.pivot", V(sv.pivot));
        Put("sceneView.frame.zero.size", sv.size);

        bool framedTiny = sv.Frame(new Bounds(new Vector3(2f, 3f, 4f), new Vector3(0.001f, 0.001f, 0.001f)), true);
        Put("sceneView.frame.tiny.ret", framedTiny);
        Put("sceneView.frame.tiny.size", sv.size);

        var pivotBeforeInf = sv.pivot;
        var sizeBeforeInf = sv.size;
        bool framedInf = sv.Frame(new Bounds(Vector3.zero, new Vector3(float.PositiveInfinity, 1f, 1f)), true);
        Put("sceneView.frame.inf.ret", framedInf);
        Put("sceneView.frame.inf.unchanged", sv.pivot == pivotBeforeInf && sv.size == sizeBeforeInf);

        bool framedAnim = sv.Frame(new Bounds(new Vector3(12f, 13f, 14f), new Vector3(2f, 2f, 2f)), false);
        Put("sceneView.frame.anim.ret", framedAnim);
        Put("sceneView.frame.anim.pivotTarget", V(GetAnimVec3Target(sv)));
        Put("sceneView.frame.anim.targetSize", GetTargetSize(sv));

        // Divergent control: Frame uses m_Ortho.value (false), not m_Ortho.target (true)
        sv.LookAt(Vector3.zero, Quaternion.identity, 10f, false, true);
        sv.LookAt(Vector3.zero, Quaternion.identity, 10f, true, false);
        sv.Frame(new Bounds(Vector3.one, Vector3.one), true);
        Put("sceneView.frame.usesOrthoValue", sv.orthographic);

        DestroyImmediate(sv);
    }

    void RecordSceneViewMoveAndAlign()
    {
        var sv = ScriptableObject.CreateInstance<SceneView>();
        sv.in2DMode = false;
        sv.orthographic = false;
        sv.LookAt(new Vector3(3f, 4f, 5f), Quaternion.identity, 10f, false, true);

        var go1 = new GameObject("MoveTarget");
        go1.transform.position = new Vector3(10f, 20f, 30f);
        sv.MoveToView(go1.transform);
        Put("sceneView.moveToView.target", V(go1.transform.position));
        Put("sceneView.moveToView.null", Catch(() => sv.MoveToView(null)));

        // MoveToView() with selection in Center vs Pivot mode
        var prevSel = Selection.objects;
        var prevActive = Selection.activeObject;
        var prevPivotMode = Tools.pivotMode;
        var goA = new GameObject("MoveSelA");
        var goB = new GameObject("MoveSelB");

        Tools.pivotMode = PivotMode.Center;
        goA.transform.position = new Vector3(2f, 0f, 0f);
        goB.transform.position = new Vector3(10f, 0f, 0f);
        Selection.objects = new Object[] { goB, goA };
        Put("sceneView.moveToView.center.handlePos", V(Tools.handlePosition));
        sv.MoveToView();
        Put("sceneView.moveToView.center.selA", V(goA.transform.position));
        Put("sceneView.moveToView.center.selB", V(goB.transform.position));

        Tools.pivotMode = PivotMode.Pivot;
        goA.transform.position = new Vector3(2f, 0f, 0f);
        goB.transform.position = new Vector3(10f, 0f, 0f);
        Selection.objects = new Object[] { goB, goA };
        Put("sceneView.moveToView.pivot.handlePos", V(Tools.handlePosition));
        sv.MoveToView();
        Put("sceneView.moveToView.pivot.selA", V(goA.transform.position));
        Put("sceneView.moveToView.pivot.selB", V(goB.transform.position));

        Selection.objects = Array.Empty<Object>();
        Put("sceneView.moveToView.emptySel", Catch(() => sv.MoveToView()));
        Tools.pivotMode = prevPivotMode;
        Selection.objects = prevSel;
        Selection.activeObject = prevActive;

        // AlignViewToObject
        var goAlign = new GameObject("AlignTarget");
        goAlign.transform.position = new Vector3(2f, 3f, 4f);
        goAlign.transform.rotation = Quaternion.Euler(10f, 20f, 30f);
        sv.LookAt(Vector3.zero, Quaternion.identity, 10f, false, true);
        sv.AlignViewToObject(goAlign.transform);
        Put("sceneView.align.pivotTarget", V(GetAnimVec3Target(sv)));
        Put("sceneView.align.rotTarget", V(GetAnimQuatTarget(sv)));
        Put("sceneView.align.targetSize", GetTargetSize(sv));
        Put("sceneView.align.camTargetPos", V(GetCameraTargetPosition(sv)));
        Put("sceneView.align.null", Catch(() => sv.AlignViewToObject(null)));

        // AlignViewToObject in 2D mode
        sv.in2DMode = true;
        sv.LookAt(Vector3.zero, Quaternion.identity, 10f, true, true);
        sv.AlignViewToObject(goAlign.transform);
        Put("sceneView.align2D.pivotTarget", V(GetAnimVec3Target(sv)));
        Put("sceneView.align2D.rotTarget", V(GetAnimQuatTarget(sv)));
        Put("sceneView.align2D.rot", V(sv.rotation));
        Put("sceneView.align2D.ortho", sv.orthographic);

        // AlignViewToObject divergent controls: size != 10 resets to 10; 3D orthographic uses 0 offset
        sv.in2DMode = false;
        sv.LookAt(Vector3.zero, Quaternion.identity, 25f, false, true);
        goAlign.transform.position = new Vector3(2f, 3f, 4f);
        goAlign.transform.rotation = Quaternion.identity;
        sv.AlignViewToObject(goAlign.transform);
        Put("sceneView.align.size25.size", sv.size);
        Put("sceneView.align.size25.pivotTarget", V(GetAnimVec3Target(sv)));

        sv.LookAt(Vector3.zero, Quaternion.identity, 10f, true, true);
        sv.AlignViewToObject(goAlign.transform);
        Put("sceneView.align.ortho3D.pivotTarget", V(GetAnimVec3Target(sv)));

        // MoveToView() fixes negative size before computing delta
        sv.in2DMode = false;
        sv.LookAt(new Vector3(1f, 2f, 3f), Quaternion.identity, 10f, false, true);
        sv.size = -12f;
        go1.transform.position = Vector3.zero;
        Selection.objects = new Object[] { go1 };
        sv.MoveToView();
        Put("sceneView.moveToView.fixesNegSize", sv.size);
        Put("sceneView.moveToView.afterNegPos", V(go1.transform.position));
        Selection.objects = prevSel;
        Selection.activeObject = prevActive;

        DestroyImmediate(go1);
        DestroyImmediate(goA);
        DestroyImmediate(goB);
        DestroyImmediate(goAlign);
        DestroyImmediate(sv);
    }

    void RecordWindowAndInspectorHelpers()
    {
        // PlayModeView.RepaintAll
        Put("playModeView.repaintAll", Catch(() => s_PlayModeViewRepaintAll?.Invoke(null, null)));

        // EditorWindow.GetWindowDontShow<T> + namespaced title + GetWindow reuse
        var getDontShow = s_GetWindowDontShow?.MakeGenericMethod(typeof(ProbeAuxWindow));
        var w1 = getDontShow?.Invoke(null, null) as ProbeAuxWindow;
        Put("editorWindow.getDontShow.notNull", w1 != null);
        Put("editorWindow.getDontShow.hasOpen", EditorWindow.HasOpenInstances<ProbeAuxWindow>());
        EditorWindow.FocusWindowIfItsOpen<ProbeAuxWindow>();
        Put("editorWindow.focusIfOpen.unshownFocusCalls", w1.FocusCalls);
        Put("editorWindow.focusIfOpen.nullType", Catch(() => EditorWindow.FocusWindowIfItsOpen(null)));
        var w2 = getDontShow?.Invoke(null, null) as ProbeAuxWindow;
        Put("editorWindow.getDontShow.reusesSame", ReferenceEquals(w1, w2));

        var getDontShowNs = s_GetWindowDontShow?.MakeGenericMethod(typeof(ProbeNs.NamespacedAuxWindow));
        var wNs = getDontShowNs?.Invoke(null, null) as ProbeNs.NamespacedAuxWindow;
        Put("editorWindow.getDontShow.nsTitle", wNs != null ? wNs.titleContent.text : "null");
        var wNsGet = EditorWindow.GetWindow<ProbeNs.NamespacedAuxWindow>(false, null, false);
        Put("editorWindow.getDontShow.thenGetWindowSame", ReferenceEquals(wNs, wNsGet));
        if (wNs != null) DestroyImmediate(wNs);

        // EditorWindow.baseRootVisualElement
        var baseRoot = s_BaseRootVisualElement?.GetValue(w1) as VisualElement;
        var rootVe = w1.rootVisualElement;
        Put("editorWindow.baseRoot.notNull", baseRoot != null);
        Put("editorWindow.baseRoot.sameAsRoot", ReferenceEquals(baseRoot, rootVe));

        // EditorWindow.RepaintImmediately / OnResized / OnBackingScaleFactorChanged / DisableViewDataPersistence / ShowTooltip
        Put("editorWindow.repaintImmediately", Catch(() => s_RepaintImmediately?.Invoke(w1, null)));
        Put("editorWindow.onResized", Catch(() => s_OnResized?.Invoke(w1, null)));
        Put("editorWindow.onBackingScale", Catch(() => w1.InvokeBackingScaleFactorChanged()));
        Put("editorWindow.onBackingScaleCalls", w1.BackingScaleCalls);
        Put("editorWindow.disableViewData", Catch(() => s_DisableViewDataPersistence?.Invoke(w1, null)));
        Put("editorWindow.rootViewDataKeyAfterDisable", rootVe.viewDataKey ?? "null");
        Put("editorWindow.showTooltip", Catch(() => s_ShowTooltip?.Invoke(w1, null)));

        w1.Close();

        // EditorWindow.ShowWithMode / ShowPopupWithMode across ShowModes (panel attachment, CreateGUI, idempotency)
        var wm1 = ScriptableObject.CreateInstance<ProbeModeWindow>();
        var showModePopup = s_ShowModeType != null ? Enum.ToObject(s_ShowModeType, 1) : null;
        Put("editorWindow.showWithMode", Catch(() => s_ShowWithMode?.Invoke(wm1, new[] { showModePopup })));
        Put("editorWindow.showWithMode.hasOpen", EditorWindow.HasOpenInstances<ProbeModeWindow>());
        Put("editorWindow.showWithMode.popupHasPanel", wm1.rootVisualElement.panel != null);
        Put("editorWindow.showWithMode.popupCreateGui", wm1.CreateGuiCalls);
        s_ShowWithMode?.Invoke(wm1, new[] { showModePopup });
        Put("editorWindow.showWithMode.popupCreateGuiAfterSecondShow", wm1.CreateGuiCalls);
        wm1.Close();

        var wmNormal = ScriptableObject.CreateInstance<ProbeModeWindow>();
        var showModeNormal = s_ShowModeType != null ? Enum.ToObject(s_ShowModeType, 0) : null;
        Put("editorWindow.showWithMode.normal", Catch(() => s_ShowWithMode?.Invoke(wmNormal, new[] { showModeNormal })));
        Put("editorWindow.showWithMode.normalHasPanel", wmNormal.rootVisualElement.panel != null);
        Put("editorWindow.showWithMode.normalCreateGui", wmNormal.CreateGuiCalls);
        wmNormal.Close();

        var wmUtil = ScriptableObject.CreateInstance<ProbeModeWindow>();
        var showModeUtil = s_ShowModeType != null ? Enum.ToObject(s_ShowModeType, 2) : null;
        Put("editorWindow.showWithMode.utility", Catch(() => s_ShowWithMode?.Invoke(wmUtil, new[] { showModeUtil })));
        Put("editorWindow.showWithMode.utilityHasPanel", wmUtil.rootVisualElement.panel != null);
        Put("editorWindow.showWithMode.utilityCreateGui", wmUtil.CreateGuiCalls);
        wmUtil.Close();

        var wmAux = ScriptableObject.CreateInstance<ProbeModeWindow>();
        var showModeAux = s_ShowModeType != null ? Enum.ToObject(s_ShowModeType, 5) : null;
        Put("editorWindow.showWithMode.aux", Catch(() => s_ShowWithMode?.Invoke(wmAux, new[] { showModeAux })));
        Put("editorWindow.showWithMode.auxHasPanel", wmAux.rootVisualElement.panel != null);
        Put("editorWindow.showWithMode.auxCreateGui", wmAux.CreateGuiCalls);
        wmAux.Close();

        var wm2 = ScriptableObject.CreateInstance<ProbeModeWindow>();
        Put("editorWindow.showPopupWithMode.noFocus", Catch(() => s_ShowPopupWithMode?.Invoke(wm2, new[] { showModePopup, false })));
        Put("editorWindow.showPopupWithMode.hasOpen", EditorWindow.HasOpenInstances<ProbeModeWindow>());
        Put("editorWindow.showPopupWithMode.noFocusHasPanel", wm2.rootVisualElement.panel != null);
        Put("editorWindow.showPopupWithMode.noFocusCreateGui", wm2.CreateGuiCalls);
        s_ShowPopupWithMode?.Invoke(wm2, new[] { showModePopup, false });
        Put("editorWindow.showPopupWithMode.noFocusCreateGuiAfterSecondShow", wm2.CreateGuiCalls);
        wm2.Close();

        var wm3 = ScriptableObject.CreateInstance<ProbeModeWindow>();
        Put("editorWindow.showPopupWithMode.giveFocus", Catch(() => s_ShowPopupWithMode?.Invoke(wm3, new[] { showModePopup, true })));
        Put("editorWindow.showPopupWithMode.giveFocusHasPanel", wm3.rootVisualElement.panel != null);
        Put("editorWindow.showPopupWithMode.giveFocusCreateGui", wm3.CreateGuiCalls);
        wm3.Close();

        // InspectorWindow.isLocked & ActiveEditorTracker.isLocked & RefreshInspectors
        if (s_InspectorWindowType != null && s_InspectorIsLocked != null)
        {
            var selGo = new GameObject("InspLockTarget");
            var otherGo = new GameObject("InspOtherTarget");
            var prevSel = Selection.activeGameObject;

            Selection.activeGameObject = null;
            var inspEmpty = ScriptableObject.CreateInstance(s_InspectorWindowType) as EditorWindow;
            s_InspectorIsLocked.SetValue(inspEmpty, true);
            Put("inspector.isLocked.emptySelection", (bool)s_InspectorIsLocked.GetValue(inspEmpty));
            DestroyImmediate(inspEmpty);

            // Standalone ActiveEditorTracker lock/unlock with empty vs non-empty selection + isDirty + destroyed locked target
            var standalone = new ActiveEditorTracker();
            Selection.activeGameObject = null;
            standalone.isLocked = true;
            Put("tracker.standalone.lockEmpty", standalone.isLocked);
            Selection.activeGameObject = selGo;
            standalone.ClearDirty();
            standalone.isLocked = true;
            Put("tracker.standalone.lockSelected", standalone.isLocked);
            Put("tracker.standalone.dirtyAfterLock", standalone.isDirty);
            Selection.activeGameObject = otherGo;
            var standaloneLocked = new System.Collections.Generic.List<Object>();
            s_GetObjectsLockedByThisTracker?.Invoke(standalone, new object[] { standaloneLocked });
            Put("tracker.standalone.lockedTarget", standaloneLocked.Count > 0 && standaloneLocked[0] != null ? standaloneLocked[0].name : "none");
            standalone.ClearDirty();
            standalone.isLocked = false;
            Put("tracker.standalone.afterUnlock", standalone.isLocked);
            Put("tracker.standalone.dirtyAfterUnlock", standalone.isDirty);

            var ephemeralGo = new GameObject("InspEphemeralLock");
            Selection.activeGameObject = ephemeralGo;
            standalone.isLocked = true;
            DestroyImmediate(ephemeralGo);
            var destroyedLocked = new System.Collections.Generic.List<Object>();
            s_GetObjectsLockedByThisTracker?.Invoke(standalone, new object[] { destroyedLocked });
            Put("tracker.standalone.afterDestroyLockedCount", destroyedLocked.Count);
            Put("tracker.standalone.afterDestroyStillLocked", standalone.isLocked);
            standalone.Destroy();

            Selection.activeGameObject = selGo;
            var insp = ScriptableObject.CreateInstance(s_InspectorWindowType) as EditorWindow;
            var tracker = s_PropertyEditorTracker?.GetValue(insp) as ActiveEditorTracker;
            Put("inspector.trackerNotNull", tracker != null);
            bool initLocked = (bool)s_InspectorIsLocked.GetValue(insp);
            s_InspectorIsLocked.SetValue(insp, true);
            bool afterTrue = (bool)s_InspectorIsLocked.GetValue(insp);
            bool trackerAfterTrue = tracker != null && tracker.isLocked;
            Selection.activeGameObject = otherGo;
            var lockedList = new System.Collections.Generic.List<Object>();
            if (tracker != null) s_GetObjectsLockedByThisTracker?.Invoke(tracker, new object[] { lockedList });
            string lockedTargetName = lockedList.Count > 0 && lockedList[0] != null ? lockedList[0].name : "none";
            s_InspectorIsLocked.SetValue(insp, false);
            bool afterFalse = (bool)s_InspectorIsLocked.GetValue(insp);
            if (tracker != null) s_GetObjectsLockedByThisTracker?.Invoke(tracker, new object[] { lockedList });
            Put("inspector.isLocked.init", initLocked);
            Put("inspector.isLocked.afterTrue", afterTrue);
            Put("inspector.isLocked.trackerAfterTrue", trackerAfterTrue);
            Put("inspector.isLocked.lockedKeepsTarget", lockedTargetName);
            Put("inspector.isLocked.afterFalse", afterFalse);
            Put("inspector.isLocked.unlockedCount", lockedList.Count);
            Put("inspector.refreshInspectors", Catch(() => s_RefreshInspectors?.Invoke(null, null)));
            DestroyImmediate(insp);
            Selection.activeGameObject = prevSel;
            DestroyImmediate(selGo);
            DestroyImmediate(otherGo);
        }
    }

    void RecordOutsideGuiErrors()
    {
        var amountProp = m_Serialized.FindProperty("amount");
        Put("outside.iconButton", Catch(() => s_GuiIconButton?.Invoke(null, new object[] { 1234, s_GuiIconRect, new GUIContent("G"), m_BtnStyle })));
        Put("outside.delayedFloat.prop", Catch(() => EditorGUILayout.DelayedFloatField(amountProp)));
        Put("outside.powerSlider", Catch(() => s_LayoutPowerSliderStr?.Invoke(null, new object[] { "P", 1f, 0f, 2f, 2f, Array.Empty<GUILayoutOption>() })));
        Put("outside.addCursorRect", Catch(() => s_AddCursorRect?.Invoke(null, new object[] { new Rect(0, 0, 10, 10), MouseCursor.Link })));
        GUI.tooltip = "";
        Put("outside.setMouseTooltip", Catch(() => s_SetMouseTooltip?.Invoke(null, new object[] { "outTip", new Rect(0, 0, 10, 10) })));
        Put("outside.setMouseTooltip.tooltipValue", GUI.tooltip);
        Put("outside.setMouseTooltip.mouseTooltipValue", s_GuiMouseTooltip?.GetValue(null) as string ?? "null");
        GUI.tooltip = "";
    }

    static Vector3 GetAnimVec3Target(SceneView sv) => (s_SvPosition?.GetValue(sv) as AnimVector3)?.target ?? Vector3.zero;
    static Quaternion GetAnimQuatTarget(SceneView sv) => (s_SvRotation?.GetValue(sv) as AnimQuaternion)?.target ?? Quaternion.identity;
    static bool GetAnimBoolTarget(SceneView sv) => (s_SvOrtho?.GetValue(sv) as AnimBool)?.target ?? false;
    static float GetTargetSize(SceneView sv) => s_SvTargetSize != null ? (float)s_SvTargetSize.GetValue(sv) : float.NaN;
    static Vector3 GetCameraTargetPosition(SceneView sv) => s_SvCameraTargetPosition != null ? (Vector3)s_SvCameraTargetPosition.GetValue(sv) : Vector3.zero;

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
        if (m_PanelRt != null)
        {
            m_PanelRt.Release();
            Destroy(m_PanelRt);
        }
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    static string Catch(Action action)
    {
        try
        {
            action();
            return "ok";
        }
        catch (TargetInvocationException tie)
        {
            var inner = tie.InnerException ?? tie;
            return inner.GetType().Name;
        }
        catch (Exception ex)
        {
            return ex.GetType().Name;
        }
    }

    static object[] V(Vector2 v) => new object[] { v.x, v.y };
    static object[] V(Vector3 v) => new object[] { v.x, v.y, v.z };
    static object[] V(Quaternion q)
    {
        if (q.w < 0f || (q.w == 0f && (q.x < 0f || (q.x == 0f && (q.y < 0f || (q.y == 0f && q.z < 0f))))))
            q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
        return new object[] { q.x, q.y, q.z, q.w };
    }
    static object[] V(Color c) => new object[] { c.r, c.g, c.b, c.a };

    void Put(string key, object value) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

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
