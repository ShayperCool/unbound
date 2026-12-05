using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Object = UnityEngine.Object;

/// <summary>
/// Play-mode probe covering Animation.SyncLayer (Once, negative/mixed speeds, fadeout,
/// zero-weight transitions, thread check) and AnimatorControllerPlayable parameter curves
/// under outer mixers and multi-Animator graphs.
/// </summary>
[InitializeOnLoad]
public static class AnimSyncCurveProbe
{
    const string Variable = "ANIM_SYNC_CURVE_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<bool> s_Steps;

    static AnimSyncCurveProbe()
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

    public static void Record() => EditorApplication.EnterPlaymode();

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
                s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(F(f)).Append("\"}\n");
            else
                s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(f.ToString("G9", CultureInfo.InvariantCulture)).Append("}\n");
            return;
        }
        var text = Convert.ToString(value, CultureInfo.InvariantCulture) ?? "null";
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(Escape(text)).Append("\"}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\t", "\\t");
    static string F(float v) => Math.Abs(v) < 1e-6f ? "0" : v.ToString("0.####", CultureInfo.InvariantCulture);

    static void Logs(string key)
    {
        Put(key + ".logs", string.Join(" | ", s_Logs));
        s_Logs.Clear();
    }

    static GameObject MakeRig(string name)
    {
        var rig = new GameObject(name);
        var child = new GameObject("Child");
        child.transform.SetParent(rig.transform, false);
        return rig;
    }

    static AnimationClip MakeLegacyClip(string name, float length, string prop, float targetValue, WrapMode wrap)
    {
        var clip = new AnimationClip { name = name, legacy = true, wrapMode = wrap };
        clip.SetCurve("Child", typeof(Transform), prop, AnimationCurve.Linear(0f, 0f, length, targetValue));
        return clip;
    }

    static void PutAnimState(string prefix, AnimationState s)
    {
        Put(prefix + ".en", s.enabled);
        Put(prefix + ".t", s.time);
        Put(prefix + ".nt", s.normalizedTime);
        Put(prefix + ".w", s.weight);
        Put(prefix + ".spd", s.speed);
    }

    static IEnumerator<bool> Steps()
    {
        Time.captureDeltaTime = 0.125f;
        yield return true;

        foreach (var step in SyncLayerOnceAndNegProbe()) yield return step;
        foreach (var step in SyncLayerDropToZeroAndThreadProbe()) yield return step;
        foreach (var step in PlayableCurveMixerProbe()) yield return step;
        foreach (var step in PlayableCurveMultiAnimatorProbe()) yield return step;
    }

    // ------------------------------------------------------------------ 1. SyncLayer Once & negative speeds

    static Animation MakeSyncAnim(string name, AnimationClip shortClip, AnimationClip longClip,
        float wS, float spdS, float tS, float wL, float spdL, float tL, bool sync)
    {
        var go = MakeRig(name);
        var anim = go.AddComponent<Animation>();
        anim.playAutomatically = false;
        anim.cullingType = AnimationCullingType.AlwaysAnimate;
        anim.AddClip(shortClip, "Short");
        anim.AddClip(longClip, "Long");
        var s = anim["Short"]; s.layer = 0; s.weight = wS; s.speed = spdS; s.time = tS; s.enabled = true;
        var l = anim["Long"]; l.layer = 0; l.weight = wL; l.speed = spdL; l.time = tL; l.enabled = true;
        if (sync) anim.SyncLayer(0);
        return anim;
    }

    static IEnumerable<bool> SyncLayerOnceAndNegProbe()
    {
        var onceS = MakeLegacyClip("OnceS", 1f, "m_LocalPosition.x", 1f, WrapMode.Once);
        var onceL = MakeLegacyClip("OnceL", 2f, "m_LocalPosition.y", 2f, WrapMode.Once);
        var loopS = MakeLegacyClip("LoopS", 1f, "m_LocalPosition.x", 1f, WrapMode.Loop);
        var loopL = MakeLegacyClip("LoopL", 2f, "m_LocalPosition.y", 2f, WrapMode.Loop);
        var loopEq = MakeLegacyClip("LoopEq", 1f, "m_LocalPosition.z", 1f, WrapMode.Loop);

        // 1a. Once, both positive speeds
        var aPos = MakeSyncAnim("OncePos", onceS, onceL, 0.25f, 1f, 0.5f, 0.75f, 3f, 1.0f, true);
        // 1b. Once, both negative speeds
        var aNeg = MakeSyncAnim("OnceNeg", onceS, onceL, 0.25f, -1f, 0.5f, 0.75f, -3f, 1.0f, true);
        // 1c. Once, mixed signs, net positive (S: +3 w=0.75, L: -1 w=0.25 => avgNormSpeed = +2.125)
        var aMixPos = MakeSyncAnim("OnceMixPos", onceS, onceL, 0.75f, 3f, 0.6f, 0.25f, -1f, 1.2f, true);
        // 1d. Once, mixed signs, net negative (S: +1 w=0.25, L: -3 w=0.75 => avgNormSpeed = -0.875)
        var aMixNeg = MakeSyncAnim("OnceMixNeg", onceS, onceL, 0.25f, 1f, 0.3f, 0.75f, -3f, 0.6f, true);
        // 1e. Loop, both negative speeds
        var aLoopNeg = MakeSyncAnim("LoopNeg", loopS, loopL, 0.25f, -1f, 0.1f, 0.75f, -3f, 1.0f, true);
        // 1f. Loop, equal-length exact speed cancellation (avgNormSpeed == 0)
        var aCancel = MakeSyncAnim("LoopCancel", loopS, loopEq, 0.5f, 2f, 0.2f, 0.5f, -2f, 0.6f, true);

        // 1g. Once with CrossFade fadeout length and synced layer
        var goFade = MakeRig("OnceFade");
        var aFade = goFade.AddComponent<Animation>();
        aFade.playAutomatically = false;
        aFade.cullingType = AnimationCullingType.AlwaysAnimate;
        aFade.AddClip(onceS, "Short");
        aFade.AddClip(onceL, "Long");
        aFade.SyncLayer(0);
        aFade["Short"].speed = 2f;
        aFade["Long"].speed = 4f;
        aFade.CrossFade("Short", 0.25f);
        aFade.Blend("Long", 0.5f, 0.25f);
        aFade["Short"].time = 0.5f;
        aFade["Long"].time = 1.0f;

        for (int f = 1; f <= 6; f++)
        {
            yield return true;
            PutAnimState($"synclayer.once.pos.f{f}.s", aPos["Short"]);
            PutAnimState($"synclayer.once.pos.f{f}.l", aPos["Long"]);
            PutAnimState($"synclayer.once.neg.f{f}.s", aNeg["Short"]);
            PutAnimState($"synclayer.once.neg.f{f}.l", aNeg["Long"]);
            PutAnimState($"synclayer.once.mixPos.f{f}.s", aMixPos["Short"]);
            PutAnimState($"synclayer.once.mixPos.f{f}.l", aMixPos["Long"]);
            PutAnimState($"synclayer.once.mixNeg.f{f}.s", aMixNeg["Short"]);
            PutAnimState($"synclayer.once.mixNeg.f{f}.l", aMixNeg["Long"]);
            PutAnimState($"synclayer.once.fade.f{f}.s", aFade["Short"]);
            PutAnimState($"synclayer.once.fade.f{f}.l", aFade["Long"]);
            if (f <= 3)
            {
                PutAnimState($"synclayer.loop.neg.f{f}.s", aLoopNeg["Short"]);
                PutAnimState($"synclayer.loop.neg.f{f}.l", aLoopNeg["Long"]);
                PutAnimState($"synclayer.loop.cancel.f{f}.s", aCancel["Short"]);
                PutAnimState($"synclayer.loop.cancel.f{f}.l", aCancel["Long"]);
            }
        }

        Object.Destroy(aPos.gameObject);
        Object.Destroy(aNeg.gameObject);
        Object.Destroy(aMixPos.gameObject);
        Object.Destroy(aMixNeg.gameObject);
        Object.Destroy(aLoopNeg.gameObject);
        Object.Destroy(aCancel.gameObject);
        Object.Destroy(goFade);
        Logs("synclayer.once");
    }

    static IEnumerable<bool> SyncLayerDropToZeroAndThreadProbe()
    {
        var loopS = MakeLegacyClip("DropS", 1f, "m_LocalPosition.x", 1f, WrapMode.Loop);
        var loopL = MakeLegacyClip("DropL", 2f, "m_LocalPosition.y", 2f, WrapMode.Loop);

        var anim = MakeSyncAnim("SyncDropZero", loopS, loopL, 0.25f, 1f, 0.1f, 0.75f, 3f, 1.0f, true);
        yield return true;
        PutAnimState("synclayer.drop.f1.s", anim["Short"]);
        PutAnimState("synclayer.drop.f1.l", anim["Long"]);

        // Drop both weights to zero after sync has already run once
        anim["Short"].weight = 0f;
        anim["Long"].weight = 0f;
        yield return true;
        PutAnimState("synclayer.drop.f2.s", anim["Short"]);
        PutAnimState("synclayer.drop.f2.l", anim["Long"]);

        // Reassign Short.speed (same value 1f) while weights remain zero
        anim["Short"].speed = 1f;
        yield return true;
        PutAnimState("synclayer.drop.f3.s", anim["Short"]);
        PutAnimState("synclayer.drop.f3.l", anim["Long"]);

        // Off-main-thread check
        string threadEx = "none";
        var t = new Thread(() =>
        {
            try { anim.SyncLayer(0); }
            catch (Exception ex) { threadEx = ex.GetType().Name + ": " + ex.Message.Split('\n')[0]; }
        });
        t.Start();
        t.Join();
        Put("synclayer.thread.ex", threadEx);

        Object.Destroy(anim.gameObject);
        Logs("synclayer.drop");
    }

    // ------------------------------------------------------------------ 2. Playable parameter curves: outer mixers

    static AnimationClip MakeParamClip(string name, params (string Param, float From, float To)[] curves)
    {
        var clip = new AnimationClip { name = name, frameRate = 60f };
        clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
        foreach (var (param, from, to) in curves)
            clip.SetCurve("", typeof(Animator), param, AnimationCurve.Linear(0f, from, 1f, to));
        return clip;
    }

    static AnimatorController MakeController(string name, AnimationClip clip,
        params (string Name, AnimatorControllerParameterType Type, float DefaultFloat, int DefaultInt)[] parameters)
    {
        var ctrl = new AnimatorController { name = name };
        ctrl.AddLayer("Base Layer");
        foreach (var (pName, pType, defF, defI) in parameters)
        {
            var p = new AnimatorControllerParameter
            {
                name = pName,
                type = pType,
                defaultFloat = defF,
                defaultInt = defI,
            };
            ctrl.AddParameter(p);
        }
        if (clip != null) ctrl.AddMotion(clip);
        return ctrl;
    }

    static IEnumerable<bool> PlayableCurveMixerProbe()
    {
        // 2a. Own curve under outer AnimationMixerPlayable (weights 0.5/0.5 -> 0/1 -> 1/0)
        {
            var go = MakeRig("MixerOwnRig");
            var anim = go.AddComponent<Animator>();
            var clipOwn = MakeParamClip("OwnClip", ("OwnP", 0f, 4f));
            var clipPlain = MakeParamClip("PlainClip");
            var ctrl = MakeController("OwnCtrl", clipOwn,
                ("OwnP", AnimatorControllerParameterType.Float, 0.25f, 0),
                ("PlainP", AnimatorControllerParameterType.Float, 0.5f, 0));

            var graph = PlayableGraph.Create("MixerOwnGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var mixer = AnimationMixerPlayable.Create(graph, 2);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cp = AnimationClipPlayable.Create(graph, clipPlain);
            graph.Connect(acp, 0, mixer, 0);
            graph.Connect(cp, 0, mixer, 1);
            mixer.SetInputWeight(0, 0.5f);
            mixer.SetInputWeight(1, 0.5f);
            var output = AnimationPlayableOutput.Create(graph, "Out", anim);
            output.SetSourcePlayable(mixer);

            Put("playablecurve.mixer.own.before",
                $"own={acp.IsParameterControlledByCurve("OwnP")} plain={acp.IsParameterControlledByCurve("PlainP")} val={F(acp.GetFloat("OwnP"))}");

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.own.w05",
                $"own={acp.IsParameterControlledByCurve("OwnP")} plain={acp.IsParameterControlledByCurve("PlainP")} val={F(acp.GetFloat("OwnP"))}");

            mixer.SetInputWeight(0, 0f);
            mixer.SetInputWeight(1, 1f);
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.own.w0",
                $"own={acp.IsParameterControlledByCurve("OwnP")} plain={acp.IsParameterControlledByCurve("PlainP")} val={F(acp.GetFloat("OwnP"))}");

            mixer.SetInputWeight(0, 1f);
            mixer.SetInputWeight(1, 0f);
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.own.w1",
                $"own={acp.IsParameterControlledByCurve("OwnP")} plain={acp.IsParameterControlledByCurve("PlainP")} val={F(acp.GetFloat("OwnP"))}");

            graph.Destroy();
            Object.Destroy(go);
        }

        // 2b. Sibling AnimationClipPlayable has curve matching acp's float, int, bool & trigger parameters
        {
            var go = MakeRig("MixerSibClipRig");
            var anim = go.AddComponent<Animator>();
            var clipNone = MakeParamClip("NoParamClip");
            var clipSib = MakeParamClip("SibParamClip", ("SibP", 0f, 10f), ("SibInt", 0f, 10f), ("SibBool", 0f, 1f), ("SibTrig", 0f, 1f));
            var ctrl = MakeController("SibCtrl", clipNone,
                ("SibP", AnimatorControllerParameterType.Float, 1.5f, 0),
                ("OnlyOwn", AnimatorControllerParameterType.Float, 2.0f, 0),
                ("SibInt", AnimatorControllerParameterType.Int, 0f, 7),
                ("SibBool", AnimatorControllerParameterType.Bool, 0f, 0),
                ("SibTrig", AnimatorControllerParameterType.Trigger, 0f, 0));

            var graph = PlayableGraph.Create("MixerSibClipGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var mixer = AnimationMixerPlayable.Create(graph, 2);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cp = AnimationClipPlayable.Create(graph, clipSib);
            graph.Connect(acp, 0, mixer, 0);
            graph.Connect(cp, 0, mixer, 1);
            mixer.SetInputWeight(0, 0.5f);
            mixer.SetInputWeight(1, 0.5f);
            var output = AnimationPlayableOutput.Create(graph, "Out", anim);
            output.SetSourcePlayable(mixer);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.sibClip.w05",
                $"sib={acp.IsParameterControlledByCurve("SibP")} own={acp.IsParameterControlledByCurve("OnlyOwn")} int={acp.IsParameterControlledByCurve("SibInt")} bool={acp.IsParameterControlledByCurve("SibBool")} trig={acp.IsParameterControlledByCurve("SibTrig")} val={F(acp.GetFloat("SibP"))} intVal={acp.GetInteger("SibInt")}");

            s_Logs.Clear();
            acp.SetFloat("SibP", 99f);
            Put("playablecurve.mixer.sibClip.afterSet", F(acp.GetFloat("SibP")));
            Logs("playablecurve.mixer.sibClip.setFloatName");

            acp.SetFloat(Animator.StringToHash("SibP"), 88f);
            Put("playablecurve.mixer.sibClip.afterSetHash", F(acp.GetFloat("SibP")));
            Logs("playablecurve.mixer.sibClip.setFloatHash");

            acp.SetInteger("SibInt", 99);
            Put("playablecurve.mixer.sibClip.afterSetInt", acp.GetInteger("SibInt"));
            Logs("playablecurve.mixer.sibClip.setIntName");

            acp.SetInteger(Animator.StringToHash("SibInt"), 88);
            Put("playablecurve.mixer.sibClip.afterSetIntHash", acp.GetInteger("SibInt"));
            Logs("playablecurve.mixer.sibClip.setIntHash");

            // Mismatched-type write on a curve-controlled parameter: tests curve warning vs type-mismatch order.
            acp.SetFloat("SibInt", 77f);
            Logs("playablecurve.mixer.sibClip.setFloatOnInt");

            acp.SetBool("SibBool", true);
            Put("playablecurve.mixer.sibClip.afterSetBool", acp.GetBool("SibBool"));
            Logs("playablecurve.mixer.sibClip.setBoolName");

            acp.SetBool(Animator.StringToHash("SibBool"), true);
            Put("playablecurve.mixer.sibClip.afterSetBoolHash", acp.GetBool("SibBool"));
            Logs("playablecurve.mixer.sibClip.setBoolHash");

            acp.SetTrigger("SibTrig");
            Put("playablecurve.mixer.sibClip.afterSetTrig", acp.GetBool("SibTrig"));
            Logs("playablecurve.mixer.sibClip.setTrigName");

            acp.SetTrigger(Animator.StringToHash("SibTrig"));
            Put("playablecurve.mixer.sibClip.afterSetTrigHash", acp.GetBool("SibTrig"));
            Logs("playablecurve.mixer.sibClip.setTrigHash");

            acp.ResetTrigger("SibTrig");
            Logs("playablecurve.mixer.sibClip.resetTrigName");

            acp.ResetTrigger(Animator.StringToHash("SibTrig"));
            Logs("playablecurve.mixer.sibClip.resetTrigHash");

            mixer.SetInputWeight(0, 1f);
            mixer.SetInputWeight(1, 0f);
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.sibClip.w10",
                $"sib={acp.IsParameterControlledByCurve("SibP")} val={F(acp.GetFloat("SibP"))}");

            graph.Destroy();
            Object.Destroy(go);
        }

        // 2c. Two sibling AnimatorControllerPlayables under one outer AnimationMixerPlayable
        {
            var go = MakeRig("MixerSibCtrlRig");
            var anim = go.AddComponent<Animator>();
            var clip1 = MakeParamClip("Ctrl1Clip", ("P1", 0f, 4f));
            var clip2 = MakeParamClip("Ctrl2Clip", ("P2", 0f, 8f));
            var ctrl1 = MakeController("Ctrl1", clip1,
                ("P1", AnimatorControllerParameterType.Float, 1f, 0),
                ("P2", AnimatorControllerParameterType.Float, 2f, 0));
            var ctrl2 = MakeController("Ctrl2", clip2,
                ("P1", AnimatorControllerParameterType.Float, 10f, 0),
                ("P2", AnimatorControllerParameterType.Float, 20f, 0));

            var graph = PlayableGraph.Create("MixerSibCtrlGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var mixer = AnimationMixerPlayable.Create(graph, 2);
            var acp1 = AnimatorControllerPlayable.Create(graph, ctrl1);
            var acp2 = AnimatorControllerPlayable.Create(graph, ctrl2);
            graph.Connect(acp1, 0, mixer, 0);
            graph.Connect(acp2, 0, mixer, 1);
            mixer.SetInputWeight(0, 0.5f);
            mixer.SetInputWeight(1, 0.5f);
            var output = AnimationPlayableOutput.Create(graph, "Out", anim);
            output.SetSourcePlayable(mixer);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.mixer.sibCtrl.acp1",
                $"p1={acp1.IsParameterControlledByCurve("P1")} p2={acp1.IsParameterControlledByCurve("P2")} v1={F(acp1.GetFloat("P1"))} v2={F(acp1.GetFloat("P2"))}");
            Put("playablecurve.mixer.sibCtrl.acp2",
                $"p1={acp2.IsParameterControlledByCurve("P1")} p2={acp2.IsParameterControlledByCurve("P2")} v1={F(acp2.GetFloat("P1"))} v2={F(acp2.GetFloat("P2"))}");

            graph.Destroy();
            Object.Destroy(go);
        }

        // 2d. Outer AnimationLayerMixerPlayable (override and weight 0)
        {
            var go = MakeRig("LayerMixerRig");
            var anim = go.AddComponent<Animator>();
            var clipOwn = MakeParamClip("LayerOwnClip", ("OwnP", 0f, 4f));
            var clipLayer = MakeParamClip("LayerTopClip", ("LayerP", 0f, 8f));
            var ctrl = MakeController("LayerCtrl", clipOwn,
                ("OwnP", AnimatorControllerParameterType.Float, 0.5f, 0),
                ("LayerP", AnimatorControllerParameterType.Float, 3.0f, 0));

            var graph = PlayableGraph.Create("LayerMixerGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var lmixer = AnimationLayerMixerPlayable.Create(graph, 2);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cp = AnimationClipPlayable.Create(graph, clipLayer);
            graph.Connect(acp, 0, lmixer, 0);
            graph.Connect(cp, 0, lmixer, 1);
            lmixer.SetInputWeight(0, 1f);
            lmixer.SetInputWeight(1, 0.5f);
            var output = AnimationPlayableOutput.Create(graph, "Out", anim);
            output.SetSourcePlayable(lmixer);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.layermixer.w105",
                $"own={acp.IsParameterControlledByCurve("OwnP")} layer={acp.IsParameterControlledByCurve("LayerP")} vOwn={F(acp.GetFloat("OwnP"))} vLayer={F(acp.GetFloat("LayerP"))}");

            lmixer.SetInputWeight(0, 0f);
            lmixer.SetInputWeight(1, 1f);
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.layermixer.w01",
                $"own={acp.IsParameterControlledByCurve("OwnP")} layer={acp.IsParameterControlledByCurve("LayerP")} vOwn={F(acp.GetFloat("OwnP"))} vLayer={F(acp.GetFloat("LayerP"))}");

            graph.Destroy();
            Object.Destroy(go);
        }

        Logs("playablecurve.mixer");
    }

    // ------------------------------------------------------------------ 3. Playable parameter curves: multi-Animator graphs

    static IEnumerable<bool> PlayableCurveMultiAnimatorProbe()
    {
        // 3a. One graph, two outputs targeting two different Animators A and B + unconnected playable
        {
            var goA = MakeRig("MultiAnimA");
            var goB = MakeRig("MultiAnimB");
            var animA = goA.AddComponent<Animator>();
            var animB = goB.AddComponent<Animator>();

            var clipA = MakeParamClip("ClipA", ("ParamA", 0f, 4f));
            var clipB = MakeParamClip("ClipB", ("ParamB", 0f, 8f));
            var ctrlA = MakeController("CtrlA", clipA,
                ("ParamA", AnimatorControllerParameterType.Float, 1f, 0),
                ("ParamB", AnimatorControllerParameterType.Float, 2f, 0));
            var ctrlB = MakeController("CtrlB", clipB,
                ("ParamA", AnimatorControllerParameterType.Float, 3f, 0),
                ("ParamB", AnimatorControllerParameterType.Float, 4f, 0));

            var graph = PlayableGraph.Create("MultiAnimSeparateGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acpA = AnimatorControllerPlayable.Create(graph, ctrlA);
            var acpB = AnimatorControllerPlayable.Create(graph, ctrlB);
            var acpFree = AnimatorControllerPlayable.Create(graph, ctrlA);
            var outA = AnimationPlayableOutput.Create(graph, "OutA", animA);
            var outB = AnimationPlayableOutput.Create(graph, "OutB", animB);
            outA.SetSourcePlayable(acpA);
            outB.SetSourcePlayable(acpB);

            Put("playablecurve.multi.sep.before",
                $"a={acpA.IsParameterControlledByCurve("ParamA")}/{acpA.IsParameterControlledByCurve("ParamB")} b={acpB.IsParameterControlledByCurve("ParamA")}/{acpB.IsParameterControlledByCurve("ParamB")} free={acpFree.IsParameterControlledByCurve("ParamA")}");

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.sep.f1",
                $"a={acpA.IsParameterControlledByCurve("ParamA")}/{acpA.IsParameterControlledByCurve("ParamB")}:{F(acpA.GetFloat("ParamA"))}/{F(acpA.GetFloat("ParamB"))} b={acpB.IsParameterControlledByCurve("ParamA")}/{acpB.IsParameterControlledByCurve("ParamB")}:{F(acpB.GetFloat("ParamA"))}/{F(acpB.GetFloat("ParamB"))} free={acpFree.IsParameterControlledByCurve("ParamA")}:{F(acpFree.GetFloat("ParamA"))}");

            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.sep.f2",
                $"a={F(acpA.GetFloat("ParamA"))}/{F(goA.transform.Find("Child").localPosition.x)} b={F(acpB.GetFloat("ParamB"))}/{F(goB.transform.Find("Child").localPosition.x)}");

            graph.Destroy();
            Object.Destroy(goA);
            Object.Destroy(goB);
        }

        // 3b. First output has null target, second output has valid Animator B
        {
            var goB = MakeRig("MultiNullFirstB");
            var animB = goB.AddComponent<Animator>();
            var clipA = MakeParamClip("NullA", ("ParamA", 0f, 4f));
            var clipB = MakeParamClip("ValidB", ("ParamB", 0f, 8f));
            var ctrlA = MakeController("NullCtrlA", clipA, ("ParamA", AnimatorControllerParameterType.Float, 1f, 0));
            var ctrlB = MakeController("ValidCtrlB", clipB, ("ParamB", AnimatorControllerParameterType.Float, 2f, 0));

            var graph = PlayableGraph.Create("MultiNullFirstGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acpA = AnimatorControllerPlayable.Create(graph, ctrlA);
            var acpB = AnimatorControllerPlayable.Create(graph, ctrlB);
            var outA = AnimationPlayableOutput.Create(graph, "OutNull", null);
            var outB = AnimationPlayableOutput.Create(graph, "OutB", animB);
            outA.SetSourcePlayable(acpA);
            outB.SetSourcePlayable(acpB);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.nullFirst",
                $"a={acpA.IsParameterControlledByCurve("ParamA")}:{F(acpA.GetFloat("ParamA"))} b={acpB.IsParameterControlledByCurve("ParamB")}:{F(acpB.GetFloat("ParamB"))}");

            graph.Destroy();
            Object.Destroy(goB);
        }

        // 3c. Two outputs in one graph targeting the SAME Animator A
        {
            var goA = MakeRig("MultiSameTarget");
            var animA = goA.AddComponent<Animator>();
            var clipNone = MakeParamClip("SameNone");
            var clipCross = MakeParamClip("SameCross", ("CrossP", 0f, 10f));
            var ctrl = MakeController("SameCtrl", clipNone, ("CrossP", AnimatorControllerParameterType.Float, 1.25f, 0));

            var graph = PlayableGraph.Create("MultiSameTargetGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cp = AnimationClipPlayable.Create(graph, clipCross);
            var out1 = AnimationPlayableOutput.Create(graph, "Out1", animA);
            var out2 = AnimationPlayableOutput.Create(graph, "Out2", animA);
            out1.SetSourcePlayable(acp);
            out2.SetSourcePlayable(cp);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.sameTarget",
                $"cross={acp.IsParameterControlledByCurve("CrossP")} val={F(acp.GetFloat("CrossP"))}");

            graph.Destroy();
            Object.Destroy(goA);
        }

        // 3d. Rebinding a playable from Animator A to Animator B (with B also having a sibling curve for ParamB)
        {
            var goA = MakeRig("RebindA");
            var goB = MakeRig("RebindB");
            var animA = goA.AddComponent<Animator>();
            var animB = goB.AddComponent<Animator>();

            var clipA = MakeParamClip("RebindOwn", ("ParamA", 0f, 4f));
            var clipB = MakeParamClip("RebindSibB", ("ParamB", 0f, 8f));
            var ctrl = MakeController("RebindCtrl", clipA,
                ("ParamA", AnimatorControllerParameterType.Float, 1f, 0),
                ("ParamB", AnimatorControllerParameterType.Float, 2f, 0));

            var graph = PlayableGraph.Create("RebindGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cpB = AnimationClipPlayable.Create(graph, clipB);
            var mixerB = AnimationMixerPlayable.Create(graph, 2);
            graph.Connect(cpB, 0, mixerB, 1);
            mixerB.SetInputWeight(0, 0.5f);
            mixerB.SetInputWeight(1, 0.5f);
            var outA = AnimationPlayableOutput.Create(graph, "OutA", animA);
            var outB = AnimationPlayableOutput.Create(graph, "OutB", animB);
            outA.SetSourcePlayable(acp);
            outB.SetSourcePlayable(mixerB);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.rebind.onA",
                $"a={acp.IsParameterControlledByCurve("ParamA")} b={acp.IsParameterControlledByCurve("ParamB")} vA={F(acp.GetFloat("ParamA"))} vB={F(acp.GetFloat("ParamB"))}");

            // Move acp from outA to mixerB (on animB)
            outA.SetSourcePlayable(Playable.Null);
            graph.Connect(acp, 0, mixerB, 0);
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.rebind.onB",
                $"a={acp.IsParameterControlledByCurve("ParamA")} b={acp.IsParameterControlledByCurve("ParamB")} vA={F(acp.GetFloat("ParamA"))} vB={F(acp.GetFloat("ParamB"))}");

            graph.Destroy();
            Object.Destroy(goA);
            Object.Destroy(goB);
        }

        // 3e. Animator's own runtimeAnimatorController has a curve for OwnCtrlP while playable does not
        {
            var go = MakeRig("OwnCtrlCurveRig");
            var anim = go.AddComponent<Animator>();
            var clipCurved = MakeParamClip("OwnCtrlClip", ("OwnCtrlP", 0f, 4f));
            var clipPlain = MakeParamClip("PlayablePlainClip");
            var animCtrl = MakeController("AnimOwnCtrl", clipCurved,
                ("OwnCtrlP", AnimatorControllerParameterType.Float, 0.5f, 0));
            var playCtrl = MakeController("PlayPlainCtrl", clipPlain,
                ("OwnCtrlP", AnimatorControllerParameterType.Float, 1.5f, 0));
            anim.runtimeAnimatorController = animCtrl;
            anim.Update(0f);

            var graph = PlayableGraph.Create("OwnCtrlCurveGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, playCtrl);
            var output = AnimationPlayableOutput.Create(graph, "Out", anim);
            output.SetSourcePlayable(acp);

            Put("playablecurve.multi.ownCtrl.before",
                $"play={acp.IsParameterControlledByCurve("OwnCtrlP")}");

            anim.Update(0.25f);
            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.ownCtrl.after",
                $"anim={anim.IsParameterControlledByCurve("OwnCtrlP")}:{F(anim.GetFloat("OwnCtrlP"))} play={acp.IsParameterControlledByCurve("OwnCtrlP")}:{F(acp.GetFloat("OwnCtrlP"))}");

            graph.Destroy();
            Object.Destroy(go);
        }

        // 3f. One playable connected simultaneously to two outputs targeting Animator A and Animator B
        {
            var goA = MakeRig("SharedA");
            var goB = MakeRig("SharedB");
            var animA = goA.AddComponent<Animator>();
            var animB = goB.AddComponent<Animator>();
            var clipA = MakeParamClip("SharedOwn", ("ParamA", 0f, 4f));
            var clipB = MakeParamClip("SharedSibB", ("ParamB", 0f, 8f));
            var ctrl = MakeController("SharedCtrl", clipA,
                ("ParamA", AnimatorControllerParameterType.Float, 1f, 0),
                ("ParamB", AnimatorControllerParameterType.Float, 2f, 0));

            var graph = PlayableGraph.Create("SharedGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cpB = AnimationClipPlayable.Create(graph, clipB);
            var mixerB = AnimationMixerPlayable.Create(graph, 2);
            graph.Connect(acp, 0, mixerB, 0);
            graph.Connect(cpB, 0, mixerB, 1);
            mixerB.SetInputWeight(0, 0.5f);
            mixerB.SetInputWeight(1, 0.5f);
            var outA = AnimationPlayableOutput.Create(graph, "OutA", animA);
            var outB = AnimationPlayableOutput.Create(graph, "OutB", animB);
            outA.SetSourcePlayable(acp);
            outB.SetSourcePlayable(mixerB);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.shared",
                $"a={acp.IsParameterControlledByCurve("ParamA")} b={acp.IsParameterControlledByCurve("ParamB")} vA={F(acp.GetFloat("ParamA"))} vB={F(acp.GetFloat("ParamB"))}");

            graph.Destroy();
            Object.Destroy(goA);
            Object.Destroy(goB);
        }

        // 3g. Reverse output order for shared playable (OutB with ParamA+ParamB created before OutA with ParamA only)
        {
            var goA = MakeRig("SharedRevA");
            var goB = MakeRig("SharedRevB");
            var animA = goA.AddComponent<Animator>();
            var animB = goB.AddComponent<Animator>();
            var clipA = MakeParamClip("SharedRevOwn", ("ParamA", 0f, 4f));
            var clipB = MakeParamClip("SharedRevSibB", ("ParamB", 0f, 8f));
            var ctrl = MakeController("SharedRevCtrl", clipA,
                ("ParamA", AnimatorControllerParameterType.Float, 1f, 0),
                ("ParamB", AnimatorControllerParameterType.Float, 2f, 0));

            var graph = PlayableGraph.Create("SharedRevGraph");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var acp = AnimatorControllerPlayable.Create(graph, ctrl);
            var cpB = AnimationClipPlayable.Create(graph, clipB);
            var mixerB = AnimationMixerPlayable.Create(graph, 2);
            graph.Connect(acp, 0, mixerB, 0);
            graph.Connect(cpB, 0, mixerB, 1);
            mixerB.SetInputWeight(0, 0.5f);
            mixerB.SetInputWeight(1, 0.5f);
            var outB = AnimationPlayableOutput.Create(graph, "OutB", animB);
            var outA = AnimationPlayableOutput.Create(graph, "OutA", animA);
            outB.SetSourcePlayable(mixerB);
            outA.SetSourcePlayable(acp);

            graph.Play();
            graph.Evaluate(0.25f);
            yield return true;
            Put("playablecurve.multi.sharedRev",
                $"a={acp.IsParameterControlledByCurve("ParamA")} b={acp.IsParameterControlledByCurve("ParamB")} vA={F(acp.GetFloat("ParamA"))} vB={F(acp.GetFloat("ParamB"))}");

            graph.Destroy();
            Object.Destroy(goA);
            Object.Destroy(goB);
        }

        Logs("playablecurve.multi");
    }
}
