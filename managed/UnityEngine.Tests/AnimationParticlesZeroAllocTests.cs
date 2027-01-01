using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using Unbound.Runtime;
using Unbound.Runtime.Playables;
using UnityEditor.Animations;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Deterministic allocation and timing benchmarks plus Unity 6000.0.71f1 parity and invalidation
    /// controls covering Animation, Playables, and ParticleSystem managed hotpaths.
    /// </summary>
    [Collection("Frames")]
    public sealed class AnimationParticlesZeroAllocTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;
        readonly float m_SavedDelta;
        readonly float m_SavedUnscaledDelta;
        readonly int m_SavedFrameCount;

        public AnimationParticlesZeroAllocTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedVersion = ProjectInfo.UnityVersion;
            m_SavedDelta = Time.s_DeltaTime;
            m_SavedUnscaledDelta = Time.s_UnscaledDeltaTime;
            m_SavedFrameCount = Time.s_FrameCount;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            Time.s_DeltaTime = 1f / 60f;
            Time.s_UnscaledDeltaTime = 1f / 60f;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i], true);
            m_Owned.Clear();
            ProjectInfo.UnityVersion = m_SavedVersion;
            Time.s_DeltaTime = m_SavedDelta;
            Time.s_UnscaledDeltaTime = m_SavedUnscaledDelta;
            Time.s_FrameCount = m_SavedFrameCount;
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static double TicksToMs(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;

        sealed class BenchEventReceiver : MonoBehaviour
        {
            internal int PingCount;
            internal float FloatSum;
            internal int IntSum;
            internal int StringHits;

            public void OnPing() => PingCount++;
            public void OnFloat(float v) => FloatSum += v;
            public void OnInt(int v) => IntSum += v;
            public void OnTag(string s) { if (s != null) StringHits++; }
        }

        enum SampleIntEnum { Zero = 0, Two = 2, Five = 5 }
        enum SampleByteEnum : byte { None = 0, Alpha = 3, Beta = 7 }
        enum SampleSByteEnum : sbyte { Neg = -2, Pos = 4 }
        enum SampleShortEnum : short { Neg = -12, Pos = 12 }
        enum SampleUShortEnum : ushort { Low = 1, High = 500 }
        enum SampleUIntEnum : uint { One = 1, Max = uint.MaxValue }
        enum SampleLongEnum : long { Neg = -3, Big = 99 }
        enum SampleULongEnum : ulong { Two = 2, NegBits = unchecked((ulong)-1L) }

        abstract class BaseEventReceiver : MonoBehaviour
        {
            internal int BaseHits;
            internal int VirtualHits;

            public void OnBaseMethod(int v) => BaseHits += v;
            public virtual void OnVirtualMethod(int v) => VirtualHits += v;
        }

        sealed class EdgeCaseEventReceiver : BaseEventReceiver
        {
            internal int PrivateHits;
            internal int ObjectCoroutineStarts;
            internal bool ReceivedRealNullForClip;
            internal bool ReceivedRealNullForObject;
            internal SampleSByteEnum LastSByte;
            internal SampleShortEnum LastShort;
            internal SampleUShortEnum LastUShort;
            internal SampleUIntEnum LastUInt;
            internal SampleLongEnum LastLong;
            internal SampleULongEnum LastULong;

            void OnPrivateMethod(int v) => PrivateHits += v;

            public override void OnVirtualMethod(int v) => VirtualHits += v * 10;

            public object OnObjectCoroutine()
            {
                return RunObjectCoroutine();
            }

            IEnumerator RunObjectCoroutine()
            {
                ObjectCoroutineStarts++;
                yield return null;
            }

            public void OnDestroyedClip(AnimationClip clip) => ReceivedRealNullForClip = ReferenceEquals(clip, null);
            public void OnDestroyedObject(object obj) => ReceivedRealNullForObject = ReferenceEquals(obj, null);

            public void OnSByte(SampleSByteEnum e) => LastSByte = e;
            public void OnShort(SampleShortEnum e) => LastShort = e;
            public void OnUShort(SampleUShortEnum e) => LastUShort = e;
            public void OnUInt(SampleUIntEnum e) => LastUInt = e;
            public void OnLong(SampleLongEnum e) => LastLong = e;
            public void OnULong(SampleULongEnum e) => LastULong = e;
        }

        sealed class ReentrantGraphEventReceiver : MonoBehaviour
        {
            internal PlayableGraph Graph;
            internal AnimatorControllerPlayable ControllerPlayable;
            internal int FirstHits;
            internal int SecondHits;
            internal bool DidReenter;

            public void OnFirst()
            {
                FirstHits++;
                if (!DidReenter)
                {
                    DidReenter = true;
                    // Re-entrantly advance states multiple times via Graph.Evaluate while outer
                    // FireEvents is still iterating `contributions` (whose next entry is StateB).
                    // Without m_ActiveDispatchDepth, RecycleRetiredRuns() would null StateB's run.Def.
                    ControllerPlayable.Play("StateC", 0, 0f);
                    Graph.Evaluate(0.05f);
                    ControllerPlayable.Play("StateA", 0, 0.5f);
                    Graph.Evaluate(0.05f);
                    ControllerPlayable.Play("StateC", 0, 0f);
                    Graph.Evaluate(0.05f);
                }
            }

            public void OnSecond() => SecondHits++;
        }

        sealed class PauseTrackingBehaviour : PlayableBehaviour
        {
            internal int PauseCount;
            internal int PlayCount;
            public override void OnBehaviourPlay(Playable playable, FrameData info) => PlayCount++;
            public override void OnBehaviourPause(Playable playable, FrameData info) => PauseCount++;
        }

        sealed class FullEventReceiver : MonoBehaviour
        {
            internal readonly List<string> Log = new List<string>();
            internal int VoidHits;
            internal float LastFloat;
            internal int LastInt;
            internal string LastString;
            internal SampleIntEnum LastIntEnum;
            internal SampleByteEnum LastByteEnum;
            internal Object LastObject;
            internal AnimationClip LastClipObject;
            internal object LastBoxed;
            internal AnimationEvent LastEvent;
            internal int CoroutineStarts;
            internal bool RecordLog = true;

            public void OnVoid()
            {
                VoidHits++;
                if (RecordLog) Log.Add("void");
            }

            public void OnFloat(float v)
            {
                LastFloat = v;
                if (RecordLog) Log.Add($"float:{v:F2}");
            }

            public void OnInt(int v)
            {
                LastInt = v;
                if (RecordLog) Log.Add($"int:{v}");
            }

            public void OnString(string s)
            {
                LastString = s;
                if (RecordLog) Log.Add($"str:{s}");
            }

            public void OnIntEnum(SampleIntEnum e)
            {
                LastIntEnum = e;
                if (RecordLog) Log.Add($"ienum:{e}");
            }

            public void OnByteEnum(SampleByteEnum e)
            {
                LastByteEnum = e;
                if (RecordLog) Log.Add($"benum:{e}");
            }

            public void OnUnityObj(Object o)
            {
                LastObject = o;
                if (RecordLog) Log.Add($"uobj:{(o != null ? o.name : "null")}");
            }

            public void OnClipObj(AnimationClip c)
            {
                LastClipObject = c;
                if (RecordLog) Log.Add($"clip:{(c != null ? c.name : "null")}");
            }

            public void OnBoxedObj(object o)
            {
                LastBoxed = o;
                if (RecordLog) Log.Add($"obj:{(o != null ? o.GetType().Name : "null")}");
            }

            public void OnFullEvent(AnimationEvent e)
            {
                LastEvent = e;
                if (RecordLog) Log.Add($"evt:{e.stringParameter}:{e.intParameter}:{e.floatParameter:F2}");
            }

            public IEnumerator OnCoroutine()
            {
                CoroutineStarts++;
                if (RecordLog) Log.Add("coro");
                yield return null;
            }

            public void OnThrow()
            {
                throw new InvalidOperationException("expected event test exception");
            }
        }

        sealed class SecondaryEventReceiver : MonoBehaviour
        {
            internal int Hits;
            public void OnThrow() => Hits++;
        }

        sealed class RecordingStateBehaviour : StateMachineBehaviour
        {
            internal List<string> Events;
            public string Label;

            public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
            {
                Events?.Add($"enter:{Label}:{stateInfo.shortNameHash}");
            }

            public override void OnStateUpdate(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
            {
                Events?.Add($"update:{Label}");
            }

            public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
            {
                Events?.Add($"exit:{Label}:{stateInfo.shortNameHash}");
            }
        }

        sealed class TestNotification : INotification
        {
            public PropertyName id => new PropertyName("test-notify");
            internal int Payload;
        }

        sealed class TestNotificationReceiver : INotificationReceiver
        {
            internal int Count;
            internal int PayloadSum;
            internal object LastContext;

            public void OnNotify(Playable origin, INotification notification, object context)
            {
                Count++;
                if (notification is TestNotification tn) PayloadSum += tn.Payload;
                LastContext = context;
            }
        }

        sealed class CountingPlayableBehaviour : PlayableBehaviour
        {
            internal int PrepareCount;
            internal int ProcessCount;
            public override void PrepareFrame(Playable playable, FrameData info) => PrepareCount++;
            public override void ProcessFrame(Playable playable, FrameData info, object playerData) => ProcessCount++;
        }

        sealed class ReentrantStopCallback : MonoBehaviour
        {
            internal ParticleSystem Target;
            internal ParticleSystem ChildToClear;
            internal int StopCallbacks;
            internal bool ReemitOnStop;

            public void OnParticleSystemStopped()
            {
                StopCallbacks++;
                if (ReemitOnStop && Target != null)
                {
                    ReemitOnStop = false;
                    Target.Play(false);
                    Target.Emit(5);
                    if (ChildToClear != null) ChildToClear.Clear(false);
                }
            }
        }

        static AnimationCurve MakeWaveCurve(float offset, float amp, float phase)
        {
            var keys = new Keyframe[5];
            for (int k = 0; k < 5; k++)
            {
                float t = k * 0.25f;
                float a = t * MathF.PI * 2f + phase;
                keys[k] = new Keyframe(t, offset + MathF.Sin(a) * amp,
                    MathF.Cos(a) * amp * MathF.PI * 2f,
                    MathF.Cos(a) * amp * MathF.PI * 2f);
            }
            return new AnimationCurve(keys);
        }

        AnimationClip BuildRigClip(string name, int boneCount, float amp, float phase, bool withEvents)
        {
            var clip = Track(new AnimationClip { name = name, m_LoopTime = true });
            for (int b = 0; b < boneCount; b++)
            {
                string path = b == 0 ? "Bone_00" : $"Bone_00/Bone_{b:D2}";
                float ph = phase + b * 0.41f;
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.x", MakeWaveCurve(0.1f * b, amp, ph));
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.y", MakeWaveCurve(0.2f, amp * 0.5f, ph + 0.5f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.x", MakeWaveCurve(0f, 0.15f, ph));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.y", MakeWaveCurve(0f, 0.12f, ph + 0.7f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.z", MakeWaveCurve(0f, 0.10f, ph + 1.3f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.w", MakeWaveCurve(0.98f, 0.02f, ph + 1.9f));
            }
            if (withEvents)
            {
                clip.AddEvent(new AnimationEvent { time = 0.2f, functionName = nameof(BenchEventReceiver.OnPing) });
                clip.AddEvent(new AnimationEvent { time = 0.45f, functionName = nameof(BenchEventReceiver.OnFloat), floatParameter = 1.25f });
                clip.AddEvent(new AnimationEvent { time = 0.7f, functionName = nameof(BenchEventReceiver.OnInt), intParameter = 3 });
                clip.AddEvent(new AnimationEvent { time = 0.9f, functionName = nameof(BenchEventReceiver.OnTag), stringParameter = "step" });
            }
            return clip;
        }

        static ParticleSystemRenderer.View BenchView()
        {
            var pos = new Vector3(0f, 5f, -15f);
            var rot = Quaternion.LookRotation((Vector3.zero - pos).normalized, Vector3.up);
            var w2c = Matrix4x4.TRS(pos, rot, new Vector3(1f, 1f, -1f)).inverse;
            var view = ParticleSystemRenderer.View.FromMatrix(w2c, pos, orthographic: false, null);
            view.TanHalfFov = Mathf.Tan(30f * Mathf.Deg2Rad);
            view.Aspect = 16f / 9f;
            view.Velocity = new Vector3(0.4f, 0f, 0.1f);
            return view;
        }

        // =========================================================================
        // Benchmark 1: 50 active Animators + transitions + events + ClipInfo + 10 culled
        // =========================================================================

        [Fact]
        public void Benchmark_Animators_50Active_TransitionsEventsClipInfo()
        {
            const int ActiveCount = 50;
            const int CulledCount = 10;
            const int BoneCount = 12;
            const int WarmupFrames = 90;
            const int MeasureFrames = 120;

            var idleClip = BuildRigClip("Idle", BoneCount, 0.04f, 0f, withEvents: true);
            var runClip = BuildRigClip("Run", BoneCount, 0.12f, 1.1f, withEvents: true);

            var ctrl = Track(new AnimatorController { name = "LocomotionCtrl" });
            ctrl.AddParameter("Move", AnimatorControllerParameterType.Bool);
            ctrl.AddLayer("Base");
            var sm = ctrl.layers[0].stateMachine;
            var idleState = sm.AddState("Idle");
            idleState.motion = idleClip;
            var runState = sm.AddState("Run");
            runState.motion = runClip;

            var tToRun = idleState.AddTransition(runState);
            tToRun.hasExitTime = false;
            tToRun.duration = 0.15f;
            tToRun.hasFixedDuration = true;
            tToRun.AddCondition(AnimatorConditionMode.If, 0f, "Move");

            var tToIdle = runState.AddTransition(idleState);
            tToIdle.hasExitTime = false;
            tToIdle.duration = 0.15f;
            tToIdle.hasFixedDuration = true;
            tToIdle.AddCondition(AnimatorConditionMode.IfNot, 0f, "Move");

            int moveHash = Animator.StringToHash("Move");
            int runHash = Animator.StringToHash("Run");
            int idleHash = Animator.StringToHash("Idle");

            var animators = new Animator[ActiveCount];
            var receivers = new BenchEventReceiver[ActiveCount];
            var clipInfoList = new List<AnimatorClipInfo>(4);

            for (int i = 0; i < ActiveCount + CulledCount; i++)
            {
                var root = Track(new GameObject($"Char_{i:D2}"));
                var b0 = new GameObject("Bone_00");
                b0.transform.SetParent(root.transform, false);
                for (int b = 1; b < BoneCount; b++)
                {
                    var child = new GameObject($"Bone_{b:D2}");
                    child.transform.SetParent(b0.transform, false);
                }
                var anim = root.AddComponent<Animator>();
                anim.runtimeAnimatorController = ctrl;
                if (i < ActiveCount)
                {
                    anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                    receivers[i] = root.AddComponent<BenchEventReceiver>();
                    animators[i] = anim;
                }
                else
                {
                    // No renderer -> completely culled after first tick.
                    anim.cullingMode = AnimatorCullingMode.CullCompletely;
                }
            }

            int totalInfoSum = 0;

            void StepFrame(int f)
            {
                Time.s_FrameCount++;
                // Trigger periodic parameter transitions and CrossFade calls across characters.
                if ((f % 20) == 0)
                {
                    bool move = ((f / 20) & 1) == 0;
                    for (int i = 0; i < 35; i++)
                        animators[i].SetBool(moveHash, move);
                    for (int i = 35; i < ActiveCount; i++)
                        animators[i].CrossFade(move ? runHash : idleHash, 0.12f, 0, 0f);
                }
                AnimationSystem.TickAnimators(false);
                AnimationPhases.DeliverMovement();
                AnimationPhases.WritePoses();
                int infoSum = 0;
                for (int i = 0; i < ActiveCount; i++)
                {
                    infoSum += animators[i].GetCurrentAnimatorClipInfoCount(0);
                    animators[i].GetCurrentAnimatorClipInfo(0, clipInfoList);
                    infoSum += clipInfoList.Count;
                }
                totalInfoSum += infoSum;
            }

            for (int f = 0; f < WarmupFrames; f++) StepFrame(f);

            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();

            long t0 = Stopwatch.GetTimestamp();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < MeasureFrames; f++) StepFrame(WarmupFrames + f);
            long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            long t1 = Stopwatch.GetTimestamp();

            int totalPings = 0;
            for (int i = 0; i < ActiveCount; i++) totalPings += receivers[i].PingCount;

            double msPerFrame = TicksToMs(t1 - t0) / MeasureFrames;
            double bPerFrame = (double)allocTotal / MeasureFrames;
            m_Output.WriteLine($"[BENCH Animators 50+10culled] {msPerFrame:F3} ms/f | Alloc={bPerFrame:F1} B/f (total {allocTotal} B) | pings={totalPings} info={totalInfoSum}");
            Assert.True(totalPings > 0);
            Assert.True(totalInfoSum > 0);
            Assert.Equal(0L, allocTotal);
        }

        // =========================================================================
        // Benchmark 2: 20 active PlayableGraphs (Clip + Mixer + AnimationOutput)
        // =========================================================================

        [Fact]
        public void Benchmark_PlayableGraphs_20Active_ClipMixer()
        {
            const int GraphCount = 20;
            const int BoneCount = 8;
            const int WarmupFrames = 90;
            const int MeasureFrames = 120;

            var clipA = BuildRigClip("ClipA", BoneCount, 0.05f, 0f, withEvents: true);
            var clipB = BuildRigClip("ClipB", BoneCount, 0.10f, 1.5f, withEvents: false);

            var graphs = new PlayableGraph[GraphCount];
            var mixers = new AnimationMixerPlayable[GraphCount];
            var receivers = new BenchEventReceiver[GraphCount];

            try
            {
                for (int i = 0; i < GraphCount; i++)
                {
                    var root = Track(new GameObject($"PlayableChar_{i:D2}"));
                    var b0 = new GameObject("Bone_00");
                    b0.transform.SetParent(root.transform, false);
                    for (int b = 1; b < BoneCount; b++)
                    {
                        var child = new GameObject($"Bone_{b:D2}");
                        child.transform.SetParent(b0.transform, false);
                    }
                    var anim = root.AddComponent<Animator>();
                    anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                    receivers[i] = root.AddComponent<BenchEventReceiver>();

                    var g = PlayableGraph.Create($"Graph_{i:D2}");
                    g.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                    var mixer = AnimationMixerPlayable.Create(g, 2);
                    var pA = AnimationClipPlayable.Create(g, clipA);
                    var pB = AnimationClipPlayable.Create(g, clipB);
                    pA.SetApplyFootIK(false);
                    pB.SetApplyFootIK(false);
                    mixer.ConnectInput(0, pA, 0, 0.6f);
                    mixer.ConnectInput(1, pB, 0, 0.4f);
                    var output = AnimationPlayableOutput.Create(g, "Anim", anim);
                    output.SetSourcePlayable(mixer);
                    g.Play();

                    graphs[i] = g;
                    mixers[i] = mixer;
                }

                void StepFrame(int f)
                {
                    Time.s_FrameCount++;
                    float w = 0.5f + 0.4f * MathF.Sin(f * 0.1f);
                    for (int i = 0; i < GraphCount; i++)
                    {
                        mixers[i].SetInputWeight(0, w);
                        mixers[i].SetInputWeight(1, 1f - w);
                    }
                    PlayableGraphData.UpdateAll();
                    PlayableGraphData.ProcessOtherOutputs();
                    AnimationTestLoop.Tick();
                    PlayableGraphData.DeliverAllNotifications();
                    PlayableGraphData.LateUpdate();
                }

                for (int f = 0; f < WarmupFrames; f++) StepFrame(f);

                GC.Collect();
                GC.WaitForPendingFinalizers();
                EmptyAllocationContext();

                long t0 = Stopwatch.GetTimestamp();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                for (int f = 0; f < MeasureFrames; f++) StepFrame(WarmupFrames + f);
                long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
                long t1 = Stopwatch.GetTimestamp();

                int totalPings = 0;
                for (int i = 0; i < GraphCount; i++) totalPings += receivers[i].PingCount;

                double msPerFrame = TicksToMs(t1 - t0) / MeasureFrames;
                double bPerFrame = (double)allocTotal / MeasureFrames;
                m_Output.WriteLine($"[BENCH Playables 20xClipMixer] {msPerFrame:F3} ms/f | Alloc={bPerFrame:F1} B/f (total {allocTotal} B) | pings={totalPings}");
                Assert.True(totalPings > 0);
                Assert.Equal(0L, allocTotal);
            }
            finally
            {
                for (int i = 0; i < GraphCount; i++)
                    if (graphs[i].IsValid()) graphs[i].Destroy();
                PlayableGraphData.FlushDestroyed();
            }
        }

        // =========================================================================
        // Benchmark 3: 30 active ParticleSystems (Billboard/Stretch/Trails/Bursts/Pooling) + 20 idle
        // =========================================================================

        [Fact]
        public void Benchmark_ParticleSystems_30Active_20Idle_SimMeshTrailsPooling()
        {
            const int ActiveCount = 30;
            const int IdleCount = 20;
            const int MinWarmupFrames = 240;
            const int MaxWarmupFrames = 600;
            const int QuietStreak = 40;
            const int MeasureFrames = 120;

            var systems = new ParticleSystem[ActiveCount];
            var renderers = new ParticleSystemRenderer[ActiveCount];
            var geometries = new ParticleSystemRenderer.Geometry[ActiveCount];
            var trailGeometries = new ParticleSystemRenderer.Geometry[ActiveCount];
            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            };

            var sizeCurve = AnimationCurve.EaseInOut(0f, 0.5f, 1f, 1.2f);
            var grad = new Gradient { mode = GradientMode.Blend };
            grad.SetKeys(
                new[] { new GradientColorKey(Color.white, 0f), new GradientColorKey(new Color(1f, 0.4f, 0.1f), 1f) },
                new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(0f, 1f) });

            for (int i = 0; i < ActiveCount; i++)
            {
                var go = Track(new GameObject($"VFX_{i:D2}"));
                go.transform.position = new Vector3((i % 6) * 2.5f, 0f, (i / 6) * 2.5f);
                var ps = go.AddComponent<ParticleSystem>();
                ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                ps.useAutoRandomSeed = false;
                ps.randomSeed = (uint)(2000 + i * 19);

                var main = ps.main;
                main.playOnAwake = false;
                main.loop = true;
                main.duration = 2f;
                main.maxParticles = 120;
                main.startLifetime = new ParticleSystem.MinMaxCurve(0.8f, 1.2f);
                main.startSpeed = new ParticleSystem.MinMaxCurve(1.5f, 3.5f);
                main.startSize = new ParticleSystem.MinMaxCurve(0.2f, 0.5f);
                main.startColor = new ParticleSystem.MinMaxGradient(Color.white, new Color(0.8f, 0.9f, 1f, 1f));
                main.simulationSpace = (i % 2 == 0) ? ParticleSystemSimulationSpace.Local : ParticleSystemSimulationSpace.World;

                var emission = ps.emission;
                emission.enabled = true;
                emission.rateOverTime = 60f;
                emission.SetBursts(new[] { new ParticleSystem.Burst(0.25f, 6, 6, 1, 0.5f) });

                var shape = ps.shape;
                shape.enabled = true;
                shape.shapeType = ParticleSystemShapeType.Cone;
                shape.radius = 0.4f;

                var sol = ps.sizeOverLifetime;
                sol.enabled = true;
                sol.size = new ParticleSystem.MinMaxCurve(1f, sizeCurve);

                var col = ps.colorOverLifetime;
                col.enabled = true;
                col.color = new ParticleSystem.MinMaxGradient(grad);

                var r = go.GetComponent<ParticleSystemRenderer>();
                if (i < 12)
                {
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                }
                else if (i < 22)
                {
                    r.renderMode = ParticleSystemRenderMode.Stretch;
                    r.lengthScale = 1.8f;
                    r.velocityScale = 0.2f;
                }
                else
                {
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    var trails = ps.trails;
                    trails.enabled = true;
                    trails.mode = (i % 2 == 0) ? ParticleSystemTrailMode.PerParticle : ParticleSystemTrailMode.Ribbon;
                    trails.lifetime = new ParticleSystem.MinMaxCurve(0.35f);
                    trails.minVertexDistance = 0.08f;
                    trails.worldSpace = true;
                    trailGeometries[i] = new ParticleSystemRenderer.Geometry();
                }

                ps.Play(false);
                systems[i] = ps;
                renderers[i] = r;
                geometries[i] = new ParticleSystemRenderer.Geometry();
            }

            // 20 completely idle 0-particle systems (pooled/stopped VFX).
            var idleSystems = new ParticleSystem[IdleCount];
            var idleRenderers = new ParticleSystemRenderer[IdleCount];
            var idleGeometries = new ParticleSystemRenderer.Geometry[IdleCount];
            for (int i = 0; i < IdleCount; i++)
            {
                var go = Track(new GameObject($"IdleVFX_{i:D2}"));
                var ps = go.AddComponent<ParticleSystem>();
                ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                var main = ps.main;
                main.playOnAwake = false;
                idleSystems[i] = ps;
                idleRenderers[i] = go.GetComponent<ParticleSystemRenderer>();
                idleGeometries[i] = new ParticleSystemRenderer.Geometry();
            }

            var view = BenchView();
            long allocQuery = 0, allocUpdate = 0, allocBuild = 0, allocTrails = 0, allocIdle = 0;
            int totalAliveCount = 0;

            void StepFrame(int f, bool measurePhases)
            {
                Time.s_FrameCount++;
                // Typical VFX pool queries & restart on a couple of systems every 15 frames.
                long a0 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                int aliveCount = 0;
                for (int i = 0; i < ActiveCount; i++)
                    if (systems[i].IsAlive(true)) aliveCount++;
                for (int i = 0; i < IdleCount; i++)
                    if (idleSystems[i].IsAlive(false)) aliveCount++;
                if ((f % 15) == 0)
                {
                    systems[0].Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                    systems[0].Play(false);
                    systems[1].Clear(false);
                    systems[1].Emit(8);
                }
                long a1 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
                long a2 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                for (int i = 0; i < ActiveCount; i++)
                    geometries[i].Build(renderers[i], systems[i], view);
                long a3 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                for (int i = 0; i < ActiveCount; i++)
                    if (trailGeometries[i] != null)
                        trailGeometries[i].BuildTrails(systems[i], view, trailStreams);
                long a4 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                for (int i = 0; i < IdleCount; i++)
                    idleGeometries[i].Build(idleRenderers[i], idleSystems[i], view);
                long a5 = measurePhases ? GC.GetAllocatedBytesForCurrentThread() : 0;
                if (measurePhases)
                {
                    allocQuery += a1 - a0;
                    allocUpdate += a2 - a1;
                    allocBuild += a3 - a2;
                    allocTrails += a4 - a3;
                    allocIdle += a5 - a4;
                }
                totalAliveCount += aliveCount;
            }

            // Warm until pools and trail list capacities reach steady-state high-water mark.
            int warmupUsed = 0;
            int quiet = 0;
            for (int f = 0; f < MaxWarmupFrames; f++)
            {
                long b = GC.GetAllocatedBytesForCurrentThread();
                StepFrame(f, false);
                long d = GC.GetAllocatedBytesForCurrentThread() - b;
                warmupUsed = f + 1;
                if (f >= MinWarmupFrames)
                {
                    quiet = d == 0 ? quiet + 1 : 0;
                    if (quiet >= QuietStreak) break;
                }
            }

            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();

            long t0 = Stopwatch.GetTimestamp();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < MeasureFrames; f++) StepFrame(warmupUsed + f, true);
            long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            long t1 = Stopwatch.GetTimestamp();

            int totalParticles = 0;
            for (int i = 0; i < ActiveCount; i++) totalParticles += systems[i].particleCount;

            double msPerFrame = TicksToMs(t1 - t0) / MeasureFrames;
            double bPerFrame = (double)allocTotal / MeasureFrames;
            m_Output.WriteLine($"[BENCH Particles 30act+20idle] {msPerFrame:F3} ms/f | Alloc={bPerFrame:F1} B/f (total {allocTotal} B after {warmupUsed}w: q={allocQuery} u={allocUpdate} b={allocBuild} t={allocTrails} idle={allocIdle}) | particles={totalParticles} alive={totalAliveCount}");
            Assert.True(totalParticles > 500);
            Assert.True(totalAliveCount > 0);
            Assert.Equal(0L, allocQuery);
            Assert.Equal(0L, allocBuild);
            Assert.Equal(0L, allocTrails);
            Assert.Equal(0L, allocIdle);
            // Allow at most rare trail-pool peak-capacity growth; queries/mesh/trails/idle must stay strictly 0 B.
            Assert.True(allocTotal <= 2048L, $"Expected steady-state particle allocations <= 2048 B over {MeasureFrames} frames, got {allocTotal} B (u={allocUpdate}).");
        }

        // =========================================================================
        // Parity Control 1: Animator transitions, CrossFade, Play, SMB order & pool reuse
        // =========================================================================

        [Fact]
        public void Animator_Transitions_CrossFade_Play_StateMachineBehaviour_OrderAndPoolReuse()
        {
            var clipA = Track(new AnimationClip { name = "StateA_Clip", m_LoopTime = true });
            clipA.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));
            var clipB = Track(new AnimationClip { name = "StateB_Clip", m_LoopTime = true });
            clipB.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 100f, 1f, 110f));
            var clipC = Track(new AnimationClip { name = "StateC_Clip", m_LoopTime = false });
            clipC.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 200f, 0.5f, 210f));

            var ctrl = Track(new AnimatorController { name = "SMBCtrl" });
            ctrl.AddParameter("GoB", AnimatorControllerParameterType.Bool);
            ctrl.AddParameter("TriggerC", AnimatorControllerParameterType.Trigger);
            ctrl.AddLayer("Base");
            var sm = ctrl.layers[0].stateMachine;
            var sA = sm.AddState("StateA"); sA.motion = clipA;
            var sB = sm.AddState("StateB"); sB.motion = clipB;
            var sC = sm.AddState("StateC"); sC.motion = clipC;

            var events = new List<string>();
            var bA = sA.AddStateMachineBehaviour<RecordingStateBehaviour>();
            bA.Label = "A";
            var bB = sB.AddStateMachineBehaviour<RecordingStateBehaviour>();
            bB.Label = "B";
            var bC = sC.AddStateMachineBehaviour<RecordingStateBehaviour>();
            bC.Label = "C";

            // Parameter-driven A -> B
            var tAB = sA.AddTransition(sB);
            tAB.hasExitTime = false;
            tAB.duration = 0.05f;
            tAB.hasFixedDuration = true;
            tAB.AddCondition(AnimatorConditionMode.If, 0f, "GoB");

            // Trigger-driven B -> C
            var tBC = sB.AddTransition(sC);
            tBC.hasExitTime = false;
            tBC.duration = 0f;
            tBC.hasFixedDuration = true;
            tBC.AddCondition(AnimatorConditionMode.If, 0f, "TriggerC");

            // Auto exit-time C -> A
            var tCA = sC.AddTransition(sA);
            tCA.hasExitTime = true;
            tCA.exitTime = 0.8f;
            tCA.duration = 0.05f;
            tCA.hasFixedDuration = true;

            var root = Track(new GameObject("SMBHost"));
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.runtimeAnimatorController = ctrl;

            // Attach shared event list to runtime cloned SMB instances.
            foreach (var inst in anim.GetBehaviours<RecordingStateBehaviour>())
                inst.Events = events;

            void Tick(float dt)
            {
                Time.s_FrameCount++;
                anim.Update(dt);
            }

            // Initial entry into StateA.
            Tick(0.02f);
            Assert.Equal(Animator.StringToHash("StateA"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
            Assert.Contains($"enter:A:{Animator.StringToHash("StateA")}", events);

            // Parameter-driven transition A -> B with ClipInfo checks during blend.
            events.Clear();
            anim.SetBool("GoB", true);
            Tick(0.02f);
            Assert.True(anim.IsInTransition(0));
            var curList = new List<AnimatorClipInfo>(4);
            var nextList = new List<AnimatorClipInfo>(4);
            Assert.Equal(1, anim.GetCurrentAnimatorClipInfoCount(0));
            Assert.Equal(1, anim.GetNextAnimatorClipInfoCount(0));
            anim.GetCurrentAnimatorClipInfo(0, curList);
            anim.GetNextAnimatorClipInfo(0, nextList);
            Assert.Single(curList);
            Assert.Same(clipA, curList[0].clip);
            Assert.Single(nextList);
            Assert.Same(clipB, nextList[0].clip);

            // Complete A -> B transition.
            for (int i = 0; i < 4; i++) Tick(0.02f);
            Assert.False(anim.IsInTransition(0));
            Assert.Equal(Animator.StringToHash("StateB"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
            int enterB = events.IndexOf($"enter:B:{Animator.StringToHash("StateB")}");
            int exitA = events.IndexOf($"exit:A:{Animator.StringToHash("StateA")}");
            Assert.True(enterB >= 0 && exitA > enterB, $"Expected enter:B before exit:A, got [{string.Join(", ", events)}]");

            // Trigger B -> C (instant) and wait for auto exit-time C -> A.
            events.Clear();
            anim.SetBool("GoB", false);
            anim.SetTrigger("TriggerC");
            Tick(0.02f);
            Assert.Equal(Animator.StringToHash("StateC"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
            for (int i = 0; i < 30; i++) Tick(0.02f);
            Assert.Equal(Animator.StringToHash("StateA"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
            Assert.Contains($"exit:C:{Animator.StringToHash("StateC")}", events);
            Assert.Contains($"enter:A:{Animator.StringToHash("StateA")}", events);

            // Repeated CrossFade and Play cycles to thoroughly exercise StateRun/TransitionRun pool reuse.
            for (int cycle = 0; cycle < 10; cycle++)
            {
                anim.CrossFade("StateB", 0.05f, 0, 0f);
                for (int i = 0; i < 5; i++) Tick(0.02f);
                Assert.Equal(Animator.StringToHash("StateB"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
                Assert.True(bone.transform.localPosition.x >= 99f && bone.transform.localPosition.x <= 111f);

                anim.Play("StateA", 0, 0f);
                Tick(0.02f);
                Assert.Equal(Animator.StringToHash("StateA"), anim.GetCurrentAnimatorStateInfo(0).shortNameHash);
                Assert.True(bone.transform.localPosition.x >= -0.1f && bone.transform.localPosition.x <= 11f);
            }

            // Zero-alloc check on GetCurrentAnimatorClipInfo(int, List<>) + Count (warm once for tiered JIT).
            int clipSum = 0;
            for (int i = 0; i < 64; i++)
            {
                clipSum += anim.GetCurrentAnimatorClipInfoCount(0);
                anim.GetCurrentAnimatorClipInfo(0, curList);
                clipSum += curList.Count;
            }
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 64; i++)
            {
                clipSum += anim.GetCurrentAnimatorClipInfoCount(0);
                anim.GetCurrentAnimatorClipInfo(0, curList);
                clipSum += curList.Count;
            }
            long allocClipInfo = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(256, clipSum);
            Assert.Equal(0L, allocClipInfo);
        }

        // =========================================================================
        // Parity Control 2: AnimatorOverrideController swap invalidates mask/binding caches
        // =========================================================================

        [Fact]
        public void AnimatorOverrideController_SwapInvalidatesBindingAndMaskCaches()
        {
            var baseClip = Track(new AnimationClip { name = "BaseBoneA", m_LoopTime = true });
            baseClip.SetCurve("Bone_A", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 7.5f));

            var swapClip = Track(new AnimationClip { name = "SwapBoneB", m_LoopTime = true });
            swapClip.SetCurve("Bone_B", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, 4.25f));

            var otherClipA = Track(new AnimationClip { name = "OtherBoneA", m_LoopTime = true });
            otherClipA.SetCurve("Bone_A", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 9.0f));
            var otherClipB = Track(new AnimationClip { name = "OtherBoneB", m_LoopTime = true });
            otherClipB.SetCurve("Bone_B", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, 8.0f));

            var ctrl = Track(new AnimatorController { name = "OverrideBaseCtrl" });
            ctrl.AddLayer("Base");
            var sm = ctrl.layers[0].stateMachine;
            var state = sm.AddState("Idle");
            state.motion = baseClip;
            state.writeDefaultValues = true;
            // Companion states keep Bone_A and Bone_B in the layer's animated channels across override swaps.
            var otherStateA = sm.AddState("OtherA");
            otherStateA.motion = otherClipA;
            otherStateA.writeDefaultValues = true;
            var otherStateB = sm.AddState("OtherB");
            otherStateB.motion = otherClipB;
            otherStateB.writeDefaultValues = true;

            var aoc = Track(new AnimatorOverrideController(ctrl) { name = "AOC" });

            var root = Track(new GameObject("OverrideHost"));
            var boneA = new GameObject("Bone_A");
            boneA.transform.SetParent(root.transform, false);
            boneA.transform.localPosition = new Vector3(1f, 2f, 3f); // default pose
            var boneB = new GameObject("Bone_B");
            boneB.transform.SetParent(root.transform, false);
            boneB.transform.localPosition = new Vector3(4f, 5f, 6f); // default pose

            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.runtimeAnimatorController = aoc;

            // Step with base clip: Bone_A animates (x=7.5), Bone_B stays at default (4, 5, 6).
            anim.Update(0.05f);
            Assert.Equal(7.5f, boneA.transform.localPosition.x, 3);
            Assert.Equal(5f, boneB.transform.localPosition.y, 3);

            // Swap override at runtime: Bone_B must become y=4.25 and Bone_A must revert to default x=1.0
            // (proving motion masks, missing-layer caches, and layer channel caches were invalidated).
            aoc[baseClip] = swapClip;
            anim.Update(0.05f);
            Assert.Equal(1f, boneA.transform.localPosition.x, 3);
            Assert.Equal(4.25f, boneB.transform.localPosition.y, 3);

            // Swap back to null (restores base clip): Bone_A becomes 7.5 again and Bone_B reverts to default 5.
            aoc[baseClip] = null;
            anim.Update(0.05f);
            Assert.Equal(7.5f, boneA.transform.localPosition.x, 3);
            Assert.Equal(5f, boneB.transform.localPosition.y, 3);
        }

        // =========================================================================
        // Parity Control 3: AnimationEvents all parameter types, coroutines, reverse & zero-alloc
        // =========================================================================

        [Fact]
        public void AnimationEvents_AllParameterTypes_Coroutines_Order_ReverseAndZeroAlloc()
        {
            var payloadClip = Track(new AnimationClip { name = "PayloadClip" });
            var clip = Track(new AnimationClip { name = "EventsClip", m_LoopTime = true });
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));

            clip.AddEvent(new AnimationEvent { time = 0.10f, functionName = nameof(FullEventReceiver.OnVoid) });
            clip.AddEvent(new AnimationEvent { time = 0.18f, functionName = nameof(FullEventReceiver.OnFloat), floatParameter = 3.5f });
            clip.AddEvent(new AnimationEvent { time = 0.26f, functionName = nameof(FullEventReceiver.OnInt), intParameter = 42 });
            clip.AddEvent(new AnimationEvent { time = 0.34f, functionName = nameof(FullEventReceiver.OnString), stringParameter = "hello" });
            clip.AddEvent(new AnimationEvent { time = 0.42f, functionName = nameof(FullEventReceiver.OnIntEnum), intParameter = (int)SampleIntEnum.Five });
            clip.AddEvent(new AnimationEvent { time = 0.50f, functionName = nameof(FullEventReceiver.OnByteEnum), intParameter = (int)SampleByteEnum.Beta });
            clip.AddEvent(new AnimationEvent { time = 0.58f, functionName = nameof(FullEventReceiver.OnUnityObj), objectReferenceParameter = payloadClip });
            clip.AddEvent(new AnimationEvent { time = 0.66f, functionName = nameof(FullEventReceiver.OnClipObj), objectReferenceParameter = payloadClip });
            clip.AddEvent(new AnimationEvent { time = 0.74f, functionName = nameof(FullEventReceiver.OnBoxedObj), objectReferenceParameter = payloadClip });
            clip.AddEvent(new AnimationEvent
            {
                time = 0.82f,
                functionName = nameof(FullEventReceiver.OnFullEvent),
                floatParameter = 9.25f,
                intParameter = 7,
                stringParameter = "ctx",
                objectReferenceParameter = payloadClip,
            });
            clip.AddEvent(new AnimationEvent { time = 0.90f, functionName = nameof(FullEventReceiver.OnCoroutine) });
            clip.AddEvent(new AnimationEvent { time = 0.95f, functionName = nameof(FullEventReceiver.OnThrow) });

            var ctrl = Track(new AnimatorController { name = "EventCtrl" });
            ctrl.AddLayer("Base");
            var state = ctrl.layers[0].stateMachine.AddState("Play");
            state.motion = clip;

            var root = Track(new GameObject("EventHost"));
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var recv = root.AddComponent<FullEventReceiver>();
            var secondary = root.AddComponent<SecondaryEventReceiver>();
            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.runtimeAnimatorController = ctrl;

            // Forward sweep across full [0, 1] clip.
            for (int f = 0; f < 60; f++) anim.Update(1f / 60f);

            Assert.Equal(1, recv.VoidHits);
            Assert.Equal(3.5f, recv.LastFloat, 3);
            Assert.Equal(42, recv.LastInt);
            Assert.Equal("hello", recv.LastString);
            Assert.Equal(SampleIntEnum.Five, recv.LastIntEnum);
            Assert.Equal(SampleByteEnum.Beta, recv.LastByteEnum);
            Assert.Same(payloadClip, recv.LastObject);
            Assert.Same(payloadClip, recv.LastClipObject);
            Assert.Same(payloadClip, recv.LastBoxed);
            Assert.NotNull(recv.LastEvent);
            Assert.Same(clip, recv.LastEvent.animatorClipInfo.clip);
            Assert.Equal(1f, recv.LastEvent.animatorClipInfo.weight, 3);
            Assert.Equal(Animator.StringToHash("Play"), recv.LastEvent.animatorStateInfo.shortNameHash);
            Assert.Equal(9.25f, recv.LastEvent.floatParameter, 3);
            Assert.Equal(7, recv.LastEvent.intParameter);
            Assert.Equal("ctx", recv.LastEvent.stringParameter);
            Assert.Same(payloadClip, recv.LastEvent.objectReferenceParameter);
            Assert.Equal(1, recv.CoroutineStarts);
            // Exception in first component must not prevent delivery to second component.
            Assert.Equal(1, secondary.Hits);
            Assert.Equal(
                new[]
                {
                    "void", "float:3.50", "int:42", "str:hello", "ienum:Five", "benum:Beta",
                    "uobj:PayloadClip", "clip:PayloadClip", "obj:AnimationClip", "evt:ctx:7:9.25", "coro"
                },
                recv.Log);

            // Reverse playback (negative speed): curves evaluate backwards and events fire in reverse order!
            var revClip = Track(new AnimationClip { name = "RevClip", m_LoopTime = true });
            revClip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));
            revClip.AddEvent(new AnimationEvent { time = 0.2f, functionName = nameof(FullEventReceiver.OnString), stringParameter = "early" });
            revClip.AddEvent(new AnimationEvent { time = 0.5f, functionName = nameof(FullEventReceiver.OnString), stringParameter = "mid" });
            revClip.AddEvent(new AnimationEvent { time = 0.8f, functionName = nameof(FullEventReceiver.OnString), stringParameter = "late" });

            var revCtrl = Track(new AnimatorController { name = "RevCtrl" });
            revCtrl.AddLayer("Base");
            var revState = revCtrl.layers[0].stateMachine.AddState("Rev");
            revState.motion = revClip;
            revState.speed = -1f;

            var revRoot = Track(new GameObject("RevHost"));
            var revBone = new GameObject("Bone");
            revBone.transform.SetParent(revRoot.transform, false);
            var revRecv = revRoot.AddComponent<FullEventReceiver>();
            var revAnim = revRoot.AddComponent<Animator>();
            revAnim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            revAnim.runtimeAnimatorController = revCtrl;

            // Unity 6000.0.71f1: negative static m_Speed advances normalizedTime positively (0.05 -> 0.95)
            // while reversing clip sampling (1 - nt: 0.95 -> 0.05) and firing events in reverse order.
            revAnim.Play("Rev", 0, 0.05f);
            revAnim.Update(0f);
            float posStart = revBone.transform.localPosition.x;
            for (int f = 0; f < 54; f++) revAnim.Update(1f / 60f); // nt 0.05 -> 0.95 => clip 0.95 -> 0.05 backwards
            float posEnd = revBone.transform.localPosition.x;

            Assert.True(posStart > 9f && posEnd < 1f, $"Expected reverse curve 9.5 -> 0.5, got {posStart} -> {posEnd}");
            Assert.Equal(new[] { "str:late", "str:mid", "str:early" }, revRecv.Log);

            // Zero-alloc control: steady-state dispatch of void/float/int/string/enum/Object events allocates 0 B!
            var zeroClip = Track(new AnimationClip { name = "ZeroEvtClip", m_LoopTime = true });
            zeroClip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            zeroClip.AddEvent(new AnimationEvent { time = 0.15f, functionName = nameof(FullEventReceiver.OnVoid) });
            zeroClip.AddEvent(new AnimationEvent { time = 0.30f, functionName = nameof(FullEventReceiver.OnFloat), floatParameter = 1.5f });
            zeroClip.AddEvent(new AnimationEvent { time = 0.45f, functionName = nameof(FullEventReceiver.OnInt), intParameter = 9 });
            zeroClip.AddEvent(new AnimationEvent { time = 0.60f, functionName = nameof(FullEventReceiver.OnString), stringParameter = "ok" });
            zeroClip.AddEvent(new AnimationEvent { time = 0.75f, functionName = nameof(FullEventReceiver.OnIntEnum), intParameter = (int)SampleIntEnum.Two });
            zeroClip.AddEvent(new AnimationEvent { time = 0.85f, functionName = nameof(FullEventReceiver.OnByteEnum), intParameter = (int)SampleByteEnum.Alpha });
            zeroClip.AddEvent(new AnimationEvent { time = 0.95f, functionName = nameof(FullEventReceiver.OnUnityObj), objectReferenceParameter = payloadClip });

            var zeroCtrl = Track(new AnimatorController { name = "ZeroEvtCtrl" });
            zeroCtrl.AddLayer("Base");
            zeroCtrl.layers[0].stateMachine.AddState("Z").motion = zeroClip;

            var zeroRoot = Track(new GameObject("ZeroEvtHost"));
            var zeroBone = new GameObject("Bone");
            zeroBone.transform.SetParent(zeroRoot.transform, false);
            var zeroRecv = zeroRoot.AddComponent<FullEventReceiver>();
            zeroRecv.RecordLog = false;
            var zeroAnim = zeroRoot.AddComponent<Animator>();
            zeroAnim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            zeroAnim.runtimeAnimatorController = zeroCtrl;

            for (int f = 0; f < 120; f++) zeroAnim.Update(1f / 60f);
            int hitsBefore = zeroRecv.VoidHits;

            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < 120; f++) zeroAnim.Update(1f / 60f);
            long allocAfter = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            Assert.True(zeroRecv.VoidHits >= hitsBefore + 2);
            Assert.Equal(0L, allocAfter);
        }

        // =========================================================================
        // Parity Control 4: PlayableGraph single vs multi-output, CullCompletely, Notifications & Director
        // =========================================================================

        [Fact]
        public void PlayableGraph_SingleVsMultiOutput_CullCompletely_NotificationsAndDirector()
        {
            var clip = Track(new AnimationClip { name = "PGClip", m_LoopTime = true });
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));

            var gSingle = PlayableGraph.Create("SingleCulled");
            var gMulti = PlayableGraph.Create("MultiOutput");
            try
            {
                // Single-output graph attached to a CullCompletely Animator (no renderer -> culled):
                // Must still run its first prepare/tick once, then hold on subsequent updates without double-ticking.
                var culledRoot = Track(new GameObject("CulledPG"));
                var culledBone = new GameObject("Bone");
                culledBone.transform.SetParent(culledRoot.transform, false);
                var culledAnim = culledRoot.AddComponent<Animator>();
                culledAnim.cullingMode = AnimatorCullingMode.CullCompletely;

                var singleClipP = AnimationClipPlayable.Create(gSingle, clip);
                var singleCount = ScriptPlayable<CountingPlayableBehaviour>.Create(gSingle, 1);
                singleCount.ConnectInput(0, singleClipP, 0, 1f);
                var singleOut = AnimationPlayableOutput.Create(gSingle, "Anim", culledAnim);
                singleOut.SetSourcePlayable(singleCount);
                gSingle.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                gSingle.Play();

                // Multi-output graph with Animation + Script output and notification receiver.
                var visRoot = Track(new GameObject("VisPG"));
                var visBone = new GameObject("Bone");
                visBone.transform.SetParent(visRoot.transform, false);
                var visAnim = visRoot.AddComponent<Animator>();
                visAnim.cullingMode = AnimatorCullingMode.AlwaysAnimate;

                var multiClipP = AnimationClipPlayable.Create(gMulti, clip);
                var multiAnimOut = AnimationPlayableOutput.Create(gMulti, "Anim", visAnim);
                multiAnimOut.SetSourcePlayable(multiClipP);

                var scriptP = ScriptPlayable<CountingPlayableBehaviour>.Create(gMulti);
                var scriptOut = ScriptPlayableOutput.Create(gMulti, "Script");
                scriptOut.SetSourcePlayable(scriptP);
                var notifyRecv = new TestNotificationReceiver();
                scriptOut.AddNotificationReceiver(notifyRecv);
                gMulti.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                gMulti.Play();

                // Push notification and verify DeliverAllNotifications delivers it and resets idle flag.
                var note = new TestNotification { Payload = 17 };
                scriptOut.PushNotification(scriptP, note, "ctx-obj");
                PlayableGraphData.DeliverAllNotifications();
                Assert.Equal(1, notifyRecv.Count);
                Assert.Equal(17, notifyRecv.PayloadSum);
                Assert.Equal("ctx-obj", notifyRecv.LastContext);

                // Subsequent idle DeliverAllNotifications takes the O(1) zero-alloc early-out.
                EmptyAllocationContext();
                long bNotify = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 32; i++) PlayableGraphData.DeliverAllNotifications();
                Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - bNotify);

                // Tick several frames: culled single-output Animator must not double-tick or advance while culled;
                // visible multi-output Animator and ScriptPlayableOutput must advance every frame.
                for (int f = 0; f < 10; f++)
                {
                    Time.s_FrameCount++;
                    PlayableGraphData.UpdateAll();
                    PlayableGraphData.ProcessOtherOutputs();
                    AnimationTestLoop.Tick();
                    PlayableGraphData.DeliverAllNotifications();
                    PlayableGraphData.LateUpdate();
                }

                // Under Unity 6000.0 (PlayableCullingHoldsAnimationPlayablesOnly), CullCompletely holds
                // the AnimationClipPlayable time at 0 and skips pose writes while ScriptPlayable still prepares.
                Assert.Equal(0.0, singleClipP.GetTime(), 6);
                Assert.Equal(0f, culledBone.transform.localPosition.x, 4);
                Assert.Equal(10, singleCount.GetBehaviour().PrepareCount);
                Assert.Equal(10, scriptP.GetBehaviour().PrepareCount);
                Assert.Equal(10, scriptP.GetBehaviour().ProcessCount);
                Assert.True(visBone.transform.localPosition.x > 1f);

                // PlayableDirector bindings & exposed references clear/lookup parity.
                var dirGo = Track(new GameObject("DirectorHost"));
                var dir = dirGo.AddComponent<PlayableDirector>();
                var keyObj = Track(new GameObject("BindKey"));
                var valObj = Track(new GameObject("BindVal"));
                dir.SetGenericBinding(keyObj, valObj);
                Assert.Same(valObj, dir.GetGenericBinding(keyObj));
                dir.ClearGenericBinding(keyObj);
                Assert.Null(dir.GetGenericBinding(keyObj));

                var refName = new PropertyName("exp-ref");
                dir.SetReferenceValue(refName, valObj);
                Assert.Same(valObj, dir.GetReferenceValue(refName, out bool idValid));
                Assert.True(idValid);
                dir.ClearReferenceValue(refName);
                Assert.Null(dir.GetReferenceValue(refName, out idValid));
                Assert.False(idValid);
            }
            finally
            {
                if (gSingle.IsValid()) gSingle.Destroy();
                if (gMulti.IsValid()) gMulti.Destroy();
                PlayableGraphData.FlushDestroyed();
            }
        }

        // =========================================================================
        // Parity Control 5: ParticleSystem bursts, sub-emitters, wraparound, Get/Set, re-entrancy & idle
        // =========================================================================

        [Fact]
        public void ParticleSystem_Parity_BurstsSubEmittersWraparoundGetSetAndReentrancy()
        {
            // 1. Bursts + Birth & Death sub-emitters + Clear(true) propagation
            var parentGo = Track(new GameObject("PS_Parent"));
            var birthGo = Track(new GameObject("PS_BirthSub"));
            var deathGo = Track(new GameObject("PS_DeathSub"));
            birthGo.transform.SetParent(parentGo.transform, false);
            deathGo.transform.SetParent(parentGo.transform, false);

            var parentPs = parentGo.AddComponent<ParticleSystem>();
            var birthPs = birthGo.AddComponent<ParticleSystem>();
            var deathPs = deathGo.AddComponent<ParticleSystem>();
            parentPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            birthPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            deathPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);

            var pMain = parentPs.main;
            pMain.playOnAwake = false;
            pMain.loop = false;
            pMain.duration = 0.5f;
            pMain.startLifetime = 0.1f;
            pMain.startSpeed = 1f;
            pMain.maxParticles = 32;
            var pEmit = parentPs.emission;
            pEmit.enabled = true;
            pEmit.rateOverTime = 0f;
            pEmit.SetBursts(new[] { new ParticleSystem.Burst(0f, 4) });

            var bMain = birthPs.main;
            bMain.playOnAwake = false;
            bMain.startLifetime = 1f;
            bMain.maxParticles = 64;
            var bEmit = birthPs.emission;
            bEmit.enabled = true;
            bEmit.rateOverTime = 0f;
            bEmit.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });

            var dMain = deathPs.main;
            dMain.playOnAwake = false;
            dMain.startLifetime = 1f;
            dMain.maxParticles = 64;
            var dEmit = deathPs.emission;
            dEmit.enabled = true;
            dEmit.rateOverTime = 0f;
            dEmit.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });

            var subs = parentPs.subEmitters;
            subs.enabled = true;
            subs.AddSubEmitter(birthPs, ParticleSystemSubEmitterType.Birth, ParticleSystemSubEmitterProperties.InheritNothing);
            subs.AddSubEmitter(deathPs, ParticleSystemSubEmitterType.Death, ParticleSystemSubEmitterProperties.InheritNothing);

            parentPs.Play(false);
            for (int f = 0; f < 3; f++)
            {
                Time.s_FrameCount++;
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
            }
            Assert.Equal(4, parentPs.particleCount);
            Assert.True(birthPs.particleCount >= 4, $"Expected Birth sub-emitter particles >= 4, got {birthPs.particleCount}");
            Assert.Equal(0, deathPs.particleCount);

            // Advance past parent lifetime (0.1s = 6 frames) so parent particles die and trigger Death sub-emitter.
            for (int f = 0; f < 8; f++)
            {
                Time.s_FrameCount++;
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
            }
            Assert.Equal(0, parentPs.particleCount);
            Assert.True(deathPs.particleCount >= 4, $"Expected Death sub-emitter particles >= 4, got {deathPs.particleCount}");

            // Hierarchy IsAlive(false) vs IsAlive(true) zero-alloc control:
            parentPs.Stop(false, ParticleSystemStopBehavior.StopEmitting);
            Assert.False(parentPs.IsAlive(false));
            Assert.True(parentPs.IsAlive(true));
            EmptyAllocationContext();
            long bAlive = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 64; i++)
            {
                Assert.False(parentPs.IsAlive(false));
                Assert.True(parentPs.IsAlive(true));
            }
            Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - bAlive);

            // Clear(true) clears parent + child + sub-emitter buffers.
            parentPs.Clear(true);
            Assert.Equal(0, parentPs.particleCount);
            Assert.Equal(0, birthPs.particleCount);
            Assert.Equal(0, deathPs.particleCount);

            // 2. maxParticles cap & RingBufferMode wraparound (Disabled vs LoopUntilReplaced vs PauseUntilReplaced)
            var ringGo = Track(new GameObject("PS_Ring"));
            var ringPs = ringGo.AddComponent<ParticleSystem>();
            ringPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var rMain = ringPs.main;
            rMain.playOnAwake = false;
            rMain.maxParticles = 4;
            rMain.startLifetime = 2f;
            rMain.ringBufferMode = ParticleSystemRingBufferMode.Disabled;
            ringPs.Emit(6);
            Assert.Equal(4, ringPs.particleCount);

            ringPs.Clear(false);
            rMain.ringBufferMode = ParticleSystemRingBufferMode.PauseUntilReplaced;
            ringPs.Emit(4);
            ringPs.Emit(2);
            Assert.Equal(4, ringPs.particleCount);

            // LoopUntilReplaced keeps replaced particles alive in the overflow half (up to 2*maxParticles)
            // until their remaining lifetime expires.
            ringPs.Clear(false);
            rMain.ringBufferMode = ParticleSystemRingBufferMode.LoopUntilReplaced;
            ringPs.Emit(4);
            ringPs.Emit(2);
            Assert.Equal(6, ringPs.particleCount);
            ringPs.Emit(4);
            Assert.Equal(8, ringPs.particleCount);

            // 3. GetParticles / SetParticles round-trip accuracy (full + partial offset + 3D size/rotation)
            var gsGo = Track(new GameObject("PS_GetSet"));
            var gsPs = gsGo.AddComponent<ParticleSystem>();
            gsPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var gsMain = gsPs.main;
            gsMain.playOnAwake = false;
            gsMain.maxParticles = 16;
            gsMain.startSize3D = true;
            gsMain.startRotation3D = true;

            var input = new ParticleSystem.Particle[4];
            for (int i = 0; i < 4; i++)
            {
                input[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 1.5f, i * -0.5f, i * 2f),
                    velocity = new Vector3(0.5f, 1f + i, -0.25f),
                    startLifetime = 5f,
                    remainingLifetime = 3.5f - i * 0.25f,
                    startSize3D = new Vector3(1f + i * 0.1f, 2f + i * 0.2f, 3f + i * 0.3f),
                    rotation3D = new Vector3(10f * i, 20f * i, 30f * i),
                    startColor = new Color32((byte)(50 + i * 40), 120, 200, 255),
                };
            }
            gsPs.SetParticles(input, 4);
            Assert.Equal(4, gsPs.particleCount);

            var readBack = new ParticleSystem.Particle[4];
            int got = gsPs.GetParticles(readBack, 4, 0);
            Assert.Equal(4, got);
            for (int i = 0; i < 4; i++)
            {
                Assert.Equal(input[i].position.x, readBack[i].position.x, 3);
                Assert.Equal(input[i].position.y, readBack[i].position.y, 3);
                Assert.Equal(input[i].position.z, readBack[i].position.z, 3);
                Assert.Equal(input[i].velocity.y, readBack[i].velocity.y, 3);
                Assert.Equal(input[i].remainingLifetime, readBack[i].remainingLifetime, 3);
                Assert.Equal(input[i].startSize3D.y, readBack[i].startSize3D.y, 3);
                Assert.Equal(input[i].startColor.r, readBack[i].startColor.r);
            }

            // Partial offset read (offset = 2, size = 2)
            var partial = new ParticleSystem.Particle[2];
            int gotPartial = gsPs.GetParticles(partial, 2, 2);
            Assert.Equal(2, gotPartial);
            Assert.Equal(input[2].position.x, partial[0].position.x, 3);
            Assert.Equal(input[3].position.x, partial[1].position.x, 3);

            // 4. OnParticleSystemStopped re-entrancy while Stop(true, StopEmittingAndClear) runs on a hierarchy
            var reRoot = Track(new GameObject("PS_ReentrantRoot"));
            var reChild = Track(new GameObject("PS_ReentrantChild"));
            reChild.transform.SetParent(reRoot.transform, false);
            var rePs = reRoot.AddComponent<ParticleSystem>();
            var reChildPs = reChild.AddComponent<ParticleSystem>();
            var reCb = reRoot.AddComponent<ReentrantStopCallback>();
            reCb.Target = rePs;
            reCb.ChildToClear = reChildPs;
            reCb.ReemitOnStop = true;

            rePs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var reMain = rePs.main;
            reMain.playOnAwake = false;
            reMain.stopAction = ParticleSystemStopAction.Callback;
            reMain.startLifetime = 2f;
            rePs.Play(true);
            rePs.Emit(3);
            reChildPs.Emit(4);
            Assert.Equal(3, rePs.particleCount);
            Assert.Equal(4, reChildPs.particleCount);

            // Stop with StopEmittingAndClear invokes callback; callback re-entrantly calls Play/Emit(5)/Clear(false).
            // The 5 newly emitted particles must survive, and pooled lists must remain uncorrupted.
            rePs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            Assert.Equal(1, reCb.StopCallbacks);
            Assert.Equal(5, rePs.particleCount);
            Assert.Equal(0, reChildPs.particleCount);

            // 5. 0-particle idle fast path + PerParticle/Ribbon trail geometry parity & restart
            var trailGo = Track(new GameObject("PS_TrailsParity"));
            var trailPs = trailGo.AddComponent<ParticleSystem>();
            trailPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var tMain = trailPs.main;
            tMain.playOnAwake = false;
            tMain.startLifetime = 1f;
            tMain.startSpeed = 4f;
            var tEmit = trailPs.emission;
            tEmit.enabled = true;
            tEmit.rateOverTime = 30f;
            var tMod = trailPs.trails;
            tMod.enabled = true;
            tMod.mode = ParticleSystemTrailMode.PerParticle;
            tMod.lifetime = 0.4f;
            tMod.minVertexDistance = 0.05f;
            tMod.worldSpace = true;

            var tGeom = new ParticleSystemRenderer.Geometry();
            var tStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            };
            var view = BenchView();

            trailPs.Play(false);
            for (int f = 0; f < 15; f++)
            {
                Time.s_FrameCount++;
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
            }
            Assert.True(tGeom.BuildTrails(trailPs, view, tStreams));
            Assert.True(tGeom.VertexCount > 0 && tGeom.IndexCount > 0);

            // Switch to Ribbon mode and verify ribbon geometry builds cleanly.
            tMod.mode = ParticleSystemTrailMode.Ribbon;
            Assert.True(tGeom.BuildTrails(trailPs, view, tStreams));
            Assert.True(tGeom.VertexCount > 0 && tGeom.IndexCount > 0);

            // Stop & Clear -> idle 0-particle fast path allocates 0 B across UpdateAll + Geometry.Build.
            trailPs.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
            var trailRenderer = trailGo.GetComponent<ParticleSystemRenderer>();
            var mainGeom = new ParticleSystemRenderer.Geometry();
            // Warm once so bounds settle.
            Time.s_FrameCount++;
            ParticleSystemManager.UpdateAll();
            ParticleSystemManager.EndUpdateAll();
            Assert.False(mainGeom.Build(trailRenderer, trailPs, view));

            // Pause all other active systems from this test so only the idle system runs.
            rePs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            gsPs.Clear(false);
            ringPs.Clear(false);
            Time.s_FrameCount++;
            ParticleSystemManager.UpdateAll();
            ParticleSystemManager.EndUpdateAll();

            EmptyAllocationContext();
            long bIdle = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < 60; f++)
            {
                Time.s_FrameCount++;
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
                Assert.False(mainGeom.Build(trailRenderer, trailPs, view));
            }
            Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - bIdle);

            // 6. Stop(false, StopEmittingAndClear) and Clear(false) with an enabled NON-CHILD sub-emitter:
            // Must still clear the non-child sub-emitter (validating the !HasEnabledSubEmitters guard).
            var extParentGo = Track(new GameObject("PS_NonChildSubParent"));
            var extSubGo = Track(new GameObject("PS_NonChildSubTarget"));
            var extParentPs = extParentGo.AddComponent<ParticleSystem>();
            var extSubPs = extSubGo.AddComponent<ParticleSystem>();
            extParentPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            extSubPs.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var extSubMain = extSubPs.main;
            extSubMain.playOnAwake = false;
            extSubMain.startLifetime = 2f;
            var extSubs = extParentPs.subEmitters;
            extSubs.enabled = true;
            extSubs.AddSubEmitter(extSubPs, ParticleSystemSubEmitterType.Birth, ParticleSystemSubEmitterProperties.InheritNothing);

            extSubPs.Emit(5);
            Assert.Equal(5, extSubPs.particleCount);
            extParentPs.Clear(false);
            Assert.Equal(0, extSubPs.particleCount);

            extSubPs.Emit(5);
            Assert.Equal(5, extSubPs.particleCount);
            extParentPs.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
            Assert.Equal(0, extSubPs.particleCount);
        }

        // =========================================================================
        // Parity Control 6: Reviewer edge cases (object coroutine, fake-null, private/base/virtual,
        // all enum underlying types, MatchTarget pool safety, re-entrant PlayableGraph.Evaluate,
        // PlayableEngine pending-stop & pending-notification counter invariants)
        // =========================================================================

        [Fact]
        public void AnimationEvents_EdgeCases_ObjectCoroutine_DestroyedObject_InheritanceAndAllEnums()
        {
            var doomedClip = new AnimationClip { name = "DoomedClip" };
            Object.DestroyImmediate(doomedClip, true);
            // Verify Unity fake-null is active (ReferenceEquals is false, == null is true).
            Assert.False(ReferenceEquals(doomedClip, null));
            Assert.True(doomedClip == null);

            var clip = Track(new AnimationClip { name = "EdgeEventClip", m_LoopTime = false });
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            clip.AddEvent(new AnimationEvent { time = 0.05f, functionName = "OnPrivateMethod", intParameter = 5 });
            clip.AddEvent(new AnimationEvent { time = 0.10f, functionName = nameof(BaseEventReceiver.OnBaseMethod), intParameter = 7 });
            clip.AddEvent(new AnimationEvent { time = 0.15f, functionName = nameof(BaseEventReceiver.OnVirtualMethod), intParameter = 3 });
            clip.AddEvent(new AnimationEvent { time = 0.20f, functionName = nameof(EdgeCaseEventReceiver.OnObjectCoroutine) });
            clip.AddEvent(new AnimationEvent { time = 0.25f, functionName = nameof(EdgeCaseEventReceiver.OnDestroyedClip), objectReferenceParameter = doomedClip });
            clip.AddEvent(new AnimationEvent { time = 0.30f, functionName = nameof(EdgeCaseEventReceiver.OnDestroyedObject), objectReferenceParameter = doomedClip });
            clip.AddEvent(new AnimationEvent { time = 0.40f, functionName = nameof(EdgeCaseEventReceiver.OnSByte), intParameter = -2 });
            clip.AddEvent(new AnimationEvent { time = 0.45f, functionName = nameof(EdgeCaseEventReceiver.OnShort), intParameter = -12 });
            clip.AddEvent(new AnimationEvent { time = 0.50f, functionName = nameof(EdgeCaseEventReceiver.OnUShort), intParameter = 500 });
            clip.AddEvent(new AnimationEvent { time = 0.55f, functionName = nameof(EdgeCaseEventReceiver.OnUInt), intParameter = -1 });
            clip.AddEvent(new AnimationEvent { time = 0.60f, functionName = nameof(EdgeCaseEventReceiver.OnLong), intParameter = -3 });
            clip.AddEvent(new AnimationEvent { time = 0.65f, functionName = nameof(EdgeCaseEventReceiver.OnULong), intParameter = -1 });

            var ctrl = Track(new AnimatorController { name = "EdgeEventCtrl" });
            ctrl.AddLayer("Base");
            ctrl.layers[0].stateMachine.AddState("Run").motion = clip;

            var root = Track(new GameObject("EdgeEventHost"));
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var recv = root.AddComponent<EdgeCaseEventReceiver>();
            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.runtimeAnimatorController = ctrl;

            for (int f = 0; f < 50; f++) anim.Update(1f / 60f);

            Assert.Equal(5, recv.PrivateHits);
            Assert.Equal(7, recv.BaseHits);
            Assert.Equal(30, recv.VirtualHits); // Derived override multiplies by 10.
            Assert.Equal(1, recv.ObjectCoroutineStarts);
            Assert.True(recv.ReceivedRealNullForClip);
            Assert.True(recv.ReceivedRealNullForObject);
            Assert.Equal(SampleSByteEnum.Neg, recv.LastSByte);
            Assert.Equal(SampleShortEnum.Neg, recv.LastShort);
            Assert.Equal(SampleUShortEnum.High, recv.LastUShort);
            Assert.Equal(SampleUIntEnum.Max, recv.LastUInt);
            Assert.Equal(SampleLongEnum.Neg, recv.LastLong);
            Assert.Equal(SampleULongEnum.NegBits, recv.LastULong);
        }

        [Fact]
        public void AnimatorPlayer_MatchTargetPoolSafety_AndReentrantPlayableEvaluate()
        {
            // 1. MatchTarget interruption across StateRun pool reuse (applyRootMotion = false).
            var clipA = Track(new AnimationClip { name = "MT_A", m_LoopTime = true });
            clipA.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var clipB = Track(new AnimationClip { name = "MT_B", m_LoopTime = true });
            clipB.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 2f, 1f, 3f));
            var clipC = Track(new AnimationClip { name = "MT_C", m_LoopTime = true });
            clipC.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 4f, 1f, 5f));

            var ctrl = Track(new AnimatorController { name = "MTCtrl" });
            ctrl.AddLayer("Base");
            var sm = ctrl.layers[0].stateMachine;
            sm.AddState("StateA").motion = clipA;
            sm.AddState("StateB").motion = clipB;
            sm.AddState("StateC").motion = clipC;

            var root = Track(new GameObject("MTHost"));
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.applyRootMotion = false;
            anim.runtimeAnimatorController = ctrl;

            anim.Update(0.05f);
            anim.MatchTarget(new Vector3(5f, 0f, 0f), Quaternion.identity, AvatarTarget.Root,
                new MatchTargetWeightMask(Vector3.one, 0f), 0.1f, 0.9f);
            Assert.True(anim.isMatchingTarget);
            var matchRun = anim.m_Match.Run;
            Assert.NotNull(matchRun);

            // Transition StateA -> StateB -> StateC while applyRootMotion == false so m_Match remains alive.
            anim.Play("StateB", 0, 0f);
            anim.Update(0.05f);
            anim.Play("StateC", 0, 0f);
            anim.Update(0.05f);

            // m_Match.Run must NOT have been recycled into StateC's active StateRun!
            Assert.Same(matchRun, anim.m_Match.Run);
            Assert.NotSame(matchRun, anim.m_Player.Layers[0].Current);
            Assert.NotNull(matchRun.Def);

            // 2. Re-entrant PlayableGraph.Evaluate during AnimatorControllerPlayable event dispatch.
            // StateA and StateB both contribute during a CrossFade; StateA's OnFirst re-entrantly
            // calls Play+Graph.Evaluate enough times to push StateB out of Current/PreviousCurrent.
            // m_ActiveDispatchDepth must defer RecycleRetiredRuns so StateB's run.Def is not nulled
            // before outer FireEvents processes StateB's looping clip entry.
            var reClipA = Track(new AnimationClip { name = "Re_A", m_LoopTime = true });
            reClipA.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            reClipA.AddEvent(new AnimationEvent { time = 0.05f, functionName = nameof(ReentrantGraphEventReceiver.OnFirst) });

            var reClipB = Track(new AnimationClip { name = "Re_B", m_LoopTime = true });
            reClipB.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 10f, 1f, 11f));
            reClipB.AddEvent(new AnimationEvent { time = 0.03f, functionName = nameof(ReentrantGraphEventReceiver.OnSecond) });

            var reClipC = Track(new AnimationClip { name = "Re_C", m_LoopTime = true });
            reClipC.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 20f, 1f, 21f));

            var reCtrl = Track(new AnimatorController { name = "ReCtrl" });
            reCtrl.AddLayer("Base");
            var reSm = reCtrl.layers[0].stateMachine;
            reSm.AddState("StateA").motion = reClipA;
            reSm.AddState("StateB").motion = reClipB;
            reSm.AddState("StateC").motion = reClipC;

            var reRoot = Track(new GameObject("ReGraphHost"));
            var reBone = new GameObject("Bone");
            reBone.transform.SetParent(reRoot.transform, false);
            var reAnim = reRoot.AddComponent<Animator>();
            reAnim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            var reRecv = reRoot.AddComponent<ReentrantGraphEventReceiver>();

            var g = PlayableGraph.Create("ReentrantEval");
            try
            {
                var ctrlPlayable = AnimatorControllerPlayable.Create(g, reCtrl);
                var animOut = AnimationPlayableOutput.Create(g, "Anim", reAnim);
                animOut.SetSourcePlayable(ctrlPlayable);
                reRecv.Graph = g;
                reRecv.ControllerPlayable = ctrlPlayable;

                // Prime StateA, begin CrossFade to StateB (so StateB enters on the second Evaluate),
                // then step across both StateA's OnFirst (0.05) and StateB's OnSecond (0.03) in one frame.
                g.Evaluate(0.01f);
                ctrlPlayable.CrossFade("StateB", 0.5f, 0, 0f);
                g.Evaluate(0.02f);
                g.Evaluate(0.04f);

                Assert.True(reRecv.DidReenter);
                Assert.True(reRecv.FirstHits >= 1);
                Assert.True(reRecv.SecondHits >= 1);
            }
            finally
            {
                if (g.IsValid()) g.Destroy();
                PlayableGraphData.FlushDestroyed();
            }
        }

        [Fact]
        public void PlayableEngine_PendingStopsAndNotifications_CounterInvariants()
        {
            var g1 = PlayableGraph.Create("StopPlay");
            var g2 = PlayableGraph.Create("StopDestroy");
            var g3 = PlayableGraph.Create("NotifyDestroy");
            var g4 = PlayableGraph.Create("NotifyAfterDestroy");
            try
            {
                // 1. Stop() -> Play() cancels pending stop without corrupting counter.
                var p1 = ScriptPlayable<PauseTrackingBehaviour>.Create(g1);
                var o1 = ScriptPlayableOutput.Create(g1, "S1");
                o1.SetSourcePlayable(p1);
                g1.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                g1.Play();
                PlayableGraphData.UpdateAll();
                g1.Stop();
                g1.Play();
                PlayableGraphData.UpdateAll();
                Assert.Equal(0, p1.GetBehaviour().PauseCount);

                // 2. Stop() -> UpdateAll() when s_Playing.Count == 0 still delivers OnBehaviourPause!
                g1.Stop();
                PlayableGraphData.UpdateAll();
                Assert.Equal(1, p1.GetBehaviour().PauseCount);

                // 3. Stop() -> Destroy() decrements pending-stop counter cleanly.
                var p2 = ScriptPlayable<PauseTrackingBehaviour>.Create(g2);
                var o2 = ScriptPlayableOutput.Create(g2, "S2");
                o2.SetSourcePlayable(p2);
                g2.Play();
                PlayableGraphData.UpdateAll();
                g2.Stop();
                g2.Destroy();
                PlayableGraphData.FlushDestroyed();
                PlayableGraphData.UpdateAll();

                // 4. PushNotification() -> DestroyOutput() and Graph.Destroy() keep s_PendingNotifications exact
                // so a subsequent graph's notification still delivers cleanly!
                var p3 = ScriptPlayable<PauseTrackingBehaviour>.Create(g3);
                var o3a = ScriptPlayableOutput.Create(g3, "S3a");
                var o3b = ScriptPlayableOutput.Create(g3, "S3b");
                o3a.SetSourcePlayable(p3);
                o3b.SetSourcePlayable(p3);
                o3a.PushNotification(p3, new TestNotification { Payload = 1 }, null);
                o3a.PushNotification(p3, new TestNotification { Payload = 2 }, null);
                g3.DestroyOutput(o3a);
                o3b.PushNotification(p3, new TestNotification { Payload = 3 }, null);
                g3.Destroy();
                PlayableGraphData.FlushDestroyed();
                PlayableGraphData.DeliverAllNotifications();

                var p4 = ScriptPlayable<PauseTrackingBehaviour>.Create(g4);
                var o4 = ScriptPlayableOutput.Create(g4, "S4");
                o4.SetSourcePlayable(p4);
                var recv4 = new TestNotificationReceiver();
                o4.AddNotificationReceiver(recv4);
                o4.PushNotification(p4, new TestNotification { Payload = 42 }, "ok");
                PlayableGraphData.DeliverAllNotifications();
                Assert.Equal(1, recv4.Count);
                Assert.Equal(42, recv4.PayloadSum);
            }
            finally
            {
                if (g1.IsValid()) g1.Destroy();
                if (g2.IsValid()) g2.Destroy();
                if (g3.IsValid()) g3.Destroy();
                if (g4.IsValid()) g4.Destroy();
                PlayableGraphData.FlushDestroyed();
            }
        }
    }
}
