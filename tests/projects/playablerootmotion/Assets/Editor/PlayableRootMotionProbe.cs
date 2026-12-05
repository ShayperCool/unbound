using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Object = UnityEngine.Object;

/// <summary>
/// Play-mode parity probe for generic playable root motion and AnimationStream root-motion
/// properties (velocity, angularVelocity, rootMotionPosition, rootMotionRotation,
/// CopyAnimationStreamMotion) across clips, mixers, layer mixers, controller playables,
/// multi-input jobs, ProcessInputs=false, weighted/multiple outputs, and OnAnimatorMove.
/// </summary>
[InitializeOnLoad]
public static class PlayableRootMotionProbe
{
    const string Variable = "PLAYABLE_ROOT_MOTION_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<bool> s_Steps;

    static PlayableRootMotionProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state != PlayModeStateChange.EnteredPlayMode) return;
            Application.logMessageReceived += (message, stack, type) =>
            {
                if (type != LogType.Log) s_Logs.Add(type + ": " + message.Split('\n')[0]);
            };
            s_Steps = Steps();
            EditorApplication.update += Tick;
        };
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static void Tick()
    {
        bool more;
        try { more = s_Steps.MoveNext(); }
        catch (Exception e) { Put("run.threw", e.GetType().FullName + ": " + e.Message); more = false; }
        if (more) return;
        EditorApplication.update -= Tick;
        Put("complete", true);
        File.WriteAllText(Path.Combine(Environment.GetEnvironmentVariable(Variable), "values.jsonl"), s_Out.ToString());
        EditorApplication.Exit(0);
    }

    static void Put(string key, object value)
    {
        if (!s_Keys.Add(key)) key = key + "#" + s_Keys.Count;
        if (value is bool b)
        {
            s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(b ? "true" : "false").Append("}\n");
            return;
        }
        if (value is int i)
        {
            s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(i.ToString(CultureInfo.InvariantCulture)).Append("}\n");
            return;
        }
        if (value is float f)
        {
            if (float.IsNaN(f) || float.IsInfinity(f))
                s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(f.ToString(CultureInfo.InvariantCulture)).Append("\"}\n");
            else
                s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append((f == 0f ? 0f : f).ToString("G9", CultureInfo.InvariantCulture)).Append("}\n");
            return;
        }
        var text = Convert.ToString(value, CultureInfo.InvariantCulture) ?? "null";
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(Escape(text)).Append("\"}\n");
    }

    static void PutV3(string key, Vector3 v)
    {
        Put(key + ".x", v.x);
        Put(key + ".y", v.y);
        Put(key + ".z", v.z);
    }

    static void PutQ(string key, Quaternion q)
    {
        // Canonicalize quaternion sign (q == -q) for stable numeric comparison.
        if (q.w < 0f || (q.w == 0f && (q.x < 0f || (q.x == 0f && (q.y < 0f || (q.y == 0f && q.z < 0f))))))
            q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
        Put(key + ".x", q.x);
        Put(key + ".y", q.y);
        Put(key + ".z", q.z);
        Put(key + ".w", q.w);
    }

    static void PutMotion(string prefix, StreamSample m)
    {
        PutV3(prefix + ".vel", m.vel);
        PutV3(prefix + ".ang", m.ang);
        PutV3(prefix + ".rmPos", m.rmPos);
        PutQ(prefix + ".rmRot", m.rmRot);
    }

    static void PutAnimator(string prefix, Transform actor, Animator anim)
    {
        PutV3(prefix + ".pos", actor.position);
        PutQ(prefix + ".rot", actor.rotation);
        PutV3(prefix + ".dPos", anim.deltaPosition);
        PutQ(prefix + ".dRot", anim.deltaRotation);
        PutV3(prefix + ".vel", anim.velocity);
        PutV3(prefix + ".angVel", anim.angularVelocity);
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\t", "\\t");

    static void Logs(string key)
    {
        Put(key + ".logs", string.Join(" | ", s_Logs));
        s_Logs.Clear();
    }

    struct StreamSample
    {
        public Vector3 vel, ang, rmPos;
        public Quaternion rmRot;

        public static StreamSample Read(AnimationStream s) => new StreamSample
        {
            vel = s.velocity,
            ang = s.angularVelocity,
            rmPos = s.rootMotionPosition,
            rmRot = s.rootMotionRotation,
        };
    }

    struct ObserveJob : IAnimationJob
    {
        public NativeArray<StreamSample> rootOut;
        public NativeArray<StreamSample> animOut;
        public bool writeInRoot;
        public Vector3 overrideVel;
        public Vector3 overrideAng;

        public void ProcessRootMotion(AnimationStream stream)
        {
            rootOut[0] = StreamSample.Read(stream);
            if (writeInRoot)
            {
                stream.velocity = overrideVel;
                stream.angularVelocity = overrideAng;
                rootOut[1] = StreamSample.Read(stream);
            }
        }

        public void ProcessAnimation(AnimationStream stream)
        {
            animOut[0] = StreamSample.Read(stream);
        }
    }

    struct CopyInputJob : IAnimationJob
    {
        public int copyIndex;
        public NativeArray<StreamSample> samples; // 0=in0, 1=in1, 2=beforeCopy, 3=afterCopyRoot, 4=anim

        public void ProcessRootMotion(AnimationStream stream)
        {
            var in0 = stream.GetInputStream(0);
            var in1 = stream.GetInputStream(1);
            samples[0] = StreamSample.Read(in0);
            samples[1] = StreamSample.Read(in1);
            samples[2] = StreamSample.Read(stream);
            stream.CopyAnimationStreamMotion(copyIndex == 0 ? in0 : in1);
            samples[3] = StreamSample.Read(stream);
        }

        public void ProcessAnimation(AnimationStream stream)
        {
            samples[4] = StreamSample.Read(stream);
        }
    }

    sealed class MoveObserver : MonoBehaviour
    {
        public int calls;
        public Vector3 deltaPos, vel, angVel;
        public Quaternion deltaRot;

        void OnAnimatorMove()
        {
            calls++;
            var anim = GetComponent<Animator>();
            deltaPos = anim.deltaPosition;
            deltaRot = anim.deltaRotation;
            vel = anim.velocity;
            angVel = anim.angularVelocity;
            anim.ApplyBuiltinRootMotion();
        }
    }

    static AnimationClip MakeRootClip(string name, Vector3 posEnd, Vector3 eulerEndDeg, bool useEulerCurve, bool loop)
    {
        var clip = new AnimationClip { name = name };
        if (loop)
        {
            var settings = AnimationUtility.GetAnimationClipSettings(clip);
            settings.loopTime = true;
            AnimationUtility.SetAnimationClipSettings(clip, settings);
        }
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, posEnd.x));
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, posEnd.y));
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Linear(0f, 0f, 1f, posEnd.z));
        if (useEulerCurve)
        {
            clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.x", AnimationCurve.Linear(0f, 0f, 1f, eulerEndDeg.x));
            clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.y", AnimationCurve.Linear(0f, 0f, 1f, eulerEndDeg.y));
            clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.z", AnimationCurve.Linear(0f, 0f, 1f, eulerEndDeg.z));
        }
        else
        {
            var q0 = Quaternion.identity;
            var q1 = Quaternion.Euler(eulerEndDeg);
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Linear(0f, q0.x, 1f, q1.x));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Linear(0f, q0.y, 1f, q1.y));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Linear(0f, q0.z, 1f, q1.z));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Linear(0f, q0.w, 1f, q1.w));
        }
        return clip;
    }

    static AnimationClip MakeChildOnlyClip(string name)
    {
        var clip = new AnimationClip { name = name };
        clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 5f));
        return clip;
    }

    static (GameObject parent, Transform actor, Animator anim) MakeRig(string name, bool scaledParent, bool applyRootMotion, bool moveCallback = false)
    {
        var parent = new GameObject(name + "Parent");
        if (scaledParent)
        {
            parent.transform.SetPositionAndRotation(new Vector3(10f, 0f, 4f), Quaternion.Euler(0f, 30f, 0f));
            parent.transform.localScale = new Vector3(2f, 1f, 0.5f);
        }
        var actorGo = new GameObject(name);
        actorGo.transform.SetParent(parent.transform, false);
        actorGo.transform.localPosition = new Vector3(2f, 0f, 1f);
        actorGo.transform.localRotation = Quaternion.Euler(0f, 20f, 0f);
        var child = new GameObject("Child");
        child.transform.SetParent(actorGo.transform, false);
        var anim = actorGo.AddComponent<Animator>();
        anim.applyRootMotion = applyRootMotion;
        if (moveCallback) actorGo.AddComponent<MoveObserver>();
        return (parent, actorGo.transform, anim);
    }

    static IEnumerator<bool> Steps()
    {
        yield return true;

        // Shared clips:
        // clipA: +4 X translate, +90 deg Y turn (Euler curve, looping)
        // clipB: +3 Z translate, +90 deg X turn (Euler curve, looping)
        // clipQuat: +2 X +1 Y translate, +60 deg Y +30 deg Z (Quaternion curve, non-looping)
        // clipChild: only moves Child.y (no root curves)
        var clipA = MakeRootClip("ClipA", new Vector3(4f, 0f, 0f), new Vector3(0f, 90f, 0f), useEulerCurve: true, loop: true);
        var clipB = MakeRootClip("ClipB", new Vector3(0f, 0f, 3f), new Vector3(90f, 0f, 0f), useEulerCurve: true, loop: true);
        var clipQuat = MakeRootClip("ClipQuat", new Vector3(2f, 1f, 0f), new Vector3(0f, 60f, 30f), useEulerCurve: false, loop: false);
        var clipChild = MakeChildOnlyClip("ClipChild");

        RunClipJob("clipJob.eulerScaled", clipA, scaledParent: true, applyRootMotion: true, moveCallback: false, speed: 1f, new[] { 0f, 0.25f, 0.5f, 0.5f });
        RunClipJob("clipJob.quatScaled", clipQuat, scaledParent: true, applyRootMotion: true, moveCallback: false, speed: 1f, new[] { 0f, 0.25f, 0.25f });
        RunClipJob("clipJob.reverse", clipA, scaledParent: false, applyRootMotion: true, moveCallback: false, speed: -1f, new[] { 0f, 0.25f, 0.5f });
        RunClipJob("clipJob.rootMotionOff", clipA, scaledParent: true, applyRootMotion: false, moveCallback: false, speed: 1f, new[] { 0f, 0.25f });
        RunClipJob("clipJob.callbackMotionOff", clipA, scaledParent: true, applyRootMotion: false, moveCallback: true, speed: 1f, new[] { 0f, 0.25f });

        RunMixer("mixer.unit05", clipA, clipB, 0.5f, 0.5f);
        RunMixer("mixer.under03", clipA, clipB, 0.3f, 0.3f);
        RunMixer("mixer.over08_06", clipA, clipB, 0.8f, 0.6f);
        RunMixer("mixer.onlyA", clipA, clipB, 1f, 0f);
        RunMixer("mixer.onlyB", clipA, clipB, 0f, 1f);

        RunLayerMixer("layer.override04", clipA, clipB, weight1: 0.4f, additive: false, maskOutRoot: false);
        RunLayerMixer("layer.override10", clipA, clipB, weight1: 1.0f, additive: false, maskOutRoot: false);
        RunLayerMixer("layer.override00", clipA, clipB, weight1: 0.0f, additive: false, maskOutRoot: false);
        RunLayerMixer("layer.additive05", clipA, clipB, weight1: 0.5f, additive: true, maskOutRoot: false);
        RunLayerMixer("layer.additive10", clipA, clipB, weight1: 1.0f, additive: true, maskOutRoot: false);
        RunLayerMixer("layer.unanimatedRoot", clipA, clipChild, weight1: 1.0f, additive: false, maskOutRoot: false);
        RunLayerMixer("layer.maskedOutRoot", clipA, clipB, weight1: 1.0f, additive: false, maskOutRoot: true);
        var clipBScale = MakeRootClip("ClipBScale", new Vector3(0f, 0f, 3f), new Vector3(90f, 0f, 0f), useEulerCurve: true, loop: true);
        clipBScale.SetCurve("", typeof(Transform), "m_LocalScale.x", AnimationCurve.Linear(0f, 1f, 1f, 3f));
        clipBScale.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 5f));
        RunLayerMixer("layer.maskedOutRootOff", clipA, clipBScale, weight1: 1.0f, additive: false, maskOutRoot: true, applyRootMotion: false, recordExtra: true);
        RunLayerMixer("layer.maskedOutRootScale", clipA, clipBScale, weight1: 1.0f, additive: false, maskOutRoot: true, applyRootMotion: true, recordExtra: true);

        RunControllerJob("ctrlJob.read", clipA, writeOverride: false);
        RunControllerJob("ctrlJob.override", clipA, writeOverride: true);

        RunCopyMotion("copyMotion.copyIn0", clipA, clipB, copyIndex: 0);
        RunCopyMotion("copyMotion.copyIn1", clipA, clipB, copyIndex: 1);
        RunNoProcessInputs("noProcessInputs.setVel", clipA);

        RunWeightedOutputs("outputs.singleHalf", clipA, clipB, twoOutputs: false);
        RunWeightedOutputs("outputs.twoBlend", clipA, clipB, twoOutputs: true);

        Object.DestroyImmediate(clipBScale);

        Object.DestroyImmediate(clipA);
        Object.DestroyImmediate(clipB);
        Object.DestroyImmediate(clipQuat);
        Object.DestroyImmediate(clipChild);
        Logs("all");
    }

    static void RunClipJob(string prefix, AnimationClip clip, bool scaledParent, bool applyRootMotion, bool moveCallback, float speed, float[] steps)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent, applyRootMotion, moveCallback);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(graph, clip);
            cp.SetSpeed(speed);
            if (speed < 0f) cp.SetTime(0.6);
            var job = AnimationScriptPlayable.Create(graph, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, cp, 0, 1f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            for (int i = 0; i < steps.Length; i++)
            {
                rootOut[0] = default;
                animOut[0] = default;
                graph.Evaluate(steps[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
            if (moveCallback)
            {
                var obs = actor.GetComponent<MoveObserver>();
                Put($"{prefix}.cbCalls", obs.calls);
                PutV3($"{prefix}.cbDPos", obs.deltaPos);
                PutQ($"{prefix}.cbDRot", obs.deltaRot);
            }
        }
        finally
        {
            graph.Destroy();
            rootOut.Dispose();
            animOut.Dispose();
            Object.DestroyImmediate(parent);
        }
    }

    static void RunMixer(string prefix, AnimationClip clipA, AnimationClip clipB, float w0, float w1)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var mixer = AnimationMixerPlayable.Create(graph, 2);
            var cpA = AnimationClipPlayable.Create(graph, clipA);
            var cpB = AnimationClipPlayable.Create(graph, clipB);
            graph.Connect(cpA, 0, mixer, 0);
            graph.Connect(cpB, 0, mixer, 1);
            mixer.SetInputWeight(0, w0);
            mixer.SetInputWeight(1, w1);
            var job = AnimationScriptPlayable.Create(graph, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, mixer, 0, 1f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.4f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally
        {
            graph.Destroy();
            rootOut.Dispose();
            animOut.Dispose();
            Object.DestroyImmediate(parent);
        }
    }

    static void RunLayerMixer(string prefix, AnimationClip clip0, AnimationClip clip1, float weight1, bool additive, bool maskOutRoot, bool applyRootMotion = true, bool recordExtra = false)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: applyRootMotion);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var mask = maskOutRoot ? new AvatarMask() : null;
        if (mask != null)
        {
            mask.transformCount = 2;
            mask.SetTransformPath(0, "");
            mask.SetTransformActive(0, false);
            mask.SetTransformPath(1, "Child");
            mask.SetTransformActive(1, true);
        }
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var lm = AnimationLayerMixerPlayable.Create(graph, 2);
            var cp0 = AnimationClipPlayable.Create(graph, clip0);
            var cp1 = AnimationClipPlayable.Create(graph, clip1);
            graph.Connect(cp0, 0, lm, 0);
            graph.Connect(cp1, 0, lm, 1);
            lm.SetInputWeight(0, 1f);
            lm.SetInputWeight(1, weight1);
            lm.SetLayerAdditive(1, additive);
            if (mask != null) lm.SetLayerMaskFromAvatarMask(1, mask);
            var job = AnimationScriptPlayable.Create(graph, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, lm, 0, 1f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.4f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
            if (recordExtra)
            {
                PutV3($"{prefix}.localPos", actor.localPosition);
                PutQ($"{prefix}.localRot", actor.localRotation);
                PutV3($"{prefix}.localScale", actor.localScale);
                PutV3($"{prefix}.childPos", actor.Find("Child").localPosition);
            }
        }
        finally
        {
            graph.Destroy();
            rootOut.Dispose();
            animOut.Dispose();
            if (mask != null) Object.DestroyImmediate(mask);
            Object.DestroyImmediate(parent);
        }
    }

    static void RunControllerJob(string prefix, AnimationClip clip, bool writeOverride)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: true);
        var ctrl = new AnimatorController { name = prefix + "Ctrl" };
        ctrl.AddLayer("Base");
        var state = ctrl.layers[0].stateMachine.AddState("Play");
        state.motion = clip;
        ctrl.layers[0].stateMachine.defaultState = state;

        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var job = AnimationScriptPlayable.Create(graph, new ObserveJob
            {
                rootOut = rootOut,
                animOut = animOut,
                writeInRoot = writeOverride,
                overrideVel = new Vector3(1f, 2f, -3f),
                overrideAng = new Vector3(0.4f, -0.8f, 0.2f),
            }, 1);
            job.ConnectInput(0, acp, 0, 1f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.25f);
            PutMotion($"{prefix}.root", rootOut[0]);
            if (writeOverride) PutMotion($"{prefix}.written", rootOut[1]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally
        {
            graph.Destroy();
            rootOut.Dispose();
            animOut.Dispose();
            Object.DestroyImmediate(ctrl);
            Object.DestroyImmediate(parent);
        }
    }

    static void RunCopyMotion(string prefix, AnimationClip clipA, AnimationClip clipB, int copyIndex)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: true);
        var samples = new NativeArray<StreamSample>(5, Allocator.Persistent);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(graph, clipA);
            var cpB = AnimationClipPlayable.Create(graph, clipB);
            var job = AnimationScriptPlayable.Create(graph, new CopyInputJob { copyIndex = copyIndex, samples = samples }, 2);
            job.ConnectInput(0, cpA, 0, 0.3f);
            job.ConnectInput(1, cpB, 0, 0.7f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.4f);
            PutMotion($"{prefix}.in0", samples[0]);
            PutMotion($"{prefix}.in1", samples[1]);
            PutMotion($"{prefix}.before", samples[2]);
            PutMotion($"{prefix}.copied", samples[3]);
            PutMotion($"{prefix}.anim", samples[4]);
            PutAnimator(prefix, actor, anim);
        }
        finally
        {
            graph.Destroy();
            samples.Dispose();
            Object.DestroyImmediate(parent);
        }
    }

    static void RunNoProcessInputs(string prefix, AnimationClip clipA)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(graph, clipA);
            var job = AnimationScriptPlayable.Create(graph, new ObserveJob
            {
                rootOut = rootOut,
                animOut = animOut,
                writeInRoot = true,
                overrideVel = new Vector3(2f, -1f, 3f),
                overrideAng = new Vector3(0.3f, 0.6f, -0.2f),
            }, 1);
            job.SetProcessInputs(false);
            job.ConnectInput(0, cpA, 0, 1f);
            AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(job);
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.25f);
            PutMotion($"{prefix}.before", rootOut[0]);
            PutMotion($"{prefix}.written", rootOut[1]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally
        {
            graph.Destroy();
            rootOut.Dispose();
            animOut.Dispose();
            Object.DestroyImmediate(parent);
        }
    }

    static void RunWeightedOutputs(string prefix, AnimationClip clipA, AnimationClip clipB, bool twoOutputs)
    {
        var (parent, actor, anim) = MakeRig(prefix, scaledParent: true, applyRootMotion: true);
        var graph = PlayableGraph.Create(prefix);
        try
        {
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(graph, clipA);
            var outA = AnimationPlayableOutput.Create(graph, "OutA", anim);
            outA.SetSourcePlayable(cpA);
            outA.SetWeight(twoOutputs ? 1f : 0.5f);
            if (twoOutputs)
            {
                var cpB = AnimationClipPlayable.Create(graph, clipB);
                var outB = AnimationPlayableOutput.Create(graph, "OutB", anim);
                outB.SetSourcePlayable(cpB);
                outB.SetWeight(0.5f);
            }
            graph.Play();

            graph.Evaluate(0f);
            graph.Evaluate(0.4f);
            PutAnimator(prefix, actor, anim);
        }
        finally
        {
            graph.Destroy();
            Object.DestroyImmediate(parent);
        }
    }
}
