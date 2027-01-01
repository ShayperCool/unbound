using System;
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
