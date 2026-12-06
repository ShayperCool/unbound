using System;
using System.Collections.Generic;
using System.Linq;
using UnityEngine.UIElements;
using UnityEngine.UIElements.Internal;
using Unbound.UIElements;
using Xunit;

// MultiColumnListView, MultiColumnTreeView and their column layout. The probe
// (tests/projects/uitkcollections, columns and column-tree sections) records the Editor's behaviour;
// these tests check the same rules on cases outside its setup: other widths, the Grow mode, tree
// data added and removed, sorting by several columns.
namespace UnityEngine.Tests
{
    [Collection("UXML custom controls")]
    public class UitkMultiColumnTests
    {
        static Panel NewPanel()
        {
            var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
            panel.visualTree.style.width = 400;
            panel.visualTree.style.height = 300;
            return panel;
        }

        static void Layout(Panel panel)
        {
            // Scheduled items (the header's layout, rebuilds), styles and layout.
            for (int i = 0; i < 3; i++)
            {
                panel.uaScheduler.UpdateScheduledEvents();
                panel.ApplyStyles();
                panel.ValidateLayout();
            }
        }

        static Columns ThreeColumns(Columns.StretchMode mode = Columns.StretchMode.GrowAndFill)
        {
            var columns = new Columns { stretchMode = mode };
            columns.Add(new Column { name = "name", width = 80, stretchable = true });
            columns.Add(new Column { name = "value", width = 60 });
            columns.Add(new Column { name = "flag", width = 40 });
            return columns;
        }

        static float[] Widths(Columns columns) => columns.visibleColumns.Select(c => c.desiredWidth).ToArray();

        [Fact]
        public void StretchableColumnsFillTheHeader()
        {
            var columns = ThreeColumns();
            var layout = new ColumnLayout(columns);
            layout.DoLayout(256);
            Assert.Equal(new[] { 156f, 60f, 40f }, Widths(columns));
            // A wider header grows the stretchable column only.
            layout.DoLayout(300);
            Assert.Equal(new[] { 200f, 60f, 40f }, Widths(columns));
            // Narrower than the fixed columns: the stretchable one stops at its minimum width.
            layout.DoLayout(120);
            Assert.Equal(Column.kDefaultMinWidth, columns["name"].desiredWidth);
        }

        // The layout's own arithmetic for one header width after another (the probe's grow steps
        // record the Editor's widths as the header is laid out).
        [Fact]
        public void GrowModeKeepsPreferredWidthsUntilTheHeaderGrows()
        {
            var columns = ThreeColumns(Columns.StretchMode.Grow);
            var layout = new ColumnLayout(columns);
            layout.DoLayout(256);
            Assert.Equal(new[] { 80f, 60f, 40f }, Widths(columns));
            layout.DoLayout(300);
            Assert.Equal(new[] { 124f, 60f, 40f }, Widths(columns));
        }

        [Fact]
        public void HiddenColumnsTakeNoWidthAndANewWidthIsLaidOutAgain()
        {
            var columns = ThreeColumns();
            var layout = new ColumnLayout(columns);
            layout.DoLayout(256);
            columns["value"].visible = false;
            Assert.True(layout.isDirty);
            layout.DoLayout(256);
            Assert.Equal(new[] { 216f, 40f }, Widths(columns));
            columns["flag"].width = 70;
            Assert.True(float.IsNaN(columns["flag"].desiredWidth));
            layout.DoLayout(256);
            Assert.Equal(new[] { 186f, 70f }, Widths(columns));
        }

        sealed class ListFixture
        {
            public readonly List<string> Log = new List<string>();
            public readonly List<int> Items = Enumerable.Range(0, 20).ToList();
            public readonly Panel Panel = NewPanel();
            public readonly MultiColumnListView View;

            public ListFixture()
            {
                View = new MultiColumnListView(ThreeColumns()) { fixedItemHeight = 20 };
                View.style.position = Position.Absolute;
                View.style.width = 280;
                View.style.height = 120;
                foreach (var column in View.columns)
                {
                    string tag = column.name;
                    column.makeCell = () => { Log.Add(tag + ":make"); return new Label(); };
                    column.bindCell = (e, i) => { Log.Add(tag + ":bind " + i); ((Label)e).text = tag + i; };
                    column.unbindCell = (e, i) => Log.Add(tag + ":unbind " + i);
                }
                View.columns["value"].comparison = (a, b) => Items[a].CompareTo(Items[b]);
                View.columns["flag"].comparison = (a, b) => (Items[a] % 2).CompareTo(Items[b] % 2);
                View.itemsSource = Items;
                Panel.visualTree.Add(View);
                Layout(Panel);
            }

            public VisualElement Row(int index) => View.GetRootElementForIndex(index);

            public string FirstCellText(int index) => ((Label)Row(index)[0][0]).text;
        }

