using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.UIElements;
using UnityEngine.UIElements;
using Xunit;

// macOS press-time ContextualMenuManipulator / EditorContextualMenuManager triggers and UXML
// <Columns>/<SortColumnDescriptions> instantiation.
// Sources:
//   [doc]      Unity 6000.0 Manual "MultiColumnListView", "MultiColumnTreeView"; Scripting API
//              ContextualMenuManipulator, ContextualMenuManager, Columns, Column,
//              SortColumnDescriptions, SortColumnDescription;
//   [measured] tests/projects/uitkmacoscontext (Unity 6000.0.71f1 Editor, uxml & macos profiles).
namespace UnityEngine.Tests
{
    public class CustomAliasMlv : VisualElement { }

    [UxmlElement("CustomAliasMlv")]
    public partial class TestAliasMultiColumnView : MultiColumnListView { }

    [UxmlElement("BoundedNestedCloneElement")]
    public partial class BoundedNestedCloneElement : VisualElement
    {
        internal static VisualTreeAsset s_Asset;
        internal static int s_Remaining;

        public BoundedNestedCloneElement()
        {
            if (s_Remaining > 0 && s_Asset != null)
            {
                s_Remaining--;
                Add(s_Asset.Instantiate());
            }
        }
    }

    [Collection("UXML custom controls")]
    public class UitkMacosContextAndUxmlColumnsTests
    {
        sealed class ProbeEditorWindow : UnityEditor.EditorWindow { }

        sealed class RecordingMenuManager : ContextualMenuManager
        {
            public readonly List<string> Shown = new List<string>();

            public override void DisplayMenuIfEventMatches(EventBase evt, IEventHandler eventHandler) { }

            protected internal override void DoDisplayMenu(DropdownMenu menu, EventBase triggerEvent) =>
                Shown.Add($"{menu.Count}:{triggerEvent?.GetType().Name}");
        }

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
            using var probe = PointerMoveEvent.GetPooled(Mouse(EventType.MouseMove, Vector2.zero));
            return probe.pressedButtons;
        }

        sealed class RecordingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();

