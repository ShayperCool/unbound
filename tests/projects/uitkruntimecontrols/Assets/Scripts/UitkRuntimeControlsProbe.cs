using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;

public enum UitkControlsProbeEnum
{
    Alpha = 0,
    Beta = 1,
    [InspectorName("Gamma Ray")] Gamma = 2,
    BetaAlias = 1,
    [Obsolete("old")] OldChoice = 3,
    [Obsolete("err", true)] ErrChoice = 4,
    CamelCaseValue = 5,
}

[Flags]
public enum UitkControlsFlagsEnum
{
    None = 0,
    Read = 1,
    Write = 2,
}

public enum UitkControlsOtherEnum
{
    First = 0,
    Second = 1,
}

public sealed class UitkRuntimeControlsProbeWindow : EditorWindow { }

public sealed class UitkRuntimeControlsProbe : MonoBehaviour
{
    const string OutVar = "UITK_RUNTIME_CONTROLS_OUT";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Install()
    {
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar)))
            new GameObject("UitkRuntimeControlsProbe").AddComponent<UitkRuntimeControlsProbe>();
    }

    readonly List<string> m_Lines = new List<string>();
    readonly List<string> m_Logs = new List<string>();

    static string Esc(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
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

    void Put(string k, string v) => m_Lines.Add($"{{\"k\":{Esc(k)},\"v\":{Esc(v)}}}");
    void Put(string k, bool v) => m_Lines.Add($"{{\"k\":{Esc(k)},\"v\":{(v ? "true" : "false")}}}");
    void Put(string k, int v) => m_Lines.Add($"{{\"k\":{Esc(k)},\"v\":{v}}}");
    void Put(string k, float v)
    {
        if (float.IsNaN(v) || float.IsInfinity(v)) Put(k, v.ToString(CultureInfo.InvariantCulture));
        else m_Lines.Add($"{{\"k\":{Esc(k)},\"v\":{v.ToString("R", CultureInfo.InvariantCulture)}}}");
    }

    static string V2(Vector2 v) =>
        v.x.ToString("0.####", CultureInfo.InvariantCulture) + "," + v.y.ToString("0.####", CultureInfo.InvariantCulture);

    static void Send(VisualElement target, EventBase evt)
    {
        using (evt)
        {
            evt.target = target;
            target.SendEvent(evt);
        }
    }

    static Event Mouse(EventType type, Vector2 pos, int button = 0, Vector2 delta = default, EventModifiers mods = EventModifiers.None) =>
        new Event
        {
            type = type,
            button = button,
            mousePosition = pos,
            delta = delta,
            modifiers = mods,
            clickCount = type == EventType.MouseDown ? 1 : 0,
        };

    sealed class RecordingMenuManager : ContextualMenuManager
    {
        public readonly List<string> Displayed = new List<string>();
        public readonly List<string> TriggerTypes = new List<string>();

        public override void DisplayMenuIfEventMatches(EventBase evt, IEventHandler eventHandler) { }

        protected override void DoDisplayMenu(DropdownMenu menu, EventBase triggerEvent)
        {
            Displayed.Add(FormatMenu(menu));
            TriggerTypes.Add(triggerEvent != null ? triggerEvent.GetType().Name : "<null>");
        }
    }

    static string FormatMenu(DropdownMenu menu) =>
        string.Join("|", menu.MenuItems().Select(item =>
            item is DropdownMenuAction a ? $"A:{a.name}:{(int)a.status}" :
            item is DropdownMenuSeparator s ? $"S:{s.subMenuPath}" : "?"));

    void OnLog(string msg, string stack, LogType type)
    {
        if (type == LogType.Error || type == LogType.Exception || type == LogType.Warning)
            m_Logs.Add($"{type}: {msg}");
    }

    IEnumerator Start()
    {
        string outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) yield break;
        Directory.CreateDirectory(outDir);
        Application.logMessageReceived += OnLog;

        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.themeStyleSheet = Resources.Load<ThemeStyleSheet>("ProbeTheme");
        if (Screen.dpi > 0) settings.scale = 96f / Screen.dpi;
        var docGo = new GameObject("Doc");
        var doc = docGo.AddComponent<UIDocument>();
        doc.panelSettings = settings;
        var root = doc.rootVisualElement;
        root.style.width = 400;
        root.style.height = 400;

        // Add laid-out controls first in non-overlapping regions, then wait a few frames so panel layout settles.
        var menuContainer = new TemplateContainer { name = "menu-root" };
        menuContainer.style.width = 400;
        menuContainer.style.height = 120;
        root.Add(menuContainer);
        var efInteractive = new EnumField("Pick", UitkControlsProbeEnum.Beta);
        efInteractive.style.width = 200;
        efInteractive.style.height = 24;
        menuContainer.Add(efInteractive);

        var mmLayout = new MinMaxSlider("Range", 20f, 60f, 0f, 100f);
        mmLayout.style.position = Position.Absolute;
        mmLayout.style.left = 0;
        mmLayout.style.top = 200;
        mmLayout.style.width = 200;
        mmLayout.style.height = 24;
        mmLayout.labelElement.style.display = DisplayStyle.None;
        var mmInput = mmLayout.Q(null, MinMaxSlider.inputUssClassName);
        mmInput.style.width = 200;
        mmInput.style.height = 24;
        var mmDragger = mmLayout.Q("unity-dragger") ?? mmLayout.Q(null, MinMaxSlider.draggerUssClassName);
        var mmMinThumb = mmLayout.Q("unity-thumb-min") ?? mmLayout.Q(null, MinMaxSlider.minThumbUssClassName);
        var mmMaxThumb = mmLayout.Q("unity-thumb-max") ?? mmLayout.Q(null, MinMaxSlider.maxThumbUssClassName);
        mmDragger.style.borderLeftWidth = 0;
        mmDragger.style.borderRightWidth = 0;
        mmDragger.style.marginLeft = 0;
        mmDragger.style.marginRight = 0;
        mmDragger.style.height = 20;
        mmMinThumb.style.width = 10;
        mmMinThumb.style.height = 20;
        mmMaxThumb.style.width = 10;
        mmMaxThumb.style.height = 20;
        root.Add(mmLayout);

        for (int i = 0; i < 6; i++) yield return null;

        bool failed = false;
        try
        {
            RecordEnumField(root, efInteractive);
            RecordMinMaxSlider(root, mmLayout, mmInput, mmDragger, mmMinThumb, mmMaxThumb);
            RecordUxml(root);
            RecordContextualMenus(root);
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            failed = true;
        }

        // Wait one frame for any scheduled menu action and test selecting an item from EnumField's menu.
        yield return null;
        try
        {
            RecordEnumFieldMenuAfterTick(root, efInteractive);
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            failed = true;
        }

        Application.logMessageReceived -= OnLog;
        m_Lines.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), m_Lines);
        DestroyImmediate(docGo);
        DestroyImmediate(settings);
        EditorApplication.Exit(failed ? 1 : 0);
    }

    void RecordEnumField(VisualElement root, EnumField interactive)
    {
        Put("ef.uss.main", EnumField.ussClassName);
        Put("ef.uss.text", EnumField.textUssClassName);
        Put("ef.uss.arrow", EnumField.arrowUssClassName);
        Put("ef.uss.label", EnumField.labelUssClassName);
        Put("ef.uss.input", EnumField.inputUssClassName);

        var empty = new EnumField();
        Put("ef.empty.valueNull", empty.value == null);
        Put("ef.empty.text", empty.text);
        Put("ef.empty.pickingMode", empty.pickingMode.ToString());
        var emptyInput = empty.Q(null, EnumField.inputUssClassName);
        var emptyText = empty.Q<TextElement>(null, EnumField.textUssClassName);
        var emptyArrow = empty.Q(null, EnumField.arrowUssClassName);
        Put("ef.empty.textType", emptyText.GetType().Name);
        Put("ef.empty.textPick", emptyText.pickingMode.ToString());
        Put("ef.empty.arrowPick", emptyArrow.pickingMode.ToString());
        Put("ef.empty.inputPick", emptyInput.pickingMode.ToString());

        // Setting value on an untyped EnumField: does NOT auto-initialize type; text stays empty.
        empty.value = UitkControlsProbeEnum.Beta;
        Put("ef.untypedSet.val", empty.value?.ToString() ?? "<null>");
        Put("ef.untypedSet.text", empty.text);

        // Init(null) throws ArgumentNullException.
        string nullEx = "none";
        try { empty.Init(null); } catch (Exception ex) { nullEx = ex.GetType().Name; }
        Put("ef.initNull.ex", nullEx);

        // Constructor with value & Init variations.
        var f = new EnumField("L", UitkControlsProbeEnum.Beta);
        root.Add(f);
        var changes = new List<string>();
        f.RegisterValueChangedCallback(e => changes.Add($"{e.previousValue}>{e.newValue}"));
        Put("ef.ctor.val", f.value.ToString());
        Put("ef.ctor.text", f.text);

        f.value = UitkControlsProbeEnum.Gamma;
        Put("ef.inspectorName.text", f.text);
        f.value = UitkControlsProbeEnum.CamelCaseValue;
        Put("ef.nicified.text", f.text);
        f.value = UitkControlsProbeEnum.BetaAlias;
        Put("ef.alias.text", f.text);
        f.value = (UitkControlsProbeEnum)99;
        Put("ef.undeclared.text", f.text);
#pragma warning disable 618
        f.value = UitkControlsProbeEnum.OldChoice;
#pragma warning restore 618
        Put("ef.obsoleteExcluded.text", f.text);
        Put("ef.changes.count", changes.Count);

        // Setting a value of a DIFFERENT enum type: check whether Unity throws or accepts with empty text.
        string wrongTypeEx = "none";
        try { f.value = UitkControlsOtherEnum.Second; }
        catch (Exception ex) { wrongTypeEx = ex.GetType().Name; }
        Put("ef.wrongType.ex", wrongTypeEx);
        Put("ef.wrongType.val", f.value?.GetType().Name + "." + f.value);
        Put("ef.wrongType.text", f.text);

        // Init with includeObsoleteValues = true: shows OldChoice, excludes ErrChoice.
#pragma warning disable 618
        f.Init(UitkControlsProbeEnum.OldChoice, true);
#pragma warning restore 618
        Put("ef.obsoleteIncluded.text", f.text);
        f.SetValueWithoutNotify((UitkControlsProbeEnum)4);
        Put("ef.obsoleteError.text", f.text);
        Put("ef.afterInitAndSwn.changes", changes.Count);

        // Flags enum combined value (not declared) shows empty text.
        var flagsField = new EnumField(UitkControlsFlagsEnum.Read | UitkControlsFlagsEnum.Write);
        Put("ef.flagsCombined.text", flagsField.text);
        flagsField.value = UitkControlsFlagsEnum.Read;
        Put("ef.flagsSingle.text", flagsField.text);

        // showMixedValue classes and text.
        var fText = f.Q<TextElement>(null, EnumField.textUssClassName);
        f.Init(UitkControlsProbeEnum.Alpha);
        f.showMixedValue = true;
        Put("ef.mixed.text", f.text);
        Put("ef.mixed.hasLabelClass", fText.ClassListContains(EnumField.labelUssClassName));
        Put("ef.mixed.hasMixedClass", fText.ClassListContains(BaseField<Enum>.mixedValueLabelUssClassName));
        f.showMixedValue = false;
        Put("ef.unmixed.text", f.text);
        Put("ef.unmixed.hasLabelClass", fText.ClassListContains(EnumField.labelUssClassName));
        Put("ef.unmixed.hasMixedClass", fText.ClassListContains(BaseField<Enum>.mixedValueLabelUssClassName));

        // Open menu via NavigationSubmitEvent on interactive field (runtime panel uses GenericDropdownMenu).
        Send(interactive, NavigationSubmitEvent.GetPooled());
        var visualTree = root.panel.visualTree;
        var dropdown = visualTree.Q(null, GenericDropdownMenu.ussClassName);
        Put("ef.navSubmit.menuOpened", dropdown != null);
        if (dropdown != null)
        {
            var labels = dropdown.Query<Label>(null, GenericDropdownMenu.labelUssClassName).ToList();
            Put("ef.menu.items", string.Join("|", labels.Select(l => l.text)));
            var items = dropdown.Query<VisualElement>(null, GenericDropdownMenu.itemUssClassName).ToList();
            Put("ef.menu.itemCount", items.Count);
            var checkedItems = dropdown.Query<VisualElement>(null, GenericDropdownMenu.itemUssClassName).Checked().ToList();
            Put("ef.menu.checked", string.Join("|", checkedItems.Select(it => it.Q<Label>(null, GenericDropdownMenu.labelUssClassName)?.text ?? "")));
            dropdown.RemoveFromHierarchy();
        }

        // Mixed-value EnumField opens menu with IndexOf(rawValue) still checked on Unity 6000.0.
        interactive.showMixedValue = true;
        Send(interactive, NavigationSubmitEvent.GetPooled());
        var mixedDropdown = visualTree.Q(null, GenericDropdownMenu.ussClassName);
        Put("ef.mixed.menuOpened", mixedDropdown != null);
        if (mixedDropdown != null)
        {
            var checkedMixed = mixedDropdown.Query<VisualElement>(null, GenericDropdownMenu.itemUssClassName).Checked().ToList();
            Put("ef.mixed.menuCheckedCount", checkedMixed.Count);
            mixedDropdown.RemoveFromHierarchy();
        }
        interactive.showMixedValue = false;

        // Untyped EnumField NavigationSubmitEvent opens NO menu.
        var untypedInPanel = new EnumField();
        interactive.parent.Add(untypedInPanel);
        Send(untypedInPanel, NavigationSubmitEvent.GetPooled());
        Put("ef.untypedNav.menuOpened", visualTree.Q(null, GenericDropdownMenu.ussClassName) != null);
        untypedInPanel.RemoveFromHierarchy();
        f.RemoveFromHierarchy();

        // PointerDownEvent button 0 on visualInput schedules ShowMenu (verified after yield return null).
        var interInput = interactive.Q(null, EnumField.inputUssClassName);
        var center = interInput.worldBound.center;
        Send(visualTree, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, center, 0)));
        Send(interInput, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, center, 1)));
        Put("ef.rightDown.menuOpenedNow", visualTree.Q(null, GenericDropdownMenu.ussClassName) != null);
        Send(interInput, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, center, 0)));
        Put("ef.leftDown.menuOpenedSync", visualTree.Q(null, GenericDropdownMenu.ussClassName) != null);
        Send(interInput, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, center, 0)));
    }

    void RecordEnumFieldMenuAfterTick(VisualElement root, EnumField interactive)
    {
        var dropdown = root.panel.visualTree.Q(null, GenericDropdownMenu.ussClassName);
        Put("ef.leftDown.menuOpenedAfterTick", dropdown != null);
        if (dropdown != null) dropdown.RemoveFromHierarchy();
    }

    void RecordMinMaxSlider(VisualElement root, MinMaxSlider laid, VisualElement input,
        VisualElement dragger, VisualElement minThumb, VisualElement maxThumb)
    {
        Put("mm.uss.main", MinMaxSlider.ussClassName);
        Put("mm.uss.label", MinMaxSlider.labelUssClassName);
        Put("mm.uss.input", MinMaxSlider.inputUssClassName);
        Put("mm.uss.tracker", MinMaxSlider.trackerUssClassName);
        Put("mm.uss.dragger", MinMaxSlider.draggerUssClassName);
        Put("mm.uss.minThumb", MinMaxSlider.minThumbUssClassName);
        Put("mm.uss.maxThumb", MinMaxSlider.maxThumbUssClassName);
        Put("mm.uss.movable", MinMaxSlider.movableUssClassName);

        var plain = new MinMaxSlider();
        Put("mm.plain.val", V2(plain.value));
        Put("mm.plain.lowIsMin", plain.lowLimit == float.MinValue);
        Put("mm.plain.highIsMax", plain.highLimit == float.MaxValue);
        Put("mm.plain.pickingMode", plain.pickingMode.ToString());
        Put("mm.ctor.invHi", V2(new MinMaxSlider("InvHi", 50f, 10f, 5f, 10f).value));
        Put("mm.ctor.invLo", V2(new MinMaxSlider("InvLo", 6f, -5f, 5f, 10f).value));
        var tracker = plain.Q(null, MinMaxSlider.trackerUssClassName);
        var pDragger = plain.Q(null, MinMaxSlider.draggerUssClassName);
        var pMinT = plain.Q(null, MinMaxSlider.minThumbUssClassName);
        var pMaxT = plain.Q(null, MinMaxSlider.maxThumbUssClassName);
        Put("mm.names", $"{tracker.name}|{pDragger.name}|{pMinT.name}|{pMaxT.name}");
        Put("mm.picks", $"{tracker.pickingMode}|{pDragger.pickingMode}|{pMinT.pickingMode}|{pMaxT.pickingMode}");

        // Crossed limit exceptions.
        var lim = new MinMaxSlider("L", 0f, 20f, -10f, 40f);
        Put("mm.lim.range", lim.range);
        string lowGtEx = "none";
        try { lim.lowLimit = 50f; } catch (Exception ex) { lowGtEx = ex.GetType().Name + ":" + ex.Message; }
        Put("mm.lowGtHigh.ex", lowGtEx);
        string highLtEx = "none";
        try { lim.highLimit = -20f; } catch (Exception ex) { highLtEx = ex.GetType().Name + ":" + ex.Message; }
        Put("mm.highLtLow.ex", highLtEx);

        // Clamping rules and ChangeEvent<Vector2>.
        root.Add(lim);
        var evts = new List<string>();
        lim.RegisterValueChangedCallback(e => evts.Add($"{V2(e.previousValue)}>{V2(e.newValue)}"));
        lim.value = new Vector2(-100f, 100f);
        Put("mm.clamp.wide", V2(lim.value));
        lim.value = new Vector2(0f, 20f);
        lim.lowLimit = 5f;
        Put("mm.clamp.lowUp", V2(lim.value));
        lim.highLimit = 10f;
        Put("mm.clamp.highDown", V2(lim.value));
        lim.minValue = 50f;
        Put("mm.clamp.minPastMax", V2(lim.value));
        lim.value = new Vector2(6f, 8f);
        lim.maxValue = -5f;
        Put("mm.clamp.maxPastMin", V2(lim.value));
        lim.value = new Vector2(9f, 7f);
        Put("mm.clamp.invertedPair", V2(lim.value));
        int beforeSwn = evts.Count;
        lim.SetValueWithoutNotify(new Vector2(6f, 9f));
        Put("mm.swn.noEvent", evts.Count == beforeSwn);
        Put("mm.events.count", evts.Count);

        // showMixedValue leaves dragger in hierarchy.
        lim.showMixedValue = true;
        Put("mm.mixed.draggerHasParent", lim.Q(null, MinMaxSlider.draggerUssClassName) != null);
        lim.showMixedValue = false;
        lim.RemoveFromHierarchy();

        // Laid-out geometry & pointer interactions on mmLayout (width 200, thumbs 10, limits 0..100, value 20..60).
        Put("mm.layout.inputW", input.layout.width);
        Put("mm.layout.draggerLeft", dragger.style.left.value.value);
        Put("mm.layout.draggerWidth", dragger.style.width.value.value);
        Put("mm.layout.minThumbLeft", minThumb.style.left.value.value);
        Put("mm.layout.maxThumbRight", maxThumb.style.right.value.value);

        // Drag min thumb right by +20 px (10 value units on 200px width).
        var minC = minThumb.worldBound.center;
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, minC, 0)));
        Send(input, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, minC, 0)));
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseDrag, minC + new Vector2(20f, 0f), 0, new Vector2(20f, 0f))));
        Send(input, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, minC + new Vector2(20f, 0f), 0)));
        Put("mm.drag.minThumb", V2(laid.value));

        // Drag max thumb right by +20 px.
        var maxC = maxThumb.worldBound.center;
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, maxC, 0)));
        Send(input, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, maxC, 0)));
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseDrag, maxC + new Vector2(20f, 0f), 0, new Vector2(20f, 0f))));
        Send(input, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, maxC + new Vector2(20f, 0f), 0)));
        Put("mm.drag.maxThumb", V2(laid.value));

        // Drag middle bar right by +10 px.
        var midC = dragger.worldBound.center;
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, midC, 0)));
        Send(input, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, midC, 0)));
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseDrag, midC + new Vector2(10f, 0f), 0, new Vector2(10f, 0f))));
        Send(input, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, midC + new Vector2(10f, 0f), 0)));
        Put("mm.drag.middle", V2(laid.value));

        // Click tracker LEFT of dragger (at local x = 10 -> 5% = 5.0): jumps minValue!
        var leftTrack = new Vector2(input.worldBound.xMin + 10f, input.worldBound.center.y);
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, leftTrack, 0)));
        Send(input, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, leftTrack, 0)));
        Send(input, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, leftTrack, 0)));
        Put("mm.click.trackerLeft", V2(laid.value));

        // Click tracker RIGHT of dragger (at local x = 190 -> 95% = 95.0): jumps maxValue!
        var rightTrack = new Vector2(input.worldBound.xMin + 190f, input.worldBound.center.y);
        Send(input, PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, rightTrack, 0)));
        Send(input, PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, rightTrack, 0)));
        Send(input, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, rightTrack, 0)));
        Put("mm.click.trackerRight", V2(laid.value));

        // Keyboard navigation cycle + RoundToMultipleOf snapping + FocusIn/Blur.
        var nav = new MinMaxSlider("Nav", 12.3f, 67.8f, 0f, 100f);
        root.Add(nav);
        var nDragger = nav.Q(null, MinMaxSlider.draggerUssClassName);
        var nMin = nav.Q(null, MinMaxSlider.minThumbUssClassName);
        var nMax = nav.Q(null, MinMaxSlider.maxThumbUssClassName);
        string NavFlags() =>
            $"{(nMin.ClassListContains(MinMaxSlider.movableUssClassName) ? 1 : 0)}" +
            $"{(nMax.ClassListContains(MinMaxSlider.movableUssClassName) ? 1 : 0)}" +
            $"{(nDragger.ClassListContains(MinMaxSlider.movableUssClassName) ? 1 : 0)}";

        Put("mm.nav.init", NavFlags());
        nav.Focus();
        Put("mm.nav.focusIn", NavFlags());
        Send(nav, NavigationMoveEvent.GetPooled(NavigationMoveEvent.Direction.Right));
        Put("mm.nav.minRight", V2(nav.value));
        Send(nav, NavigationSubmitEvent.GetPooled());
        Put("mm.nav.afterSub1", NavFlags());
        Send(nav, NavigationMoveEvent.GetPooled(NavigationMoveEvent.Direction.Left, EventModifiers.Shift));
        Put("mm.nav.maxShiftLeft", V2(nav.value));
        Send(nav, NavigationSubmitEvent.GetPooled());
        Put("mm.nav.afterSub2", NavFlags());
        Send(nav, NavigationMoveEvent.GetPooled(NavigationMoveEvent.Direction.Right));
        Put("mm.nav.midRight", V2(nav.value));
        Send(nav, NavigationSubmitEvent.GetPooled());
        Put("mm.nav.afterSub3", NavFlags());
        Send(nav, NavigationMoveEvent.GetPooled(NavigationMoveEvent.Direction.Right));
        Put("mm.nav.noThumbMove", V2(nav.value));
        Send(nav, NavigationSubmitEvent.GetPooled());
        Put("mm.nav.afterSub4", NavFlags());
        nav.Blur();
        Put("mm.nav.afterBlur", NavFlags());
    }

    void RecordUxml(VisualElement root)
    {
        var vta = Resources.Load<VisualTreeAsset>("Controls");
        Put("uxml.loaded", vta != null);
        if (vta == null) return;
        var container = new VisualElement();
        vta.CloneTree(container);
        root.Add(container);

        void PutEf(string name)
        {
            var f = container.Q<EnumField>(name);
            Put($"uxml.{name}.val", f.value?.ToString() ?? "<null>");
            Put($"uxml.{name}.text", f.text);
        }
        PutEf("efTypeVal");
        PutEf("efValType");
        PutEf("efTypeOnly");
        PutEf("efObsolete");
        PutEf("efBadVal");
        PutEf("efLowerVal");
        PutEf("efNoType");

        void PutMm(string name)
        {
            var m = container.Q<MinMaxSlider>(name);
            Put($"uxml.{name}.val", V2(m.value));
            Put($"uxml.{name}.low", m.lowLimit == float.MinValue ? "Min" : m.lowLimit.ToString("R", CultureInfo.InvariantCulture));
            Put($"uxml.{name}.high", m.highLimit == float.MaxValue ? "Max" : m.highLimit.ToString("R", CultureInfo.InvariantCulture));
        }
        PutMm("mmFull");
        PutMm("mmDefault");
        PutMm("mmMinOnly");
    }

    void RecordContextualMenus(VisualElement root)
    {
        // 1. DropdownMenu API edge cases.
        var menu = new DropdownMenu();
        Put("dm.allowDup.default", menu.allowDuplicateNames);
        menu.allowDuplicateNames = true;
        Put("dm.allowDup.set", menu.allowDuplicateNames);
        menu.AppendSeparator();
        Put("dm.sepOnEmpty", FormatMenu(menu));
        menu.AppendAction("A", null, DropdownMenuAction.Status.Normal);
        menu.AppendAction("Sub/B", null, DropdownMenuAction.Status.Checked);
        menu.AppendSeparator("Other/");
        menu.AppendSeparator("Sub/");
        menu.AppendSeparator("Sub/");
        menu.AppendSeparator();
        Put("dm.afterAppendSeps", FormatMenu(menu));
        menu.InsertSeparator("x/", 0);
        menu.InsertSeparator("x/", 1);
        menu.InsertSeparator("y/", 2);
        Put("dm.afterInsertSeps", FormatMenu(menu));
        menu.RemoveItemAt(1);
        Put("dm.afterRemove", FormatMenu(menu));

        int execCount = 0;
        menu.AppendAction("Run", a => execCount++, a => DropdownMenuAction.Status.Normal | DropdownMenuAction.Status.Checked, "payload");
        menu.AppendAction("NullCb", null, (Func<DropdownMenuAction, DropdownMenuAction.Status>)null);
        menu.AppendSeparator();
        using (var ptrUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(12, 34), 1, Vector2.zero, EventModifiers.Shift)))
            menu.PrepareForDisplay(ptrUp);
        Put("dm.prepared", FormatMenu(menu));
        var runAction = menu.MenuItems().OfType<DropdownMenuAction>().First(a => a.name == "Run");
        Put("dm.run.userData", runAction.userData?.ToString() ?? "<null>");
        Put("dm.run.evPos", V2(runAction.eventInfo.mousePosition));
        Put("dm.run.evMods", runAction.eventInfo.modifiers.ToString());
        runAction.Execute();
        Put("dm.run.execCount", execCount);
        menu.ClearItems();
        Put("dm.afterClear", menu.MenuItems().Count);

        // DropdownMenuEventInfo on KeyUpEvent.
        using (var keyUp = KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.Control))
        {
            var info = new DropdownMenuEventInfo(keyUp);
            Put("dm.keyInfo.mods", info.modifiers.ToString());
            Put("dm.keyInfo.pos", V2(info.mousePosition));
        }

        // 2. Custom ContextualMenuManager.DisplayMenu (populated & empty).
        var customMgr = new RecordingMenuManager();
        var host = new VisualElement();
        root.Add(host);
        var popLog = new List<string>();
        host.AddManipulator(new ContextualMenuManipulator(e =>
        {
            popLog.Add($"host:{e.button}:{V2(e.mousePosition)}");
            e.menu.AppendAction("Item1", null);
            e.menu.AppendSeparator();
        }));
        using (var trig = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(25, 35), 1, Vector2.zero, EventModifiers.Alt)))
            customMgr.DisplayMenu(trig, host);
        Put("cm.custom.popLog", string.Join(";", popLog));
        Put("cm.custom.displayed", string.Join(";", customMgr.Displayed));
        Put("cm.custom.triggers", string.Join(";", customMgr.TriggerTypes));

        var emptyHost = new VisualElement();
        root.Add(emptyHost);
        emptyHost.AddManipulator(new ContextualMenuManipulator(e => { }));
        using (var trig = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(5, 5), 1)))
            customMgr.DisplayMenu(trig, emptyHost);
        Put("cm.custom.emptyNotDisplayed", customMgr.Displayed.Count);

        // 3. Runtime panel has no contextualMenuManager.
        Put("cm.runtime.hasManager", root.panel.contextualMenuManager != null);
        popLog.Clear();
        bool rootSawRightUp = false;
        root.RegisterCallback<PointerUpEvent>(e => { if (e.button == 1) rootSawRightUp = true; });
        Send(host, PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(10, 10), 1)));
        Put("cm.runtime.rightUpPopCount", popLog.Count);
        Put("cm.runtime.rightUpPropagated", rootSawRightUp);

        // 4. EditorWindow panel (ContextType.Editor) has a built-in contextualMenuManager.
        var win = ScriptableObject.CreateInstance<UitkRuntimeControlsProbeWindow>();
        try
        {
            win.Show();
            var edRoot = win.rootVisualElement;
            var edMgr = edRoot.panel?.contextualMenuManager;
            Put("cm.editor.hasManager", edMgr != null);
            if (edMgr != null)
            {
                var edParent = new VisualElement { name = "edParent" };
                var edChild = new VisualElement { name = "edChild", focusable = true };
                edParent.Add(edChild);
                edRoot.Add(edParent);

                var edOrder = new List<string>();
                bool stopInChild = false;
                edChild.AddManipulator(new ContextualMenuManipulator(e =>
                {
                    edOrder.Add($"child:{e.button}:{e.triggerEvent?.GetType().Name}:{V2(e.mousePosition)}");
                    if (stopInChild) e.StopPropagation();
                }));
                edParent.AddManipulator(new ContextualMenuManipulator(e =>
                {
                    edOrder.Add($"parent:{e.button}");
                }));

                // Right PointerDown (on Linux does not trigger; does not stop propagation).
                using (var dn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 1)))
                {
                    dn.target = edChild;
                    edChild.SendEvent(dn);
                    Put("cm.editor.rightDown.order", string.Join(";", edOrder));
                    Put("cm.editor.rightDown.stopped", dn.isPropagationStopped);
                }

                // Right PointerUp (triggers populate on child then bubbles to parent; stops propagation).
                edOrder.Clear();
                using (var up = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
                {
                    up.target = edChild;
                    edChild.SendEvent(up);
                    Put("cm.editor.rightUp.order", string.Join(";", edOrder));
                    Put("cm.editor.rightUp.stopped", up.isPropagationStopped);
                }

                // Child stops ContextualMenuPopulateEvent propagation -> parent not called.
                edOrder.Clear();
                stopInChild = true;
                using (var up2 = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
                {
                    up2.target = edChild;
                    edChild.SendEvent(up2);
                    Put("cm.editor.stopProp.order", string.Join(";", edOrder));
                }
                stopInChild = false;

                // KeyUpEvent(KeyCode.Menu) triggers populate & stops propagation; KeyCode.A does not.
                edOrder.Clear();
                using (var kMenu = KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.None))
                {
                    kMenu.target = edChild;
                    edChild.SendEvent(kMenu);
                    Put("cm.editor.menuKey.order", string.Join(";", edOrder));
                    Put("cm.editor.menuKey.stopped", kMenu.isPropagationStopped);
                }
                edOrder.Clear();
                using (var kA = KeyUpEvent.GetPooled('a', KeyCode.A, EventModifiers.None))
                {
                    kA.target = edChild;
                    edChild.SendEvent(kA);
                    Put("cm.editor.keyA.order", string.Join(";", edOrder));
                    Put("cm.editor.keyA.stopped", kA.isPropagationStopped);
                }

                // Direct DisplayMenuIfEventMatches: left up ignored, right up fires, Menu key fires.
                edOrder.Clear();
                using (var lUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 0)))
                {
                    edMgr.DisplayMenuIfEventMatches(lUp, edChild);
                    Put("cm.editor.matchLeft.order", string.Join(";", edOrder));
                    Put("cm.editor.matchLeft.stopped", lUp.isPropagationStopped);
                }
                edOrder.Clear();
                using (var rUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 1)))
                {
                    edMgr.DisplayMenuIfEventMatches(rUp, edChild);
                    Put("cm.editor.matchRight.order", string.Join(";", edOrder));
                    Put("cm.editor.matchRight.stopped", rUp.isPropagationStopped);
                }
                edOrder.Clear();
                using (var kM2 = KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.None))
                {
                    edMgr.DisplayMenuIfEventMatches(kM2, edChild);
                    Put("cm.editor.matchKey.order", string.Join(";", edOrder));
                    Put("cm.editor.matchKey.stopped", kM2.isPropagationStopped);
                }
            }
        }
        finally
        {
            win.Close();
        }
    }
}