        [Fact]
        public void RowsHoldACellPerVisibleColumnMadeThenBound()
        {
            var f = new ListFixture();
            var row = f.Row(0);
            Assert.Equal(MultiColumnController.rowContainerUssClassName, row.name);
            Assert.Equal(3, row.childCount);
            Assert.All(row.Children(), cell => Assert.Contains(MultiColumnController.cellUssClassName, cell.GetClasses()));
            Assert.Equal(new[] { "name:make", "value:make", "flag:make", "name:bind 0", "value:bind 0", "flag:bind 0" }, f.Log.Take(6));
            // Hiding a column rebuilds the rows with one cell less.
            f.View.columns["value"].visible = false;
            Layout(f.Panel);
            Assert.Equal(2, f.Row(0).childCount);
            Assert.Equal("name0", f.FirstCellText(0));
        }

        [Fact]
        public void DefaultSortingOrdersRowsThroughTheComparisons()
        {
            var f = new ListFixture();
            f.View.sortingMode = ColumnSortingMode.Default;
            int changes = 0;
            f.View.columnSortingChanged += () => changes++;
            f.View.sortColumnDescriptions.Add(new SortColumnDescription("value", SortDirection.Descending));
            Layout(f.Panel);
            Assert.Equal(1, changes);
            Assert.Equal("name19", f.FirstCellText(0));
            Assert.Equal(19, f.View.viewController.columnController.GetSourceIndex(0));
            Assert.Equal(0, f.View.viewController.columnController.GetSortedIndex(19));
            // Two sorted columns: flag first (even before odd), then value descending among equals.
            f.View.sortColumnDescriptions.Insert(0, new SortColumnDescription("flag", SortDirection.Ascending));
            Layout(f.Panel);
            Assert.Equal(2, changes);
            Assert.Equal(new[] { "name18", "name16", "name14" }, Enumerable.Range(0, 3).Select(f.FirstCellText));
            var header = f.View.viewController.header;
            Assert.Equal("1", header.columnDataMap[f.View.columns["flag"]].control.sortOrderLabel);
            Assert.Equal("2", header.columnDataMap[f.View.columns["value"]].control.sortOrderLabel);
            // Sorting turned off matches no description but keeps the last order (as the Editor does,
            // tests/projects/uitkcollections, columns mode-none-only).
            f.View.sortingMode = ColumnSortingMode.None;
            Layout(f.Panel);
            Assert.Equal(3, changes);
            Assert.Empty(f.View.sortedColumns);
            f.View.RefreshItems();
            Layout(f.Panel);
            Assert.Equal("name18", f.FirstCellText(0));
        }

        [Fact]
        public void CustomSortingLeavesTheOrderToTheGame()
        {
            var f = new ListFixture();
            f.View.sortingMode = ColumnSortingMode.Custom;
            f.View.sortColumnDescriptions.Add(new SortColumnDescription("value", SortDirection.Descending));
            Layout(f.Panel);
            Assert.Single(f.View.sortedColumns);
            Assert.Equal("name0", f.FirstCellText(0));
        }

        [Fact]
        public void StretchableColumnsLaidOutAtZeroWidthShareTheRest()
        {
            var columns = new Columns();
            columns.Add(new Column { name = "a", stretchable = true, minWidth = 0 });
            columns.Add(new Column { name = "b", stretchable = true, minWidth = 0 });
            var layout = new ColumnLayout(columns);
            layout.DoLayout(0);
            columns.Add(new Column { name = "c", stretchable = true, minWidth = 0 });
            layout.DoLayout(90);
            Assert.All(columns.visibleColumns, c => Assert.False(float.IsNaN(c.desiredWidth)));
            Assert.Equal(90f, columns.visibleColumns.Sum(c => c.desiredWidth), 3);
        }

        [Fact]
        public void ADisposedHeaderLeavesItsLayoutFollowingTheColumns()
        {
            var columns = ThreeColumns();
            var header = new MultiColumnCollectionHeader(columns, new SortColumnDescriptions(), new List<SortColumnDescription>());
            var layout = header.columnLayout;
            layout.DoLayout(256);
            int requests = 0;
            layout.layoutRequested += () => requests++;
            header.Dispose();
            Assert.False(layout is IDisposable);
            columns["value"].visible = false;
            columns.Add(new Column { name = "extra", width = 30 });
            Assert.True(requests > 0);
            Assert.True(layout.isDirty);
        }

        [Theory]
        // tests/projects/columnlayout stale.show: laid out last at 400, the old layout makes room.
        [InlineData(400f, 100f)]
        // Laid out last at 600, it has room and leaves the columns.
        [InlineData(600f, 150f)]
        public void ALingeringLayoutMakesRoomAgainstItsLastWidth(float lastWidth, float stretched)
        {
            var columns = new Columns { stretchMode = Columns.StretchMode.Grow };
            columns.Add(new Column { name = "a", width = 150, maxWidth = 150, stretchable = true });
            columns.Add(new Column { name = "b", width = 150, maxWidth = 150, stretchable = true });
            columns.Add(new Column { name = "c", width = 200, visible = false });
            var old = new MultiColumnCollectionHeader(columns, new SortColumnDescriptions(), new List<SortColumnDescription>());
            old.columnLayout.DoLayout(lastWidth);
            old.Dispose();
            var current = new ColumnLayout(columns);
            current.DoLayout(600);
            columns["c"].visible = true;
            current.DoLayout(600);
            Assert.Equal(stretched, columns["a"].desiredWidth);
            Assert.Equal(stretched, columns["b"].desiredWidth);
            Assert.Equal(200f, columns["c"].desiredWidth);
        }

