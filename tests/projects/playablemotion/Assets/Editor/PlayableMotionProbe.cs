using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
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
/// Play-mode parity probe for AnimationOffsetPlayable, AnimationMotionXToDeltaPlayable,
/// AnimationRemoveScalePlayable, AnimationPosePlayable, and composed humanoid playable
/// root-motion graphs.
/// </summary>
[InitializeOnLoad]
public static class PlayableMotionProbe
{
    const string Variable = "PLAYABLE_MOTION_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<bool> s_Steps;

    static PlayableMotionProbe()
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

    // ------------------------------------------------------------------ serialization helpers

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

    static void PutAnimator(string prefix, Transform actor, Animator anim, bool includeRoot = true)
    {
        PutV3(prefix + ".pos", actor.position);
        PutQ(prefix + ".rot", actor.rotation);
        PutV3(prefix + ".dPos", anim.deltaPosition);
        PutQ(prefix + ".dRot", anim.deltaRotation);
        PutV3(prefix + ".vel", anim.velocity);
        PutV3(prefix + ".angVel", anim.angularVelocity);
        if (includeRoot)
        {
            PutV3(prefix + ".rPos", anim.rootPosition);
            PutQ(prefix + ".rRot", anim.rootRotation);
        }
        if (anim.isHuman)
        {
            var hips = anim.GetBoneTransform(HumanBodyBones.Hips);
            if (hips != null)
            {
                PutV3(prefix + ".hipsPos", hips.position);
                PutQ(prefix + ".hipsRot", hips.rotation);
            }
        }
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\t", "\\t");

    static void Logs(string key)
    {
        Put(key + ".logs", string.Join(" | ", s_Logs));
        s_Logs.Clear();
    }

    // ------------------------------------------------------------------ internal playable helpers

    static readonly Assembly s_AnimAsm = typeof(AnimationClipPlayable).Assembly;
    static readonly Type s_OffsetType = s_AnimAsm.GetType("UnityEngine.Animations.AnimationOffsetPlayable", true);
    static readonly Type s_M2DType = s_AnimAsm.GetType("UnityEngine.Animations.AnimationMotionXToDeltaPlayable", true);
    static readonly Type s_RemScaleType = s_AnimAsm.GetType("UnityEngine.Animations.AnimationRemoveScalePlayable", true);
    static readonly Type s_PoseType = s_AnimAsm.GetType("UnityEngine.Animations.AnimationPosePlayable", true);

    static Playable ToPlayable(object box) =>
        (Playable)box.GetType().GetMethod("op_Implicit", BindingFlags.Public | BindingFlags.Static, null, new[] { box.GetType() }, null)
            .Invoke(null, new[] { box });

    static object CreateOffset(PlayableGraph graph, Vector3 pos, Quaternion rot, int inputCount) =>
        s_OffsetType.GetMethod("Create", BindingFlags.Public | BindingFlags.Static)
            .Invoke(null, new object[] { graph, pos, rot, inputCount });

    static Vector3 OffsetGetPos(object p) => (Vector3)s_OffsetType.GetMethod("GetPosition").Invoke(p, null);
    static Quaternion OffsetGetRot(object p) => (Quaternion)s_OffsetType.GetMethod("GetRotation").Invoke(p, null);
    static void OffsetSetPos(object p, Vector3 v) => s_OffsetType.GetMethod("SetPosition").Invoke(p, new object[] { v });
    static void OffsetSetRot(object p, Quaternion q) => s_OffsetType.GetMethod("SetRotation").Invoke(p, new object[] { q });

    static object CreateM2D(PlayableGraph graph) =>
        s_M2DType.GetMethod("Create", BindingFlags.Public | BindingFlags.Static)
            .Invoke(null, new object[] { graph });

    static bool M2DIsAbsolute(object p) => (bool)s_M2DType.GetMethod("IsAbsoluteMotion").Invoke(p, null);
    static void M2DSetAbsolute(object p, bool v) => s_M2DType.GetMethod("SetAbsoluteMotion").Invoke(p, new object[] { v });

    static object CreateRemoveScale(PlayableGraph graph, int inputCount) =>
        s_RemScaleType.GetMethod("Create", BindingFlags.Public | BindingFlags.Static)
            .Invoke(null, new object[] { graph, inputCount });

    static object CreatePose(PlayableGraph graph) =>
        s_PoseType.GetMethod("Create", BindingFlags.Public | BindingFlags.Static)
            .Invoke(null, new object[] { graph });

    static bool PoseGetMustReadPrev(object p) => (bool)s_PoseType.GetMethod("GetMustReadPreviousPose").Invoke(p, null);
    static void PoseSetMustReadPrev(object p, bool v) => s_PoseType.GetMethod("SetMustReadPreviousPose").Invoke(p, new object[] { v });
    static bool PoseGetReadDefault(object p) => (bool)s_PoseType.GetMethod("GetReadDefaultPose").Invoke(p, null);
    static void PoseSetReadDefault(object p, bool v) => s_PoseType.GetMethod("SetReadDefaultPose").Invoke(p, new object[] { v });
    static bool PoseGetApplyFootIK(object p) => (bool)s_PoseType.GetMethod("GetApplyFootIK").Invoke(p, null);
    static void PoseSetApplyFootIK(object p, bool v) => s_PoseType.GetMethod("SetApplyFootIK").Invoke(p, new object[] { v });

    static void ClipSetOverrideLoopTime(AnimationClipPlayable clip, bool v) =>
        typeof(AnimationClipPlayable).GetMethod("SetOverrideLoopTime", BindingFlags.Instance | BindingFlags.NonPublic)
            .Invoke(clip, new object[] { v });

    static void ClipSetLoopTime(AnimationClipPlayable clip, bool v) =>
        typeof(AnimationClipPlayable).GetMethod("SetLoopTime", BindingFlags.Instance | BindingFlags.NonPublic)
            .Invoke(clip, new object[] { v });

    static bool ClipGetRemoveStartOffset(AnimationClipPlayable clip) =>
        (bool)typeof(AnimationClipPlayable).GetMethod("GetRemoveStartOffset", BindingFlags.Instance | BindingFlags.NonPublic)
            .Invoke(clip, null);

    static void ClipSetRemoveStartOffset(AnimationClipPlayable clip, bool v) =>
        typeof(AnimationClipPlayable).GetMethod("SetRemoveStartOffset", BindingFlags.Instance | BindingFlags.NonPublic)
            .Invoke(clip, new object[] { v });

    // ------------------------------------------------------------------ jobs & observers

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
        public bool skipStreamMotion;
        public bool writeInRoot;
        public Vector3 overrideVel;
        public Vector3 overrideAng;

        public void ProcessRootMotion(AnimationStream stream)
        {
            if (skipStreamMotion)
            {
                rootOut[0] = new StreamSample { rmRot = Quaternion.identity };
                return;
            }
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
            if (skipStreamMotion)
            {
                animOut[0] = new StreamSample { rmRot = Quaternion.identity };
                return;
            }
            animOut[0] = StreamSample.Read(stream);
        }
    }