            public RecordingLogHandler(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
                m_Inner?.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, Object context)
            {
                Entries.Add((LogType.Exception, exception?.Message ?? string.Empty));
                m_Inner?.LogException(exception, context);
            }
        }

        static List<(LogType Type, string Message)> CaptureLogs(Action action)
        {
            var prev = Debug.unityLogger.logHandler;
            var handler = new RecordingLogHandler(prev);
            Debug.unityLogger.logHandler = handler;
            try { action(); }
            finally { Debug.unityLogger.logHandler = prev; }
            return handler.Entries;
        }

        static VisualTreeAsset ImportUxml(string name, string body, Dictionary<string, VisualTreeAsset> templates = null)
        {
            var asset = ScriptableObject.CreateInstance<VisualTreeAsset>();
            asset.name = name;
            UxmlImporter.Import($"Assets/UI/{name}.uxml", "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n" + body + "\n</ui:UXML>", asset);
            if (templates != null)
            {
                foreach (var kv in templates)
                    asset.m_UaTemplates[kv.Key] = kv.Value;
            }
            return asset;
        }

        [Fact]
        public void LengthParseStringMatchesUnity6000Rules()
        {
            Assert.Equal(new Length(120f, LengthUnit.Pixel), Length.ParseString("120px"));
            Assert.Equal(new Length(25f, LengthUnit.Percent), Length.ParseString("25%"));
            Assert.Equal(new Length(80f, LengthUnit.Pixel), Length.ParseString("80"));
            Assert.Equal(new Length(12.5f, LengthUnit.Percent), Length.ParseString(" 12.5% "));
            Assert.Equal(Length.Auto(), Length.ParseString("auto"));
            Assert.Equal(Length.Auto(), Length.ParseString("AUTO"));
            Assert.Equal(Length.None(), Length.ParseString("none"));
            Assert.Equal(default(Length), Length.ParseString("bad"));
            Assert.Equal(default(Length), Length.ParseString("-10px"));
            Assert.Equal(default(Length), Length.ParseString(""));
            Assert.Equal(default(Length), Length.ParseString("   "));
            Assert.Equal(new Length(35f, LengthUnit.Pixel), Length.ParseString("bad", new Length(35f, LengthUnit.Pixel)));
        }

        [Fact]
        public void OsxContextualMenuPressTriggersSuppressReleaseAndReleaseButtons()
        {
            bool wasEnabled = UIElementsUtility.s_EnableOSXContextualMenuEventsOnNonOSXPlatforms;
            UIElementsUtility.EnableOSXContextualMenuEventsOnNonOSXPlatforms();
            try
            {
                bool nativeOsx = Application.platform == RuntimePlatform.OSXEditor || Application.platform == RuntimePlatform.OSXPlayer;
                if (!Unbound.Runtime.Compat.UitkRuntimeControlsMeasured && !nativeOsx)
                {
                    Assert.False(UIElementsUtility.isOSXContextualMenuPlatform);
                    Assert.False(ContextualMenuManipulator.isOSXContextualMenuPlatform);
                    return;
                }
                Assert.True(UIElementsUtility.isOSXContextualMenuPlatform);
                Assert.True(ContextualMenuManipulator.isOSXContextualMenuPlatform);

                var manip = new ContextualMenuManipulator(_ => { });
                Assert.Equal(2, manip.activators.Count);
                Assert.Equal(MouseButton.RightMouse, manip.activators[0].button);
                Assert.Equal(EventModifiers.None, manip.activators[0].modifiers);
                Assert.Equal(MouseButton.LeftMouse, manip.activators[1].button);
                Assert.Equal(EventModifiers.Control, manip.activators[1].modifiers);

                var mgr = new RecordingMenuManager();
                using var panel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault(), null)
                {
                    contextualMenuManager = mgr
                };
                var parent = new VisualElement();
                var child = new VisualElement { focusable = true };
                parent.Add(child);
                panel.visualTree.Add(parent);

                var log = new List<string>();
                child.AddManipulator(new ContextualMenuManipulator(e =>
                {
                    log.Add($"child:{e.button}:{e.modifiers}:{e.triggerEvent?.GetType().Name}");
                    e.menu.AppendAction("Item", null);
                }));
                parent.AddManipulator(new ContextualMenuManipulator(e => log.Add($"parent:{e.button}")));

                // Right PointerDown triggers immediately, stops propagation, and releases button 1.
                using (var dn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 1)))
                {
                    dn.target = child;
                    child.SendEvent(dn);
                    Assert.True(dn.isPropagationStopped);
                    Assert.Equal(0, CurrentPressedButtons());
                }
                Assert.Equal(new[] { "child:1:None:PointerDownEvent", "parent:1" }, log);
                Assert.Equal(new[] { "1:PointerDownEvent" }, mgr.Shown);

                // Matching Right PointerUp is suppressed.
                log.Clear();
                mgr.Shown.Clear();
                using (var up = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
                {
                    up.target = child;
                    child.SendEvent(up);
                    Assert.False(up.isPropagationStopped);
                }
                Assert.Empty(log);
                Assert.Empty(mgr.Shown);

                // Plain Left PointerDown resets displayMenuHandledOSX; unmatched Right PointerUp fires.
                using (var lDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(15, 25), 0)))
                {
                    lDn.target = child;
                    child.SendEvent(lDn);
                    Assert.False(lDn.isPropagationStopped);
                }
                using (var lUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 0)))
                {
                    lUp.target = child;
                    child.SendEvent(lUp);
                }
                using (var unmatchedUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(15, 25), 1)))
                {
                    unmatchedUp.target = child;
                    child.SendEvent(unmatchedUp);
                    Assert.True(unmatchedUp.isPropagationStopped);
                }
                Assert.Equal(new[] { "child:1:None:PointerUpEvent", "parent:1" }, log);

                // Ctrl+Left PointerDown fires, releases button 0, and suppresses matching Ctrl+Left PointerUp.
                log.Clear();
                using (var cDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(20, 30), 0, EventModifiers.Control)))
                {
                    cDn.target = child;
                    child.SendEvent(cDn);
                    Assert.True(cDn.isPropagationStopped);
                    Assert.Equal(0, CurrentPressedButtons());
                }
                Assert.Equal(new[] { "child:0:Control:PointerDownEvent", "parent:0" }, log);

                log.Clear();
                using (var cUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(20, 30), 0, EventModifiers.Control)))
                {
                    cUp.target = child;
                    child.SendEvent(cUp);
                    Assert.False(cUp.isPropagationStopped);
                }
                Assert.Empty(log);

                // Negative modifier controls do not trigger.
                foreach (var (btn, mods) in new[]
                {
                    (0, EventModifiers.Shift),
                    (0, EventModifiers.Control | EventModifiers.Shift),
                    (0, EventModifiers.Command),
                    (1, EventModifiers.Shift),
                    (2, EventModifiers.None),
                })
                {
                    log.Clear();
                    using (var negDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(8, 9), btn, mods)))
                    {
                        negDn.target = child;
                        child.SendEvent(negDn);
                        Assert.False(negDn.isPropagationStopped);
                    }
                    using (var negUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(8, 9), btn, mods)))
                    {
                        negUp.target = child;
                        child.SendEvent(negUp);
                    }
                    Assert.Empty(log);
                }

                // PointerMoveEvent carrying right press fires; matching move-up is suppressed.
                log.Clear();
                using (var mDn = PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(7, 8), 1)))
                {
                    mDn.target = child;
                    child.SendEvent(mDn);
                    Assert.True(mDn.isPropagationStopped);
                    Assert.Equal(0, CurrentPressedButtons());
                }
                Assert.Equal(new[] { "child:1:None:PointerMoveEvent", "parent:1" }, log);

                log.Clear();
                using (var mUp = PointerMoveEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(7, 8), 1)))
                {
                    mUp.target = child;
                    child.SendEvent(mUp);
                    Assert.False(mUp.isPropagationStopped);
                }
                Assert.Empty(log);
            }
            finally
            {
                if (!wasEnabled) UIElementsUtility.ResetOSXContextualMenuEventsOnNonOSXPlatforms();
            }
        }

        [Fact]
        public void EditorContextualMenuManagerDisplayMenuIfEventMatchesOnOsx()
        {
            if (!Unbound.Runtime.Compat.UitkRuntimeControlsMeasured) return;

            bool wasEnabled = UIElementsUtility.s_EnableOSXContextualMenuEventsOnNonOSXPlatforms;
            UIElementsUtility.EnableOSXContextualMenuEventsOnNonOSXPlatforms();
            var win = ScriptableObject.CreateInstance<ProbeEditorWindow>();
            try
            {
                win.Show();
                var edMgr = win.rootVisualElement.panel.contextualMenuManager;
                Assert.NotNull(edMgr);
                var target = new VisualElement { focusable = true };
                win.rootVisualElement.Add(target);
                var log = new List<string>();
                target.AddManipulator(new ContextualMenuManipulator(e =>
                    log.Add($"{e.button}:{e.modifiers}:{e.triggerEvent?.GetType().Name}")));

                using (var rDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 1)))
                {
                    edMgr.DisplayMenuIfEventMatches(rDn, target);
                    Assert.True(rDn.isPropagationStopped);
                }
                Assert.Equal(new[] { "1:None:PointerDownEvent" }, log);

                log.Clear();
                using (var cDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0, EventModifiers.Control)))
                {
                    edMgr.DisplayMenuIfEventMatches(cDn, target);
                    Assert.True(cDn.isPropagationStopped);
                }
                Assert.Equal(new[] { "0:Control:PointerDownEvent" }, log);

                // PointerUpEvent does not match DisplayMenuIfEventMatches on macOS.
                log.Clear();
                using (var rUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 1)))
                {
                    edMgr.DisplayMenuIfEventMatches(rUp, target);
                    Assert.False(rUp.isPropagationStopped);
                }
                Assert.Empty(log);

                // Ctrl+Shift+Left PointerDownEvent does not match exact Control check.
                log.Clear();
                using (var csDn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 0, EventModifiers.Control | EventModifiers.Shift)))
                {
                    edMgr.DisplayMenuIfEventMatches(csDn, target);
                    Assert.False(csDn.isPropagationStopped);
                }
                using (var csUp = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 0))) { }
                Assert.Empty(log);

                // PointerMoveEvent with isPointerDown matches; isPointerUp does not.
                log.Clear();
                using (var mDn = PointerMoveEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(4, 5), 1)))
                {
                    edMgr.DisplayMenuIfEventMatches(mDn, target);
                    Assert.True(mDn.isPropagationStopped);
                }
                Assert.Equal(new[] { "1:None:PointerMoveEvent" }, log);

                log.Clear();
                using (var mUp = PointerMoveEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(4, 5), 1)))
                {
                    edMgr.DisplayMenuIfEventMatches(mUp, target);
                    Assert.False(mUp.isPropagationStopped);
                }
                Assert.Empty(log);

                // Menu key still matches on macOS.
                log.Clear();
                using (var kMenu = KeyUpEvent.GetPooled('\0', KeyCode.Menu, EventModifiers.None))
                {
                    edMgr.DisplayMenuIfEventMatches(kMenu, target);
                    Assert.True(kMenu.isPropagationStopped);
                }
                Assert.Equal(new[] { "0:None:KeyUpEvent" }, log);
            }
            finally
            {
                win.Close();
                if (!wasEnabled) UIElementsUtility.ResetOSXContextualMenuEventsOnNonOSXPlatforms();
            }
        }

        [Fact]
        public void UxmlColumnsAndSortColumnDescriptionsInstantiateOnMeasuredRelease()
        {
            var hdrTpl = ImportUxml("HdrTpl", "<ui:Label name=\"hdrLabel\" text=\"CustomHdr\" />");
            var cellTpl = ImportUxml("CellTpl", "<ui:Label name=\"cellLabel\" text=\"CustomCell\" />");
            VisualTreeAsset vta = null;
            var importLogs = CaptureLogs(() => vta = ImportUxml("ColumnsTest", @"
                <ui:MultiColumnListView name=""mlv"" sorting-mode=""Default"" sorting-enabled=""false"">
                    <ui:Columns primary-column-name=""colB"" stretch-mode=""Grow"" reorderable=""false"" resizable=""false"" resize-preview=""true"">
                        <ui:Column name=""colA"" title=""Title A"" width=""120px"" min-width=""50px"" max-width=""300px"" stretchable=""true"" sortable=""false"" resizable=""false"" optional=""false"" visible=""true"" binding-path=""propA"" />
                        <ui:Column name=""colB"" title=""Title B"" width=""25%"" min-width=""10%"" max-width=""60%"" visible=""false"" header-template=""HdrTpl"" cell-template=""CellTpl"" />
                        <ui:Column name=""colDefault"" />
                        <ui:Column name=""colAuto"" width=""80"" min-width=""auto"" max-width=""none"" />
                        <ui:Column name=""colBad"" width=""bad"" min-width=""bad"" max-width=""bad"" visible=""bad"" sortable=""bad"" optional=""bad"" resizable=""bad"" stretchable=""bad"" />
                        <ui:SortColumnDescription column-name=""ignoredInsideCols"" />
                    </ui:Columns>
                    <ui:Columns primary-column-name=""secondIgnored"">
                        <ui:Column name=""ignored"" />
                    </ui:Columns>
                    <ui:SortColumnDescriptions>
                        <ui:SortColumnDescription column-name=""colDefault"" direction=""Descending"" />
                        <ui:SortColumnDescription column-index=""1"" direction=""ascending"" />
                        <ui:SortColumnDescription />
                        <ui:SortColumnDescription column-index=""bad"" direction=""invalid"" />
                    </ui:SortColumnDescriptions>
                    <ui:SortColumnDescriptions>
                        <ui:SortColumnDescription column-name=""secondIgnored"" />
                    </ui:SortColumnDescriptions>
                </ui:MultiColumnListView>
                <ui:MultiColumnListView name=""mlvEmpty"" sorting-enabled=""true"">
                    <ui:Columns stretch-mode=""grow"" />
                </ui:MultiColumnListView>
                <ui:MultiColumnTreeView name=""mtv"" sorting-mode=""Default"">
                    <ui:Columns primary-column-name=""tName"">
                        <ui:Column name=""tName"" title=""Node"" width=""140px"" />
                        <ui:Column name=""tVal"" title=""Val"" width=""40%"" cell-template=""CellTpl"" />
                    </ui:Columns>
                    <ui:SortColumnDescriptions>
                        <ui:SortColumnDescription column-name=""tName"" direction=""Descending"" />
                    </ui:SortColumnDescriptions>
                </ui:MultiColumnTreeView>
                <ui:VisualElement name=""plain"">
                    <ui:Columns><ui:Column name=""x"" /></ui:Columns>
                </ui:VisualElement>
            ", new Dictionary<string, VisualTreeAsset> { ["HdrTpl"] = hdrTpl, ["CellTpl"] = cellTpl }));

            var root = new VisualElement();
            var clone1Logs = CaptureLogs(() => vta.CloneTree(root));
            var clone2Logs = CaptureLogs(() => vta.CloneTree(new VisualElement()));

            var mlv = root.Q<MultiColumnListView>("mlv");
            var mlvEmpty = root.Q<MultiColumnListView>("mlvEmpty");
            var mtv = root.Q<MultiColumnTreeView>("mtv");
            var plain = root.Q<VisualElement>("plain");

            if (!Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                // Unmeasured release families retain prior behavior (UXML object children skipped).
                Assert.Empty(mlv.columns);
                Assert.Empty(mlv.sortColumnDescriptions);
                Assert.Empty(mtv.columns);
                Assert.Empty(mtv.sortColumnDescriptions);
                Assert.Equal(0, plain.childCount);
                return;
            }

            // Duplicate UXML object warning fires twice during import (once per non-list reference
            // field on the view, reporting the first duplicate type) and never during CloneTree.
            Assert.Equal(2, importLogs.Count(l => l.Type == LogType.Warning && l.Message.Contains("Multiple UxmlObjects Found for UxmlObjectReference Field UnityEngine.UIElements.Columns")));
            Assert.Empty(clone1Logs);
            Assert.Empty(clone2Logs);

            Assert.Equal(ColumnSortingMode.Default, mlv.sortingMode);
            Assert.NotNull(mlv.viewController);
            Assert.Equal("colB", mlv.columns.primaryColumnName);
            Assert.Equal(Columns.StretchMode.Grow, mlv.columns.stretchMode);
            Assert.False(mlv.columns.reorderable);
            Assert.False(mlv.columns.resizable);
            Assert.True(mlv.columns.resizePreview);
            Assert.Equal(5, mlv.columns.Count);

            var colA = mlv.columns[0];
            Assert.Equal("colA", colA.name);
            Assert.Equal("Title A", colA.title);
            Assert.Equal(new Length(120f, LengthUnit.Pixel), colA.width);
            Assert.Equal(new Length(50f, LengthUnit.Pixel), colA.minWidth);
            Assert.Equal(new Length(300f, LengthUnit.Pixel), colA.maxWidth);
            Assert.True(colA.stretchable);
            Assert.False(colA.sortable);
            Assert.False(colA.resizable);
            Assert.False(colA.optional);
            Assert.True(colA.visible);
            Assert.Equal("propA", colA.bindingPath);

            var colB = mlv.columns[1];
            Assert.Equal(Length.Percent(25f), colB.width);
            Assert.Equal(Length.Percent(10f), colB.minWidth);
            Assert.Equal(Length.Percent(60f), colB.maxWidth);
            Assert.False(colB.visible);
            Assert.Same(hdrTpl, colB.headerTemplate);
            Assert.Same(cellTpl, colB.cellTemplate);
            Assert.NotNull(colB.makeHeader);
            Assert.NotNull(colB.makeCell);
            Assert.Equal("CustomHdr", colB.makeHeader().Q<Label>("hdrLabel")?.text);
            Assert.Equal("CustomCell", colB.makeCell().Q<Label>("cellLabel")?.text);

            var colDefault = mlv.columns[2];
            Assert.Equal(new Length(0f, LengthUnit.Pixel), colDefault.width);
            Assert.Equal(new Length(35f, LengthUnit.Pixel), colDefault.minWidth);
            Assert.Equal(new Length(8388608f, LengthUnit.Pixel), colDefault.maxWidth);
            Assert.True(colDefault.visible);
            Assert.True(colDefault.sortable);
            Assert.True(colDefault.optional);
            Assert.True(colDefault.resizable);
            Assert.False(colDefault.stretchable);
            Assert.Null(colDefault.makeHeader);
            Assert.Null(colDefault.makeCell);

            var colAuto = mlv.columns[3];
            Assert.Equal(new Length(80f, LengthUnit.Pixel), colAuto.width);
            Assert.True(colAuto.minWidth.IsAuto());
            Assert.True(colAuto.maxWidth.IsNone());

            var colBad = mlv.columns[4];
            Assert.Equal(new Length(0f, LengthUnit.Pixel), colBad.width);
            Assert.Equal(new Length(0f, LengthUnit.Pixel), colBad.minWidth);
            Assert.Equal(new Length(0f, LengthUnit.Pixel), colBad.maxWidth);
            Assert.False(colBad.visible);
            Assert.False(colBad.sortable);
            Assert.False(colBad.optional);
            Assert.False(colBad.resizable);
            Assert.False(colBad.stretchable);

            Assert.Equal(4, mlv.sortColumnDescriptions.Count);
            Assert.Equal("colDefault", mlv.sortColumnDescriptions[0].columnName);
            Assert.Equal(-1, mlv.sortColumnDescriptions[0].columnIndex);
            Assert.Equal(SortDirection.Descending, mlv.sortColumnDescriptions[0].direction);
            Assert.Null(mlv.sortColumnDescriptions[1].columnName);
            Assert.Equal(1, mlv.sortColumnDescriptions[1].columnIndex);
            Assert.Equal(SortDirection.Ascending, mlv.sortColumnDescriptions[1].direction);
            Assert.Null(mlv.sortColumnDescriptions[2].columnName);
            Assert.Equal(-1, mlv.sortColumnDescriptions[2].columnIndex);
            Assert.Equal(SortDirection.Ascending, mlv.sortColumnDescriptions[2].direction);
            Assert.Equal(0, mlv.sortColumnDescriptions[3].columnIndex);
            Assert.Equal(SortDirection.Ascending, mlv.sortColumnDescriptions[3].direction);

            // Runtime default sorting works directly from UXML-declared columns & sort descriptions.
            var items = new List<string> { "Alpha", "Charlie", "Bravo" };
            colDefault.comparison = (a, b) => string.CompareOrdinal(items[a], items[b]);
            mlv.itemsSource = items;
            mlv.Rebuild();
            Assert.Equal(new[] { "Charlie", "Bravo", "Alpha" },
                Enumerable.Range(0, 3).Select(i => (string)mlv.viewController.GetItemForIndex(i)));

            // Empty <Columns> with deprecated sorting-enabled="true" and case-insensitive stretch-mode.
            Assert.Equal(ColumnSortingMode.Custom, mlvEmpty.sortingMode);
            Assert.Null(mlvEmpty.viewController);
            Assert.Empty(mlvEmpty.columns);
            Assert.Equal(Columns.StretchMode.Grow, mlvEmpty.columns.stretchMode);

            // MultiColumnTreeView.
            Assert.Equal(ColumnSortingMode.Default, mtv.sortingMode);
            Assert.NotNull(mtv.viewController);
            Assert.Equal("tName", mtv.columns.primaryColumnName);
            Assert.Equal(2, mtv.columns.Count);
            Assert.Same(cellTpl, mtv.columns["tVal"].cellTemplate);
            Assert.NotNull(mtv.columns["tVal"].makeCell);
            Assert.Single(mtv.sortColumnDescriptions);
            Assert.Equal("tName", mtv.sortColumnDescriptions[0].columnName);
            Assert.Equal(SortDirection.Descending, mtv.sortColumnDescriptions[0].direction);

            // Plain VisualElement ignores <Columns> child cleanly.
            Assert.Equal(0, plain.childCount);
        }

        [Fact]
        public void MissingColumnTemplateReferencesAndDuplicateCollectionsEmitImportTimeDiagnosticsOnly()
        {
            if (!Unbound.Runtime.Compat.UitkRuntimeControlsMeasured) return;

            VisualTreeAsset missingVta = null;
            var missingImportLogs = CaptureLogs(() => missingVta = ImportUxml("MissingColumnTemplates", @"
                <ui:MultiColumnListView name=""mlv"">
                    <ui:Columns>
                        <ui:Column name=""missing"" header-template=""MissingHeader.uxml"" cell-template=""MissingCell.uxml"" />
                        <ui:Column name=""empty"" header-template="""" cell-template="""" />
                        <ui:Column name=""spaces"" header-template=""   "" cell-template=""   "" />
                    </ui:Columns>
                </ui:MultiColumnListView>"));

            var root = new VisualElement();
            var clone1Logs = CaptureLogs(() => missingVta.CloneTree(root));
            var clone2Logs = CaptureLogs(() => missingVta.CloneTree(new VisualElement()));

            var mlv = root.Q<MultiColumnListView>("mlv");
            Assert.Equal(3, mlv.columns.Count);
            Assert.Null(mlv.columns[0].headerTemplate);
            Assert.Null(mlv.columns[0].makeHeader);
            Assert.Null(mlv.columns[0].cellTemplate);
            Assert.Null(mlv.columns[0].makeCell);
            Assert.Null(mlv.columns[1].headerTemplate);
            Assert.Null(mlv.columns[1].cellTemplate);
            Assert.Null(mlv.columns[2].headerTemplate);
            Assert.Null(mlv.columns[2].cellTemplate);

            Assert.Equal(4, missingImportLogs.Count);
            Assert.Contains(missingImportLogs, l => l.Type == LogType.Warning && l.Message.Contains("does not exist in the current project") && l.Message.Contains("MissingHeader.uxml"));
            Assert.Contains(missingImportLogs, l => l.Type == LogType.Warning && l.Message.Contains("does not exist in the current project") && l.Message.Contains("MissingCell.uxml"));
            Assert.Equal(2, missingImportLogs.Count(l => l.Type == LogType.Warning && l.Message.Contains("The specified URL is empty or invalid : ''")));
            Assert.Empty(clone1Logs);
            Assert.Empty(clone2Logs);

            // Duplicate <SortColumnDescriptions> warns twice on import and never on clone.
            VisualTreeAsset dupSortVta = null;
            var dupSortImportLogs = CaptureLogs(() => dupSortVta = ImportUxml("DupSortsOnly", @"
                <ui:MultiColumnListView name=""mlv"">
                    <ui:SortColumnDescriptions><ui:SortColumnDescription column-name=""a"" /></ui:SortColumnDescriptions>
                    <ui:SortColumnDescriptions><ui:SortColumnDescription column-name=""b"" /></ui:SortColumnDescriptions>
                </ui:MultiColumnListView>"));
            var dupSortCloneLogs = CaptureLogs(() => dupSortVta.CloneTree(new VisualElement()));
            Assert.Equal(2, dupSortImportLogs.Count(l => l.Type == LogType.Warning && l.Message.Contains("Multiple UxmlObjects Found for UxmlObjectReference Field UnityEngine.UIElements.SortColumnDescriptions")));
            Assert.Empty(dupSortCloneLogs);

            // Self-referencing header-template / cell-template (including dot segments in project and
            // root-relative URLs) imports and clones silently without recursing.
            VisualTreeAsset selfVta = null;
            var selfImportLogs = CaptureLogs(() => selfVta = ImportUxml("SelfTemplateRef", @"
                <ui:MultiColumnListView name=""mlv"">
                    <ui:Columns>
                        <ui:Column name=""self"" header-template=""SelfTemplateRef.uxml"" cell-template=""project://database/Assets/UI/SelfTemplateRef.uxml"" />
                        <ui:Column name=""selfDot"" header-template=""project://database/Assets/UI/../UI/SelfTemplateRef.uxml"" cell-template=""/Assets/./UI/SelfTemplateRef.uxml"" />
                    </ui:Columns>
                </ui:MultiColumnListView>"));
            var selfRoot = new VisualElement();
            var selfCloneLogs = CaptureLogs(() => selfVta.CloneTree(selfRoot));
            var selfMlv = selfRoot.Q<MultiColumnListView>("mlv");
            Assert.Equal(2, selfMlv.columns.Count);
            Assert.Null(selfMlv.columns[0].headerTemplate);
            Assert.Null(selfMlv.columns[0].makeHeader);
            Assert.Null(selfMlv.columns[0].cellTemplate);
            Assert.Null(selfMlv.columns[0].makeCell);
            Assert.Null(selfMlv.columns[1].headerTemplate);
            Assert.Null(selfMlv.columns[1].makeHeader);
            Assert.Null(selfMlv.columns[1].cellTemplate);
            Assert.Null(selfMlv.columns[1].makeCell);
            Assert.Empty(selfImportLogs);
            Assert.Empty(selfCloneLogs);

            // Custom [UxmlElement] alias subclass of MultiColumnListView emits the same duplicate warnings on import.
            VisualTreeAsset aliasVta = null;
            var aliasImportLogs = CaptureLogs(() => aliasVta = ImportUxml("AliasDupCols", @"
                <UnityEngine.Tests.CustomAliasMlv name=""mlv"">
                    <ui:Columns><ui:Column name=""a"" /></ui:Columns>
                    <ui:Columns><ui:Column name=""b"" /></ui:Columns>
                </UnityEngine.Tests.CustomAliasMlv>"));
            var aliasRoot = new VisualElement();
            var aliasCloneLogs = CaptureLogs(() => aliasVta.CloneTree(aliasRoot));
            var aliasMlv = aliasRoot.Q<TestAliasMultiColumnView>("mlv");
            Assert.NotNull(aliasMlv);
            Assert.Single(aliasMlv.columns);
            Assert.Equal("a", aliasMlv.columns[0].name);
            Assert.Equal(2, aliasImportLogs.Count(l => l.Type == LogType.Warning && l.Message.Contains("Multiple UxmlObjects Found for UxmlObjectReference Field UnityEngine.UIElements.Columns")));
            Assert.Empty(aliasCloneLogs);

            // Boundary slashes: trailing slash folder and leading double slash warn on import and stay unset.
            VisualTreeAsset slashVta = null;
            var slashImportLogs = CaptureLogs(() => slashVta = ImportUxml("BoundarySlashes", @"
                <ui:MultiColumnListView name=""mlv"">
                    <ui:Columns>
                        <ui:Column name=""a"" header-template=""project://database//Assets/Resources/RowCell.uxml"" cell-template=""project://database/Assets/Resources/"" />
                    </ui:Columns>
                </ui:MultiColumnListView>"));
            var slashRoot = new VisualElement();
            var slashCloneLogs = CaptureLogs(() => slashVta.CloneTree(slashRoot));
            var slashMlv = slashRoot.Q<MultiColumnListView>("mlv");
            Assert.Single(slashMlv.columns);
            Assert.Null(slashMlv.columns[0].headerTemplate);
            Assert.Null(slashMlv.columns[0].cellTemplate);
            Assert.Equal(2, slashImportLogs.Count(l => l.Type == LogType.Warning && l.Message.Contains("Invalid AssetDatabase path: /Assets/Resources/RowCell.uxml")));
            Assert.Contains(slashImportLogs, l => l.Type == LogType.Warning && l.Message.Contains("The specified URI does not exist in the current project : /Assets/Resources/RowCell.uxml"));
            Assert.Contains(slashImportLogs, l => l.Type == LogType.Warning && l.Message.Contains("The specified URI does not exist in the current project : Assets/Resources/"));
            Assert.Empty(slashCloneLogs);

            // Full reference numeric type validation against real loadable assets:
            // imported UXML resolves for type=1 and type=3, and is rejected for type=0 and type=2;
            // native YAML resolves for type=2 and is rejected for type=3.
            const string hdrGuid = "7a11b2c3d4e54f6a890123456789ab03";
            const string matGuid = "7a11b2c3d4e54f6a890123456789ab27";
            var prevOverride = Unbound.Runtime.AssetDatabaseRuntime.InfoOverride;
            var loadableHdr = ImportUxml("HeaderCell", "<ui:Label text=\"H\" />");
            loadableHdr.name = "HeaderCell";
            var matShader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Test/RefTypeMat\" { SubShader { Pass {} } }", false);
            var loadableMat = new Material(matShader) { name = "DummyMat", IsPersistentAsset = true };
            var hdrFile = new Unbound.Runtime.LoadedFile { Guid = hdrGuid, Path = "Assets/Resources/HeaderCell.uxml", MainObject = loadableHdr };
            hdrFile.Objects[Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId] = loadableHdr;
            var matFile = new Unbound.Runtime.LoadedFile { Guid = matGuid, Path = "Assets/Resources/DummyMat.mat", MainObject = loadableMat };
            matFile.Objects[2100000L] = loadableMat;
            Unbound.Runtime.AssetDatabaseRuntime.AddLoaded(hdrFile);
            Unbound.Runtime.AssetDatabaseRuntime.AddLoaded(matFile);
            Unbound.Runtime.AssetDatabaseRuntime.InfoOverride = g => g == hdrGuid
                ? new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo { Guid = hdrGuid, Path = "Assets/Resources/HeaderCell.uxml", Kind = "uxml", MainFileId = Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId }
                : g == matGuid
                    ? new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo { Guid = matGuid, Path = "Assets/Resources/DummyMat.mat", Kind = "yaml", MainFileId = 2100000L }
                    : null;
            try
            {
                // Valid types (1 and 3) resolve the registered loadable VisualTreeAsset.
                VisualTreeAsset validTypeVta = null;
                var validTypeLogs = CaptureLogs(() => validTypeVta = ImportUxml("ValidRefTypes", $@"
                    <ui:MultiColumnListView name=""mlv"">
                        <ui:Columns>
                            <ui:Column name=""a"" header-template=""project://database/Assets/Resources/HeaderCell.uxml?fileID=9197481963319205126&amp;guid={hdrGuid}&amp;type=1"" cell-template=""project://database/Assets/Resources/HeaderCell.uxml?fileID=9197481963319205126&amp;guid={hdrGuid}&amp;type=3"" />
                        </ui:Columns>
                    </ui:MultiColumnListView>"));
                Assert.Empty(validTypeLogs);
                var validTypeRoot = new VisualElement();
                validTypeVta.CloneTree(validTypeRoot);
                var validTypeCol = validTypeRoot.Q<MultiColumnListView>("mlv").columns[0];
                Assert.Same(loadableHdr, validTypeCol.headerTemplate);
                Assert.Same(loadableHdr, validTypeCol.cellTemplate);

                // Rejected types (0 and 2) leave the same loadable VisualTreeAsset unset.
                VisualTreeAsset rejectedTypeVta = null;
                var rejectedTypeLogs = CaptureLogs(() => rejectedTypeVta = ImportUxml("RejectedRefTypes", $@"
                    <ui:MultiColumnListView name=""mlv"">
                        <ui:Columns>
                            <ui:Column name=""a"" header-template=""project://database/Assets/Resources/RowCell.uxml?fileID=9197481963319205126&amp;guid={hdrGuid}&amp;type=0"" cell-template=""project://database/Assets/Resources/HeaderCell.uxml?fileID=9197481963319205126&amp;guid={hdrGuid}&amp;type=2"" />
                        </ui:Columns>
                    </ui:MultiColumnListView>"));
                Assert.Contains(rejectedTypeLogs, l => l.Type == LogType.Warning && l.Message.Contains("resolved to 'Assets/Resources/HeaderCell.uxml', but URL path hints at 'Assets/Resources/RowCell.uxml'"));
                Assert.Contains(rejectedTypeLogs, l => l.Type == LogType.Error && l.Message.Contains("Failed to load") && l.Message.Contains("Assets/Resources/HeaderCell.uxml"));
                var rejectedTypeRoot = new VisualElement();
                rejectedTypeVta.CloneTree(rejectedTypeRoot);
                var rejectedTypeCol = rejectedTypeRoot.Q<MultiColumnListView>("mlv").columns[0];
                Assert.Null(rejectedTypeCol.headerTemplate);
                Assert.Null(rejectedTypeCol.cellTemplate);

                // Native YAML resolves for type=2 (moved warning on missing hint) and is rejected for type=3 (path-hint mismatch warning).
                VisualTreeAsset yamlTypeVta = null;
                var yamlTypeLogs = CaptureLogs(() => yamlTypeVta = ImportUxml("YamlRefTypes", $@"
                    <ui:MultiColumnListView name=""mlv"">
                        <ui:Columns>
                            <ui:Column name=""a"" header-template=""project://database/Assets/Resources/MovedMat.mat?fileID=2100000&amp;guid={matGuid}&amp;type=2"" cell-template=""project://database/Assets/Resources/MovedMat.mat?fileID=2100000&amp;guid={matGuid}&amp;type=3"" />
                        </ui:Columns>
                    </ui:MultiColumnListView>"));
                Assert.Contains(yamlTypeLogs, l => l.Type == LogType.Exception && l.Message.Contains("Object of type 'UnityEngine.Material' cannot be converted to type 'UnityEngine.UIElements.VisualTreeAsset'."));
                Assert.Contains(yamlTypeLogs, l => l.Type == LogType.Warning && l.Message.Contains("was moved from 'Assets/Resources/MovedMat.mat' to 'Assets/Resources/DummyMat.mat'"));
                Assert.Contains(yamlTypeLogs, l => l.Type == LogType.Warning && l.Message.Contains("resolved to 'Assets/Resources/DummyMat.mat', but URL path hints at 'Assets/Resources/MovedMat.mat'"));
                var yamlTypeRoot = new VisualElement();
                yamlTypeVta.CloneTree(yamlTypeRoot);
                var yamlTypeCol = yamlTypeRoot.Q<MultiColumnListView>("mlv").columns[0];
                Assert.Null(yamlTypeCol.headerTemplate);
                Assert.Null(yamlTypeCol.cellTemplate);
            }
            finally
            {
                Unbound.Runtime.AssetDatabaseRuntime.InfoOverride = prevOverride;
                Unbound.Runtime.AssetDatabaseRuntime.Invalidate(hdrGuid);
                Unbound.Runtime.AssetDatabaseRuntime.ForgetPersistentIds(hdrGuid);
                Unbound.Runtime.AssetDatabaseRuntime.Invalidate(matGuid);
                Unbound.Runtime.AssetDatabaseRuntime.ForgetPersistentIds(matGuid);
                Object.DestroyImmediate(loadableMat, true);
                Object.DestroyImmediate(matShader, true);
            }

            // Two-asset circular column header/cell templates (A -> B -> A) must not overflow the stack.
            const string cycleAGuid = "7a11b2c3d4e54f6a890123456789ac01";
            const string cycleBGuid = "7a11b2c3d4e54f6a890123456789ac02";
            var prevCycleInfo = Unbound.Runtime.AssetDatabaseRuntime.InfoOverride;
            Unbound.Runtime.AssetDatabaseRuntime.InfoOverride = g => g == cycleAGuid
                ? new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo { Guid = cycleAGuid, Path = "Assets/Resources/CycleA.uxml", Kind = "uxml", MainFileId = Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId }
                : g == cycleBGuid
                    ? new Unbound.Runtime.AssetDatabaseRuntime.AssetInfo { Guid = cycleBGuid, Path = "Assets/Resources/CycleB.uxml", Kind = "uxml", MainFileId = Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId }
                    : null;
            try
            {
                var cycleA = ImportUxml("CycleA", $@"
                    <ui:MultiColumnListView name=""mlvA"">
                        <ui:Columns>
                            <ui:Column name=""a"" header-template=""project://database/Assets/Resources/CycleB.uxml?fileID=9197481963319205126&amp;guid={cycleBGuid}&amp;type=3"" cell-template=""project://database/Assets/Resources/CycleB.uxml?fileID=9197481963319205126&amp;guid={cycleBGuid}&amp;type=3"" />
                        </ui:Columns>
                    </ui:MultiColumnListView>");
                cycleA.name = "CycleA";
                cycleA.m_UaAssetPath = "Assets/Resources/CycleA.uxml";
                var cycleB = ImportUxml("CycleB", $@"
                    <ui:MultiColumnListView name=""mlvB"">
                        <ui:Columns>
                            <ui:Column name=""b"" header-template=""project://database/Assets/Resources/CycleA.uxml?fileID=9197481963319205126&amp;guid={cycleAGuid}&amp;type=3"" cell-template=""project://database/Assets/Resources/CycleA.uxml?fileID=9197481963319205126&amp;guid={cycleAGuid}&amp;type=3"" />
                        </ui:Columns>
                    </ui:MultiColumnListView>");
                cycleB.name = "CycleB";
                cycleB.m_UaAssetPath = "Assets/Resources/CycleB.uxml";

                var fileA = new Unbound.Runtime.LoadedFile { Guid = cycleAGuid, Path = "Assets/Resources/CycleA.uxml", MainObject = cycleA };
                fileA.Objects[Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId] = cycleA;
                var fileB = new Unbound.Runtime.LoadedFile { Guid = cycleBGuid, Path = "Assets/Resources/CycleB.uxml", MainObject = cycleB };
                fileB.Objects[Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId] = cycleB;
                Unbound.Runtime.AssetDatabaseRuntime.AddLoaded(fileA);
                Unbound.Runtime.AssetDatabaseRuntime.AddLoaded(fileB);

                var cycleRoot = new VisualElement();
                cycleA.CloneTree(cycleRoot);
                var mlvA = cycleRoot.Q<MultiColumnListView>("mlvA");
                Assert.NotNull(mlvA);
                Assert.Single(mlvA.columns);
                Assert.Same(cycleB, mlvA.columns[0].headerTemplate);
                Assert.Same(cycleB, mlvA.columns[0].cellTemplate);
                var mlvB = mlvA.Q<MultiColumnListView>("mlvB");
                Assert.NotNull(mlvB);
                Assert.Same(cycleA, mlvB.columns[0].headerTemplate);
                Assert.NotNull(mlvA.columns[0].makeHeader?.Invoke());
                Assert.NotNull(mlvA.columns[0].makeCell?.Invoke());
            }
            finally
            {
                Unbound.Runtime.AssetDatabaseRuntime.InfoOverride = prevCycleInfo;
                Unbound.Runtime.AssetDatabaseRuntime.Invalidate(cycleAGuid);
                Unbound.Runtime.AssetDatabaseRuntime.ForgetPersistentIds(cycleAGuid);
                Unbound.Runtime.AssetDatabaseRuntime.Invalidate(cycleBGuid);
                Unbound.Runtime.AssetDatabaseRuntime.ForgetPersistentIds(cycleBGuid);
            }

            // Custom [UxmlElement] constructor performing a bounded nested Instantiate() on the same
            // asset must still populate both outer and nested containers.
            var boundedVta = ImportUxml("BoundedNested", @"
                <UnityEngine.Tests.BoundedNestedCloneElement name=""outer"" />
                <ui:Label name=""sibling"" text=""ok"" />");
            BoundedNestedCloneElement.s_Asset = boundedVta;
            BoundedNestedCloneElement.s_Remaining = 1;
            try
            {
                var nestedRoot = boundedVta.Instantiate();
                Assert.Equal(2, nestedRoot.childCount);
                var outerEl = nestedRoot.Q<BoundedNestedCloneElement>("outer");
                Assert.NotNull(outerEl);
                var innerContainer = Assert.Single(outerEl.Children());
                Assert.Equal(2, innerContainer.childCount);
                Assert.NotNull(innerContainer.Q<BoundedNestedCloneElement>("outer"));
                Assert.NotNull(innerContainer.Q<Label>("sibling"));
            }
            finally
            {
                BoundedNestedCloneElement.s_Asset = null;
                BoundedNestedCloneElement.s_Remaining = 0;
            }

            // Document A uses B as a column header, and a custom element in B calls A.Instantiate()
            // once: the public Instantiate() starts a fresh traversal so nested A's column header
            // still renders B's content.
            var headerDocB = ImportUxml("NestedHeaderB", @"
                <UnityEngine.Tests.BoundedNestedCloneElement name=""nestHost"" />
                <ui:Label name=""hdrMarker"" text=""HeaderBody"" />");
            var outerDocA = ImportUxml("NestedOuterA", @"
                <ui:MultiColumnListView name=""mlvNested"">
                    <ui:Columns>
                        <ui:Column name=""c0"" header-template=""HeaderB"" />
                    </ui:Columns>
                </ui:MultiColumnListView>",
                new Dictionary<string, VisualTreeAsset> { ["HeaderB"] = headerDocB });
            BoundedNestedCloneElement.s_Asset = outerDocA;
            BoundedNestedCloneElement.s_Remaining = 1;
            try
            {
                var outerTree = outerDocA.Instantiate();
                var outerMlv = outerTree.Q<MultiColumnListView>("mlvNested");
                Assert.NotNull(outerMlv);
                var nestHost = outerMlv.Q<BoundedNestedCloneElement>("nestHost");
                Assert.NotNull(nestHost);
                var nestedMlv = nestHost.Q<MultiColumnListView>("mlvNested");
                Assert.NotNull(nestedMlv);
                var nestedHdrLabel = nestedMlv.Q<Label>("hdrMarker");
                Assert.NotNull(nestedHdrLabel);
                Assert.Equal("HeaderBody", nestedHdrLabel.text);
            }
            finally
            {
                BoundedNestedCloneElement.s_Asset = null;
                BoundedNestedCloneElement.s_Remaining = 0;
            }
        }

        [Fact]
        public void UnmeasuredReleaseFamilyRetainsLegacyBehavior()
        {
            bool wasEnabled = UIElementsUtility.s_EnableOSXContextualMenuEventsOnNonOSXPlatforms;
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var vta = ImportUxml("UnmeasuredCols", @"
                    <ui:MultiColumnListView name=""mlv"">
                        <ui:Columns><ui:Column name=""c"" /></ui:Columns>
                        <ui:SortColumnDescriptions><ui:SortColumnDescription column-name=""c"" /></ui:SortColumnDescriptions>
                    </ui:MultiColumnListView>");
                var root = new VisualElement();
                vta.CloneTree(root);
                var mlv = root.Q<MultiColumnListView>("mlv");
                Assert.Empty(mlv.columns);
                Assert.Empty(mlv.sortColumnDescriptions);

                // Under an unmeasured release family, the non-OSX override stays gated off and
                // non-macOS panels retain release-time triggering.
                UIElementsUtility.EnableOSXContextualMenuEventsOnNonOSXPlatforms();
                try
                {
                    bool nativeOsx = Application.platform == RuntimePlatform.OSXEditor || Application.platform == RuntimePlatform.OSXPlayer;
                    Assert.Equal(nativeOsx, UIElementsUtility.isOSXContextualMenuPlatform);
                    if (!nativeOsx)
                    {
                        var mgr = new RecordingMenuManager();
                        using var panel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault(), null)
                        {
                            contextualMenuManager = mgr
                        };
                        var el = new VisualElement();
                        panel.visualTree.Add(el);
                        el.AddManipulator(new ContextualMenuManipulator(e => e.menu.AppendAction("A", null)));

                        using (var dn = PointerDownEvent.GetPooled(Mouse(EventType.MouseDown, new Vector2(5, 5), 1)))
                        {
                            dn.target = el;
                            el.SendEvent(dn);
                            Assert.False(dn.isPropagationStopped);
                        }
                        Assert.Empty(mgr.Shown);

                        using (var up = PointerUpEvent.GetPooled(Mouse(EventType.MouseUp, new Vector2(5, 5), 1)))
                        {
                            up.target = el;
                            el.SendEvent(up);
                            Assert.True(up.isPropagationStopped);
                        }
                        Assert.Equal(new[] { "1:PointerUpEvent" }, mgr.Shown);
                    }
                }
                finally
                {
                    if (!wasEnabled) UIElementsUtility.ResetOSXContextualMenuEventsOnNonOSXPlatforms();
                }
            }
        }
    }
}
