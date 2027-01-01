using System;
using System.Runtime.CompilerServices;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class UitkSchedulerTests : IDisposable
    {
        readonly Panel m_Panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
        readonly VisualElement m_Element = new VisualElement();

        public UitkSchedulerTests() => m_Panel.visualTree.Add(m_Element);
        public void Dispose() => m_Panel.Dispose();
        void Tick() => m_Panel.uaScheduler.UpdateScheduledEvents();

        [MethodImpl(MethodImplOptions.NoInlining)]
        WeakReference SchedulePayload(Action fired)
        {
            var data = new byte[4096];
            m_Element.schedule.Execute(() => { fired(); GC.KeepAlive(data); });
            return new WeakReference(data);
        }

        [Fact]
        public void OneShotsReleasePayloadsOnLiveElement()
        {
            int calls = 0;
            var payloads = new WeakReference[32];
            for (int i = 0; i < payloads.Length; i++)
                payloads[i] = SchedulePayload(() => calls++);
            Tick();
            Assert.Equal(payloads.Length, calls);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            Assert.All(payloads, p => Assert.False(p.IsAlive));
            GC.KeepAlive(m_Element);
        }

        // Unity 6000.0.71f1, uitkanimclock scheduler.*. A paused sibling can resume in its
        // original slot. Also exercise the engine's guard against recursive dispatch.
        [Fact]
        public void PauseAndResumeDuringTick()
        {
            int paused = 0, resumed = 0, nested = 0, delayed = 0, parent = 0;
            IVisualElementScheduledItem stop = null, restart = null, later = null;
            m_Element.schedule.Execute(() =>
            {
                if (++parent > 1) return;
                stop.Pause();
                restart.Pause();
                restart.Resume();
                later.ExecuteLater(60000);
                m_Element.schedule.Execute(() => nested++);
                Tick();
            });
            stop = m_Element.schedule.Execute(() => paused++);
            restart = m_Element.schedule.Execute(() => resumed++);
            later = m_Element.schedule.Execute(() => delayed++);
            Tick();
            Assert.Equal((1, 0, 1, 0, 0), (parent, paused, resumed, nested, delayed));
            Assert.False(stop.isActive);
            Assert.False(restart.isActive);
            Assert.True(later.isActive);
            stop.Resume();
            restart.Resume();
            later.ExecuteLater(0);
            Tick();
            Tick();
            Assert.Equal((1, 1, 2, 1, 1), (parent, paused, resumed, nested, delayed));
        }

        [Fact]
        public void DetachAndReattachKeepOneSubscriptionPair()
        {
            int calls = 0;
            m_Panel.visualTree.schedule.Execute(m_Element.RemoveFromHierarchy);
            var item = m_Element.schedule.Execute(() => calls++).Every(0);
            m_Element.schedule.Execute(() => calls++);
            Tick();
            Assert.Equal(0, calls);
            Assert.True(item.isActive);
            for (int i = 1; i <= 3; i++)
            {
                m_Panel.visualTree.Add(m_Element);
                Tick();
                Assert.Equal(1 + i, calls);
                m_Element.RemoveFromHierarchy();
                Tick();
                Assert.Equal(1 + i, calls);
            }
            item.Pause();
            m_Panel.visualTree.Add(m_Element);
            Tick();
            Assert.Equal(4, calls);
            var callbacks = m_Element.m_UaCallbacks.bubbleUp;
            Assert.Single(callbacks, e => e.TypeId == EventBase<AttachToPanelEvent>.TypeId());
            Assert.Single(callbacks, e => e.TypeId == EventBase<DetachFromPanelEvent>.TypeId());
        }

        [Fact]
        public void SchedulingDuringDetachFollowsTheElementToItsNewPanel()
        {
            using var other = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
            int calls = 0;
            m_Element.RegisterCallbackOnce<DetachFromPanelEvent>(_ => m_Element.schedule.Execute(() => calls++));
            m_Element.RemoveFromHierarchy();
            Tick();
            Assert.Equal(0, calls);
            other.visualTree.Add(m_Element);
            Tick();
            Assert.Equal(0, calls);
            other.uaScheduler.UpdateScheduledEvents();
            Assert.Equal(1, calls);
        }

        [Fact]
        public void RepeatingTicksAllocateNothing()
        {
            int calls = 0;
            var item = m_Element.schedule.Execute(() => calls++).Every(0);
            Tick();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 128; i++) Tick();
            long bytes = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(129, calls);
            Assert.Equal(0, bytes);
            item.Pause();
        }
    }
}