    struct CopyInputJob : IAnimationJob
    {
        public int copyIndex;
        public NativeArray<StreamSample> samples; // 0=in0, 1=in1, 2=before, 3=afterCopy, 4=anim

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

    // ------------------------------------------------------------------ clips & rigs

    static AnimationClip MakeRootClip(string name, Vector3 posStart, Vector3 posEnd, Vector3 eulerStartDeg, Vector3 eulerEndDeg, bool loop, bool withScale = false)
    {
        var clip = new AnimationClip { name = name };
        if (loop)
        {
            var settings = AnimationUtility.GetAnimationClipSettings(clip);
            settings.loopTime = true;
            AnimationUtility.SetAnimationClipSettings(clip, settings);
        }
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, posStart.x, 1f, posEnd.x));
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, posStart.y, 1f, posEnd.y));
        clip.SetCurve("", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Linear(0f, posStart.z, 1f, posEnd.z));
        clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.x", AnimationCurve.Linear(0f, eulerStartDeg.x, 1f, eulerEndDeg.x));
        clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.y", AnimationCurve.Linear(0f, eulerStartDeg.y, 1f, eulerEndDeg.y));
        clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.z", AnimationCurve.Linear(0f, eulerStartDeg.z, 1f, eulerEndDeg.z));
        if (withScale)
        {
            clip.SetCurve("", typeof(Transform), "m_LocalScale.x", AnimationCurve.Linear(0f, 1f, 1f, 3f));
            clip.SetCurve("", typeof(Transform), "m_LocalScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f));
            clip.SetCurve("", typeof(Transform), "m_LocalScale.z", AnimationCurve.Linear(0f, 1f, 1f, 0.5f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalScale.x", AnimationCurve.Linear(0f, 1f, 1f, 4f));
        }
        clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 5f));
        return clip;
    }

    static AnimationClip MakeChildOnlyClip(string name)
    {
        var clip = new AnimationClip { name = name };
        clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 5f));
        return clip;
    }

    static (GameObject parent, Transform actor, Animator anim) MakeGenericRig(string name, bool scaledParent, bool applyRootMotion, bool moveCallback = false, Vector3? actorScale = null)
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
        if (actorScale.HasValue) actorGo.transform.localScale = actorScale.Value;
        var child = new GameObject("Child");
        child.transform.SetParent(actorGo.transform, false);
        var anim = actorGo.AddComponent<Animator>();
        anim.applyRootMotion = applyRootMotion;
        if (moveCallback) actorGo.AddComponent<MoveObserver>();
        return (parent, actorGo.transform, anim);
    }

    static (GameObject instance, Transform actor, Animator anim) MakeHumanRig(bool applyRootMotion, bool moveCallback = false, bool initialTransform = false, Vector3? scale = null)
    {
        var instance = Object.Instantiate(Resources.Load<GameObject>("HumanA"));
        var anim = instance.GetComponent<Animator>();
        anim.applyRootMotion = applyRootMotion;
        if (initialTransform)
        {
            instance.transform.position = new Vector3(2f, 0.5f, -1f);
            instance.transform.rotation = Quaternion.Euler(0f, 35f, 0f);
        }
        if (scale.HasValue) instance.transform.localScale = scale.Value;
        if (moveCallback) instance.AddComponent<MoveObserver>();
        return (instance, instance.transform, anim);
    }

    static AnimationClip ControllerClip(string controllerName) =>
        Resources.Load<RuntimeAnimatorController>(controllerName).animationClips[0];

    // ------------------------------------------------------------------ main sequence

    static IEnumerator<bool> Steps()
    {
        yield return true;

        var clipA = MakeRootClip("ClipA", new Vector3(1f, 0f, 0f), new Vector3(5f, 0f, 0f), new Vector3(0f, 10f, 0f), new Vector3(0f, 100f, 0f), loop: true);
        var clipB = MakeRootClip("ClipB", Vector3.zero, new Vector3(0f, 0f, 3f), Vector3.zero, new Vector3(0f, 60f, 0f), loop: true);
        var clipScale = MakeRootClip("ClipScale", Vector3.zero, new Vector3(4f, 0f, 0f), Vector3.zero, new Vector3(0f, 90f, 0f), loop: true, withScale: true);
        var clipChild = MakeChildOnlyClip("ClipChild");

        // --- Group A: AnimationOffsetPlayable ---
        TestOffsetDefaults();
        TestOffsetGenericDirect("offset.genericDirectOn", clipA, applyRootMotion: true, moveCallback: false);
        TestOffsetGenericDirect("offset.genericDirectOff", clipA, applyRootMotion: false, moveCallback: false);
        TestOffsetGenericDirect("offset.genericCallback", clipA, applyRootMotion: false, moveCallback: true);
        TestOffsetGenericChained("offset.genericChained", clipA);
        TestOffsetGenericUnanimated("offset.genericUnanimOn", clipChild, applyRootMotion: true);
        TestOffsetGenericUnanimated("offset.genericUnanimOff", clipChild, applyRootMotion: false);
        TestOffsetGenericUnanimatedBound("offset.genericUnanimBoundOn", clipA, clipChild, applyRootMotion: true);
        TestOffsetGenericUnanimatedBound("offset.genericUnanimBoundOff", clipA, clipChild, applyRootMotion: false);
        TestOffsetGenericMixed("offset.genericMixedOn", clipA, clipB, applyRootMotion: true);
        TestOffsetGenericMixed("offset.genericMixedOff", clipA, clipB, applyRootMotion: false);
        TestOffsetHuman("offset.humanDirectOn", applyRootMotion: true);
        TestOffsetHuman("offset.humanDirectOff", applyRootMotion: false);

        // --- Group B: AnimationMotionXToDeltaPlayable ---
        TestM2DDefaults(clipA);
        TestM2DGeneric("m2d.genericAbsOn", clipA, absolute: true, applyRootMotion: true, withOffset: false, removeStartOffset: false);
        TestM2DGeneric("m2d.genericAbsOnRso", clipA, absolute: true, applyRootMotion: true, withOffset: false, removeStartOffset: true);
        TestM2DGeneric("m2d.genericRelOn", clipA, absolute: false, applyRootMotion: true, withOffset: false, removeStartOffset: false);
        TestM2DGeneric("m2d.genericAbsOff", clipA, absolute: true, applyRootMotion: false, withOffset: false, removeStartOffset: false);
        TestM2DGeneric("m2d.genericRelOff", clipA, absolute: false, applyRootMotion: false, withOffset: false, removeStartOffset: false);
        TestM2DGeneric("m2d.genericOffsetAbs", clipA, absolute: true, applyRootMotion: true, withOffset: true, removeStartOffset: false);
        TestM2DGeneric("m2d.genericOffsetRel", clipA, absolute: false, applyRootMotion: true, withOffset: true, removeStartOffset: false);
        TestM2DGenericMixer("m2d.genericMixer", clipA, clipB);
        TestM2DHuman("m2d.humanAbsOn", absolute: true, applyRootMotion: true, withOffset: false, removeStartOffset: false);
        TestM2DHuman("m2d.humanAbsOnRso", absolute: true, applyRootMotion: true, withOffset: false, removeStartOffset: true);
        TestM2DHuman("m2d.humanRelOn", absolute: false, applyRootMotion: true, withOffset: false, removeStartOffset: false);
        TestM2DHuman("m2d.humanOffsetAbs", absolute: true, applyRootMotion: true, withOffset: true, removeStartOffset: false);
        TestM2DHuman("m2d.humanAbsOff", absolute: true, applyRootMotion: false, withOffset: false, removeStartOffset: false);
        TestM2DHuman("m2d.humanRelOff", absolute: false, applyRootMotion: false, withOffset: false, removeStartOffset: false);

        // --- Group C: AnimationRemoveScalePlayable ---
        TestRemoveScaleGeneric("remScale.genericDirectOn", clipScale, applyRootMotion: true, underM2D: false);
        TestRemoveScaleGeneric("remScale.genericDirectOff", clipScale, applyRootMotion: false, underM2D: false);
        TestRemoveScaleGeneric("remScale.genericUnderM2D", clipScale, applyRootMotion: true, underM2D: true);
        TestRemoveScaleHuman("remScale.humanDirect", underM2D: false);
        TestRemoveScaleHuman("remScale.humanUnderM2D", underM2D: true);

        // --- Group D: AnimationPosePlayable ---
        // Note: connecting an AnimationPosePlayable to an AnimationPlayableOutput crashes
        // the Unity 6000.0.71f1 Editor on evaluation; only its defaults/setters are recorded.
        TestPoseDefaults();

        // --- Group E: Humanoid output graph shapes ---
        TestHumanSharedClip("human.sharedClip");
        TestHumanControllerUnderMixer("human.ctrlUnderMixer");
        TestHumanControllerUnderLayer("human.ctrlUnderLayer");
        TestHumanControllerUnderJob("human.ctrlUnderJobRead", writeOverride: false);
        TestHumanControllerUnderJob("human.ctrlUnderJobWrite", writeOverride: true);
        TestHumanJobWriteVel("human.jobWriteVel", moveCallback: false);
        TestHumanJobWriteVel("human.jobWriteVelCb", moveCallback: true);
        TestHumanCopyMotion("human.copyMotion0", copyIndex: 0);
        TestHumanCopyMotion("human.copyMotion1", copyIndex: 1);
        TestHumanNoProcessInputs("human.noProcessInputs");
        TestHumanFractionalOutput("human.fractionalOutput");
        TestHumanTwoOutputs("human.twoOutputs");
        TestHumanAttachedController("human.attachedCtrlHalf", outputWeight: 0.5f);
        TestHumanAttachedController("human.attachedCtrlFull", outputWeight: 1.0f);
        foreach (var step in TestHumanAttachedControllerDeferred("human.attachedCtrlDeferredHalf", outputWeight: 0.5f)) yield return step;
        TestHumanMirroredMixer("human.mirroredMixer", moveCallback: false);
        TestHumanMirroredMixer("human.mirroredMixerCb", moveCallback: true);
        TestHumanOverrideLoopTime("human.overrideLoopOff", "HumanA", loopOverride: false);
        TestHumanOverrideLoopTime("human.overrideLoopOn", "HumanSetOrigOnce", loopOverride: true);
        TestHumanOnAnimatorMoveLayer("human.moveLayerOff", applyRootMotion: false);
        TestHumanOnAnimatorMoveLayer("human.moveLayerOn", applyRootMotion: true);

        Object.DestroyImmediate(clipA);
        Object.DestroyImmediate(clipB);
        Object.DestroyImmediate(clipScale);
        Object.DestroyImmediate(clipChild);
        Logs("all");
    }

    // ------------------------------------------------------------------ Group A: Offset

    static void TestOffsetDefaults()
    {
        var g = PlayableGraph.Create("offset.defaults");
        try
        {
            var off = CreateOffset(g, new Vector3(1f, 2f, 3f), new Quaternion(0f, 2f, 0f, 2f), 1);
            PutV3("offset.defaults.pos", OffsetGetPos(off));
            PutQ("offset.defaults.rotNorm", OffsetGetRot(off));
            OffsetSetPos(off, new Vector3(-2f, 0.5f, 4f));
            OffsetSetRot(off, Quaternion.Euler(0f, 60f, 0f));
            PutV3("offset.defaults.posAfter", OffsetGetPos(off));
            PutQ("offset.defaults.rotAfter", OffsetGetRot(off));
        }
        finally { g.Destroy(); }
    }

    static void TestOffsetGenericDirect(string prefix, AnimationClip clip, bool applyRootMotion, bool moveCallback)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: true, applyRootMotion: applyRootMotion, moveCallback: moveCallback);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, clip);
            var off = CreateOffset(g, new Vector3(1f, 2f, -3f), Quaternion.Euler(0f, 45f, 0f), 1);
            var offP = ToPlayable(off);
            g.Connect(cp, 0, offP, 0);
            offP.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion && !moveCallback }, 1);
            job.ConnectInput(0, offP, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.25f, 0.25f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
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
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestOffsetGenericChained(string prefix, AnimationClip clip)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: false, applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, clip);
            var off1 = ToPlayable(CreateOffset(g, new Vector3(2f, 0f, 0f), Quaternion.Euler(0f, 90f, 0f), 1));
            var off2 = ToPlayable(CreateOffset(g, new Vector3(0f, 3f, 1f), Quaternion.Euler(0f, 0f, 30f), 1));
            g.Connect(cp, 0, off1, 0); off1.SetInputWeight(0, 1f);
            g.Connect(off1, 0, off2, 0); off2.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, off2, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            g.Evaluate(0f);
            g.Evaluate(0.25f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestOffsetGenericUnanimated(string prefix, AnimationClip clipChild, bool applyRootMotion)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: false, applyRootMotion: applyRootMotion);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, clipChild);
            var off = ToPlayable(CreateOffset(g, new Vector3(3f, -1f, 2f), Quaternion.Euler(0f, 40f, 0f), 1));
            g.Connect(cp, 0, off, 0); off.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, off, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            g.Evaluate(0f);
            g.Evaluate(0.25f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestOffsetGenericUnanimatedBound(string prefix, AnimationClip clipRoot, AnimationClip clipChild, bool applyRootMotion)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: false, applyRootMotion: applyRootMotion);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpRoot = AnimationClipPlayable.Create(g, clipRoot);
            var cpChild = AnimationClipPlayable.Create(g, clipChild);
            var off = ToPlayable(CreateOffset(g, new Vector3(3f, -1f, 2f), Quaternion.Euler(0f, 40f, 0f), 1));
            g.Connect(cpChild, 0, off, 0); off.SetInputWeight(0, 1f);
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(cpRoot, 0, mixer, 0); mixer.SetInputWeight(0, 0f);
            g.Connect(off, 0, mixer, 1); mixer.SetInputWeight(1, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, mixer, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            g.Evaluate(0f);
            g.Evaluate(0.25f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestOffsetGenericMixed(string prefix, AnimationClip clipA, AnimationClip clipB, bool applyRootMotion)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: false, applyRootMotion: applyRootMotion);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var offA = ToPlayable(CreateOffset(g, new Vector3(2f, 0f, 0f), Quaternion.Euler(0f, 30f, 0f), 1));
            var offB = ToPlayable(CreateOffset(g, new Vector3(0f, 0f, 4f), Quaternion.Euler(0f, -60f, 0f), 1));
            g.Connect(AnimationClipPlayable.Create(g, clipA), 0, offA, 0); offA.SetInputWeight(0, 1f);
            g.Connect(AnimationClipPlayable.Create(g, clipB), 0, offB, 0); offB.SetInputWeight(0, 1f);
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(offA, 0, mixer, 0); mixer.SetInputWeight(0, 0.4f);
            g.Connect(offB, 0, mixer, 1); mixer.SetInputWeight(1, 0.6f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, mixer, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            g.Evaluate(0f);
            g.Evaluate(0.3f);
            PutMotion($"{prefix}.root", rootOut[0]);
            PutMotion($"{prefix}.anim", animOut[0]);
            PutAnimator(prefix, actor, anim);
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestOffsetHuman(string prefix, bool applyRootMotion)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion, initialTransform: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var off = ToPlayable(CreateOffset(g, new Vector3(1.5f, 0f, -2f), Quaternion.Euler(0f, 50f, 0f), 1));
            g.Connect(cp, 0, off, 0); off.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, off, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    // ------------------------------------------------------------------ Group B: MotionXToDelta

    static void TestM2DDefaults(AnimationClip clip)
    {
        var g = PlayableGraph.Create("m2d.defaults");
        try
        {
            var m2d = CreateM2D(g);
            Put("m2d.defaults.abs", M2DIsAbsolute(m2d));
            M2DSetAbsolute(m2d, false);
            Put("m2d.defaults.absFalse", M2DIsAbsolute(m2d));
            M2DSetAbsolute(m2d, true);
            Put("m2d.defaults.absTrue", M2DIsAbsolute(m2d));
            var cp = AnimationClipPlayable.Create(g, clip);
            Put("m2d.defaults.rso", ClipGetRemoveStartOffset(cp));
            ClipSetRemoveStartOffset(cp, true);
            Put("m2d.defaults.rsoTrue", ClipGetRemoveStartOffset(cp));
        }
        finally { g.Destroy(); }
    }

    static void TestM2DGeneric(string prefix, AnimationClip clip, bool absolute, bool applyRootMotion, bool withOffset, bool removeStartOffset)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: true, applyRootMotion: applyRootMotion);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, clip);
            ClipSetRemoveStartOffset(cp, removeStartOffset);
            Playable src = cp;
            if (withOffset)
            {
                var off = ToPlayable(CreateOffset(g, new Vector3(3f, 1f, -2f), Quaternion.Euler(0f, 45f, 0f), 1));
                g.Connect(src, 0, off, 0); off.SetInputWeight(0, 1f);
                src = off;
            }
            var m2dObj = CreateM2D(g);
            M2DSetAbsolute(m2dObj, absolute);
            var m2d = ToPlayable(m2dObj);
            g.Connect(src, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, m2d, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.25f, 0.25f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestM2DGenericMixer(string prefix, AnimationClip clipA, AnimationClip clipB)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: true, applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(AnimationClipPlayable.Create(g, clipA), 0, mixer, 0); mixer.SetInputWeight(0, 0.4f);
            g.Connect(AnimationClipPlayable.Create(g, clipB), 0, mixer, 1); mixer.SetInputWeight(1, 0.6f);
            var m2dObj = CreateM2D(g);
            M2DSetAbsolute(m2dObj, false);
            var m2d = ToPlayable(m2dObj);
            g.Connect(mixer, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, m2d, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.25f, 0.25f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestM2DHuman(string prefix, bool absolute, bool applyRootMotion, bool withOffset, bool removeStartOffset)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion, initialTransform: true, scale: new Vector3(1.5f, 1.5f, 1.5f));
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            ClipSetRemoveStartOffset(cp, removeStartOffset);
            Playable src = cp;
            if (withOffset)
            {
                var off = ToPlayable(CreateOffset(g, new Vector3(1f, 0f, 2f), Quaternion.Euler(0f, 45f, 0f), 1));
                g.Connect(src, 0, off, 0); off.SetInputWeight(0, 1f);
                src = off;
            }
            var m2dObj = CreateM2D(g);
            M2DSetAbsolute(m2dObj, absolute);
            var m2d = ToPlayable(m2dObj);
            g.Connect(src, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, m2d, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    // ------------------------------------------------------------------ Group C: RemoveScale

    static void TestRemoveScaleGeneric(string prefix, AnimationClip clipScale, bool applyRootMotion, bool underM2D)
    {
        var (parent, actor, anim) = MakeGenericRig(prefix, scaledParent: false, applyRootMotion: applyRootMotion, actorScale: new Vector3(2f, 1.5f, 0.5f));
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, clipScale);
            var rs = ToPlayable(CreateRemoveScale(g, 1));
            g.Connect(cp, 0, rs, 0); rs.SetInputWeight(0, 1f);
            Playable top = rs;
            if (underM2D)
            {
                var m2dObj = CreateM2D(g);
                M2DSetAbsolute(m2dObj, false);
                var m2d = ToPlayable(m2dObj);
                g.Connect(rs, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
                top = m2d;
            }
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut, skipStreamMotion = !applyRootMotion }, 1);
            job.ConnectInput(0, top, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.25f, 0.25f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
                PutV3($"{prefix}.{i}.localScale", actor.localScale);
                PutV3($"{prefix}.{i}.childScale", actor.Find("Child").localScale);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(parent); }
    }

    static void TestRemoveScaleHuman(string prefix, bool underM2D)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true, initialTransform: true, scale: new Vector3(2f, 1.5f, 0.5f));
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var rs = ToPlayable(CreateRemoveScale(g, 1));
            g.Connect(cp, 0, rs, 0); rs.SetInputWeight(0, 1f);
            Playable top = rs;
            if (underM2D)
            {
                var m2dObj = CreateM2D(g);
                M2DSetAbsolute(m2dObj, false);
                var m2d = ToPlayable(m2dObj);
                g.Connect(rs, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
                top = m2d;
            }
            var job = AnimationScriptPlayable.Create(g, new ObserveJob { rootOut = rootOut, animOut = animOut }, 1);
            job.ConnectInput(0, top, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    // ------------------------------------------------------------------ Group D: Pose

    static void TestPoseDefaults()
    {
        var g = PlayableGraph.Create("pose.defaults");
        try
        {
            var pose = CreatePose(g);
            Put("pose.defaults.prev", PoseGetMustReadPrev(pose));
            Put("pose.defaults.def", PoseGetReadDefault(pose));
            Put("pose.defaults.footIK", PoseGetApplyFootIK(pose));
            PoseSetMustReadPrev(pose, true);
            PoseSetReadDefault(pose, true);
            PoseSetApplyFootIK(pose, true);
            Put("pose.defaults.prevSet", PoseGetMustReadPrev(pose));
            Put("pose.defaults.defSet", PoseGetReadDefault(pose));
            Put("pose.defaults.footIKSet", PoseGetApplyFootIK(pose));
        }
        finally { g.Destroy(); }
    }

    // ------------------------------------------------------------------ Group E: Humanoid output graph shapes

    static void TestHumanSharedClip(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            cp.SetOutputCount(2);
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(cp, 0, mixer, 0); mixer.SetInputWeight(0, 0.4f);
            g.Connect(cp, 1, mixer, 1); mixer.SetInputWeight(1, 0.6f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(mixer);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanControllerUnderMixer(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(g, Resources.Load<RuntimeAnimatorController>("HumanA"));
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(acp, 0, mixer, 0); mixer.SetInputWeight(0, 0.4f);
            g.Connect(cpB, 0, mixer, 1); mixer.SetInputWeight(1, 0.6f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(mixer);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanControllerUnderLayer(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acpA = AnimatorControllerPlayable.Create(g, Resources.Load<RuntimeAnimatorController>("HumanA"));
            var acpB = AnimatorControllerPlayable.Create(g, Resources.Load<RuntimeAnimatorController>("HumanB"));
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var lm = AnimationLayerMixerPlayable.Create(g, 3);
            g.Connect(acpA, 0, lm, 0); lm.SetInputWeight(0, 1f);
            g.Connect(acpB, 0, lm, 1); lm.SetInputWeight(1, 0.5f);
            lm.SetLayerMaskFromAvatarMask(1, Resources.Load<AvatarMask>("MaskUpperRoot"));
            g.Connect(cpB, 0, lm, 2); lm.SetInputWeight(2, 0.5f);
            lm.SetLayerAdditive(2, true);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(lm);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanControllerUnderJob(string prefix, bool writeOverride)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(g, Resources.Load<RuntimeAnimatorController>("HumanA"));
            var job = AnimationScriptPlayable.Create(g, new ObserveJob
            {
                rootOut = rootOut,
                animOut = animOut,
                writeInRoot = writeOverride,
                overrideVel = new Vector3(0.5f, 0f, 1.5f),
                overrideAng = new Vector3(0f, 0.6f, 0f),
            }, 1);
            job.ConnectInput(0, acp, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                if (writeOverride) PutMotion($"{prefix}.{i}.written", rootOut[1]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanJobWriteVel(string prefix, bool moveCallback)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: !moveCallback, moveCallback: moveCallback);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var job = AnimationScriptPlayable.Create(g, new ObserveJob
            {
                rootOut = rootOut,
                animOut = animOut,
                writeInRoot = true,
                overrideVel = new Vector3(1.2f, 0.2f, -0.8f),
                overrideAng = new Vector3(0f, 0.8f, 0f),
            }, 1);
            job.ConnectInput(0, cp, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.written", rootOut[1]);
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
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanCopyMotion(string prefix, int copyIndex)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var samples = new NativeArray<StreamSample>(5, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var job = AnimationScriptPlayable.Create(g, new CopyInputJob { copyIndex = copyIndex, samples = samples }, 2);
            job.ConnectInput(0, cpA, 0, 0.3f);
            job.ConnectInput(1, cpB, 0, 0.7f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            g.Evaluate(0f);
            g.Evaluate(0.1f);
            g.Evaluate(0.1f);
            PutMotion($"{prefix}.in0", samples[0]);
            PutMotion($"{prefix}.in1", samples[1]);
            PutMotion($"{prefix}.before", samples[2]);
            PutMotion($"{prefix}.copied", samples[3]);
            PutMotion($"{prefix}.anim", samples[4]);
            PutAnimator(prefix, actor, anim);
        }
        finally { g.Destroy(); samples.Dispose(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanNoProcessInputs(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var rootOut = new NativeArray<StreamSample>(2, Allocator.Persistent);
        var animOut = new NativeArray<StreamSample>(1, Allocator.Persistent);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var job = AnimationScriptPlayable.Create(g, new ObserveJob
            {
                rootOut = rootOut,
                animOut = animOut,
                writeInRoot = true,
                overrideVel = new Vector3(1f, 0f, 2f),
                overrideAng = new Vector3(0f, 0.5f, 0f),
            }, 1);
            job.SetProcessInputs(false);
            job.ConnectInput(0, cp, 0, 1f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutMotion($"{prefix}.{i}.root", rootOut[0]);
                PutMotion($"{prefix}.{i}.written", rootOut[1]);
                PutMotion($"{prefix}.{i}.anim", animOut[0]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); rootOut.Dispose(); animOut.Dispose(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanFractionalOutput(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cp = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var output = AnimationPlayableOutput.Create(g, "Out", anim);
            output.SetSourcePlayable(cp);
            output.SetWeight(0.5f);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanTwoOutputs(string prefix)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var outA = AnimationPlayableOutput.Create(g, "OutA", anim);
            outA.SetSourcePlayable(cpA);
            outA.SetWeight(1f);
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var outB = AnimationPlayableOutput.Create(g, "OutB", anim);
            outB.SetSourcePlayable(cpB);
            outB.SetWeight(0.5f);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanAttachedController(string prefix, float outputWeight)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        anim.runtimeAnimatorController = Resources.Load<RuntimeAnimatorController>("HumanA");
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var output = AnimationPlayableOutput.Create(g, "Out", anim);
            output.SetSourcePlayable(cpB);
            output.SetWeight(outputWeight);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                anim.Update(dts[i]);
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static IEnumerable<bool> TestHumanAttachedControllerDeferred(string prefix, float outputWeight)
    {
        int prevCap = Time.captureFramerate;
        Time.captureFramerate = 30;
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        anim.runtimeAnimatorController = Resources.Load<RuntimeAnimatorController>("HumanA");
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var output = AnimationPlayableOutput.Create(g, "Out", anim);
            output.SetSourcePlayable(cpB);
            output.SetWeight(outputWeight);
            g.Play();

            for (int i = 0; i < 4; i++)
            {
                yield return true;
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
        }
        finally
        {
            g.Destroy();
            Object.DestroyImmediate(inst);
            Time.captureFramerate = prevCap;
        }
    }

    static void TestHumanMirroredMixer(string prefix, bool moveCallback)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: !moveCallback, moveCallback: moveCallback);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpMirror = AnimationClipPlayable.Create(g, ControllerClip("HumanSetMirror"));
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var mixer = AnimationMixerPlayable.Create(g, 2);
            g.Connect(cpMirror, 0, mixer, 0); mixer.SetInputWeight(0, 0.5f);
            g.Connect(cpB, 0, mixer, 1); mixer.SetInputWeight(1, 0.5f);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(mixer);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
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
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanOverrideLoopTime(string prefix, string controllerName, bool loopOverride)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var clip = ControllerClip(controllerName);
            var cp = AnimationClipPlayable.Create(g, clip);
            ClipSetOverrideLoopTime(cp, true);
            ClipSetLoopTime(cp, loopOverride);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(cp);
            g.Play();

            float len = clip.length;
            g.Evaluate(0f);
            g.Evaluate(len * 0.7f);
            PutAnimator($"{prefix}.mid", actor, anim);
            g.Evaluate(len * 0.6f); // crosses 1.0 -> 1.3 * len
            PutAnimator($"{prefix}.past", actor, anim);
            g.Evaluate(len * 0.3f); // 1.3 -> 1.6 * len (0 if clamped, continues moving if looping!)
            PutAnimator($"{prefix}.far", actor, anim);
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }

    static void TestHumanOnAnimatorMoveLayer(string prefix, bool applyRootMotion)
    {
        var (inst, actor, anim) = MakeHumanRig(applyRootMotion: applyRootMotion, moveCallback: true);
        var g = PlayableGraph.Create(prefix);
        try
        {
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var cpA = AnimationClipPlayable.Create(g, ControllerClip("HumanA"));
            var cpB = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var cpC = AnimationClipPlayable.Create(g, ControllerClip("HumanB"));
            var lm = AnimationLayerMixerPlayable.Create(g, 3);
            g.Connect(cpA, 0, lm, 0); lm.SetInputWeight(0, 1f);
            g.Connect(cpB, 0, lm, 1); lm.SetInputWeight(1, 0.5f);
            lm.SetLayerMaskFromAvatarMask(1, Resources.Load<AvatarMask>("MaskNoRoot"));
            g.Connect(cpC, 0, lm, 2); lm.SetInputWeight(2, 0.5f);
            lm.SetLayerAdditive(2, true);
            AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(lm);
            g.Play();

            float[] dts = { 0f, 0.1f, 0.1f };
            for (int i = 0; i < dts.Length; i++)
            {
                g.Evaluate(dts[i]);
                PutAnimator($"{prefix}.{i}", actor, anim);
            }
            var obs = actor.GetComponent<MoveObserver>();
            Put($"{prefix}.cbCalls", obs.calls);
            PutV3($"{prefix}.cbDPos", obs.deltaPos);
            PutQ($"{prefix}.cbDRot", obs.deltaRot);
            PutV3($"{prefix}.cbVel", obs.vel);
            PutV3($"{prefix}.cbAngVel", obs.angVel);
        }
        finally { g.Destroy(); Object.DestroyImmediate(inst); }
    }
}
