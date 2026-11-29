using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine.Analytics;
using UnityEngine.Events;
using UnityEngine.Networking;
using UnityEngine.TestTools;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class CoreUtilsTests
    {
        struct Datum
        {
            public int Value;
        }

        sealed class TargetBehaviour : MonoBehaviour
        {
            public int Hits;
            public string Last;
            public void Ping() => Hits++;
            public void TakeInt(int v) => Hits += v;
            public void TakeText(string s) => Last = s;
            public static int StaticHits;
            public static void StaticPing() => StaticHits++;
        }

        sealed class ExposedEvent : UnityEvent
        {
            public bool Check(MethodInfo m, object target, PersistentListenerMode mode) => ValidateRegistration(m, target, mode);
            public void RegisterProtected(int index, object target, MethodInfo m) => RegisterPersistentListener(index, target, m);
            public MethodInfo FindImpl(string name, object target) => FindMethod_Impl(name, target);
        }

        [Fact]
        public void SnappingMatchesMeasuredRoundingAndAxisRules()
        {
            Assert.Equal(3.7f, Snapping.Snap(3.7f, 0f));
            Assert.Equal(2f, Snapping.Snap(1.5f, 1f));
            Assert.Equal(0f, Snapping.Snap(0.5f, 1f));
            Assert.Equal(2f, Snapping.Snap(2.5f, 1f));
            Assert.Equal(2f, Snapping.Snap(1.5f, -1f));
            Assert.True(float.IsNaN(Snapping.Snap(1.5f, float.NaN)));
            Assert.True(float.IsNaN(Snapping.Snap(1.5f, float.PositiveInfinity)));
            Assert.True(float.IsNaN(Snapping.Snap(new Vector2(1.5f, 2f), new Vector2(float.NaN, 1f)).x));
            Assert.Equal(new Vector3(1f, 2.6f, -4f), Snapping.Snap(new Vector3(1.4f, 2.6f, -3.4f), new Vector3(1f, 0.5f, 2f), SnapAxis.X | SnapAxis.Z));

            Assert.True(Snapping.IsCardinalDirection(new Vector3(-3f, 0f, 0f)));
            Assert.False(Snapping.IsCardinalDirection(Vector3.zero));
            Assert.False(Snapping.IsCardinalDirection(new Vector3(1f, 1e-7f, 0f)));
            Assert.False(Snapping.IsCardinalDirection(new Vector3(float.NaN, 0f, 0f)));
        }

        [Fact]
        public void NoAllocHelpersMatchesClearResizeAndBackingArraySemantics()
        {
            Assert.Equal(0, NoAllocHelpers.SafeLength((Array)null));
            Assert.Equal(6, NoAllocHelpers.SafeLength(new int[2, 3]));
            Assert.Equal(0, NoAllocHelpers.SafeLength((List<int>)null));
            Assert.Null(NoAllocHelpers.ExtractArrayFromList<int>(null));

            var ints = new List<int>(8) { 10, 20, 30 };
            var backing = NoAllocHelpers.ExtractArrayFromList(ints);
            Assert.Equal(8, backing.Length);
            backing[1] = 77;
            Assert.Equal(77, ints[1]);

            // EnsureListElemCount clears existing values (even for unmanaged value types) and bumps list version.
            using var enumerator = ints.GetEnumerator();
            NoAllocHelpers.EnsureListElemCount(ints, 4);
            Assert.Equal(new[] { 0, 0, 0, 0 }, ints);
            Assert.Throws<InvalidOperationException>(() => enumerator.MoveNext());
            Assert.Throws<ArgumentNullException>(() => NoAllocHelpers.EnsureListElemCount<int>(null, 1));
            Assert.Throws<ArgumentException>(() => NoAllocHelpers.EnsureListElemCount(ints, -1));

            // ResetListSize preserves existing values and grows capacity when needed.
            ints.Clear();
            ints.AddRange(new[] { 4, 5, 6 });
            NoAllocHelpers.ResetListSize(ints, 5);
            Assert.Equal(5, ints.Count);
            Assert.Equal(4, ints[0]);
            Assert.Equal(6, ints[2]);
            NoAllocHelpers.ResetListSize(ints, 2);
            Assert.Equal(new[] { 4, 5 }, ints);
            Assert.Throws<NullReferenceException>(() => NoAllocHelpers.ResetListSize<int>(null, 1));

            // ResetListContents replaces items and drops stale reference-type slots.
            var strings = new List<string> { "a", "b", "c" };
            NoAllocHelpers.ResetListContents(strings, new[] { "x" });
            Assert.Equal(new[] { "x" }, strings);
            Assert.Null(NoAllocHelpers.ExtractArrayFromList(strings)[1]);
            Assert.Throws<NullReferenceException>(() => NoAllocHelpers.ResetListContents<string>(null, new[] { "x" }));
        }

        [Fact]
        public void ExcludeFromCoverageAttributeAndAnalyticsDataListMatchContract()
        {
            var usage = typeof(ExcludeFromCoverageAttribute).GetCustomAttribute<AttributeUsageAttribute>();
            Assert.NotNull(usage);
            Assert.Equal((AttributeTargets)109, usage.ValidOn);
            Assert.False(usage.AllowMultiple);
            Assert.True(usage.Inherited);

            var data = new IAnalytic.DataList<Datum>(new[] { new Datum { Value = 3 }, new Datum { Value = 9 } });
            var seen = new List<int>();
            foreach (Datum d in data) seen.Add(d.Value);
            Assert.Equal(new[] { 3, 9 }, seen);
            Assert.Throws<NullReferenceException>(() => new IAnalytic.DataList<Datum>(null).GetEnumerator());
            Assert.Throws<NullReferenceException>(() => default(IAnalytic.DataList<Datum>).GetEnumerator());
        }

        [Fact]
        public void UnityEventBasePersistentHelpersAndWithoutValidationMatchContract()
        {
            var go = new GameObject("EvtTarget");
            try
            {
                var recv = go.AddComponent<TargetBehaviour>();
                var ev = new ExposedEvent();
                ev.AddPersistentListener();
                ev.RegisterVoidPersistentListenerWithoutValidation(0, recv, "MissingMethodName");
                Assert.Equal(recv, ev.GetPersistentTarget(0));
                Assert.Equal("MissingMethodName", ev.GetPersistentMethodName(0));
                Assert.Throws<NullReferenceException>(() => ev.RegisterVoidPersistentListenerWithoutValidation(0, null, "StaticPing"));
                Assert.Throws<ArgumentOutOfRangeException>(() => ev.RegisterVoidPersistentListenerWithoutValidation(4, recv, "Ping"));

                ev.RegisterVoidPersistentListenerWithoutValidation(0, recv, nameof(TargetBehaviour.Ping));
                ev.AddIntPersistentListener(recv.TakeInt, 5);
                ev.AddStringPersistentListener(recv.TakeText, "ok");
                for (int i = 0; i < ev.GetPersistentEventCount(); i++)
                    ev.SetPersistentListenerState(i, UnityEventCallState.EditorAndRuntime);
                ev.Invoke();
                Assert.Equal(6, recv.Hits);
                Assert.Equal("ok", recv.Last);

                TargetBehaviour.StaticHits = 0;
                ev.AddPersistentListener();
                ev.RegisterVoidPersistentListenerWithoutValidation(3, null, typeof(TargetBehaviour), nameof(TargetBehaviour.StaticPing));
                ev.SetPersistentListenerState(3, UnityEventCallState.EditorAndRuntime);
                ev.Invoke();
                Assert.Equal(1, TargetBehaviour.StaticHits);

                Assert.Throws<NullReferenceException>(() => ev.FindImpl("Ping", null));
                Assert.Throws<ArgumentNullException>(() => ev.Check(null, recv, PersistentListenerMode.Void));
                Assert.Throws<ArgumentException>(() => ev.Check(typeof(TargetBehaviour).GetMethod(nameof(TargetBehaviour.Ping)), new object(), PersistentListenerMode.Void));
                Assert.True(ev.Check(typeof(TargetBehaviour).GetMethod(nameof(TargetBehaviour.StaticPing)), null, PersistentListenerMode.Void));
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void UnityWebRequestSuppressErrorsToConsoleEnforcesLifecycle()
        {
            using var req = UnityWebRequest.Get("http://127.0.0.1:1/test");
            Assert.False(req.suppressErrorsToConsole);
            req.suppressErrorsToConsole = true;
            Assert.True(req.suppressErrorsToConsole);
            req.suppressErrorsToConsole = false;
            Assert.False(req.suppressErrorsToConsole);
            req.SendWebRequest();
            Assert.Throws<InvalidOperationException>(() => req.suppressErrorsToConsole = true);

            var disposed = UnityWebRequest.Get("http://127.0.0.1:1/test");
            disposed.Dispose();
            Assert.Throws<NullReferenceException>(() => _ = disposed.suppressErrorsToConsole);
            Assert.Throws<NullReferenceException>(() => disposed.suppressErrorsToConsole = true);
        }
    }
}
