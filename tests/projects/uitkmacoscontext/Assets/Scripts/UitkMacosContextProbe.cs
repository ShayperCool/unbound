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

public sealed class UitkMacosContextProbeWindow : EditorWindow { }

public class AliasMultiColumnView : VisualElement { }

[UxmlElement("AliasMultiColumnView")]
public partial class ProbeCustomMlv : MultiColumnListView { }

public sealed class UitkMacosContextProbe : MonoBehaviour
{
    const string OutVar = "UITK_MACOS_CONTEXT_OUT";
    const string ProfileVar = "UITK_MACOS_CONTEXT_PROFILE";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Install()
    {
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar)))
            new GameObject("UitkMacosContextProbe").AddComponent<UitkMacosContextProbe>();
    }

    readonly List<string> m_Lines = new List<string>();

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

    static string V2(Vector2 v) =>
        v.x.ToString("0.####", CultureInfo.InvariantCulture) + "," + v.y.ToString("0.####", CultureInfo.InvariantCulture);

    static string FmtLen(Length len)
    {
        if (len.IsAuto()) return "auto";
        if (len.IsNone()) return "none";
        return len.value.ToString("0.####", CultureInfo.InvariantCulture) + (len.unit == LengthUnit.Percent ? "%" : "px");
    }

    static string FmtCol(Column c) =>
        $"name={c.name ?? "<null>"}|title={c.title ?? "<null>"}|w={FmtLen(c.width)}|min={FmtLen(c.minWidth)}|max={FmtLen(c.maxWidth)}" +
        $"|vis={c.visible}|stretch={c.stretchable}|sort={c.sortable}|res={c.resizable}|opt={c.optional}" +
        $"|bp={c.bindingPath ?? "<null>"}|ht={(c.headerTemplate != null ? c.headerTemplate.name : "<null>")}" +
        $"|ct={(c.cellTemplate != null ? c.cellTemplate.name : "<null>")}|mh={c.makeHeader != null}|mc={c.makeCell != null}";

    static string FmtSort(SortColumnDescription d) =>
        $"name={d.columnName ?? "<null>"}|idx={d.columnIndex}|dir={d.direction}";

    static Event Mouse(EventType type, Vector2 pos, int button = 0, EventModifiers mods = EventModifiers.None) =>
        new Event
        {
            type = type,
            button = button,
            mousePosition = pos,
            modifiers = mods,
            clickCount = type == EventType.MouseDown ? 1 : 0,
        };

    static int CurrentPressedButtons()
    {
        using (var probe = PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, Vector2.zero)))
            return probe.pressedButtons;
    }

    IEnumerator Start()
    {
        string outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) yield break;
        Directory.CreateDirectory(outDir);
        string profile = Environment.GetEnvironmentVariable(ProfileVar) ?? "uxml";

        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.themeStyleSheet = Resources.Load<ThemeStyleSheet>("ProbeTheme");
        if (Screen.dpi > 0) settings.scale = 96f / Screen.dpi;
        var docGo = new GameObject("Doc");
        var doc = docGo.AddComponent<UIDocument>();
        doc.panelSettings = settings;
        var root = doc.rootVisualElement;
        root.style.width = 480;
        root.style.height = 400;

        yield return null;
        yield return null;

        bool failed = false;
        try
        {
            Put("probe.profile", profile);
            Put("probe.unityVersion", Application.unityVersion);
            if (profile == "uxml") RecordUxmlColumns(root);
            else if (profile == "macos") RecordMacosContextualMenu(root);
            else throw new ArgumentException("Unknown profile: " + profile);
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            failed = true;
        }

        m_Lines.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), m_Lines);
        DestroyImmediate(docGo);
        DestroyImmediate(settings);
        EditorApplication.Exit(failed ? 1 : 0);
    }

    void RecordUxmlColumns(VisualElement root)
    {
        var vta = Resources.Load<VisualTreeAsset>("Columns");
        Put("uxml.loaded", vta != null);
        if (vta == null) return;

        var host = new VisualElement();
        host.style.width = 480;
        host.style.height = 360;
        vta.CloneTree(host);
        root.Add(host);

        // 1. MultiColumnListView with full Columns & SortColumnDescriptions.
        var mlvFull = host.Q<MultiColumnListView>("mlvFull");
        Put("uxml.mlvFull.found", mlvFull != null);
        Put("uxml.mlvFull.sortingMode", mlvFull.sortingMode.ToString());
        Put("uxml.mlvFull.hasController", mlvFull.viewController != null);
        Put("uxml.mlvFull.cols.primary", mlvFull.columns.primaryColumnName ?? "<null>");
        Put("uxml.mlvFull.cols.stretch", mlvFull.columns.stretchMode.ToString());
        Put("uxml.mlvFull.cols.reorderable", mlvFull.columns.reorderable);
        Put("uxml.mlvFull.cols.resizable", mlvFull.columns.resizable);
        Put("uxml.mlvFull.cols.resizePreview", mlvFull.columns.resizePreview);
        Put("uxml.mlvFull.cols.count", mlvFull.columns.Count);
        for (int i = 0; i < mlvFull.columns.Count; i++)
            Put($"uxml.mlvFull.col.{i}", FmtCol(mlvFull.columns[i]));

        // Verify template-backed makeHeader and makeCell instantiate their template elements.
        var colB = mlvFull.columns["colB"];
        var madeHdr = colB?.makeHeader?.Invoke();
        var madeCell = colB?.makeCell?.Invoke();
        Put("uxml.mlvFull.colB.hdrText", madeHdr?.Q<Label>("hdrLabel")?.text ?? "<null>");
        Put("uxml.mlvFull.colB.cellText", madeCell?.Q<Label>("cellLabel")?.text ?? "<null>");

        var colUrl = mlvFull.columns["colUrlTpl"];
        var madeUrlHdr = colUrl?.makeHeader?.Invoke();
        var madeUrlCell = colUrl?.makeCell?.Invoke();
        Put("uxml.mlvFull.colUrl.hdrText", madeUrlHdr?.Q<Label>("hdrLabel")?.text ?? "<null>");
        Put("uxml.mlvFull.colUrl.cellText", madeUrlCell?.Q<Label>("cellLabel")?.text ?? "<null>");

        Put("uxml.mlvFull.sorts.count", mlvFull.sortColumnDescriptions.Count);
        for (int i = 0; i < mlvFull.sortColumnDescriptions.Count; i++)
            Put($"uxml.mlvFull.sort.{i}", FmtSort(mlvFull.sortColumnDescriptions[i]));

        // 2. MultiColumnListView with Default sorting & cell template, actually bound and rebuilt.
        var mlvSort = host.Q<MultiColumnListView>("mlvSortRun");
        Put("uxml.mlvSort.sortingMode", mlvSort.sortingMode.ToString());
        Put("uxml.mlvSort.cols.count", mlvSort.columns.Count);
        Put("uxml.mlvSort.sorts.count", mlvSort.sortColumnDescriptions.Count);
        var items = new List<string> { "Alpha", "Charlie", "Bravo" };
        mlvSort.columns["sKey"].comparison = (a, b) => string.CompareOrdinal(items[a], items[b]);
        mlvSort.columns["sKey"].bindCell = (el, i) =>
        {
            var lbl = el.Q<Label>("cellLabel");
            if (lbl != null) lbl.text = items[i];
        };
        mlvSort.itemsSource = items;
        mlvSort.Rebuild();
        Put("uxml.mlvSort.sortedCount", mlvSort.sortedColumns.Count());
        Put("uxml.mlvSort.sortedFirst", mlvSort.sortedColumns.FirstOrDefault() is SortColumnDescription sd ? FmtSort(sd) : "<none>");
        Put("uxml.mlvSort.order", string.Join(",", Enumerable.Range(0, items.Count).Select(i => (string)mlvSort.viewController.GetItemForIndex(i))));

        // 3. Empty <Columns> with deprecated sorting-enabled="true" and case-insensitive stretch-mode="grow".
        var mlvEmpty = host.Q<MultiColumnListView>("mlvEmptyCols");
        Put("uxml.mlvEmpty.sortingMode", mlvEmpty.sortingMode.ToString());
        Put("uxml.mlvEmpty.hasController", mlvEmpty.viewController != null);
        Put("uxml.mlvEmpty.cols.count", mlvEmpty.columns.Count);
        Put("uxml.mlvEmpty.cols.stretch", mlvEmpty.columns.stretchMode.ToString());
        Put("uxml.mlvEmpty.sorts.count", mlvEmpty.sortColumnDescriptions.Count);

        // 4. Duplicate <Columns> / <SortColumnDescriptions> (first wins) + invalid stretch-mode + mismatched child.
        var mlvDup = host.Q<MultiColumnListView>("mlvDupObjects");
        Put("uxml.mlvDup.cols.primary", mlvDup.columns.primaryColumnName ?? "<null>");
        Put("uxml.mlvDup.cols.stretch", mlvDup.columns.stretchMode.ToString());
        Put("uxml.mlvDup.cols.count", mlvDup.columns.Count);
        Put("uxml.mlvDup.col.0", mlvDup.columns.Count > 0 ? FmtCol(mlvDup.columns[0]) : "<none>");
        Put("uxml.mlvDup.sorts.count", mlvDup.sortColumnDescriptions.Count);
        Put("uxml.mlvDup.sort.0", mlvDup.sortColumnDescriptions.Count > 0 ? FmtSort(mlvDup.sortColumnDescriptions[0]) : "<none>");

        // 5. No UXML objects -> defaults preserved.
        var mlvNone = host.Q<MultiColumnListView>("mlvNoObjects");
        Put("uxml.mlvNone.sortingMode", mlvNone.sortingMode.ToString());
        Put("uxml.mlvNone.hasController", mlvNone.viewController != null);
        Put("uxml.mlvNone.cols.count", mlvNone.columns.Count);
        Put("uxml.mlvNone.cols.stretch", mlvNone.columns.stretchMode.ToString());
        Put("uxml.mlvNone.cols.reorderable", mlvNone.columns.reorderable);
        Put("uxml.mlvNone.sorts.count", mlvNone.sortColumnDescriptions.Count);

        // 6. MultiColumnTreeView with <Columns> and <SortColumnDescriptions>.
        var mtvFull = host.Q<MultiColumnTreeView>("mtvFull");
        Put("uxml.mtvFull.found", mtvFull != null);
        Put("uxml.mtvFull.sortingMode", mtvFull.sortingMode.ToString());
        Put("uxml.mtvFull.hasController", mtvFull.viewController != null);
        Put("uxml.mtvFull.cols.primary", mtvFull.columns.primaryColumnName ?? "<null>");
        Put("uxml.mtvFull.cols.stretch", mtvFull.columns.stretchMode.ToString());
        Put("uxml.mtvFull.cols.count", mtvFull.columns.Count);
        for (int i = 0; i < mtvFull.columns.Count; i++)
            Put($"uxml.mtvFull.col.{i}", FmtCol(mtvFull.columns[i]));
        Put("uxml.mtvFull.sorts.count", mtvFull.sortColumnDescriptions.Count);
        for (int i = 0; i < mtvFull.sortColumnDescriptions.Count; i++)
            Put($"uxml.mtvFull.sort.{i}", FmtSort(mtvFull.sortColumnDescriptions[i]));

        var treeItems = new List<TreeViewItemData<string>>
        {
            new TreeViewItemData<string>(1, "Alpha"),
            new TreeViewItemData<string>(2, "Charlie"),
            new TreeViewItemData<string>(3, "Bravo"),
        };
        mtvFull.columns["tName"].comparison = (a, b) =>
            string.CompareOrdinal(mtvFull.GetItemDataForIndex<string>(a), mtvFull.GetItemDataForIndex<string>(b));
        mtvFull.SetRootItems(treeItems);
        mtvFull.Rebuild();
        Put("uxml.mtvFull.sortedCount", mtvFull.sortedColumns.Count());
        Put("uxml.mtvFull.order", string.Join(",", Enumerable.Range(0, 3).Select(i => mtvFull.GetItemDataForIndex<string>(i))));

        // 7. Plain VisualElement with <Columns> child -> ignored, not added as VisualElement child.
        var veCols = host.Q<VisualElement>("veWithCols");
        Put("uxml.veWithCols.found", veCols != null);
        Put("uxml.veWithCols.childCount", veCols.childCount);

        // 8. Import-time vs clone-time diagnostics for duplicate collections and column templates.
        RecordDiagFixture("DiagDupCols");
        RecordDiagFixture("DiagDupSorts");
        RecordDiagFixture("DiagMissingTpl");
        RecordDiagFixture("DiagEmptyTpl");
        RecordDiagFixture("DiagSpaceTpl");
        RecordDiagFixture("DiagWrongTypeTpl");
        RecordDiagFixture("DiagSelfTpl");
        RecordDiagFixture("DiagSelfDotTpl");
        RecordDiagFixture("DiagStaleSelfHintTpl");
        RecordDiagFixture("DiagDotUrlTpl");
        RecordDiagFixture("DiagRootRelTpl");
        RecordDiagFixture("DiagEncodedSchemeTpl");
        RecordDiagFixture("DiagRootGuidDotTpl");
        RecordDiagFixture("DiagHiddenTpl");
        RecordDiagFixture("DiagStaleFileIdTpl");
        RecordDiagFixture("DiagUnknownGuidValidHintTpl");
        RecordDiagFixture("DiagValidGuidWarningsTpl");
        RecordDiagFixture("DiagRenamedFragAndFolderTpl");
        RecordDiagFixture("DiagLeadingSlashTpl");
        RecordDiagFixture("DiagRefTypeTpl");
        RecordDiagFixture("DiagRefType2Tpl");
        RecordDiagFixture("DiagRootedValidGuidTpl");
        RecordDiagFixture("DiagAliasDupCols");
    }

    static List<string> CaptureDiagnostics(Action action)
    {
        var logs = new List<string>();
        var projectRoot = Path.GetDirectoryName(Application.dataPath)?.Replace('\\', '/').TrimEnd('/');
        Application.LogCallback cb = (msg, _, type) =>
        {
            if (type == LogType.Warning || type == LogType.Error || type == LogType.Exception)
            {
                var text = msg.Trim().Replace('\\', '/');
                if (!string.IsNullOrEmpty(projectRoot))
                    text = text.Replace(projectRoot, "<project>");
                logs.Add($"{type}:{text}");
            }
        };
        Application.logMessageReceived += cb;
        try { action(); }
        finally { Application.logMessageReceived -= cb; }
        return logs;
    }

    void RecordDiagFixture(string name)
    {
        string path = $"Assets/Resources/{name}.uxml";
        var importLogs = CaptureDiagnostics(() => AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate));
        var asset = Resources.Load<VisualTreeAsset>(name);
        Put($"uxml.diag.{name}.loaded", asset != null);
        Put($"uxml.diag.{name}.importLogCount", importLogs.Count);
        Put($"uxml.diag.{name}.importLogs", string.Join(" | ", importLogs));
        if (asset == null) return;

        var c1Host = new VisualElement();
        var clone1Logs = CaptureDiagnostics(() => asset.CloneTree(c1Host));
        var c2Host = new VisualElement();
        var clone2Logs = CaptureDiagnostics(() => asset.CloneTree(c2Host));
        Put($"uxml.diag.{name}.clone1Logs", string.Join(" | ", clone1Logs));
        Put($"uxml.diag.{name}.clone2Logs", string.Join(" | ", clone2Logs));

        var view = c1Host.Q<MultiColumnListView>("m");
        Put($"uxml.diag.{name}.cols", view != null ? view.columns.Count : -1);
        Put($"uxml.diag.{name}.sorts", view != null ? view.sortColumnDescriptions.Count : -1);
        if (view != null && view.columns.Count > 0)
        {
            var col = view.columns[0];
            Put($"uxml.diag.{name}.col0", $"ht={(col.headerTemplate != null ? col.headerTemplate.name : "<null>")}|ct={(col.cellTemplate != null ? col.cellTemplate.name : "<null>")}|mh={col.makeHeader != null}|mc={col.makeCell != null}");
        }
    }

    void RecordMacosContextualMenu(VisualElement root)
    {
        bool isOsx = Application.platform == RuntimePlatform.OSXEditor || Application.platform == RuntimePlatform.OSXPlayer;
        Put("cm.macos.isOsxPlatform", isOsx);

        // 1. Activators on macOS include both RightMouse and Ctrl+LeftMouse.
        var manip = new ContextualMenuManipulator(_ => { });
        Put("cm.macos.activators", string.Join("|", manip.activators.Select(a => $"{a.button}:{a.modifiers}:{a.clickCount}")));

        // 2. Runtime panel (contextualMenuManager == null): press triggers do nothing and do not stop propagation.
        var rtHost = new VisualElement { name = "rtHost" };
        root.Add(rtHost);
        int rtPopCount = 0;
        rtHost.AddManipulator(new ContextualMenuManipulator(_ => rtPopCount++));
        using (var rtRightDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(10, 10), 1)))
        {
            rtRightDn.target = rtHost;
            rtHost.SendEvent(rtRightDn);
            Put("cm.macos.runtime.rightDown.popCount", rtPopCount);
            Put("cm.macos.runtime.rightDown.stopped", rtRightDn.isPropagationStopped);
        }
        using (var rtRightUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(10, 10), 1)))
        {
            rtRightUp.target = rtHost;
            rtHost.SendEvent(rtRightUp);
        }
        using (var rtCtrlDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(10, 10), 0, EventModifiers.Control)))
        {
            rtCtrlDn.target = rtHost;
            rtHost.SendEvent(rtCtrlDn);
            Put("cm.macos.runtime.ctrlLeftDown.popCount", rtPopCount);
            Put("cm.macos.runtime.ctrlLeftDown.stopped", rtCtrlDn.isPropagationStopped);
        }
        using (var rtCtrlUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(10, 10), 0, EventModifiers.Control)))
        {
            rtCtrlUp.target = rtHost;
            rtHost.SendEvent(rtCtrlUp);
        }

        // 3. EditorWindow panel (ContextType.Editor) with built-in EditorContextualMenuManager.
        var win = ScriptableObject.CreateInstance<UitkMacosContextProbeWindow>();
        try
        {
            win.Show();
            var edRoot = win.rootVisualElement;
            var edMgr = edRoot.panel?.contextualMenuManager;
            Put("cm.macos.editor.hasManager", edMgr != null);
            if (edMgr == null) return;

            var edParent = new VisualElement { name = "edParent" };
            var edChild = new VisualElement { name = "edChild", focusable = true };
            edParent.Add(edChild);
            edRoot.Add(edParent);

            var order = new List<string>();
            bool stopInChild = false;
            edChild.AddManipulator(new ContextualMenuManipulator(e =>
            {
                order.Add($"child:{e.button}:{e.modifiers}:{e.triggerEvent?.GetType().Name}:{V2(e.mousePosition)}");
                if (stopInChild) e.StopPropagation();
            }));
            edParent.AddManipulator(new ContextualMenuManipulator(e =>
            {
                order.Add($"parent:{e.button}:{e.modifiers}");
            }));

            // 3a. Right PointerDown triggers immediately on macOS, stops propagation, releases button 1.
            order.Clear();
            using (var dn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 1)))
            {
                dn.target = edChild;
                edChild.SendEvent(dn);
                Put("cm.macos.rightDown.order", string.Join(";", order));
                Put("cm.macos.rightDown.stopped", dn.isPropagationStopped);
                Put("cm.macos.rightDown.pressedAfter", CurrentPressedButtons());
            }

            // 3b. Matching Right PointerUp is suppressed (displayMenuHandledOSX == true).
            order.Clear();
            using (var up = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
            {
                up.target = edChild;
                edChild.SendEvent(up);
                Put("cm.macos.rightUpAfterDown.order", string.Join(";", order));
                Put("cm.macos.rightUpAfterDown.stopped", up.isPropagationStopped);
            }

            // 3c. Plain Left PointerDown does NOT trigger, and resets displayMenuHandledOSX so an unmatched Right PointerUp fires.
            order.Clear();
            using (var lDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 0)))
            {
                lDn.target = edChild;
                edChild.SendEvent(lDn);
                Put("cm.macos.leftDown.order", string.Join(";", order));
                Put("cm.macos.leftDown.stopped", lDn.isPropagationStopped);
            }
            using (var lUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 0)))
            {
                lUp.target = edChild;
                edChild.SendEvent(lUp);
            }
            order.Clear();
            using (var unmatchedUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
            {
                unmatchedUp.target = edChild;
                edChild.SendEvent(unmatchedUp);
                Put("cm.macos.unmatchedRightUp.order", string.Join(";", order));
                Put("cm.macos.unmatchedRightUp.stopped", unmatchedUp.isPropagationStopped);
            }

            // 3d. Ctrl+Left PointerDown triggers on macOS, releases button 0, suppresses matching Ctrl+Left PointerUp.
            order.Clear();
            using (var cDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(20, 30), 0, EventModifiers.Control)))
            {
                cDn.target = edChild;
                edChild.SendEvent(cDn);
                Put("cm.macos.ctrlLeftDown.order", string.Join(";", order));
                Put("cm.macos.ctrlLeftDown.stopped", cDn.isPropagationStopped);
                Put("cm.macos.ctrlLeftDown.pressedAfter", CurrentPressedButtons());
            }
            order.Clear();
            using (var cUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(20, 30), 0, EventModifiers.Control)))
            {
                cUp.target = edChild;
                edChild.SendEvent(cUp);
                Put("cm.macos.ctrlLeftUpAfterDown.order", string.Join(";", order));
                Put("cm.macos.ctrlLeftUpAfterDown.stopped", cUp.isPropagationStopped);
            }

            // 3e. Negative modifier / button controls on PointerDownEvent.
            void CheckNegDown(string key, int btn, EventModifiers mods)
            {
                order.Clear();
                using (var e = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(12, 14), btn, mods)))
                {
                    e.target = edChild;
                    edChild.SendEvent(e);
                    Put($"cm.macos.neg.{key}.order", string.Join(";", order));
                    Put($"cm.macos.neg.{key}.stopped", e.isPropagationStopped);
                }
                using (var u = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(12, 14), btn, mods)))
                {
                    u.target = edChild;
                    edChild.SendEvent(u);
                }
            }
            CheckNegDown("shiftLeft", 0, EventModifiers.Shift);
            CheckNegDown("ctrlShiftLeft", 0, EventModifiers.Control | EventModifiers.Shift);
            CheckNegDown("cmdLeft", 0, EventModifiers.Command);
            CheckNegDown("shiftRight", 1, EventModifiers.Shift);
            CheckNegDown("middle", 2, EventModifiers.None);

            // 3f. PointerMoveEvent with isPointerDown and isPointerUp.
            order.Clear();
            using (var mRightDn = PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(7, 8), 1)))
            {
                mRightDn.target = edChild;
                edChild.SendEvent(mRightDn);
                Put("cm.macos.moveRightDown.order", string.Join(";", order));
                Put("cm.macos.moveRightDown.stopped", mRightDn.isPropagationStopped);
                Put("cm.macos.moveRightDown.pressedAfter", CurrentPressedButtons());
            }
            order.Clear();
            using (var mRightUp = PointerMoveEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(7, 8), 1)))
            {
                mRightUp.target = edChild;
                edChild.SendEvent(mRightUp);
                Put("cm.macos.moveRightUpAfterDown.order", string.Join(";", order));
                Put("cm.macos.moveRightUpAfterDown.stopped", mRightUp.isPropagationStopped);
            }
            // Reset displayMenuHandledOSX via plain left down, then move-up fires.
            using (var reset = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(7, 8), 0)))
            {
                reset.target = edChild;
                edChild.SendEvent(reset);
            }
            using (var resetUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(7, 8), 0)))
            {
                resetUp.target = edChild;
                edChild.SendEvent(resetUp);
            }
            order.Clear();
            using (var mRightUpFree = PointerMoveEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(7, 8), 1)))
            {
                mRightUpFree.target = edChild;
                edChild.SendEvent(mRightUpFree);
                Put("cm.macos.moveRightUpUnmatched.order", string.Join(";", order));
                Put("cm.macos.moveRightUpUnmatched.stopped", mRightUpFree.isPropagationStopped);
            }
            order.Clear();
            using (var mCtrlDn = PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(7, 8), 0, EventModifiers.Control)))
            {
                mCtrlDn.target = edChild;
                edChild.SendEvent(mCtrlDn);
                Put("cm.macos.moveCtrlLeftDown.order", string.Join(";", order));
                Put("cm.macos.moveCtrlLeftDown.stopped", mCtrlDn.isPropagationStopped);
            }
            order.Clear();
            using (var mPlain = PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, new Vector2(7, 8))))
            {
                mPlain.target = edChild;
                edChild.SendEvent(mPlain);
                Put("cm.macos.movePlain.order", string.Join(";", order));
                Put("cm.macos.movePlain.stopped", mPlain.isPropagationStopped);
            }

            // 3g. Child stops ContextualMenuPopulateEvent propagation on Right PointerDown.
            order.Clear();
            stopInChild = true;
            using (var dnStop = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 1)))
            {
                dnStop.target = edChild;
                edChild.SendEvent(dnStop);
                Put("cm.macos.stopProp.order", string.Join(";", order));
                Put("cm.macos.stopProp.stopped", dnStop.isPropagationStopped);
            }
            stopInChild = false;

            // 3h. KeyUpEvent(KeyCode.Menu) vs KeyCode.A.
            order.Clear();
            using (var kMenu = KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.None))
            {
                kMenu.target = edChild;
                edChild.SendEvent(kMenu);
                Put("cm.macos.menuKey.order", string.Join(";", order));
                Put("cm.macos.menuKey.stopped", kMenu.isPropagationStopped);
            }
            order.Clear();
            using (var kA = KeyUpEvent.GetPooled('a', KeyCode.A, EventModifiers.None))
            {
                kA.target = edChild;
                edChild.SendEvent(kA);
                Put("cm.macos.keyA.order", string.Join(";", order));
                Put("cm.macos.keyA.stopped", kA.isPropagationStopped);
            }

            // 3i. Direct EditorContextualMenuManager.DisplayMenuIfEventMatches on macOS.
            void CheckMatch(string key, EventBase evt)
            {
                order.Clear();
                using (evt)
                {
                    edMgr.DisplayMenuIfEventMatches(evt, edChild);
                    Put($"cm.macos.match.{key}.order", string.Join(";", order));
                    Put($"cm.macos.match.{key}.stopped", evt.isPropagationStopped);
                }
            }
            CheckMatch("rightDown", PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 1)));
            CheckMatch("ctrlLeftDown", PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0, EventModifiers.Control)));
            CheckMatch("leftDown", PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0)));
            using (var r0 = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 0))) { }
            CheckMatch("ctrlShiftLeftDown", PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0, EventModifiers.Control | EventModifiers.Shift)));
            using (var r1 = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 0))) { }
            CheckMatch("rightUp", PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 1)));
            CheckMatch("ctrlLeftUp", PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 0, EventModifiers.Control)));
            CheckMatch("moveRightDown", PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 1)));
            CheckMatch("moveCtrlLeftDown", PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0, EventModifiers.Control)));
            CheckMatch("moveRightUp", PointerMoveEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 1)));
            CheckMatch("menuKey", KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.None));
        }
        finally
        {
            win.Close();
        }
    }
}
