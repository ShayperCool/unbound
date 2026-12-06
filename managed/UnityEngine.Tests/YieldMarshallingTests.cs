using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Networking;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class YieldMarshallingTests : IDisposable
    {
        readonly (double Time, double Fixed, int Frames, bool InFixed) m_Clocks =
            (Time.s_Time, Time.s_FixedTime, Time.s_FrameCount, Time.s_InFixedTimeStep);
        readonly List<GameObject> m_Created = new List<GameObject>();

        sealed class Runner : MonoBehaviour { }

        sealed class DerivedAsyncOp : AsyncOperation
        {
            public int Tag = 7;
        }

        sealed class DerivedResourceReq : ResourceRequest
        {
            public int Tag = 11;
        }

        Runner CreateRunner(string name)
        {
            var go = new GameObject(name);
            m_Created.Add(go);
            return go.AddComponent<Runner>();
        }

        static void NextFrame(double deltaTime = 0.05)
        {
            Time.s_FrameCount++;
            Time.s_Time += deltaTime;
            Coroutines.Run(Coroutines.Phase.Update);
        }

        public void Dispose()
        {
            foreach (var go in m_Created)
                if (go != null) Object.DestroyImmediate(go);
            Coroutines.Reset();
            (Time.s_Time, Time.s_FixedTime, Time.s_FrameCount, Time.s_InFixedTimeStep) = m_Clocks;
        }

        static string DeclaredFields(Type type) =>
            string.Join(",", type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly)
                .Select(f => f.Name + ":" + f.FieldType.Name));

        [Fact]
        public void SequentialYieldWrappersMatchDeclaredLayoutsAndFields()
        {
            var expected = new (Type type, string fields)[]
            {
                (typeof(YieldInstruction), ""),
                (typeof(WaitForSeconds), "m_Seconds:Single"),
                (typeof(Coroutine), "m_Ptr:IntPtr"),
                (typeof(AsyncOperation), "m_Ptr:IntPtr,m_completeCallback:Action`1"),
                (typeof(ResourceRequest), "m_Path:String,m_Type:Type"),
                (typeof(AssetBundleCreateRequest), ""),
                (typeof(AssetBundleRecompressOperation), ""),
                (typeof(AssetBundleRequest), ""),
                (typeof(AssetBundleUnloadOperation), ""),
                (typeof(AsyncInstantiateOperation), "m_Result:Object[],m_CancellationToken:CancellationToken"),
                (typeof(UnityWebRequestAsyncOperation), "<webRequest>k__BackingField:UnityWebRequest"),
            };

            foreach (var (type, fields) in expected)
            {
                Assert.Equal(LayoutKind.Sequential, type.StructLayoutAttribute.Value);
                Assert.Equal(8, type.StructLayoutAttribute.Pack);
                Assert.Equal(0, type.StructLayoutAttribute.Size);
                Assert.Equal(fields, DeclaredFields(type));
            }

            Assert.Equal(1, Marshal.SizeOf(typeof(YieldInstruction)));
            Assert.Equal(4, Marshal.SizeOf(typeof(WaitForSeconds)));
            Assert.Equal(0L, Marshal.OffsetOf(typeof(WaitForSeconds), "m_Seconds").ToInt64());
            Assert.Equal(IntPtr.Size, Marshal.SizeOf(typeof(Coroutine)));
            Assert.Equal(0L, Marshal.OffsetOf(typeof(Coroutine), "m_Ptr").ToInt64());
        }

        [Fact]
        public void AutoLayoutYieldWrappersAndDerivedSubclassesPreserveFields()
        {
            Assert.Equal(LayoutKind.Auto, typeof(WaitForFixedUpdate).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(WaitForEndOfFrame).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(AsyncInstantiateOperation<GameObject>).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(CustomYieldInstruction).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(WaitForSecondsRealtime).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(WaitUntil).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(WaitWhile).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(DerivedAsyncOp).StructLayoutAttribute.Value);
            Assert.Equal(LayoutKind.Auto, typeof(DerivedResourceReq).StructLayoutAttribute.Value);

            Assert.Equal("<waitTime>k__BackingField:Single,m_WaitUntilTime:Single", DeclaredFields(typeof(WaitForSecondsRealtime)));
            Assert.Equal("m_Predicate:Func`1,m_TimeoutCallback:Action,m_TimeoutMode:WaitTimeoutMode,m_MaxExecutionTime:Double", DeclaredFields(typeof(WaitUntil)));
            Assert.Equal("m_Predicate:Func`1,m_TimeoutCallback:Action,m_TimeoutMode:WaitTimeoutMode,m_MaxExecutionTime:Double", DeclaredFields(typeof(WaitWhile)));
            Assert.Equal(7, new DerivedAsyncOp().Tag);
            Assert.Equal(11, new DerivedResourceReq().Tag);
        }

        static IEnumerator TickTwoFrames(Action onStep)
        {
            onStep();
            yield return null;
            onStep();
            yield return null;
            onStep();
        }

        [Fact]
        public void CoroutinePointerOwnershipMarshallingAndStopWork()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var runner = CreateRunner("Runner");
            var other = CreateRunner("Other");

            Assert.Empty(typeof(Coroutine).GetConstructors(BindingFlags.Instance | BindingFlags.Public));
            var nonPublicCtors = typeof(Coroutine).GetConstructors(BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.Single(nonPublicCtors);
            Assert.True(nonPublicCtors[0].IsPrivate);

            int c1Count = 0, c2Count = 0, crossCount = 0;
            var c1 = runner.StartCoroutine(TickTwoFrames(() => c1Count++));
            var c2 = runner.StartCoroutine(TickTwoFrames(() => c2Count++));
            var cCross = runner.StartCoroutine(TickTwoFrames(() => crossCount++));
            Assert.NotNull(c1);
            Assert.NotNull(c2);
            Assert.NotEqual(IntPtr.Zero, c1.m_Ptr);
            Assert.NotEqual(IntPtr.Zero, c2.m_Ptr);
            Assert.NotEqual(c1.m_Ptr, c2.m_Ptr);
            Assert.Equal(c1.m_Ptr, Coroutine.BindingsMarshaller.ConvertToNative(c1));

            // Marshal c1 into unmanaged memory, restore into a separate Coroutine wrapper, and stop via it.
            IntPtr c1Ptr = c1.m_Ptr;
            IntPtr c2Ptr = c2.m_Ptr;
            IntPtr buf = Marshal.AllocHGlobal(32);
            var clone = (Coroutine)RuntimeHelpers.GetUninitializedObject(typeof(Coroutine));
            GC.SuppressFinalize(clone);
            try
            {
                Marshal.StructureToPtr(c1, buf, false);
                Assert.Equal(c1Ptr, Marshal.ReadIntPtr(buf));
                Marshal.PtrToStructure(buf, clone);
                Assert.Equal(c1Ptr, clone.m_Ptr);
                runner.StopCoroutine(clone);
                Marshal.WriteIntPtr(buf, IntPtr.Zero);
                Marshal.PtrToStructure(buf, clone);
                Assert.Equal(IntPtr.Zero, clone.m_Ptr);
            }
            finally
            {
                Marshal.FreeHGlobal(buf);
            }

            // Zero-constructed Coroutine is a safe no-op; null throws NullReferenceException.
            var zero = (Coroutine)RuntimeHelpers.GetUninitializedObject(typeof(Coroutine));
            GC.SuppressFinalize(zero);
            runner.StopCoroutine(zero);
            Assert.Throws<NullReferenceException>(() => runner.StopCoroutine((Coroutine)null));

            // Cross-MonoBehaviour StopCoroutine stops the handle on 6000.0.
            other.StopCoroutine(cCross);

            NextFrame();
            NextFrame();
            NextFrame();

            Assert.Equal(1, c1Count);
            Assert.Equal(3, c2Count);
            Assert.Equal(1, crossCount);
            Assert.Equal(c1Ptr, c1.m_Ptr);
            Assert.Equal(c2Ptr, c2.m_Ptr);
            // Repeated stops are no-ops.
            runner.StopCoroutine(c1);
            runner.StopCoroutine(c2);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsOwnerCheckOnCrossBehaviourStopCoroutine()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var runner = CreateRunner("Runner");
            var other = CreateRunner("Other");
            int count = 0;
            var c = runner.StartCoroutine(TickTwoFrames(() => count++));
            other.StopCoroutine(c);
            NextFrame();
            NextFrame();
            Assert.Equal(3, count);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void StartDroppedCoroutine(Runner runner, Action onStep)
        {
            runner.StartCoroutine(TickTwoFrames(onStep));
        }

        [Fact]
        public void GarbageCollectingCoroutineWrapperDoesNotStopRunningCoroutine()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var runner = CreateRunner("Runner");
            int count = 0;
            StartDroppedCoroutine(runner, () => count++);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            NextFrame();
            NextFrame();
            Assert.Equal(3, count);
        }

        [Fact]
        public void YieldingFinishedStoppedAndLiveCoroutinesMatchesMeasuredFrameDeltas()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var runner = CreateRunner("Runner");
            int finishedCount = 0, stoppedCount = 0, liveCount = 0;
            var finished = runner.StartCoroutine(TickTwoFrames(() => finishedCount++));
            var stopped = runner.StartCoroutine(TickTwoFrames(() => stoppedCount++));
            runner.StopCoroutine(stopped);
            NextFrame();
            NextFrame();
            Assert.Equal(3, finishedCount);
            Assert.Equal(1, stoppedCount);

            int finishedDelta = -1, stoppedDelta = -1, liveDelta = -1;
            IEnumerator WaitFor(Coroutine target, Action<int> record)
            {
                int start = Time.frameCount;
                yield return target;
                record(Time.frameCount - start);
            }

            var live = runner.StartCoroutine(TickTwoFrames(() => liveCount++));
            runner.StartCoroutine(WaitFor(finished, d => finishedDelta = d));
            runner.StartCoroutine(WaitFor(stopped, d => stoppedDelta = d));
            runner.StartCoroutine(WaitFor(live, d => liveDelta = d));

            Assert.Equal(0, finishedDelta);
            Assert.Equal(0, stoppedDelta);
            Assert.Equal(-1, liveDelta);

            NextFrame();
            Assert.Equal(-1, liveDelta);
            NextFrame();
            Assert.Equal(2, liveDelta);
            Assert.Equal(3, liveCount);
        }

        [Fact]
        public void BareAsyncOperationYieldWaitsOneFrameWithoutThrowingAndRespectsReleaseGating()
        {
            var runner = CreateRunner("Runner");
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var bare = new AsyncOperation();
                Assert.Equal(IntPtr.Zero, bare.m_Ptr);
                Assert.Throws<NullReferenceException>(() => bare.isDone);
                Assert.Throws<NullReferenceException>(() => bare.progress);
                Assert.Throws<NullReferenceException>(() => bare.priority);
                Assert.Throws<NullReferenceException>(() => bare.allowSceneActivation);

                int delta = -1;
                IEnumerator YieldBare()
                {
                    int start = Time.frameCount;
                    yield return bare;
                    delta = Time.frameCount - start;
                }
                runner.StartCoroutine(YieldBare());
                Assert.Equal(-1, delta);
                NextFrame();
                Assert.Equal(1, delta);
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var bare = new AsyncOperation();
                Assert.Equal(IntPtr.Zero, bare.m_Ptr);
                Assert.False(bare.isDone);
                Assert.Equal(0f, bare.progress);
                Assert.Equal(0, bare.priority);
                Assert.True(bare.allowSceneActivation);
                bare.priority = 5;
                Assert.Equal(5, bare.priority);
            }
        }

        [Fact]
        public void AsyncOperationBindingsMarshallerAndInvokeCompletionEventWork()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var zeroOp = AsyncOperation.BindingsMarshaller.ConvertToManaged(IntPtr.Zero);
            Assert.Equal(IntPtr.Zero, AsyncOperation.BindingsMarshaller.ConvertToNative(zeroOp));
            Assert.Equal(IntPtr.Zero, ResourceRequest.BindingsMarshaller.ConvertToManaged(IntPtr.Zero).m_Ptr);
            Assert.Equal(IntPtr.Zero, AssetBundleCreateRequest.BindingsMarshaller.ConvertToNative(
                AssetBundleCreateRequest.BindingsMarshaller.ConvertToManaged(IntPtr.Zero)));
            Assert.Equal(IntPtr.Zero, AssetBundleRecompressOperation.BindingsMarshaller.ConvertToNative(
                AssetBundleRecompressOperation.BindingsMarshaller.ConvertToManaged(IntPtr.Zero)));
            Assert.Equal(IntPtr.Zero, AssetBundleRequest.BindingsMarshaller.ConvertToNative(
                AssetBundleRequest.BindingsMarshaller.ConvertToManaged(IntPtr.Zero)));
            Assert.Equal(IntPtr.Zero, AssetBundleUnloadOperation.BindingsMarshaller.ConvertToNative(
                AssetBundleUnloadOperation.BindingsMarshaller.ConvertToManaged(IntPtr.Zero)));
            Assert.Equal(IntPtr.Zero, AsyncInstantiateOperation.BindingsMarshaller.ConvertToNative(
                AsyncInstantiateOperation.BindingsMarshaller.ConvertToManaged(IntPtr.Zero)));
            Assert.Equal(IntPtr.Zero, UnityWebRequestAsyncOperation.BindingsMarshaller.ConvertToManaged(IntPtr.Zero).m_Ptr);

            var live = AsyncOperation.Bind(new AsyncOperation());
            Assert.NotEqual(IntPtr.Zero, live.m_Ptr);
            var alias = AsyncOperation.BindingsMarshaller.ConvertToManaged(live.m_Ptr);
            Assert.Equal(live.m_Ptr, alias.m_Ptr);
            Assert.False(alias.isDone);
            live.Complete();
            Assert.True(alias.isDone);

            var forEvent = new AsyncOperation();
            var cbField = typeof(AsyncOperation).GetField("m_completeCallback", BindingFlags.Instance | BindingFlags.NonPublic);
            int fired = 0;
            cbField.SetValue(forEvent, (Action<AsyncOperation>)(o => { Assert.Same(forEvent, o); fired++; }));
            forEvent.InvokeCompletionEvent();
            Assert.Equal(1, fired);
            Assert.Null(cbField.GetValue(forEvent));
        }

        [Fact]
        public void WaitUntilAndWaitWhileValidateAndEnforceTimeouts()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ex1 = Assert.Throws<ArgumentException>(() => new WaitUntil(() => false, TimeSpan.Zero, () => { }));
            Assert.Equal("timeout", ex1.ParamName);
            var ex2 = Assert.Throws<ArgumentNullException>(() => new WaitUntil(() => false, TimeSpan.FromSeconds(1), null));
            Assert.Equal("onTimeout", ex2.ParamName);

            var ex3 = Assert.Throws<ArgumentException>(() => new WaitWhile(() => true, TimeSpan.Zero, () => { }));
            Assert.Equal("timeout", ex3.ParamName);
            var ex4 = Assert.Throws<ArgumentNullException>(() => new WaitWhile(() => true, TimeSpan.FromSeconds(1), null));
            Assert.Equal("onTimeout", ex4.ParamName);

            EditorSession.AsEditMode(() =>
            {
                Assert.False(Application.isPlaying);
                var exEdit1 = Assert.Throws<ArgumentException>(() => new WaitUntil(() => false, TimeSpan.FromSeconds(1), () => { }, WaitTimeoutMode.InGameTime));
                Assert.Equal("timeoutMode", exEdit1.ParamName);
                var exEdit2 = Assert.Throws<ArgumentException>(() => new WaitWhile(() => true, TimeSpan.FromSeconds(1), () => { }, WaitTimeoutMode.InGameTime));
                Assert.Equal("timeoutMode", exEdit2.ParamName);
            });

            // Timeout expiry skips predicate and fires callback; non-expired completion skips callback.
            int firedUntil = 0, predUntil = 0;
            var wu = new WaitUntil(() => { predUntil++; return false; }, TimeSpan.FromMilliseconds(1), () => firedUntil++, WaitTimeoutMode.Realtime);
            int firedWhile = 0, predWhile = 0;
            var ww = new WaitWhile(() => { predWhile++; return true; }, TimeSpan.FromMilliseconds(1), () => firedWhile++, WaitTimeoutMode.Realtime);

            var sw = System.Diagnostics.Stopwatch.StartNew();
            while (sw.ElapsedMilliseconds < 5) { }

            Assert.False(wu.keepWaiting);
            Assert.Equal(1, firedUntil);
            Assert.Equal(0, predUntil);
            Assert.False(ww.keepWaiting);
            Assert.Equal(1, firedWhile);
            Assert.Equal(0, predWhile);

            int notFired = 0;
            var wuDone = new WaitUntil(() => true, TimeSpan.FromSeconds(60), () => notFired++, WaitTimeoutMode.Realtime);
            Assert.False(wuDone.keepWaiting);
            var wwDone = new WaitWhile(() => false, TimeSpan.FromSeconds(60), () => notFired++, WaitTimeoutMode.Realtime);
            Assert.False(wwDone.keepWaiting);
            Assert.Equal(0, notFired);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLegacyWaitTimeoutsAndBareAsyncOperationWaiterOrder()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Time.s_Time = 0.0;

            // Unmeasured release skips 6000.0 timeout validation on both WaitUntil and WaitWhile,
            // and negative timeouts that sum to -1 do not collide with the no-timeout sentinel.
            var wuZero = new WaitUntil(() => false, TimeSpan.Zero, null, WaitTimeoutMode.InGameTime);
            var wwZero = new WaitWhile(() => true, TimeSpan.Zero, null, WaitTimeoutMode.InGameTime);
            Assert.False(wuZero.keepWaiting);
            Assert.False(wwZero.keepWaiting);

            int wuNegFired = 0, wwNegFired = 0;
            var wuNeg = new WaitUntil(() => false, TimeSpan.FromSeconds(-1), () => wuNegFired++, WaitTimeoutMode.InGameTime);
            var wwNeg = new WaitWhile(() => true, TimeSpan.FromSeconds(-1), () => wwNegFired++, WaitTimeoutMode.InGameTime);
            Assert.False(wuNeg.keepWaiting);
            Assert.False(wwNeg.keepWaiting);
            Assert.Equal(1, wuNegFired);
            Assert.Equal(1, wwNegFired);

            // Two coroutines yielding a bare new AsyncOperation() on an unmeasured release must
            // preserve the first waiter so Complete() resumes the first coroutine first.
            var runner = CreateRunner("Runner");
            var bare = new AsyncOperation();
            var log = new List<string>();
            IEnumerator WaitFor(string name)
            {
                yield return bare;
                log.Add(name);
            }
            runner.StartCoroutine(WaitFor("first"));
            runner.StartCoroutine(WaitFor("second"));
            bare.Complete();
            Assert.Equal(new[] { "first" }, log);
            NextFrame();
            Assert.Equal(new[] { "first", "second" }, log);
        }
    }
}