        [Fact]
        public void UxmlColumnObjectsAreReportedAndSkipped()
        {
            var asset = ScriptableObject.CreateInstance<VisualTreeAsset>();
            asset.name = "UitkMultiColumnProbe";
            UxmlImporter.Import("Assets/UI/UitkMultiColumnProbe.uxml",
                "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\"><ui:MultiColumnListView name=\"m\"><ui:Columns><ui:Column name=\"a\" /></ui:Columns></ui:MultiColumnListView></ui:UXML>", asset);
            var root = new VisualElement();
            asset.CloneTree(root);
            var view = root.Q<MultiColumnListView>("m");
            Assert.NotNull(view);
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                Assert.Single(view.columns);
                Assert.Equal("a", view.columns[0].name);
            }
            else
            {
                Assert.Empty(view.columns);
                Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key.StartsWith("UXML object <Columns>", StringComparison.Ordinal));
            }
            // A type that is neither an element nor a UXML object stays an unknown tag.
            var other = ScriptableObject.CreateInstance<VisualTreeAsset>();
            other.name = "UitkMultiColumnProbeOther";
            UxmlImporter.Import("Assets/UI/UitkMultiColumnProbeOther.uxml",
                "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\"><ui:VisualElement name=\"box\"><ui:Cursor /></ui:VisualElement></ui:UXML>", other);
            var otherRoot = new VisualElement();
            other.CloneTree(otherRoot);
            var unknown = Assert.IsType<Label>(otherRoot.Q("box")[0]);
            Assert.StartsWith("Unknown type", unknown.text);
        }

        [Fact]
        public void TreeDataOfAnotherTypeIsAnError()
        {
            var panel = NewPanel();
            var view = NewTree(panel);
            var error = Assert.Throws<ArgumentException>(() => view.GetItemDataForIndex<int>(0));
            Assert.Contains("differs from data source (System.String)", error.Message);
            Assert.Throws<ArgumentException>(() => view.AddItem(new TreeViewItemData<int>(9, 9)));
            Assert.Throws<ArgumentException>(() => view.GetSelectedItems<int>().ToList());
        }

        static MultiColumnTreeView NewTree(Panel panel)
        {
            var columns = new Columns();
            columns.Add(new Column { name = "name", width = 100 });
            MultiColumnTreeView view = null;
            columns["name"].makeCell = () => new Label();
            columns["name"].bindCell = (e, i) => ((Label)e).text = view.GetItemDataForIndex<string>(i);
            view = new MultiColumnTreeView(columns) { fixedItemHeight = 20 };
            view.style.position = Position.Absolute;
            view.style.width = 200;
            view.style.height = 200;
            view.SetRootItems(new List<TreeViewItemData<string>>
            {
                new TreeViewItemData<string>(1, "A", new List<TreeViewItemData<string>> { new TreeViewItemData<string>(11, "A1"), new TreeViewItemData<string>(12, "A2") }),
                new TreeViewItemData<string>(2, "B"),
            });
            panel.visualTree.Add(view);
            Layout(panel);
            return view;
        }

        [Fact]
        public void TreesSortItemsAmongTheirSiblings()
        {
            var panel = NewPanel();
            var view = NewTree(panel);
            view.ExpandAll();
            view.columns["name"].comparison = (a, b) => view.GetIdForIndex(a).CompareTo(view.GetIdForIndex(b));
            view.sortingMode = ColumnSortingMode.Default;
            view.sortColumnDescriptions.Add(new SortColumnDescription("name", SortDirection.Descending));
            Layout(panel);
            var texts = Enumerable.Range(0, 4).Select(i => ((Label)view.GetRootElementForIndex(i).Q<Label>()).text).ToArray();
            Assert.Equal(new[] { "B", "A", "A2", "A1" }, texts);
        }

        [Fact]
        public void TreeDataIsAddedAndRemovedAsInTheSingleColumnTree()
        {
            var panel = NewPanel();
            var view = NewTree(panel);
            view.AddItem(new TreeViewItemData<string>(3, "C"), -1, -1, true);
            view.AddItem(new TreeViewItemData<string>(21, "B1"), 2, -1, true);
            Assert.Equal(2, view.viewController.GetParentId(21));
            Assert.Equal("B1", view.GetItemDataForId<string>(21));
            Assert.True(view.viewController.TryRemoveItem(1));
            Assert.Equal(new[] { 2, 3 }, view.viewController.GetRootItemIds());
            Assert.Equal(-1, view.viewController.GetIndexForId(11));
        }
    }
}
