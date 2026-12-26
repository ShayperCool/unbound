using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.Loader;
using Unbound.Runtime;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class LifecycleCoroutineAudioHotpathTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Owned = new List<Object>();
        readonly double m_SavedTime;
        readonly double m_SavedUnscaledTime;
        readonly double m_SavedFixedTime;
        readonly double m_SavedFrameDelta;
        readonly double m_SavedRealDelta;
        readonly float m_SavedFixedDelta;
        readonly int m_SavedFrameCount;

        public LifecycleCoroutineAudioHotpathTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedTime = Time.s_Time;
            m_SavedUnscaledTime = Time.s_UnscaledTime;
            m_SavedFixedTime = Time.s_FixedTime;
            m_SavedFrameDelta = Time.s_FrameDeltaTime;
            m_SavedRealDelta = Time.s_RealDeltaTime;
            m_SavedFixedDelta = Time.s_FixedDeltaTime;
            m_SavedFrameCount = Time.s_FrameCount;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
            {
                var obj = m_Owned[i];
                if (obj != null && !obj.m_Destroyed)
                    Object.DestroyImmediate(obj);
            }
            m_Owned.Clear();
            AudioSystem.ResetForTests();
            Time.s_Time = m_SavedTime;
            Time.s_UnscaledTime = m_SavedUnscaledTime;
            Time.s_FixedTime = m_SavedFixedTime;
            Time.s_FrameDeltaTime = m_SavedFrameDelta;
            Time.s_RealDeltaTime = m_SavedRealDelta;
            Time.s_FixedDeltaTime = m_SavedFixedDelta;
            Time.s_FrameCount = m_SavedFrameCount;
        }

        T Own<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static (double MedianUs, double BytesPerFrame) MeasureFrames(Action frameAction, int warmup = 60, int framesPerSample = 64, int samples = 15)
        {
            for (int i = 0; i < warmup; i++)
                frameAction();

            double[] usSamples = new double[samples];
            double tickToUs = 1_000_000.0 / Stopwatch.Frequency;
            long totalAllocBytes = 0;

            for (int s = 0; s < samples; s++)
            {
                EmptyAllocationContext();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                long t0 = Stopwatch.GetTimestamp();
                for (int f = 0; f < framesPerSample; f++)
                    frameAction();
                long t1 = Stopwatch.GetTimestamp();
                long allocAfter = GC.GetAllocatedBytesForCurrentThread();

                usSamples[s] = ((t1 - t0) * tickToUs) / framesPerSample;
                totalAllocBytes += allocAfter - allocBefore;
            }

            Array.Sort(usSamples);
            double medianUs = usSamples[samples / 2];
            double bytesPerFrame = (double)totalAllocBytes / (samples * framesPerSample);
            return (medianUs, bytesPerFrame);
        }

        // ------------------------------------------------------------------ Lifecycle types

        [DefaultExecutionOrder(-10)]
        sealed class BenchEarlyBehaviour : MonoBehaviour
        {
            public int Counter;
            void FixedUpdate() => Counter++;
            void Update() => Counter++;
            void LateUpdate() => Counter++;
        }

        sealed class BenchDefaultBehaviour : MonoBehaviour
        {
            public int Counter;
            public Action OnUpdateCallback;
            void FixedUpdate() => Counter++;
            void Update()
            {
                Counter++;
                OnUpdateCallback?.Invoke();
            }
            void LateUpdate() => Counter++;
        }

        [DefaultExecutionOrder(10)]
        sealed class BenchLateBehaviour : MonoBehaviour
        {
            public int Counter;
            void FixedUpdate() => Counter++;
            void Update() => Counter++;
            void LateUpdate() => Counter++;
        }

        // ------------------------------------------------------------------ Coroutine & Invoke types

        sealed class BenchCoroInvokeHost : MonoBehaviour
        {
            public int YieldNullTicks;
            public int WaitSecondsTicks;
            public int NestedTicks;
            public int InvokeTicks;
            public WaitForSeconds SharedWait = new WaitForSeconds(0.05f);

            public IEnumerator YieldNullLoop()
            {
                while (true)
                {
                    YieldNullTicks++;
                    yield return null;
                }
            }

            public IEnumerator WaitSecondsLoop()
            {
                while (true)
                {
                    WaitSecondsTicks++;
                    yield return SharedWait;
                }
            }

            public IEnumerator NestedOuterLoop()
            {
                while (true)
                {
                    yield return NestedInnerStep();
                }
            }

            IEnumerator NestedInnerStep()
            {
                NestedTicks++;
                yield return null;
            }

            public IEnumerator StartCoroutineNestedOuterLoop()
            {
                while (true)
                {
                    yield return StartCoroutine(NestedInnerStep());
                }
            }

            void OnInvokeTick() => InvokeTicks++;
        }

        // ------------------------------------------------------------------ Benchmarks

        [Fact]
        public void Benchmark_A_LifecycleDispatch_1000Behaviours_SteadyAndChurn()
        {
            const int count = 1000;
            var behaviours = new MonoBehaviour[count];
            var togglePool = new MonoBehaviour[64];
            int toggleCount = 0;

            for (int i = 0; i < count; i++)
            {
                var go = Own(new GameObject("lc_" + i));
                MonoBehaviour mb = (i % 10) switch
                {
                    0 => go.AddComponent<BenchEarlyBehaviour>(),
                    9 => go.AddComponent<BenchLateBehaviour>(),
                    _ => go.AddComponent<BenchDefaultBehaviour>()
                };
                behaviours[i] = mb;
                if (toggleCount < togglePool.Length && (i % 15) == 1)
                    togglePool[toggleCount++] = mb;
            }

            Lifecycle.RunPendingStarts();

            // 1. Steady-state 1,000 active MonoBehaviours (FixedUpdate + Update + LateUpdate).
            var (steadyUs, steadyBytes) = MeasureFrames(() =>
            {
                Lifecycle.RunFixedUpdate();
                Lifecycle.RunUpdate();
                Lifecycle.RunLateUpdate();
            });

            // 2. Churn: disable/enable 32 behaviours mid-Update + destroy/recreate 1 behaviour mid-Update.
            int churnCursor = 0;
            var trigger = (BenchDefaultBehaviour)behaviours[5];
            GameObject transientGo = Own(new GameObject("lc_transient_init"));
            transientGo.AddComponent<BenchDefaultBehaviour>();
            Lifecycle.RunPendingStarts();

            trigger.OnUpdateCallback = () =>
            {
                int start = (churnCursor * 16) % togglePool.Length;
                for (int k = 0; k < 16; k++)
                {
                    var b = togglePool[(start + k) % togglePool.Length];
                    b.enabled = false;
                }
                int reenableStart = ((churnCursor + 1) * 16) % togglePool.Length;
                for (int k = 0; k < 16; k++)
                {
                    var b = togglePool[(reenableStart + k) % togglePool.Length];
                    b.enabled = true;
                }
                if (transientGo != null && !transientGo.m_Destroyed)
                    Object.DestroyImmediate(transientGo);
                transientGo = new GameObject("lc_transient");
                transientGo.AddComponent<BenchDefaultBehaviour>();
                churnCursor++;
            };

            try
            {
                var (churnUs, churnBytes) = MeasureFrames(() =>
                {
                    Lifecycle.RunPendingStarts();
                    Lifecycle.RunFixedUpdate();
                    Lifecycle.RunUpdate();
                    Lifecycle.RunLateUpdate();
                }, warmup: 32, framesPerSample: 32, samples: 11);

                m_Output.WriteLine($"[BENCH A - Lifecycle 1000 MBs] Steady: {steadyUs:F2} us/f, {steadyBytes:F1} B/f | Churn: {churnUs:F2} us/f, {churnBytes:F1} B/f");
                Assert.Equal(0.0, steadyBytes);
                Assert.True(((BenchEarlyBehaviour)behaviours[0]).Counter > 0);
                Assert.True(((BenchDefaultBehaviour)behaviours[1]).Counter > 0);
                Assert.True(((BenchLateBehaviour)behaviours[9]).Counter > 0);
            }
            finally
            {
                trigger.OnUpdateCallback = null;
                if (transientGo != null && !transientGo.m_Destroyed)
                    Object.DestroyImmediate(transientGo);
            }
        }

        [Fact]
        public void Benchmark_B_CoroutinesAndInvokes_500Coroutines_200Invokes_SteadyAndChurn()
        {
            Time.s_FrameCount = 100;
            Time.s_Time = 1.0;
            Time.s_UnscaledTime = 1.0;
            Time.s_FixedTime = 1.0;
            Time.s_FrameDeltaTime = 1.0 / 60.0;
            Time.s_RealDeltaTime = 1.0 / 60.0;

            const int hostCount = 100;
            var hosts = new BenchCoroInvokeHost[hostCount];
            var steadyYieldCoros = new Coroutine[250];
            var steadyWaitCoros = new Coroutine[150];
            var churnCoros = new Coroutine[40];

            for (int i = 0; i < hostCount; i++)
            {
                var go = Own(new GameObject("ci_" + i));
                hosts[i] = go.AddComponent<BenchCoroInvokeHost>();
            }

            // 250 yield return null coroutines
            for (int i = 0; i < 250; i++)
                steadyYieldCoros[i] = hosts[i % hostCount].StartCoroutine(hosts[i % hostCount].YieldNullLoop());

            // 150 WaitForSeconds coroutines (staggered)
            for (int i = 0; i < 150; i++)
            {
                Time.s_Time += 0.0003;
                steadyWaitCoros[i] = hosts[i % hostCount].StartCoroutine(hosts[i % hostCount].WaitSecondsLoop());
            }

            // 100 nested coroutines (50 nested IEnumerator + 50 nested StartCoroutine)
            // Note: we benchmark steady-state zero-alloc coroutines separately first (yield null + WaitForSeconds + 200 InvokeRepeating),
            // and then full mixed 500 coroutines (including nested) + 200 InvokeRepeating + start/stop churn.
            for (int i = 0; i < 200; i++)
            {
                var h = hosts[i % hostCount];
                h.InvokeRepeating("OnInvokeTick", 0.01f + (i % 10) * 0.005f, 0.05f);
            }

            // 1. Steady-state: 400 active yield-null/WaitForSeconds coroutines + 200 active InvokeRepeating timers.
            var (steadyUs, steadyBytes) = MeasureFrames(() =>
            {
                Time.s_FrameCount++;
                Time.s_Time += 1.0 / 60.0;
                Time.s_FixedTime = Time.s_Time;
                Time.s_UnscaledTime += 1.0 / 60.0;
                Coroutines.Run(Coroutines.Phase.FixedUpdate);
                Coroutines.Run(Coroutines.Phase.Update);
                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                Invokes.Run();
            });

            // Add 100 nested coroutines (50 nested IEnumerator + 50 nested StartCoroutine) -> total 500 active coroutines.
            for (int i = 0; i < 50; i++)
                hosts[i % hostCount].StartCoroutine(hosts[i % hostCount].NestedOuterLoop());
            for (int i = 0; i < 50; i++)
                hosts[(50 + i) % hostCount].StartCoroutine(hosts[(50 + i) % hostCount].StartCoroutineNestedOuterLoop());

            // Also prepare 20 churn slots
            for (int i = 0; i < 20; i++)
                churnCoros[i] = hosts[i].StartCoroutine(hosts[i].YieldNullLoop());

            int churnStep = 0;
            var (fullChurnUs, fullChurnBytes) = MeasureFrames(() =>
            {
                Time.s_FrameCount++;
                Time.s_Time += 1.0 / 60.0;
                Time.s_FixedTime = Time.s_Time;
                Time.s_UnscaledTime += 1.0 / 60.0;

                // Churn 10 coroutines and 10 invokes per frame
                int baseIdx = (churnStep * 10) % 20;
                for (int k = 0; k < 10; k++)
                {
                    int idx = (baseIdx + k) % 20;
                    var h = hosts[idx];
                    if (churnCoros[idx] != null)
                        h.StopCoroutine(churnCoros[idx]);
                    churnCoros[idx] = h.StartCoroutine(h.YieldNullLoop());

                    h.CancelInvoke("OnInvokeTick");
                    h.InvokeRepeating("OnInvokeTick", 0.02f, 0.05f);
                }
                churnStep++;

                Coroutines.Run(Coroutines.Phase.FixedUpdate);
                Coroutines.Run(Coroutines.Phase.Update);
                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                Invokes.Run();
            }, warmup: 32, framesPerSample: 32, samples: 11);

            m_Output.WriteLine($"[BENCH B - Coroutines/Invokes] Steady(400c+200i): {steadyUs:F2} us/f, {steadyBytes:F1} B/f | Full+Churn(500c+200i): {fullChurnUs:F2} us/f, {fullChurnBytes:F1} B/f");
            Assert.Equal(0.0, steadyBytes);

            int totalYield = 0, totalWait = 0, totalNested = 0, totalInvoke = 0;
            for (int i = 0; i < hostCount; i++)
            {
                totalYield += hosts[i].YieldNullTicks;
                totalWait += hosts[i].WaitSecondsTicks;
                totalNested += hosts[i].NestedTicks;
                totalInvoke += hosts[i].InvokeTicks;
            }
            Assert.True(totalYield > 0);
            Assert.True(totalWait > 0);
            Assert.True(totalNested > 0);
            Assert.True(totalInvoke > 0);

            for (int i = 0; i < hostCount; i++)
            {
                hosts[i].StopAllCoroutines();
                hosts[i].CancelInvoke();
            }
        }

        [Fact]
        public void Benchmark_C_AudioPlaybackAndSync_64Sources_SteadyAndPlayOneShotBursts()
        {
            AudioSystem.ResetForTests();
            var backend = new VirtualAudioBackend();
            AudioBackend.Use(backend);

            Time.s_FrameCount = 1;
            Time.s_Time = 0.0;
            Time.s_FrameDeltaTime = 1.0 / 60.0;
            Time.s_RealDeltaTime = 1.0 / 60.0;

            var listenerGo = Own(new GameObject("AudioBenchListener"));
            listenerGo.AddComponent<AudioListener>();

            var loopClip = Own(AudioClip.Create("BenchLoop", 48000, 1, 48000, false));
            var sfxClip = Own(AudioClip.Create("BenchSfx", 12000, 1, 48000, false));

            const int sourceCount = 64;
            var sources = new AudioSource[sourceCount];
            var transforms = new Transform[sourceCount];
            for (int i = 0; i < sourceCount; i++)
            {
                var go = Own(new GameObject("AudioSrc_" + i));
                transforms[i] = go.transform;
                transforms[i].position = new Vector3((i - 32) * 0.5f, 0f, 3f + (i % 8));
                var src = go.AddComponent<AudioSource>();
                src.clip = loopClip;
                src.loop = true;
                src.spatialBlend = 1.0f;
                src.volume = 0.7f;
                src.pitch = 1.0f;
                src.Play();
                sources[i] = src;
            }

            AudioSystem.AdvanceClock();
            AudioSystem.Update();

            // 1. Steady-state 64 active moving 3D sources + per-frame volume/pitch sync.
            int frameIdx = 0;
            var (steadyUs, steadyBytes) = MeasureFrames(() =>
            {
                frameIdx++;
                float phase = (frameIdx & 63) * 0.015f;
                for (int i = 0; i < sourceCount; i++)
                {
                    transforms[i].position = new Vector3((i - 32) * 0.5f + phase, 0f, 3f + (i % 8));
                    sources[i].volume = 0.6f + 0.1f * ((frameIdx + i) & 3);
                    sources[i].pitch = 0.95f + 0.02f * ((frameIdx + i) & 3);
                }
                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            });

            // 2. Burst: 64 active moving 3D sources + 16 PlayOneShot calls per frame.
            int burstIdx = 0;
            var (burstUs, burstBytes) = MeasureFrames(() =>
            {
                burstIdx++;
                float phase = (burstIdx & 63) * 0.015f;
                for (int i = 0; i < sourceCount; i++)
                {
                    transforms[i].position = new Vector3((i - 32) * 0.5f + phase, 0f, 3f + (i % 8));
                    sources[i].volume = 0.6f + 0.1f * ((burstIdx + i) & 3);
                    sources[i].pitch = 0.95f + 0.02f * ((burstIdx + i) & 3);
                }
                int start = (burstIdx * 16) & 63;
                for (int k = 0; k < 16; k++)
                    sources[(start + k) & 63].PlayOneShot(sfxClip, 0.8f);

                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            });

            m_Output.WriteLine($"[BENCH C - Audio 64 Sources] Steady3DSync: {steadyUs:F2} us/f, {steadyBytes:F1} B/f | Burst+16OneShots: {burstUs:F2} us/f, {burstBytes:F1} B/f");
            Assert.Equal(0.0, steadyBytes);
            Assert.Equal(0.0, burstBytes);
            Assert.True(sources[0].isPlaying);
        }

        // ------------------------------------------------------------------ Semantic Edge-Case Regression Tests

        sealed class ReentrantCoroHost : MonoBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public Coroutine Target;

            public IEnumerator TargetLoop()
            {
                for (int i = 0; i < 5; i++)
                {
                    Log.Add("target:" + i);
                    yield return null;
                }
            }

            public IEnumerator Controller()
            {
                Log.Add("ctrl:start");
                yield return null;
                Log.Add("ctrl:stop_target_and_spawn");
                StopCoroutine(Target);
                StartCoroutine(Spawned());
                yield return null;
                Log.Add("ctrl:end");
            }

            IEnumerator Spawned()
            {
                Log.Add("spawned:0");
                yield return null;
                Log.Add("spawned:1");
            }
        }

        [Fact]
        public void ReentrantCoroutineStartAndStopInsideCoroutinePreservesOrderAndStopsTarget()
        {
            int frame = Time.s_FrameCount = 500;
            var go = Own(new GameObject("reentrant_coro"));
            var host = go.AddComponent<ReentrantCoroHost>();

            var ctrl = host.StartCoroutine(host.Controller());
            host.Target = host.StartCoroutine(host.TargetLoop());
            Assert.NotNull(ctrl);
            Assert.NotNull(host.Target);
            Assert.Equal(new[] { "ctrl:start", "target:0" }, host.Log);

            // Frame +1: Controller runs first, stops Target before Target resumes, and starts Spawned immediately.
            host.Log.Clear();
            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "ctrl:stop_target_and_spawn", "spawned:0" }, host.Log);

            // Frame +2: Spawned yielded and waited before Controller returned from MoveNext, so Spawned resumes first; Target never runs again.
            host.Log.Clear();
            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "spawned:1", "ctrl:end" }, host.Log);

            // Frame +3: Nothing left running.
            host.Log.Clear();
            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Empty(host.Log);
        }

        [DefaultExecutionOrder(-50)]
        sealed class OrderedA : MonoBehaviour
        {
            public List<string> Log;
            public Action OnUpdate;
            void Update() { Log.Add("A:" + name); OnUpdate?.Invoke(); }
        }

        sealed class OrderedB : MonoBehaviour
        {
            public List<string> Log;
            public Action OnUpdate;
            void Update() { Log.Add("B:" + name); OnUpdate?.Invoke(); }
        }

        [DefaultExecutionOrder(50)]
        sealed class OrderedC : MonoBehaviour
        {
            public List<string> Log;
            void Update() => Log.Add("C:" + name);
        }

        [Fact]
        public void DefaultExecutionOrderAndMidUpdateDestroySkipDestroyedAndPreserveOrder()
        {
            var log = new List<string>();
            var goC = Own(new GameObject("c1"));
            var c1 = goC.AddComponent<OrderedC>(); c1.Log = log;
            var goB1 = Own(new GameObject("b1"));
            var b1 = goB1.AddComponent<OrderedB>(); b1.Log = log;
            var goB2 = Own(new GameObject("b2"));
            var b2 = goB2.AddComponent<OrderedB>(); b2.Log = log;
            var goA = Own(new GameObject("a1"));
            var a1 = goA.AddComponent<OrderedA>(); a1.Log = log;

            // Destroy b2 during a1's Update and add a new C mid-Update.
            GameObject lateAddedGo = null;
            a1.OnUpdate = () =>
            {
                Object.DestroyImmediate(goB2);
                lateAddedGo = Own(new GameObject("c_new"));
                var cNew = lateAddedGo.AddComponent<OrderedC>();
                cNew.Log = log;
            };

            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            // b2 was destroyed mid-Update and must NOT run; c_new was added mid-Update and runs next frame.
            Assert.Equal(new[] { "A:a1", "B:b1", "C:c1" }, log);

            // Next frame: c_new runs in +50 bucket after c1.
            a1.OnUpdate = null;
            log.Clear();
            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            Assert.Equal(new[] { "A:a1", "B:b1", "C:c1", "C:c_new" }, log);
        }

        [Fact]
        public void PlayOneShotOverlappingVoicesCoexistAndAdvance()
        {
            AudioSystem.ResetForTests();
            var backend = new VirtualAudioBackend();
            AudioBackend.Use(backend);
            Time.s_FrameDeltaTime = 1.0 / 60.0;
            Time.s_RealDeltaTime = 1.0 / 60.0;

            var go = Own(new GameObject("OneShotSource"));
            go.AddComponent<AudioListener>();
            var src = go.AddComponent<AudioSource>();
            var clipA = Own(AudioClip.Create("ShotA", 24000, 1, 48000, false));
            var clipB = Own(AudioClip.Create("ShotB", 48000, 1, 48000, false));

            src.PlayOneShot(clipA, 0.5f);
            src.PlayOneShot(clipB, 1.0f);
            src.PlayOneShot(clipA, 0.25f);
            AudioSystem.AdvanceClock();
            AudioSystem.Update();
            Assert.True(src.isPlaying);

            // Advance 0.6s: clipA (0.5s) one-shots finish, clipB (1.0s) still plays.
            for (int i = 0; i < 36; i++)
            {
                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            }
            Assert.True(src.isPlaying);

            // Advance another 0.6s: clipB also finishes -> source stops playing.
            for (int i = 0; i < 36; i++)
            {
                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            }
            Assert.False(src.isPlaying);
        }

        [Fact]
        public void DomainReloadResetsPoolsAndAllowsCleanRestart()
        {
            var go = Own(new GameObject("DomainReloadHost"));
            var host = go.AddComponent<BenchCoroInvokeHost>();
            host.StartCoroutine(host.YieldNullLoop());
            host.InvokeRepeating("OnInvokeTick", 0.01f, 0.05f);
            Time.s_FrameCount++;
            Time.s_Time += 0.05;
            Coroutines.Run(Coroutines.Phase.Update);
            Invokes.Run();

            // Simulate domain reload cleanup for a collectible context + audio domain clear.
            var dummyAlc = new AssemblyLoadContext("DomainReloadPoolTest", isCollectible: true);
            try
            {
                Lifecycle.RemoveDomainBehaviours(dummyAlc);
                Coroutines.ClearDomainState(dummyAlc);
                AudioSystem.ClearDomainState();
            }
            finally
            {
                dummyAlc.Unload();
            }

            // Host (in default ALC) still functions normally after domain reload cleanup of another ALC.
            int beforeTicks = host.YieldNullTicks;
            Time.s_FrameCount++;
            Time.s_Time += 0.05;
            Coroutines.Run(Coroutines.Phase.Update);
            Invokes.Run();
            Assert.True(host.YieldNullTicks > beforeTicks);

            host.StopAllCoroutines();
            host.CancelInvoke();
        }

        sealed class CompactionShifterBehaviour : MonoBehaviour
        {
            public Action OnStart;
            public int UpdateCalls;
            void Start() => OnStart?.Invoke();
            void Update() => UpdateCalls++;
        }

        sealed class OtherUpdateBehaviour : MonoBehaviour
        {
            public int UpdateCalls;
            void Update() => UpdateCalls++;
        }

        [Fact]
        public void StartTriggeredListCompactionMidUpdateInvokesOriginalDelegate()
        {
            // Place a removable entry before the delayed-start behaviour, then trigger RemoveDomainBehaviours
            // (which compacts m_Items in-place and shifts subsequent entries left) inside Start().
            var goOther = Own(new GameObject("other_before"));
            var other = goOther.AddComponent<OtherUpdateBehaviour>();
            var goTarget = Own(new GameObject("delayed_start_target"));
            var target = goTarget.AddComponent<CompactionShifterBehaviour>();
            var goAfter = Own(new GameObject("other_after"));
            var after = goAfter.AddComponent<OtherUpdateBehaviour>();

            // Start other & after first, then disable target so it enters m_Items without DidStart,
            // then mark other removed so RemoveDomainBehaviours compacts m_Items in-place during target.Start().
            target.enabled = false;
            Lifecycle.RunPendingStarts();
            other.enabled = false;
            target.enabled = true;

            var dummyAlc = new AssemblyLoadContext("CompactionShiftTest", isCollectible: true);
            target.OnStart = () => Lifecycle.RemoveDomainBehaviours(dummyAlc);
            try
            {
                // Must invoke target.Update (not after.Update with target as receiver / InvalidCastException).
                Lifecycle.RunUpdate();
                Assert.Equal(1, target.UpdateCalls);
                Assert.Equal(0, other.UpdateCalls);
            }
            finally
            {
                dummyAlc.Unload();
            }
        }

        sealed class WaiterPoolHost : MonoBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public IEnumerator ChildCoroutine()
            {
                Log.Add("child:start");
                yield return null;
                Log.Add("child:end");
            }
            public IEnumerator WaitForYield(object yieldTarget, string tag)
            {
                Log.Add(tag + ":wait");
                yield return yieldTarget;
                Log.Add(tag + ":resumed");
            }
            public IEnumerator BusyLoop()
            {
                while (true) yield return null;
            }
        }

        [Fact]
        public void StoppingAwaitingCoroutineAndRecyclingPoolSlotClearsWaiterOnCoroutineAndAsyncOp()
        {
            int frame = Time.s_FrameCount = 900;
            var go = Own(new GameObject("waiter_pool_host"));
            var host = go.AddComponent<WaiterPoolHost>();

            // 1. CoroutineState waiter reuse check
            var child = host.StartCoroutine(host.ChildCoroutine());
            var waiterA = host.StartCoroutine(host.WaitForYield(child, "A"));
            host.StopCoroutine(waiterA);
            // Rent waiterA's recycled CoroutineState into a new live coroutine C.
            var recyclerC = host.StartCoroutine(host.BusyLoop());
            Assert.NotNull(recyclerC);
            // Start D waiting on child; D must become child's immediate waiter and resume on the
            // exact frame child completes (not delayed a frame by stale recycled Waiter C).
            host.StartCoroutine(host.WaitForYield(child, "D"));

            host.Log.Clear();
            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "child:end", "D:resumed" }, host.Log);

            // 2. AsyncOperation waiter reuse check
            var op = AsyncOperation.BindState(new AsyncOperation(), new AsyncOperationState());
            var opWaiterA = host.StartCoroutine(host.WaitForYield(op, "opA"));
            host.StopCoroutine(opWaiterA);
            var opRecyclerC = host.StartCoroutine(host.BusyLoop());
            Assert.NotNull(opRecyclerC);
            host.StartCoroutine(host.WaitForYield(op, "opD"));

            host.Log.Clear();
            op.Complete();
            // Immediate resume on completion (before next Update).
            Assert.Equal(new[] { "opD:resumed" }, host.Log);

            host.StopAllCoroutines();
        }

        class UnsealedBaseResult { }

        sealed class DerivedEnumeratorResult : UnsealedBaseResult, IEnumerator
        {
            readonly List<string> m_Log;
            int m_State;
            public DerivedEnumeratorResult(List<string> log) => m_Log = log;
            public object Current => null;
            public bool MoveNext()
            {
                if (m_State == 0)
                {
                    m_State = 1;
                    m_Log.Add("derived_enum:step0");
                    return true;
                }
                if (m_State == 1)
                {
                    m_State = 2;
                    m_Log.Add("derived_enum:step1");
                    return false;
                }
                return false;
            }
            public void Reset() => m_State = 0;
        }

        sealed class InvokeEdgeHost : MonoBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public int SpanCalls;

            ReadOnlySpan<int> ReturnRefStruct()
            {
                SpanCalls++;
                return ReadOnlySpan<int>.Empty;
            }

            UnsealedBaseResult ReturnUnsealedEnumerator()
            {
                Log.Add("invoke_method");
                return new DerivedEnumeratorResult(Log);
            }
        }

        [Fact]
        public void InvokeSupportsRefStructReturnFallbackAndUnsealedEnumeratorReturnTypes()
        {
            Time.s_FrameCount = 1000;
            Time.s_Time = 10.0;
            Time.s_FixedTime = 10.0;
            var go = Own(new GameObject("invoke_edge_host"));
            var host = go.AddComponent<InvokeEdgeHost>();

            // 1. Unsealed base return type that actually returns an IEnumerator must not be compiled
            // as a discarding Action; it must fall back and start the returned IEnumerator as a coroutine.
            host.Invoke("ReturnUnsealedEnumerator", 0.01f);
            Time.s_Time = 10.05;
            Time.s_FixedTime = 10.05;
            Invokes.Run();
            Assert.Equal(new[] { "invoke_method", "derived_enum:step0" }, host.Log);

            Time.s_FrameCount++;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "invoke_method", "derived_enum:step0", "derived_enum:step1" }, host.Log);

            // 2. Ref-struct return method must NOT throw during Invoke() scheduling/invoker compilation;
            // it must schedule normally and fall back to Messaging.TryCall on execution.
            host.Invoke("ReturnRefStruct", 0.01f);
            Assert.True(host.IsInvoking("ReturnRefStruct"));
            Time.s_Time = 10.10;
            Time.s_FixedTime = 10.10;
            Assert.Throws<NotSupportedException>(() => Invokes.Run());
        }

        sealed class SelfStopCoroutineHost : MonoBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public SelfStopCoroutineHost Companion;

            public IEnumerator Inner(string label)
            {
                Log.Add(label + ":start");
                yield return null;
                Log.Add(label + ":end");
            }

            public IEnumerator SelfStopThenStartAndBreak()
            {
                Log.Add("outerBreak:start");
                StopAllCoroutines();
                StartCoroutine(Inner("innerA"));
                yield break;
            }

            public IEnumerator SelfStopThenStartAndYield()
            {
                Log.Add("outerYield:start");
                StopAllCoroutines();
                StartCoroutine(Inner("innerB"));
                yield return null;
                Log.Add("outerYield:should_not_run");
            }

            public IEnumerator SelfDeactivateAndYield()
            {
                Log.Add("outerDeactivate:start");
                gameObject.SetActive(false);
                yield return null;
                Log.Add("outerDeactivate:should_not_run");
            }

            void OnDisable()
            {
                if (Companion != null)
                    Companion.StartCoroutine(Companion.Inner("innerC"));
            }
        }

        [Fact]
        public void CoroutineSelfStopAndRestartOutsideRunDoesNotRecycleActiveState()
        {
            var byPtrField = typeof(Coroutines).GetField("s_ByPtr", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            Assert.NotNull(byPtrField);
            var byPtr = (System.Collections.IDictionary)byPtrField.GetValue(null);

            int frame = 1100;
            Time.s_FrameCount = frame;
            Time.s_Time = 20.0;

            var go = Own(new GameObject("self_stop_coro_host"));
            var host = go.AddComponent<SelfStopCoroutineHost>();

            int handlesBefore = byPtr.Count;

            // Case 1: self-stop + StartCoroutine(Inner) + yield break from s_RunDepth == 0.
            var handleBreak = host.StartCoroutine(host.SelfStopThenStartAndBreak());
            Assert.Null(handleBreak);
            Assert.Equal(new[] { "outerBreak:start", "innerA:start" }, host.Log);

            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "outerBreak:start", "innerA:start", "innerA:end" }, host.Log);
            Assert.Equal(handlesBefore, byPtr.Count);

            // Case 2: self-stop + StartCoroutine(Inner) + yield return null from s_RunDepth == 0.
            host.Log.Clear();
            var handleYield = host.StartCoroutine(host.SelfStopThenStartAndYield());
            Assert.Null(handleYield);
            Assert.Equal(new[] { "outerYield:start", "innerB:start" }, host.Log);

            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "outerYield:start", "innerB:start", "innerB:end" }, host.Log);
            Assert.Equal(handlesBefore, byPtr.Count);

            // Case 3: self-deactivation triggers OnDisable on active companion which starts Inner.
            var companionGo = Own(new GameObject("self_stop_coro_companion"));
            var companion = companionGo.AddComponent<SelfStopCoroutineHost>();
            host.Companion = companion;
            host.Log.Clear();
            var handleDeactivate = host.StartCoroutine(host.SelfDeactivateAndYield());
            Assert.Null(handleDeactivate);
            Assert.Equal(new[] { "outerDeactivate:start" }, host.Log);
            Assert.Equal(new[] { "innerC:start" }, companion.Log);

            Time.s_FrameCount = ++frame;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "outerDeactivate:start" }, host.Log);
            Assert.Equal(new[] { "innerC:start", "innerC:end" }, companion.Log);
            Assert.Equal(handlesBefore, byPtr.Count);
        }

        sealed class UnmeasuredInvokeRescheduleHost : MonoBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public int RepeatHits;

            void CancelAndScheduleOneShot()
            {
                Log.Add("first_oneshot");
                CancelInvoke();
                Invoke(nameof(NextOneShot), 0.01f);
            }

            void NextOneShot()
            {
                Log.Add("next_oneshot");
            }

            void CancelAndScheduleRepeating()
            {
                Log.Add("first_repeat");
                CancelInvoke();
                InvokeRepeating(nameof(NextRepeating), 0.01f, 0.05f);
            }

            void NextRepeating()
            {
                RepeatHits++;
                Log.Add($"next_repeat:{RepeatHits}");
            }
        }

        [Fact]
        public void InvokeSelfCancelAndRescheduleOnUnmeasuredReleaseDoesNotRecycleExecutingEntry()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.InvokeTimingMeasured);

            Time.s_FrameCount = 1200;
            Time.s_Time = 30.0;
            Time.s_FixedTime = 30.0;

            var go = Own(new GameObject("unmeasured_invoke_host"));
            var host = go.AddComponent<UnmeasuredInvokeRescheduleHost>();

            // Case 1: CancelInvoke + one-shot Invoke inside callback must not cancel the new one-shot.
            host.Invoke("CancelAndScheduleOneShot", 0.01f);
            Time.s_Time = 30.02;
            Time.s_FixedTime = 30.02;
            Invokes.Run();
            Assert.Equal(new[] { "first_oneshot" }, host.Log);
            Assert.True(host.IsInvoking("NextOneShot"));

            Time.s_Time = 30.04;
            Time.s_FixedTime = 30.04;
            Invokes.Run();
            Assert.Equal(new[] { "first_oneshot", "next_oneshot" }, host.Log);
            Assert.False(host.IsInvoking("NextOneShot"));

            // Case 2: CancelInvoke + InvokeRepeating inside callback must fire once per interval (no double-fire).
            host.Log.Clear();
            host.RepeatHits = 0;
            host.Invoke("CancelAndScheduleRepeating", 0.01f);

            Time.s_Time = 30.06;
            Time.s_FixedTime = 30.06;
            Invokes.Run();
            Assert.Equal(new[] { "first_repeat" }, host.Log);
            Assert.True(host.IsInvoking("NextRepeating"));

            Time.s_Time = 30.08;
            Time.s_FixedTime = 30.08;
            Invokes.Run();
            Assert.Equal(1, host.RepeatHits);

            Time.s_Time = 30.13;
            Time.s_FixedTime = 30.13;
            Invokes.Run();
            Assert.Equal(2, host.RepeatHits);

            Time.s_Time = 30.18;
            Time.s_FixedTime = 30.18;
            Invokes.Run();
            Assert.Equal(3, host.RepeatHits);

            host.CancelInvoke();
        }
    }
}
