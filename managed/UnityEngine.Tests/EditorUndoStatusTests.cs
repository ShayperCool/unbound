using System;
using System.Collections.Generic;
using Unbound.Host;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditorUndoStatusTests : IDisposable
    {
        public EditorUndoStatusTests() => Undo.ClearForDomainReload();
        public void Dispose() => Undo.ClearForDomainReload();

        static void CheckRecords()
        {
            var undo = new List<string>();
            var redo = new List<string>();
            Undo.GetRecords(undo, redo);
            Assert.Equal(undo.Count, Undo.UndoRecords.Count);
            Assert.Equal(redo.Count, Undo.RedoRecords.Count);
            Assert.Equal(undo.Count == 0 ? null : undo[^1], Undo.UndoRecords.Latest);
            Assert.Equal(redo.Count == 0 ? null : redo[^1], Undo.RedoRecords.Latest);
        }

        [Fact]
        public void SummariesFollowTheDetailedListsThroughBranchingAndCollapse()
        {
            int value = 0;
            void Edit(string name) { value++; Undo.RegisterOperation(name, () => value--, () => value++); }
            for (int i = 0; i < 512; i++)
            {
                Undo.IncrementCurrentGroup();
                Undo.SetCurrentGroupName("Group");
                CheckRecords();
                Undo.SetCurrentGroupName($"Group {i}");
                if (i % 3 == 0) Edit(null);
                Edit($"Edit {i}");
                CheckRecords();
            }
            int saved = value;
            int first = Undo.GetCurrentGroup() + 1;
            for (int i = 0; i < 12; i++)
            {
                Undo.IncrementCurrentGroup();
                Edit("Drag");
            }
            Undo.CollapseUndoOperations(first);
            CheckRecords();
            Undo.PerformUndo();
            Assert.Equal(saved, value);
            CheckRecords();
            Undo.PerformRedo();
            Assert.Equal(saved + 12, value);
            for (int i = 0; i < 200; i++) { Undo.PerformUndo(); CheckRecords(); }
            Assert.Equal("Drag", Undo.RedoRecords.Latest);
            for (int i = 0; i < 100; i++) { Undo.PerformRedo(); CheckRecords(); }
            Assert.True(Undo.HasRedo());
            Edit("Branch");
            Assert.False(Undo.HasRedo());
            CheckRecords();
            Undo.RevertAllInCurrentGroup();
            CheckRecords();
            Undo.RevertAllDownToGroup(Undo.GetCurrentGroup() - 450);
            CheckRecords();
            Undo.ClearForDomainReload();
            CheckRecords();
        }

        [Fact]
        public void FlushAndClearRecomputeOnlySurvivingEntriesIncludingRedo()
        {
            var a = new GameObject("A");
            var b = new GameObject("B");
            try
            {
                Undo.RecordObject(a.transform, "Unchanged");
                Undo.FlushUndoRecordObjects();
                Assert.True(Undo.HasUndo());
                Assert.Equal(0, Undo.UndoRecords.Count);
                int first = Undo.GetCurrentGroup();
                Undo.IncrementCurrentGroup();
                Undo.RegisterCreatedObjectUndo(b, "");
                Assert.Equal(2, Undo.UndoRecords.Count);
                Assert.Equal("Update Object", Undo.UndoRecords.Latest);
                Undo.RecordObject(a.transform, "Move");
                a.transform.position = Vector3.left;
                Undo.RecordObject(a, "Unchanged");
                Undo.RecordObject(b.transform, "Move together");
                b.transform.position = Vector3.right;
                CheckRecords();
                Undo.CollapseUndoOperations(first);
                Undo.SetCurrentGroupName("Next");
                Undo.FlushUndoRecordObjects();
                CheckRecords();
                Undo.RegisterCompleteObjectUndo(new Object[] { a, b }, "Both");
                CheckRecords();
                Undo.PerformUndo();
                Undo.ClearUndo(b);
                CheckRecords();
                Undo.ClearUndo(a);
                CheckRecords();
                Undo.PerformRedo();
                CheckRecords();
                Undo.ClearAll();
                CheckRecords();
            }
            finally
            {
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
            }
        }

        [Fact]
        public void CoalescedSelectionAndRedoAfterNamingAnEmptyGroupKeepRecordOrder()
        {
            void Select(int[] ids) => Undo.RecordSelection(Array.Empty<int>(), 0, 0, default, ids, 0, 0, default);
            Select(new[] { 1 });
            Select(new[] { 1, 2 });
            Assert.Equal(1, Undo.UndoRecords.Count);
            Assert.Equal("Select Multiple from Project", Undo.UndoRecords.Latest);
            CheckRecords();
            Undo.IncrementCurrentGroup();
            Undo.SetCurrentGroupName("Older");
            Undo.PerformUndo();
            int first = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName("Newer");
            Undo.PerformRedo();
            Undo.SetCurrentGroupName("Newest");
            Undo.CollapseUndoOperations(first);
            CheckRecords();
            Assert.Equal("Older", Undo.UndoRecords.Latest);
            Undo.PerformUndo();
            Assert.Equal("Newer", Undo.UndoRecords.Latest);
            CheckRecords();
        }

        [Fact]
        public void StatusReadCostIsIndependentOfUndoDepth()
        {
            static long Measure(int additionalGroups)
            {
                for (int i = 0; i < additionalGroups; i++)
                {
                    Undo.IncrementCurrentGroup();
                    Undo.SetCurrentGroupName("Move");
                }
                for (int i = 0; i < 5; i++) EditorGuiNativeBridge.ReadStatusBytesForTests();
                long start = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 40; i++) EditorGuiNativeBridge.ReadStatusBytesForTests();
                return (GC.GetAllocatedBytesForCurrentThread() - start) / 40;
            }

            // Same labels and fixed-width counts. The test bridge also copies the response.
            long shallow = Measure(1);
            long deep = Measure(9999);
            Assert.True(deep <= shallow, $"Status allocated {shallow} B at 1 group and {deep} B at 10000");
        }
    }
}
