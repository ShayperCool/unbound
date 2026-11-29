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
            public void RegisterProtected(int index, object target, Type targetType, MethodInfo m) => RegisterPersistentListener(index, target, targetType, m);
            public MethodInfo FindImpl(string name, object target) => FindMethod_Impl(name, target);
        }

        sealed class AliasEvent : UnityEvent
        {
            public int FindCalls;
            protected override MethodInfo FindMethod_Impl(string name, Type targetObjType)
            {
                FindCalls++;
                return base.FindMethod_Impl(name == "AliasPing" ? nameof(TargetBehaviour.Ping) : name, targetObjType);
            }
            public void RegisterAlias(int index, Object target)
            {
                var field = typeof(UnityEventBase).GetField("m_PersistentCalls", BindingFlags.Instance | BindingFlags.NonPublic);
                var group = (PersistentCallGroup)field.GetValue(this);
                group.RegisterEventPersistentListener(index, target, target.GetType(), "AliasPing");
            }
        }

        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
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
            Assert.True(Snapping.IsCardinalDirection(new Vector3(1f, float.Epsilon, 0f)));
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

            // EnsureListElemCount clears via List<T>.Clear (preserving unmanaged backing slots when
            // capacity suffices, clearing reference types), keeps pre-sized backing array, and bumps version.
            using var enumerator = ints.GetEnumerator();
            NoAllocHelpers.EnsureListElemCount(ints, 4);
            Assert.Equal(new[] { 10, 77, 30, 0 }, ints);
            Assert.Same(backing, NoAllocHelpers.ExtractArrayFromList(ints));
            Assert.Throws<InvalidOperationException>(() => enumerator.MoveNext());
            var refList = new List<string>(4) { "a", "b" };
            NoAllocHelpers.EnsureListElemCount(refList, 3);
            Assert.Equal(new string[] { null, null, null }, refList);
            Assert.Throws<ArgumentNullException>(() => NoAllocHelpers.EnsureListElemCount<int>(null, 1));
            Assert.Throws<ArgumentException>(() => NoAllocHelpers.EnsureListElemCount(ints, -1));

            // ResetListSize preserves existing values and backing array without growing capacity, asserting when size > capacity.
            ints.Clear();
            ints.AddRange(new[] { 4, 5, 6 });
            var beforeSize = NoAllocHelpers.ExtractArrayFromList(ints);
            NoAllocHelpers.ResetListSize(ints, 5);
            Assert.Equal(5, ints.Count);
            Assert.Equal(8, ints.Capacity);
            Assert.Same(beforeSize, NoAllocHelpers.ExtractArrayFromList(ints));
            Assert.Equal(4, ints[0]);
            Assert.Equal(6, ints[2]);
            NoAllocHelpers.ResetListSize(ints, 2);
            Assert.Equal(new[] { 4, 5 }, ints);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                NoAllocHelpers.ResetListSize(ints, 20);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
            Assert.Equal(20, ints.Count);
            Assert.Equal(8, ints.Capacity);
            Assert.Same(beforeSize, NoAllocHelpers.ExtractArrayFromList(ints));
            Assert.Contains(capture.Entries, e => e.Type == LogType.Assert && e.Message == "Assertion failed");
            NoAllocHelpers.ResetListSize(ints, 2);
            Assert.Throws<NullReferenceException>(() => NoAllocHelpers.ResetListSize<int>(null, 1));

            // ResetListContents replaces the backing array (safe for self-aliasing slices) and matches span capacity.
            var alias = new List<int>(8) { 10, 20, 30, 40 };
            var aliasBefore = NoAllocHelpers.ExtractArrayFromList(alias);
            NoAllocHelpers.ResetListContents(alias, aliasBefore.AsSpan(1, 2));
            Assert.Equal(new[] { 20, 30 }, alias);
            Assert.Equal(2, alias.Capacity);
            Assert.NotSame(aliasBefore, NoAllocHelpers.ExtractArrayFromList(alias));

            var strings = new List<string> { "a", "b", "c" };
            NoAllocHelpers.ResetListContents(strings, new[] { "x" });
            Assert.Equal(new[] { "x" }, strings);
            Assert.Equal(1, strings.Capacity);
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
                var exNonObj = Assert.Throws<ArgumentException>(() => ev.Check(typeof(TargetBehaviour).GetMethod(nameof(TargetBehaviour.Ping)), new object(), PersistentListenerMode.EventDefined));
                Assert.Contains("System.Object", exNonObj.Message);
                var exWrongDecl = Assert.Throws<ArgumentException>(() => ev.Check(typeof(Transform).GetMethod(nameof(Transform.SetAsFirstSibling)), recv, PersistentListenerMode.Void));
                Assert.Contains("is not assignable from object type", exWrongDecl.Message);
                Assert.True(ev.Check(typeof(TargetBehaviour).GetMethod(nameof(TargetBehaviour.StaticPing)), null, PersistentListenerMode.Void));

                var mStatic = typeof(TargetBehaviour).GetMethod(nameof(TargetBehaviour.StaticPing));
                Assert.Throws<NullReferenceException>(() => ev.RegisterProtected(0, null, mStatic));
                Assert.Throws<NullReferenceException>(() => ev.RegisterProtected(0, null, null, mStatic));
                var pc = new PersistentCall();
                Assert.Throws<NullReferenceException>(() => pc.RegisterPersistentListener(recv, null, "Ping"));
                pc.RegisterPersistentListener(recv, typeof(TargetBehaviour), nameof(TargetBehaviour.Ping));
                pc.mode = PersistentListenerMode.Void;
                pc.callState = UnityEventCallState.EditorAndRuntime;
                Assert.Null(pc.GetRuntimeCall(null));

                // Registering an inherited method stores Method.DeclaringType (MonoBehaviour), not Target.GetType() (TargetBehaviour).
                var inheritedEv = new UnityEvent();
                UnityEditor.Events.UnityEventTools.AddPersistentListener(inheritedEv, recv.StopAllCoroutines);
                UnityEditor.Events.UnityEventTools.AddVoidPersistentListener(inheritedEv, recv.StopAllCoroutines);
                var callsField = typeof(UnityEventBase).GetField("m_PersistentCalls", BindingFlags.Instance | BindingFlags.NonPublic);
                var inheritedGroup = (PersistentCallGroup)callsField.GetValue(inheritedEv);
                Assert.Equal("UnityEngine.MonoBehaviour, UnityEngine", inheritedGroup.GetListener(0).targetAssemblyTypeName);
                Assert.Equal("UnityEngine.MonoBehaviour, UnityEngine", inheritedGroup.GetListener(1).targetAssemblyTypeName);

                // PersistentCall.GetRuntimeCall delegates method resolution to owner.FindMethod(this).
                var aliasEv = new AliasEvent();
                aliasEv.AddPersistentListener();
                aliasEv.RegisterAlias(0, recv);
                aliasEv.SetPersistentListenerState(0, UnityEventCallState.EditorAndRuntime);
                int beforeHits = recv.Hits;
                aliasEv.Invoke();
                Assert.Equal(beforeHits + 1, recv.Hits);
                Assert.True(aliasEv.FindCalls > 0);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void UnityWebRequestSuppressErrorsToConsoleEnforcesLifecycle()
        {
            Unbound.Runtime.Stubs.Forget("UnityEngine.Networking.UnityWebRequest.suppressErrorsToConsole");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                using var req = UnityWebRequest.Get("http://127.0.0.1:1/test");
                Assert.False(req.suppressErrorsToConsole);
                req.suppressErrorsToConsole = false;
                Assert.Empty(capture.Entries);
                req.suppressErrorsToConsole = true;
                Assert.True(req.suppressErrorsToConsole);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("suppressErrorsToConsole", StringComparison.Ordinal));
                req.suppressErrorsToConsole = false;
                Assert.False(req.suppressErrorsToConsole);
                req.SendWebRequest();
                Assert.Throws<InvalidOperationException>(() => req.suppressErrorsToConsole = true);

                var disposed = UnityWebRequest.Get("http://127.0.0.1:1/test");
                disposed.Dispose();
                Assert.Throws<NullReferenceException>(() => _ = disposed.suppressErrorsToConsole);
                Assert.Throws<NullReferenceException>(() => disposed.suppressErrorsToConsole = true);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
