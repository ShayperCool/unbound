#pragma warning disable CS0618
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public sealed class HeaderProbeTarget : ScriptableObject
{
    public int counter = 7;
    public string label = "alpha";
}

[CustomEditor(typeof(HeaderProbeTarget))]
public sealed class HeaderProbeEditor : Editor
{
    public int OnInspectorGuiCalls;
    public int OnHeaderGuiCalls;
    public int OnHeaderControlsCalls;
    public int OnHeaderIconCalls;
    public int OnHeaderTitleCalls;
    public int DrawHeaderHelpCalls;
    public Rect LastIconRect;
    public Rect LastTitleRect;
    public string LastHeaderTitle;
    public Rect LastHelpInputRect;
    public Rect LastHelpReturnRect;
    public bool CallBaseOnHeaderGui = true;
    public bool CustomUseDefaultMargins = true;

    public void SetHasUnsavedChanges(bool value) => hasUnsavedChanges = value;

    public override bool UseDefaultMargins() => CustomUseDefaultMargins;

    public override void OnInspectorGUI()
    {
        OnInspectorGuiCalls++;
        base.OnInspectorGUI();
    }

    protected override void OnHeaderGUI()
    {
        OnHeaderGuiCalls++;
        if (CallBaseOnHeaderGui)
            base.OnHeaderGUI();
    }

    internal void ResetCounters()
    {
        OnInspectorGuiCalls = 0;
        OnHeaderGuiCalls = 0;
        OnHeaderControlsCalls = 0;
        OnHeaderIconCalls = 0;
        OnHeaderTitleCalls = 0;
        DrawHeaderHelpCalls = 0;
        LastIconRect = default;
        LastTitleRect = default;
        LastHeaderTitle = null;
        LastHelpInputRect = default;
        LastHelpReturnRect = default;
    }
}

public sealed class DropDownProbeWindow : EditorWindow
{
    public int CreateGuiCalls;
    void CreateGUI() => CreateGuiCalls++;
}

public sealed class HeaderProbePopupContent : PopupWindowContent
{
    public readonly List<string> Calls = new List<string>();
    public Rect LastGuiRect;
    public Vector2 WantedSize = new Vector2(140, 84);

    public override void OnOpen() => Calls.Add(editorWindow != null ? "open" : "open-null");
    public override void OnClose() => Calls.Add("close");
    public override Vector2 GetWindowSize()
    {
        Calls.Add("size");
        return WantedSize;
    }
    public override VisualElement CreateGUI()
    {
        Calls.Add("create");
        return null;
    }
    public override void OnGUI(Rect rect)
    {
        Calls.Add("gui");
        LastGuiRect = rect;
    }
}

public sealed class EditorHeaderDropdownsProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    RenderTexture m_PanelRt;
    HeaderProbeTarget m_TargetA;
    HeaderProbeTarget m_TargetB;
    HeaderProbeEditor m_EditorA;
    SerializedObject m_SerializedA;
    HeaderProbeTarget m_MismatchAsset;
    Editor m_MismatchEditor;
    Editor m_PlayerSettingsEditor;
    int m_PostIconLayoutCalls;
    bool m_PostIconLayoutRecorded;
    int m_GuiStage;
    EventType m_SubEventType;
    Vector2 m_SubMousePos;
    bool m_GuiPassRecorded;
    Rect m_StageRect;
    int m_NotifyBtnClicks;
    bool m_LargeSplitMainClicked;
    bool m_LargeSplitDropClicked;
    bool m_LargeSplitDisabledClicked;
    bool m_BtnDropMainClicked;
    bool m_BtnDropRightClicked;
    int m_BtnDropRightEvAfter;
    int m_BtnDropRightHotAfter;
    int m_BtnDropRightStages;

    const BindingFlags StaticAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    const BindingFlags InstanceAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    static readonly MethodInfo s_DoDrawDefaultInspectorSO = typeof(Editor).GetMethod("DoDrawDefaultInspector", StaticAny, null, new[] { typeof(SerializedObject) }, null);
    static readonly MethodInfo s_DoDrawDefaultInspectorInst = typeof(Editor).GetMethod("DoDrawDefaultInspector", InstanceAny, null, Type.EmptyTypes, null);
    static readonly MethodInfo s_OnHeaderControlsGUI = typeof(Editor).GetMethod("OnHeaderControlsGUI", InstanceAny, null, Type.EmptyTypes, null);
    static readonly MethodInfo s_ShowOpenButton = typeof(Editor).GetMethod("ShowOpenButton", InstanceAny, null, new[] { typeof(Object[]), typeof(bool) }, null);
    static readonly MethodInfo s_OnHeaderIconGUI = typeof(Editor).GetMethod("OnHeaderIconGUI", InstanceAny, null, new[] { typeof(Rect) }, null);
    static readonly MethodInfo s_OnHeaderTitleGUI = typeof(Editor).GetMethod("OnHeaderTitleGUI", InstanceAny, null, new[] { typeof(Rect), typeof(string) }, null);
    static readonly MethodInfo s_DrawHeaderHelpAndSettingsGUI = typeof(Editor).GetMethod("DrawHeaderHelpAndSettingsGUI", InstanceAny, null, new[] { typeof(Rect) }, null);
    static readonly MethodInfo s_DrawHeaderGUI2 = typeof(Editor).GetMethod("DrawHeaderGUI", StaticAny, null, new[] { typeof(Editor), typeof(string) }, null);
    static readonly MethodInfo s_DrawHeaderGUI3 = typeof(Editor).GetMethod("DrawHeaderGUI", StaticAny, null, new[] { typeof(Editor), typeof(string), typeof(float) }, null);
    static readonly MethodInfo s_CheckForMainObjectNameMismatch = typeof(Editor).GetMethod("CheckForMainObjectNameMismatch", StaticAny, null, new[] { typeof(Editor) }, null);
    static readonly MethodInfo s_DrawNotification = typeof(Editor).GetMethod("DrawNotification", StaticAny, null, new[] { typeof(Texture), typeof(string), typeof(string), typeof(Action) }, null);
    static readonly MethodInfo s_DrawPostIconContent = typeof(Editor).GetMethod("DrawPostIconContent", InstanceAny, null, new[] { typeof(Rect) }, null);
    static readonly FieldInfo s_OnPostIconGUI = typeof(Editor).GetField("OnPostIconGUI", StaticAny);
    static readonly Type s_OnEditorGUIDelegateType = typeof(Editor).GetNestedType("OnEditorGUIDelegate", BindingFlags.NonPublic | BindingFlags.Public);

    static readonly Type s_PopupLocationType = typeof(EditorWindow).Assembly.GetType("UnityEditor.PopupLocation");
    static readonly Type s_PopupLocationArrayType = s_PopupLocationType?.MakeArrayType();
    static readonly Type s_ShowModeType = typeof(EditorWindow).Assembly.GetType("UnityEditor.ShowMode");

    static readonly MethodInfo s_ShowAsDropDown3 = s_PopupLocationArrayType == null ? null :
        typeof(EditorWindow).GetMethod("ShowAsDropDown", InstanceAny, null, new[] { typeof(Rect), typeof(Vector2), s_PopupLocationArrayType }, null);
    static readonly MethodInfo s_ShowAsDropDown4 = (s_PopupLocationArrayType == null || s_ShowModeType == null) ? null :
        typeof(EditorWindow).GetMethod("ShowAsDropDown", InstanceAny, null, new[] { typeof(Rect), typeof(Vector2), s_PopupLocationArrayType, s_ShowModeType }, null);
    static readonly MethodInfo s_ShowAsDropDown5 = (s_PopupLocationArrayType == null || s_ShowModeType == null) ? null :
        typeof(EditorWindow).GetMethod("ShowAsDropDown", InstanceAny, null, new[] { typeof(Rect), typeof(Vector2), s_PopupLocationArrayType, s_ShowModeType, typeof(bool) }, null);
    static readonly MethodInfo s_ShowAsDropDownFitToScreen = s_PopupLocationArrayType == null ? null :
        typeof(EditorWindow).GetMethod("ShowAsDropDownFitToScreen", InstanceAny, null, new[] { typeof(Rect), typeof(Vector2), s_PopupLocationArrayType }, null);

    static readonly MethodInfo s_PopupShow3 = s_PopupLocationArrayType == null ? null :
        typeof(UnityEditor.PopupWindow).GetMethod("Show", StaticAny, null, new[] { typeof(Rect), typeof(PopupWindowContent), s_PopupLocationArrayType }, null);
    static readonly MethodInfo s_PopupShow4 = (s_PopupLocationArrayType == null || s_ShowModeType == null) ? null :
        typeof(UnityEditor.PopupWindow).GetMethod("Show", StaticAny, null, new[] { typeof(Rect), typeof(PopupWindowContent), s_PopupLocationArrayType, s_ShowModeType }, null);
    static readonly MethodInfo s_PopupInit = (s_PopupLocationArrayType == null || s_ShowModeType == null) ? null :
        typeof(UnityEditor.PopupWindow).GetMethod("Init", InstanceAny, null, new[] { typeof(Rect), typeof(PopupWindowContent), s_PopupLocationArrayType, s_ShowModeType, typeof(bool) }, null);
    static readonly MethodInfo s_PopupOnGUI = typeof(UnityEditor.PopupWindow).GetMethod("OnGUI", InstanceAny, null, Type.EmptyTypes, null);

    static readonly Type s_MenuItemType = typeof(GenericMenu).GetNestedType("MenuItem", BindingFlags.NonPublic | BindingFlags.Public);
    static readonly PropertyInfo s_MenuItemsProp = typeof(GenericMenu).GetProperty("menuItems", InstanceAny);
    static readonly MethodInfo s_MenuDropDown2 = typeof(GenericMenu).GetMethod("DropDown", InstanceAny, null, new[] { typeof(Rect), typeof(bool) }, null);
    static readonly MethodInfo s_MenuDropDownScreen = typeof(GenericMenu).GetMethod("DropDownScreenSpace", InstanceAny, null, new[] { typeof(Rect), typeof(bool) }, null);
    static readonly MethodInfo s_MenuPopup = typeof(GenericMenu).GetMethod("Popup", InstanceAny, null, new[] { typeof(Rect), typeof(int) }, null);
    static readonly MethodInfo s_MenuObjectContext = typeof(GenericMenu).GetMethod("ObjectContextDropDown", InstanceAny, null, new[] { typeof(Rect), typeof(Object[]), typeof(int) }, null);

    static readonly Type s_GuiContentsType = typeof(EditorGUI).GetNestedType("GUIContents", BindingFlags.NonPublic | BindingFlags.Public);
    static readonly PropertyInfo s_TitleSettingsIcon = s_GuiContentsType?.GetProperty("titleSettingsIcon", StaticAny);
    static readonly PropertyInfo s_HelpIcon = s_GuiContentsType?.GetProperty("helpIcon", StaticAny);
    static readonly MethodInfo s_HelpIconButton = typeof(EditorGUI).GetMethod("HelpIconButton", StaticAny, null, new[] { typeof(Rect), typeof(Object[]) }, null);
    static readonly MethodInfo s_ButtonWithDropdownStr = typeof(EditorGUI).GetMethod("ButtonWithDropdownList", StaticAny, null, new[] { typeof(string), typeof(string[]), typeof(GenericMenu.MenuFunction2), typeof(GUILayoutOption[]) }, null);
    static readonly MethodInfo s_ButtonWithDropdownContent = typeof(EditorGUI).GetMethod("ButtonWithDropdownList", StaticAny, null, new[] { typeof(GUIContent), typeof(string[]), typeof(GenericMenu.MenuFunction2), typeof(GUILayoutOption[]) }, null);
    static readonly MethodInfo s_DrawDelimiterLine = typeof(EditorGUI).GetMethod("DrawDelimiterLine", StaticAny, null, new[] { typeof(Rect) }, null);

    static readonly PropertyInfo s_ScrollViewStates = typeof(GUI).GetProperty("scrollViewStates", StaticAny);
    static readonly MethodInfo s_GetTopScrollView = typeof(GUI).GetMethod("GetTopScrollView", StaticAny, null, Type.EmptyTypes, null);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        var dir = Environment.GetEnvironmentVariable("EDITOR_HEADER_DROPDOWNS_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var go = new GameObject("EditorHeaderDropdownsProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<EditorHeaderDropdownsProbe>();
        probe.m_Directory = dir;
        probe.m_Output = new StringBuilder();
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;

        m_TargetA = ScriptableObject.CreateInstance<HeaderProbeTarget>();
        m_TargetA.name = "ProbeTargetA";
        m_TargetB = ScriptableObject.CreateInstance<HeaderProbeTarget>();
        m_TargetB.name = "ProbeTargetB";
        m_EditorA = (HeaderProbeEditor)Editor.CreateEditor(m_TargetA, typeof(HeaderProbeEditor));
        m_SerializedA = new SerializedObject(m_TargetA);

        const string mismatchPath = "Assets/MismatchProbe.asset";
        AssetDatabase.DeleteAsset(mismatchPath);
        m_MismatchAsset = ScriptableObject.CreateInstance<HeaderProbeTarget>();
        AssetDatabase.CreateAsset(m_MismatchAsset, mismatchPath);
        m_MismatchAsset.name = "WrongName";
        m_MismatchEditor = Editor.CreateEditor(m_MismatchAsset, typeof(HeaderProbeEditor));
        var playerSettingsObj = Unsupported.GetSerializedAssetInterfaceSingleton("PlayerSettings");
        if (playerSettingsObj != null)
            m_PlayerSettingsEditor = Editor.CreateEditor(playerSettingsObj);

        RecordGenericMenu();
        RecordDropDownWindows();
        RecordPopupWindowOverloads();
        RecordScrollViewStatesDefault();

        var doc = GetComponent<UIDocument>();
        m_PanelRt = new RenderTexture(320, 480, 0, RenderTextureFormat.ARGB32);
        m_PanelRt.Create();
        doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(OnProbeGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 480;
        doc.rootVisualElement.Add(container);

        yield return null;
        yield return null;

        // Stage 0: trigger Layout + substituted Repaint pass
        m_GuiStage = 0;
        m_SubEventType = EventType.Repaint;
        m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;

        // Stage 1: measure notification box at stage origin, then click button on right
        m_StageRect = default;
        m_GuiStage = 101;
        m_SubEventType = EventType.Repaint;
        m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 1;
        if (m_StageRect.width > 0f)
        {
            var pt = new Vector2(m_StageRect.xMax - 20f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseDown, pt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseUp, pt);
            yield return null;
        }

        // Stage 2: measure & click LargeSplitButtonWithDropdownList main button
        m_StageRect = default;
        m_GuiStage = 102;
        m_SubEventType = EventType.Repaint; m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 2;
        if (m_StageRect.width > 0f)
        {
            var pt = new Vector2(m_StageRect.x + 20f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseDown, pt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseUp, pt);
            yield return null;
        }

        // Stage 3: click LargeSplitButtonWithDropdownList dropdown button (right 18px)
        m_StageRect = default;
        m_GuiStage = 103;
        m_SubEventType = EventType.Repaint; m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 3;
        if (m_StageRect.width > 0f)
        {
            var pt = new Vector2(m_StageRect.xMax - 9f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseDown, pt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseUp, pt);
            yield return null;
        }

        // Stage 4: click disabled LargeSplitButtonWithDropdownList main button
        m_StageRect = default;
        m_GuiStage = 104;
        m_SubEventType = EventType.Repaint; m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 4;
        if (m_StageRect.width > 0f)
        {
            var pt = new Vector2(m_StageRect.x + 20f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseDown, pt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = pt;
            SendMouse(container, EventType.MouseUp, pt);
            yield return null;
        }

        // Stage 5: click ButtonWithDropdownList main area (left side)
        m_StageRect = default;
        m_GuiStage = 105;
        m_SubEventType = EventType.Repaint; m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 5;
        if (m_StageRect.width > 24f)
        {
            var leftPt = new Vector2(m_StageRect.x + 12f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = leftPt;
            SendMouse(container, EventType.MouseDown, leftPt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = leftPt;
            SendMouse(container, EventType.MouseUp, leftPt);
            yield return null;
        }

        // Stage 6: click ButtonWithDropdownList right dropdown strip (within last 20px)
        m_StageRect = default;
        m_GuiStage = 106;
        m_SubEventType = EventType.Repaint; m_SubMousePos = Vector2.zero;
        SendMouse(container, EventType.MouseDown, Vector2.zero);
        yield return null;
        m_GuiStage = 6;
        if (m_StageRect.width > 24f)
        {
            var rightPt = new Vector2(m_StageRect.xMax - 8f, m_StageRect.center.y);
            m_SubEventType = EventType.MouseDown; m_SubMousePos = rightPt;
            SendMouse(container, EventType.MouseDown, rightPt);
            yield return null;
            m_SubEventType = EventType.MouseUp; m_SubMousePos = rightPt;
            SendMouse(container, EventType.MouseUp, rightPt);
            yield return null;
        }

        Put("gui.notifyBtn.clicked", m_NotifyBtnClicks);
        Put("gui.largeSplit.mainClicked", m_LargeSplitMainClicked);
        Put("gui.largeSplit.dropClickedReturnsFalse", !m_LargeSplitDropClicked);
        Put("gui.largeSplit.disabledMainClicked", m_LargeSplitDisabledClicked);
        Put("gui.btnDrop.mainClicked", m_BtnDropMainClicked);
        Put("gui.btnDrop.rightReturnsFalse", !m_BtnDropRightClicked);
        Put("gui.btnDrop.rightEvAfter", m_BtnDropRightEvAfter);
        Put("gui.btnDrop.rightHotAfter", m_BtnDropRightHotAfter);
        Put("gui.btnDrop.rightHitSeen", m_BtnDropRightStages > 0);

        RecordOutsideGui();

        if (m_EditorA != null) DestroyImmediate(m_EditorA);
        if (m_MismatchEditor != null) DestroyImmediate(m_MismatchEditor);
        if (m_PlayerSettingsEditor != null) DestroyImmediate(m_PlayerSettingsEditor);
        m_SerializedA?.Dispose();
        DestroyImmediate(m_TargetA);
        DestroyImmediate(m_TargetB);
        AssetDatabase.DeleteAsset("Assets/MismatchProbe.asset");
        Finish();
    }

    static void SendMouse(IMGUIContainer container, EventType type, Vector2 pos, int button = 0)
    {
        var e = new Event { type = type, mousePosition = pos, button = button };
        if (type == EventType.MouseDown)
        {
            using var ev = MouseDownEvent.GetPooled(e);
            ev.target = container;
            container.SendEvent(ev);
        }
        else if (type == EventType.MouseUp)
        {
            using var ev = MouseUpEvent.GetPooled(e);
            ev.target = container;
            container.SendEvent(ev);
        }
    }

    void OnProbeGui()
    {
        var origEv = Event.current;
        if (origEv == null) return;
        bool substitute = origEv.type != EventType.Layout;
        if (substitute)
        {
            Event.current = new Event
            {
                type = m_SubEventType,
                mousePosition = m_SubMousePos,
                button = 0,
                clickCount = 1,
            };
        }
        try { OnProbeGuiInner(); }
        catch (Exception ex) { Put("gui.fatal.stage" + m_GuiStage + "." + Event.current?.type, ex.GetType().Name + ": " + ex.Message); }
        finally { if (substitute) Event.current = origEv; }
    }

    void OnProbeGuiInner()
    {
        var evt = Event.current;
        if (m_GuiStage == 0)
        {
            RunFirstGuiPass(evt);
            return;
        }
        int stage = m_GuiStage >= 100 ? m_GuiStage - 100 : m_GuiStage;
        if (stage == 1)
        {
            s_DrawNotification.Invoke(null, new object[] { null, "Notice text", "ActionBtn", (Action)(() => m_NotifyBtnClicks++) });
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            return;
        }
        if (stage == 2)
        {
            bool clicked = EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("SplitMain", "MainTip"), new[] { "OptA", "OptB" }, _ => { });
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            if (clicked) m_LargeSplitMainClicked = true;
            return;
        }
        if (stage == 3)
        {
            bool clicked = EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("SplitMain", "MainTip"), new[] { "OptA", "OptB" }, _ => { });
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            if (clicked) m_LargeSplitDropClicked = true;
            return;
        }
        if (stage == 4)
        {
            bool clicked = EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("SplitDis"), new[] { "OptA" }, _ => { }, true);
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            if (clicked) m_LargeSplitDisabledClicked = true;
            return;
        }
        if (stage == 5)
        {
            bool clicked = (bool)s_ButtonWithDropdownStr.Invoke(null, new object[] { "DropBtn", new[] { "One", "Two" }, (GenericMenu.MenuFunction2)(_ => { }), new[] { GUILayout.Width(120f) } });
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            if (clicked) m_BtnDropMainClicked = true;
            return;
        }
        if (stage == 6)
        {
            bool wasDown = evt.type == EventType.MouseDown;
            bool clicked = (bool)s_ButtonWithDropdownStr.Invoke(null, new object[] { "DropBtn", new[] { "One", "Two" }, (GenericMenu.MenuFunction2)(_ => { }), new[] { GUILayout.Width(120f) } });
            if (evt.type == EventType.Repaint) m_StageRect = GUILayoutUtility.GetLastRect();
            if (clicked) m_BtnDropRightClicked = true;
            if (wasDown)
            {
                m_BtnDropRightStages++;
                m_BtnDropRightEvAfter = (int)evt.type;
                m_BtnDropRightHotAfter = GUIUtility.hotControl;
            }
            return;
        }
    }

    void RunFirstGuiPass(Event evt)
    {
        bool isRepaint = evt.type == EventType.Repaint;

        // 1. DoDrawDefaultInspector (static + instance)
        bool soChanged = (bool)s_DoDrawDefaultInspectorSO.Invoke(null, new object[] { m_SerializedA });
        bool instChanged = (bool)s_DoDrawDefaultInspectorInst.Invoke(m_EditorA, null);

        // 2. Editor.DrawPostIconContent
        int postIconCalls = 0;
        Rect postIconRect = default;
        Editor postIconEditor = null;
        Delegate prevPostIcon = s_OnPostIconGUI.GetValue(null) as Delegate;
        var postCb = Delegate.CreateDelegate(s_OnEditorGUIDelegateType, this, typeof(EditorHeaderDropdownsProbe).GetMethod(nameof(PostIconThunk), InstanceAny));
        m_PostIconHook = (ed, r) => { postIconCalls++; postIconEditor = ed; postIconRect = r; };
        s_OnPostIconGUI.SetValue(null, postCb);
        s_DrawPostIconContent.Invoke(m_EditorA, new object[] { new Rect(10, 20, 32, 32) });
        s_OnPostIconGUI.SetValue(null, prevPostIcon);
        if (evt.type == EventType.Layout && !m_PostIconLayoutRecorded)
        {
            m_PostIconLayoutCalls = postIconCalls;
            m_PostIconLayoutRecorded = true;
        }

        // 3. DrawHeaderGUI (live editor, unsaved, leftMargin, null editor)
        m_EditorA.SetHasUnsavedChanges(false);
        Rect hdrDefault = (Rect)s_DrawHeaderGUI2.Invoke(null, new object[] { m_EditorA, "PlainTitle" });
        m_EditorA.SetHasUnsavedChanges(true);
        Rect hdrMargin = (Rect)s_DrawHeaderGUI3.Invoke(null, new object[] { m_EditorA, "DirtyTitle", 10f });
        m_EditorA.SetHasUnsavedChanges(false);
        Rect hdrNull = (Rect)s_DrawHeaderGUI3.Invoke(null, new object[] { null, "NullTitle", 0f });

        // 4. Direct header hooks: OnHeaderControlsGUI, ShowOpenButton, OnHeaderIconGUI, OnHeaderTitleGUI, DrawHeaderHelpAndSettingsGUI
        s_OnHeaderControlsGUI.Invoke(m_EditorA, null);
        bool prevEnabled = GUI.enabled;
        GUI.enabled = true;
        s_ShowOpenButton.Invoke(m_EditorA, new object[] { new Object[] { m_TargetA }, false });
        bool enabledAfterShowOpen = GUI.enabled;
        GUI.enabled = prevEnabled;
        s_OnHeaderIconGUI.Invoke(m_EditorA, new object[] { new Rect(6, 6, 32, 32) });
        s_OnHeaderTitleGUI.Invoke(m_EditorA, new object[] { new Rect(50, 6, 150, 18), "DirectTitle" });
        Rect helpRet = (Rect)s_DrawHeaderHelpAndSettingsGUI.Invoke(m_EditorA, new object[] { new Rect(0, 0, 300, 44) });

        // 5. Editor.DrawHeader with hierarchyMode false and true + finishedDefaultHeaderGUI
        int finCalls = 0;
        bool finHierInCb = false;
        float finLabelWInCb = -1f;
        float finFieldWInCb = -1f;
        Editor finEditorInCb = null;
        string finPostStyleName = null;
        int[] finPostPadding = null;
        var topLevelProp = typeof(GUILayoutUtility).GetProperty("topLevel", StaticAny);
        Action<Editor> finHandler = ed =>
        {
            finCalls++;
            finEditorInCb = ed;
            finHierInCb = EditorGUIUtility.hierarchyMode;
            finLabelWInCb = EditorGUIUtility.labelWidth;
            finFieldWInCb = EditorGUIUtility.fieldWidth;
            var grp = topLevelProp?.GetValue(null);
            var st = grp?.GetType().GetProperty("style", InstanceAny)?.GetValue(grp) as GUIStyle
                ?? grp?.GetType().GetField("m_Style", InstanceAny)?.GetValue(grp) as GUIStyle;
            if (st != null)
            {
                finPostStyleName = st.name;
                finPostPadding = new[] { st.padding.left, st.padding.right, st.padding.top, st.padding.bottom };
            }
        };
        Editor.finishedDefaultHeaderGUI += finHandler;

        bool prevHier = EditorGUIUtility.hierarchyMode;
        EditorGUIUtility.hierarchyMode = false;
        EditorGUIUtility.labelWidth = 99f;
        EditorGUIUtility.fieldWidth = 55f;
        m_EditorA.ResetCounters();
        m_EditorA.DrawHeader();
        int hdrCallsFalse = m_EditorA.OnHeaderGuiCalls;
        bool hierAfterFalse = EditorGUIUtility.hierarchyMode;
        int finCallsAfterFalse = finCalls;

        EditorGUIUtility.hierarchyMode = true;
        EditorGUILayout.BeginVertical(EditorStyles.inspectorDefaultMargins);
        m_EditorA.ResetCounters();
        m_EditorA.DrawHeader();
        EditorGUILayout.EndVertical();
        int hdrCallsTrue = m_EditorA.OnHeaderGuiCalls;
        bool hierAfterTrue = EditorGUIUtility.hierarchyMode;
        int finCallsAfterTrue = finCalls;
        EditorGUIUtility.hierarchyMode = prevHier;
        Editor.finishedDefaultHeaderGUI -= finHandler;

        // 6. CheckForMainObjectNameMismatch & DrawNotification
        string mismatchNull = Catch(() => s_CheckForMainObjectNameMismatch.Invoke(null, new object[] { null }));
        string mismatchMem = Catch(() => s_CheckForMainObjectNameMismatch.Invoke(null, new object[] { m_EditorA }));
        GUILayout.BeginVertical();
        if (m_PlayerSettingsEditor != null)
            s_CheckForMainObjectNameMismatch.Invoke(null, new object[] { m_PlayerSettingsEditor });
        GUILayout.EndVertical();
        Rect psMismatchRect = GUILayoutUtility.GetLastRect();

        m_MismatchAsset.name = "WrongName";
        GUILayout.BeginVertical();
        s_CheckForMainObjectNameMismatch.Invoke(null, new object[] { m_MismatchEditor });
        GUILayout.EndVertical();
        Rect wrongNameRect = GUILayoutUtility.GetLastRect();

        m_MismatchAsset.name = "MismatchProbe";
        GUILayout.BeginVertical();
        s_CheckForMainObjectNameMismatch.Invoke(null, new object[] { m_MismatchEditor });
        GUILayout.EndVertical();
        Rect matchedNameRect = GUILayoutUtility.GetLastRect();
        m_MismatchAsset.name = "WrongName";

        s_DrawNotification.Invoke(null, new object[] { null, "Info only", "Ignored", null });
        Rect notifyNoBtnRect = GUILayoutUtility.GetLastRect();
        s_DrawNotification.Invoke(null, new object[] { null, "Notice text", "ActionBtn", (Action)(() => { }) });
        Rect notifyWithBtnRect = GUILayoutUtility.GetLastRect();

        // 7. DrawFoldoutInspector
        Editor foldEditor = null;
        Editor.DrawFoldoutInspector(null, ref foldEditor);
        bool foldNullStaysNull = foldEditor == null;

        InternalEditorUtility.SetIsInspectorExpanded(m_TargetA, true);
        Editor.DrawFoldoutInspector(m_TargetA, ref foldEditor);
        bool foldCreated = foldEditor != null && foldEditor.target == m_TargetA;
        int foldInspectorCallsExpanded = (foldEditor as HeaderProbeEditor)?.OnInspectorGuiCalls ?? -1;
        Editor firstFoldEditor = foldEditor;

        InternalEditorUtility.SetIsInspectorExpanded(m_TargetA, false);
        Editor.DrawFoldoutInspector(m_TargetA, ref foldEditor);
        bool foldReusedSame = ReferenceEquals(foldEditor, firstFoldEditor);
        int foldInspectorCallsCollapsed = (foldEditor as HeaderProbeEditor)?.OnInspectorGuiCalls ?? -1;

        Editor.DrawFoldoutInspector(m_TargetB, ref foldEditor);
        bool foldSwitchedTarget = foldEditor != null && foldEditor.target == m_TargetB && firstFoldEditor == null;

        Editor.DrawFoldoutInspector(null, ref foldEditor);
        bool foldClearedOnNull = foldEditor == null;

        // 8. EditorGUI.GUIContents, HelpIconButton, DrawDelimiterLine, LargeSplitButtonWithDropdownList, ButtonWithDropdownList
        var titleSettings = s_TitleSettingsIcon.GetValue(null) as GUIContent;
        var helpIcon = s_HelpIcon.GetValue(null) as GUIContent;
        string guiContentsCtor = Catch(() => Activator.CreateInstance(s_GuiContentsType));

        var camGo = new GameObject("HelpCam");
        var cam = camGo.AddComponent<Camera>();
        bool prevEnHelp = GUI.enabled;
        GUI.enabled = false;
        bool helpOnCam = (bool)s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), new Object[] { cam } });
        bool enabledAfterHelpCam = GUI.enabled;
        var prevMouseHelp = evt.mousePosition;
        evt.mousePosition = new Vector2(8f, 8f);
        s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), new Object[] { cam } });
        string helpHoverTooltip = GUI.tooltip;
        evt.mousePosition = prevMouseHelp;
        bool helpOnSo = (bool)s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), new Object[] { m_TargetA } });
        bool helpOnNull = (bool)s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), new Object[] { null } });
        string helpOnEmptyArr = Catch(() => s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), Array.Empty<Object>() }));
        string helpOnNullArr = Catch(() => s_HelpIconButton.Invoke(null, new object[] { new Rect(0, 0, 16, 16), null }));
        GUI.enabled = prevEnHelp;
        DestroyImmediate(camGo);

        Color prevCol = GUI.color;
        GUI.color = new Color(0.25f, 0.5f, 0.75f, 1f);
        s_DrawDelimiterLine.Invoke(null, new object[] { new Rect(0, 0, 100, 1) });
        Color colAfterDelim = GUI.color;
        GUI.color = prevCol;

        EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("SplitMain", "MainTip"), new[] { "OptA", "OptB" }, _ => { });
        Rect splitRowRect = GUILayoutUtility.GetLastRect();
        EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("SplitDis"), new[] { "OptA" }, _ => { }, true);
        Rect splitDisRect = GUILayoutUtility.GetLastRect();

        s_ButtonWithDropdownStr.Invoke(null, new object[] { "DropBtn", new[] { "One", "Two" }, (GenericMenu.MenuFunction2)(_ => { }), new[] { GUILayout.Width(120f) } });
        Rect btnDropRect = GUILayoutUtility.GetLastRect();
        s_ButtonWithDropdownContent.Invoke(null, new object[] { new GUIContent("DropContent"), new[] { "One" }, (GenericMenu.MenuFunction2)(_ => { }), new[] { GUILayout.Width(120f) } });

        // 9. GUI.scrollViewStates inside nested BeginScrollView / EndScrollView
        var svStack = s_ScrollViewStates.GetValue(null) as UnityEngineInternal.GenericStack;
        int svBefore = svStack?.Count ?? -1;
        GUI.BeginScrollView(new Rect(0, 0, 100, 100), Vector2.zero, new Rect(0, 0, 200, 200));
        int svDepth1 = svStack?.Count ?? -1;
        object svTop1 = svStack != null && svStack.Count > 0 ? svStack.Peek() : null;
        object topScroll1 = s_GetTopScrollView?.Invoke(null, null);
        bool svTop1Matches = ReferenceEquals(svTop1, topScroll1);
        GUI.BeginScrollView(new Rect(0, 0, 80, 80), Vector2.zero, new Rect(0, 0, 160, 160));
        int svDepth2 = svStack?.Count ?? -1;
        object svTop2 = svStack != null && svStack.Count > 0 ? svStack.Peek() : null;
        object topScroll2 = s_GetTopScrollView?.Invoke(null, null);
        bool svTop2Matches = ReferenceEquals(svTop2, topScroll2) && !ReferenceEquals(svTop1, svTop2);
        GUI.EndScrollView();
        int svAfterInner = svStack?.Count ?? -1;
        GUI.EndScrollView();
        int svAfterOuter = svStack?.Count ?? -1;

        // 10. PopupWindow.OnGUI inside OnGUI context + PopupWindow.Show ExitGUI inside OnGUI
        var pContent = new HeaderProbePopupContent();
        var pWin = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
        var locArr = Array.CreateInstance(s_PopupLocationType, 1);
        locArr.SetValue(Enum.Parse(s_PopupLocationType, "Below"), 0);
        object showModePopup = Enum.Parse(s_ShowModeType, "PopupMenu");
        s_PopupInit.Invoke(pWin, new object[] { new Rect(100, 100, 40, 20), pContent, locArr, showModePopup, false });
        string popupOnGuiErr = Catch(() => s_PopupOnGUI.Invoke(pWin, null));
        bool popupGuiCalled = pContent.Calls.Contains("gui");
        Rect popupGuiRect = pContent.LastGuiRect;
        pWin.Close();

        if (!isRepaint || m_GuiPassRecorded) return;
        m_GuiPassRecorded = true;

        Put("editor.doDrawDefault.soChanged", soChanged);
        Put("editor.doDrawDefault.instChanged", instChanged);
        Put("editor.postIcon.layoutCalls", m_PostIconLayoutCalls);
        Put("editor.postIcon.repaintCalls", postIconCalls);
        Put("editor.postIcon.editorMatch", ReferenceEquals(postIconEditor, m_EditorA));
        Put("editor.postIcon.rect", R(postIconRect));
        Put("editor.drawHeaderGui.defaultValid", hdrDefault.width > 0f && hdrDefault.height > 0f);
        Put("editor.drawHeaderGui.marginValid", hdrMargin.width > 0f && hdrMargin.height > 0f);
        Put("editor.drawHeaderGui.nullValid", hdrNull.width > 0f && hdrNull.height > 0f);
        Put("editor.showOpenButton.restoresEnabled", enabledAfterShowOpen);
        Put("editor.drawHeaderHelp.retXLessThanRight", helpRet.x < 300f);
        Put("editor.drawHeaderHelp.retY", helpRet.y);
        Put("editor.drawHeader.callsFalse", hdrCallsFalse);
        Put("editor.drawHeader.hierRestoredFalse", !hierAfterFalse);
        Put("editor.drawHeader.finCallsAfterFalse", finCallsAfterFalse);
        Put("editor.drawHeader.callsTrue", hdrCallsTrue);
        Put("editor.drawHeader.hierRestoredTrue", hierAfterTrue);
        Put("editor.drawHeader.finCallsAfterTrue", finCallsAfterTrue);
        Put("editor.drawHeader.finEditorMatch", ReferenceEquals(finEditorInCb, m_EditorA));
        Put("editor.drawHeader.finHierInCb", finHierInCb);
        Put("editor.drawHeader.finLabelWInCb", finLabelWInCb);
        Put("editor.drawHeader.finFieldWInCb", finFieldWInCb);
        Put("editor.drawHeader.finPostStyleName", finPostStyleName);
        Put("editor.drawHeader.finPostPadding", finPostPadding);
        Put("editor.mismatch.null", mismatchNull);
        Put("editor.mismatch.memory", mismatchMem);
        Put("editor.mismatch.playerSettingsDrawsBox", psMismatchRect.height > 0f);
        Put("editor.mismatch.mismatchedAssetDrawsBox", wrongNameRect.height > 0f);
        Put("editor.mismatch.matchedAssetDrawsBox", matchedNameRect.height > 0f);
        Put("editor.notification.noBtnValid", notifyNoBtnRect.width > 0f && notifyNoBtnRect.height > 0f);
        Put("editor.notification.withBtnValid", notifyWithBtnRect.width > 0f && notifyWithBtnRect.height > 0f);
        Put("editor.foldout.nullStaysNull", foldNullStaysNull);
        Put("editor.foldout.created", foldCreated);
        Put("editor.foldout.inspectorCallsExpanded", foldInspectorCallsExpanded);
        Put("editor.foldout.reusedSame", foldReusedSame);
        Put("editor.foldout.inspectorCallsCollapsed", foldInspectorCallsCollapsed);
        Put("editor.foldout.switchedTarget", foldSwitchedTarget);
        Put("editor.foldout.clearedOnNull", foldClearedOnNull);

        Put("editorGui.guiContents.ctor", guiContentsCtor);
        Put("editorGui.guiContents.titleSettingsNotNull", titleSettings != null);
        Put("editorGui.guiContents.titleSettingsHasImage", titleSettings != null && titleSettings.image != null);
        Put("editorGui.guiContents.helpNotNull", helpIcon != null);
        Put("editorGui.guiContents.helpHasImage", helpIcon != null && helpIcon.image != null);
        Put("editorGui.helpIconButton.cam", helpOnCam);
        Put("editorGui.helpIconButton.restoresEnabled", !enabledAfterHelpCam);
        Put("editorGui.helpIconButton.hoverTooltip", helpHoverTooltip);
        Put("editorGui.helpIconButton.so", helpOnSo);
        Put("editorGui.helpIconButton.nullObj", helpOnNull);
        Put("editorGui.helpIconButton.emptyArr", helpOnEmptyArr);
        Put("editorGui.helpIconButton.nullArr", helpOnNullArr);
        Put("editorGui.drawDelimiterLine.preservesColor", colAfterDelim == new Color(0.25f, 0.5f, 0.75f, 1f));
        Put("editorGui.largeSplit.height", splitRowRect.height);
        Put("editorGui.btnDrop.width", btnDropRect.width);
        Put("editorGui.btnDrop.height", btnDropRect.height);

        Put("gui.scrollViewStates.before", svBefore);
        Put("gui.scrollViewStates.depth1", svDepth1);
        Put("gui.scrollViewStates.top1Type", svTop1?.GetType().Name ?? "null");
        Put("gui.scrollViewStates.top1Matches", svTop1Matches);
        Put("gui.scrollViewStates.depth2", svDepth2);
        Put("gui.scrollViewStates.top2Matches", svTop2Matches);
        Put("gui.scrollViewStates.afterInner", svAfterInner);
        Put("gui.scrollViewStates.afterOuter", svAfterOuter);

        Put("popup.onGui.err", popupOnGuiErr);
        Put("popup.onGui.called", popupGuiCalled);
        Put("popup.onGui.rectOrigin", new object[] { popupGuiRect.x, popupGuiRect.y });
        Put("popup.onGui.rectSize", new object[] { popupGuiRect.width, popupGuiRect.height });
    }

    Action<Editor, Rect> m_PostIconHook;
    void PostIconThunk(Editor ed, Rect r) => m_PostIconHook?.Invoke(ed, r);

    void RecordGenericMenu()
    {
        var menu = new GenericMenu();
        GenericMenu.MenuFunction fn1 = () => { };
        GenericMenu.MenuFunction2 fn2 = _ => { };
        menu.AddItem(new GUIContent("ItemA"), true, fn1);
        menu.AddItem(new GUIContent("ItemB"), false, fn2, 42);
        menu.AddDisabledItem(new GUIContent("DisA"));
        menu.AddDisabledItem(new GUIContent("DisB"), true);
        menu.AddSeparator("Sub/");

        var items = s_MenuItemsProp.GetValue(menu) as IList;
        Put("genericMenu.menuItems.count", items?.Count ?? -1);
        Put("genericMenu.menuItems.matchesGetItemCount", items != null && items.Count == menu.GetItemCount());

        var fContent = s_MenuItemType.GetField("content");
        var fSep = s_MenuItemType.GetField("separator");
        var fOn = s_MenuItemType.GetField("on");
        var fFunc = s_MenuItemType.GetField("func");
        var fFunc2 = s_MenuItemType.GetField("func2");
        var fUserData = s_MenuItemType.GetField("userData");

        var item0 = items[0];
        var item1 = items[1];
        var item2 = items[2];
        var item3 = items[3];
        var item4 = items[4];
        Put("genericMenu.item0.summary", new object[]
        {
            ((GUIContent)fContent.GetValue(item0)).text,
            (bool)fSep.GetValue(item0),
            (bool)fOn.GetValue(item0),
            fFunc.GetValue(item0) != null,
            fFunc2.GetValue(item0) != null,
            item0.ToString(),
        });
        Put("genericMenu.item1.summary", new object[]
        {
            ((GUIContent)fContent.GetValue(item1)).text,
            (bool)fSep.GetValue(item1),
            (bool)fOn.GetValue(item1),
            fFunc.GetValue(item1) != null,
            fFunc2.GetValue(item1) != null,
            (int)fUserData.GetValue(item1),
            item1.ToString(),
        });
        Put("genericMenu.item2.disabled", new object[]
        {
            (bool)fOn.GetValue(item2),
            fFunc.GetValue(item2) == null && fFunc2.GetValue(item2) == null,
        });
        Put("genericMenu.item3.disabledOn", (bool)fOn.GetValue(item3));
        Put("genericMenu.item4.sepToString", item4.ToString());

        // Direct MenuItem ctors + null content ToString
        var ctor1 = s_MenuItemType.GetConstructor(new[] { typeof(GUIContent), typeof(bool), typeof(bool), typeof(GenericMenu.MenuFunction) });
        var ctor2 = s_MenuItemType.GetConstructor(new[] { typeof(GUIContent), typeof(bool), typeof(bool), typeof(GenericMenu.MenuFunction2), typeof(object) });
        var mNull = ctor1.Invoke(new object[] { null, false, false, null });
        var mNullSep = ctor2.Invoke(new object[] { null, true, false, null, "ud" });
        Put("genericMenu.ctor.nullToString", mNull.ToString());
        Put("genericMenu.ctor.nullSepToString", mNullSep.ToString());

        var buttonDownField = typeof(Tools).GetField("s_ButtonDown", StaticAny);
        string MeasureReset(Action call)
        {
            int prevHot = GUIUtility.hotControl;
            int prevBtn = buttonDownField != null ? (int)buttonDownField.GetValue(null) : -99;
            try
            {
                GUIUtility.hotControl = 99;
                buttonDownField?.SetValue(null, 4);
                call();
                int btnAfter = buttonDownField != null ? (int)buttonDownField.GetValue(null) : -99;
                return btnAfter + "|" + GUIUtility.hotControl;
            }
            finally
            {
                GUIUtility.hotControl = prevHot;
                buttonDownField?.SetValue(null, prevBtn);
            }
        }

        Put("genericMenu.dropDown1.reset", MeasureReset(() => menu.DropDown(new Rect(10, 20, 30, 40))));
        Put("genericMenu.dropDown2", Catch(() => s_MenuDropDown2.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), true })));
        Put("genericMenu.dropDown2.reset", MeasureReset(() => s_MenuDropDown2.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), true })));
        Put("genericMenu.dropDownScreen", Catch(() => s_MenuDropDownScreen.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), true })));
        Put("genericMenu.dropDownScreen.reset", MeasureReset(() => s_MenuDropDownScreen.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), true })));
        Put("genericMenu.popup", Catch(() => s_MenuPopup.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), 1 })));
        Put("genericMenu.popup.reset", MeasureReset(() => s_MenuPopup.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), 1 })));
        Put("genericMenu.objectContext", Catch(() => s_MenuObjectContext.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), new Object[] { m_TargetA }, 0 })));
        Put("genericMenu.objectContext.reset", MeasureReset(() => s_MenuObjectContext.Invoke(menu, new object[] { new Rect(10, 20, 30, 40), new Object[] { m_TargetA }, 0 })));
    }

    void RecordDropDownWindows()
    {
        var locBelow = Array.CreateInstance(s_PopupLocationType, 1);
        locBelow.SetValue(Enum.Parse(s_PopupLocationType, "Below"), 0);
        object showModePopup = Enum.Parse(s_ShowModeType, "PopupMenu");
        object showModeUtility = Enum.Parse(s_ShowModeType, "Utility");

        // FitToScreen before Show (m_Parent == null)
        var unshown = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        Rect fitNull = (Rect)s_ShowAsDropDownFitToScreen.Invoke(unshown, new object[] { new Rect(100, 120, 80, 20), new Vector2(150, 90), null });
        Rect fitLoc = (Rect)s_ShowAsDropDownFitToScreen.Invoke(unshown, new object[] { new Rect(100, 120, 80, 20), new Vector2(150, 90), locBelow });
        Put("editorWindow.fitToScreen.unshownNull", R(fitNull));
        Put("editorWindow.fitToScreen.unshownLoc", R(fitLoc));
        DestroyImmediate(unshown);

        // 3-arg ShowAsDropDown
        var w3 = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        string err3 = Catch(() => s_ShowAsDropDown3.Invoke(w3, new object[] { new Rect(100, 100, 80, 20), new Vector2(150, 90), locBelow }));
        Put("editorWindow.dropDown3.err", err3);
        Put("editorWindow.dropDown3.hasOpen", EditorWindow.HasOpenInstances<DropDownProbeWindow>());
        Put("editorWindow.dropDown3.hasPanel", w3.rootVisualElement.panel != null);
        Put("editorWindow.dropDown3.createGui", w3.CreateGuiCalls);
        Put("editorWindow.dropDown3.size", new object[] { w3.position.width, w3.position.height });
        Put("editorWindow.dropDown3.minMaxMatch", w3.minSize == w3.position.size && w3.maxSize == w3.position.size);
        w3.Close();

        // 4-arg ShowAsDropDown with Utility mode
        var w4 = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        string err4 = Catch(() => s_ShowAsDropDown4.Invoke(w4, new object[] { new Rect(100, 100, 80, 20), new Vector2(140, 80), null, showModeUtility }));
        Put("editorWindow.dropDown4.err", err4);
        Put("editorWindow.dropDown4.hasPanel", w4.rootVisualElement.panel != null);
        Put("editorWindow.dropDown4.createGui", w4.CreateGuiCalls);
        Put("editorWindow.dropDown4.size", new object[] { w4.position.width, w4.position.height });
        w4.Close();

        // 5-arg ShowAsDropDown with giveFocus=false
        var focusBase = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        focusBase.Show();
        focusBase.Focus();
        var w5NoFocus = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        string err5 = Catch(() => s_ShowAsDropDown5.Invoke(w5NoFocus, new object[] { new Rect(100, 100, 80, 20), new Vector2(130, 70), locBelow, showModePopup, false }));
        Put("editorWindow.dropDown5NoFocus.err", err5);
        Put("editorWindow.dropDown5NoFocus.hasPanel", w5NoFocus.rootVisualElement.panel != null);
        Put("editorWindow.dropDown5NoFocus.createGui", w5NoFocus.CreateGuiCalls);
        Put("editorWindow.dropDown5NoFocus.size", new object[] { w5NoFocus.position.width, w5NoFocus.position.height });
        Put("editorWindow.dropDown5NoFocus.minMaxMatch", w5NoFocus.minSize == w5NoFocus.position.size && w5NoFocus.maxSize == w5NoFocus.position.size);
        Put("editorWindow.dropDown5NoFocus.stoleFocus", ReferenceEquals(EditorWindow.focusedWindow, w5NoFocus));
        w5NoFocus.Close();

        // 5-arg ShowAsDropDown with Tooltip & NoShadow + giveFocus=false
        object showModeTooltip = Enum.Parse(s_ShowModeType, "Tooltip");
        object showModeNoShadow = Enum.Parse(s_ShowModeType, "NoShadow");
        var w5Tooltip = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        string err5Tip = Catch(() => s_ShowAsDropDown5.Invoke(w5Tooltip, new object[] { new Rect(100, 100, 80, 20), new Vector2(130, 70), locBelow, showModeTooltip, false }));
        Put("editorWindow.dropDown5Tooltip.err", err5Tip);
        Put("editorWindow.dropDown5Tooltip.hasPanel", w5Tooltip.rootVisualElement.panel != null);
        Put("editorWindow.dropDown5Tooltip.size", new object[] { w5Tooltip.position.width, w5Tooltip.position.height });
        Put("editorWindow.dropDown5Tooltip.minMaxMatch", w5Tooltip.minSize == w5Tooltip.position.size && w5Tooltip.maxSize == w5Tooltip.position.size);
        w5Tooltip.Close();

        var w5NoShadow = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        string err5Ns = Catch(() => s_ShowAsDropDown5.Invoke(w5NoShadow, new object[] { new Rect(100, 100, 80, 20), new Vector2(130, 70), locBelow, showModeNoShadow, false }));
        Put("editorWindow.dropDown5NoShadow.err", err5Ns);
        Put("editorWindow.dropDown5NoShadow.hasPanel", w5NoShadow.rootVisualElement.panel != null);
        Put("editorWindow.dropDown5NoShadow.size", new object[] { w5NoShadow.position.width, w5NoShadow.position.height });
        Put("editorWindow.dropDown5NoShadow.minMaxMatch", w5NoShadow.minSize == w5NoShadow.position.size && w5NoShadow.maxSize == w5NoShadow.position.size);
        w5NoShadow.Close();
        focusBase.Close();
    }

    void RecordPopupWindowOverloads()
    {
        var locBelow = Array.CreateInstance(s_PopupLocationType, 1);
        locBelow.SetValue(Enum.Parse(s_PopupLocationType, "Below"), 0);
        object showModePopup = Enum.Parse(s_ShowModeType, "PopupMenu");

        var c3 = new HeaderProbePopupContent { WantedSize = new Vector2(132, 76) };
        string err3 = Catch(() => s_PopupShow3.Invoke(null, new object[] { new Rect(110, 110, 40, 20), c3, locBelow }));
        Put("popup.show3.err", err3);
        Put("popup.show3.hasWindow", c3.editorWindow != null);
        Put("popup.show3.size", c3.editorWindow != null ? new object[] { c3.editorWindow.position.width, c3.editorWindow.position.height } : null);
        Put("popup.show3.calls", c3.Calls);
        if (c3.editorWindow != null) c3.editorWindow.Close();

        var c4 = new HeaderProbePopupContent { WantedSize = new Vector2(148, 88) };
        string err4 = Catch(() => s_PopupShow4.Invoke(null, new object[] { new Rect(150, 120, 40, 20), c4, locBelow, showModePopup }));
        Put("popup.show4.err", err4);
        Put("popup.show4.hasWindow", c4.editorWindow != null);
        Put("popup.show4.size", c4.editorWindow != null ? new object[] { c4.editorWindow.position.width, c4.editorWindow.position.height } : null);
        Put("popup.show4.calls", c4.Calls);
        if (c4.editorWindow != null) c4.editorWindow.Close();

        var baseWin = ScriptableObject.CreateInstance<DropDownProbeWindow>();
        baseWin.Show();
        baseWin.Focus();
        var cInit = new HeaderProbePopupContent { WantedSize = new Vector2(124, 64) };
        var pWin = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
        string errInit = Catch(() => s_PopupInit.Invoke(pWin, new object[] { new Rect(180, 120, 40, 20), cInit, locBelow, showModePopup, false }));
        Put("popup.initNoFocus.err", errInit);
        Put("popup.initNoFocus.hideFlags", (int)pWin.hideFlags);
        Put("popup.initNoFocus.wantsMouseMove", pWin.wantsMouseMove);
        Put("popup.initNoFocus.stoleFocus", ReferenceEquals(EditorWindow.focusedWindow, pWin));
        Put("popup.initNoFocus.size", new object[] { pWin.position.width, pWin.position.height });
        pWin.Close();

        var cZero = new HeaderProbePopupContent { WantedSize = Vector2.zero };
        var pZero = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
        s_PopupInit.Invoke(pZero, new object[] { new Rect(200, 120, 40, 20), cZero, locBelow, showModePopup, false });
        Put("popup.initZeroSize.size", new object[] { pZero.position.width, pZero.position.height });
        pZero.Close();
        baseWin.Close();
    }

    void RecordScrollViewStatesDefault()
    {
        var orig = s_ScrollViewStates.GetValue(null) as UnityEngineInternal.GenericStack;
        Put("gui.scrollViewStates.defaultNotNull", orig != null);
        Put("gui.scrollViewStates.defaultCount", orig?.Count ?? -1);
        var custom = new UnityEngineInternal.GenericStack();
        s_ScrollViewStates.SetValue(null, custom);
        Put("gui.scrollViewStates.setterWorks", ReferenceEquals(s_ScrollViewStates.GetValue(null), custom));
        s_ScrollViewStates.SetValue(null, orig);
    }

    void RecordOutsideGui()
    {
        Put("outside.doDrawDefaultSO", Catch(() => s_DoDrawDefaultInspectorSO.Invoke(null, new object[] { m_SerializedA })));
        Put("outside.doDrawDefaultSONull", Catch(() => s_DoDrawDefaultInspectorSO.Invoke(null, new object[] { null })));
        Put("outside.doDrawDefaultInst", Catch(() => s_DoDrawDefaultInspectorInst.Invoke(m_EditorA, null)));
        Put("outside.drawHeader", Catch(() => m_EditorA.DrawHeader()));
        Put("outside.drawHeaderGui", Catch(() => s_DrawHeaderGUI2.Invoke(null, new object[] { m_EditorA, "Out" })));
        Put("outside.drawNotification", Catch(() => s_DrawNotification.Invoke(null, new object[] { null, "Out", "Btn", null })));
        Put("outside.drawPostIcon.noCb", Catch(() => s_DrawPostIconContent.Invoke(m_EditorA, new object[] { new Rect(0, 0, 32, 32) })));
        Editor foldEd = null;
        Put("outside.drawFoldout.nullTarget", Catch(() => Editor.DrawFoldoutInspector(null, ref foldEd)));
        Put("outside.drawFoldout.liveTarget", Catch(() => Editor.DrawFoldoutInspector(m_TargetA, ref foldEd)));
        if (foldEd != null) DestroyImmediate(foldEd);
        Put("outside.largeSplit", Catch(() => EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Out"), new[] { "A" }, _ => { })));
        Put("outside.buttonWithDropdown", Catch(() => s_ButtonWithDropdownStr.Invoke(null, new object[] { "Out", new[] { "A" }, (GenericMenu.MenuFunction2)(_ => { }), Array.Empty<GUILayoutOption>() })));
        Put("outside.drawDelimiterLine", Catch(() => s_DrawDelimiterLine.Invoke(null, new object[] { new Rect(0, 0, 10, 1) })));
    }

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

    static object[] R(Rect r) => new object[] { r.x, r.y, r.width, r.height };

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
        if (value is double d) return d.ToString("R", CultureInfo.InvariantCulture);
        if (value is string s)
            return "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";
        if (value is IEnumerable enumerable)
        {
            var sb = new StringBuilder("[");
            bool first = true;
            foreach (var item in enumerable)
            {
                if (!first) sb.Append(',');
                first = false;
                sb.Append(Json(item));
            }
            sb.Append(']');
            return sb.ToString();
        }
        return Json(value.ToString());
    }
}
