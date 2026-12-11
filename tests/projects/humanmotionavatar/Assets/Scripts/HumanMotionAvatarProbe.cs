using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;

public class HumanMotionAvatarProbe : MonoBehaviour
{
    readonly List<string> m_Rows = new List<string>();

    static string F(float x) => float.IsNaN(x) ? "NaN" : x.ToString("0.######", CultureInfo.InvariantCulture);
    static string B(bool b) => b ? "true" : "false";
    static string V3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";
    static string Q4(Quaternion q)
    {
        // Canonicalize quaternion hemisphere for comparison stability only when printing? No: record raw
        // and let comparator handle q / -q sign equivalence.
        return $"[{F(q.x)},{F(q.y)},{F(q.z)},{F(q.w)}]";
    }
    static string Esc(string s) => s == null ? "" : s.Replace("\\", "\\\\").Replace("\"", "\\\"");

    void Row(string json) => m_Rows.Add(json);

    void Start()
    {
        RecordMotionClip("motion_full", "MotionFull");
        RecordMotionClip("motion_q_only", "MotionQOnly");
        RecordMotionClip("motion_t_only", "MotionTOnly");
        RecordMotionClip("motion_bake_flags", "MotionBakeFlags");
        RecordMotionClip("motion_mirror", "MotionMirror");
        RecordMotionPlayable("motion_playable", "MotionFull");
        RecordGenericPartial("motion_generic_t_only", "GenericMotionTOnly");

        RecordAutoMapAvatar("automap_full", "AutoMapFull");
        RecordAutoMapAvatar("automap_minimal", "AutoMapMinimal");
        RecordAutoMapAvatar("automap_prefixed", "AutoMapPrefixed");
        RecordAutoMapAvatar("automap_disabled", "AutoMapDisabled");

        Row("{\"case\":\"complete\",\"value\":1}");
        var outPath = Environment.GetEnvironmentVariable("HUMAN_MOTION_AVATAR_OUT");
        if (!string.IsNullOrEmpty(outPath))
            File.WriteAllLines(outPath, m_Rows);
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    void RecordMotionClip(string name, string clipName)
    {
        var clip = Resources.Load<AnimationClip>(clipName);
        var ctrl = Resources.Load<RuntimeAnimatorController>(clipName);
        var prefab = Resources.Load<GameObject>("HumanA");
        Row($"{{\"case\":\"{name}.stats\",\"hasMotionCurves\":{B(clip.hasMotionCurves)},\"hasMotionFloatCurves\":{B(clip.hasMotionFloatCurves)},\"hasRootCurves\":{B(clip.hasRootCurves)},\"humanMotion\":{B(clip.humanMotion)},\"avgSpeed\":{V3(clip.averageSpeed)},\"avgAngSpeed\":{F(clip.averageAngularSpeed)},\"apparentSpeed\":{F(clip.apparentSpeed)}}}");

        var go = Instantiate(prefab);
        go.transform.SetPositionAndRotation(new Vector3(1f, 0.2f, -0.5f), Quaternion.Euler(0f, 25f, 0f));
        var anim = go.GetComponent<Animator>();
        anim.applyRootMotion = true;
        anim.runtimeAnimatorController = ctrl;
        anim.Rebind();

        float[] dts = { 0f, 0.25f, 0.35f, 0.55f, 0.40f };
        for (int i = 0; i < dts.Length; i++)
        {
            anim.Update(dts[i]);
            var hips = anim.GetBoneTransform(HumanBodyBones.Hips);
            var head = anim.GetBoneTransform(HumanBodyBones.Head);
            var lfoot = anim.GetBoneTransform(HumanBodyBones.LeftFoot);
            Row($"{{\"case\":\"{name}.step{i}\",\"rootPos\":{V3(go.transform.position)},\"rootRot\":{Q4(go.transform.rotation)},\"deltaPos\":{V3(anim.deltaPosition)},\"deltaRot\":{Q4(anim.deltaRotation)},\"vel\":{V3(anim.velocity)},\"angVel\":{V3(anim.angularVelocity)},\"pivotPos\":{V3(anim.pivotPosition)},\"pivotWeight\":{F(anim.pivotWeight)},\"hipsPos\":{V3(hips.position)},\"hipsRot\":{Q4(hips.rotation)},\"headPos\":{V3(head.position)},\"lfootPos\":{V3(lfoot.position)}}}");
        }
        DestroyImmediate(go);
    }

    void RecordMotionPlayable(string name, string clipName)
    {
        var clip = Resources.Load<AnimationClip>(clipName);
        var prefab = Resources.Load<GameObject>("HumanA");
        var go = Instantiate(prefab);
        go.transform.SetPositionAndRotation(new Vector3(-0.5f, 0f, 0.3f), Quaternion.Euler(0f, -15f, 0f));
        var anim = go.GetComponent<Animator>();
        anim.applyRootMotion = true;
        anim.runtimeAnimatorController = null;

        var graph = PlayableGraph.Create(name);
        graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
        var output = AnimationPlayableOutput.Create(graph, "Anim", anim);
        var playable = AnimationClipPlayable.Create(graph, clip);
        output.SetSourcePlayable(playable);

        float[] dts = { 0f, 0.30f, 0.45f, 0.50f };
        for (int i = 0; i < dts.Length; i++)
        {
            graph.Evaluate(dts[i]);
            var hips = anim.GetBoneTransform(HumanBodyBones.Hips);
            Row($"{{\"case\":\"{name}.step{i}\",\"rootPos\":{V3(go.transform.position)},\"rootRot\":{Q4(go.transform.rotation)},\"deltaPos\":{V3(anim.deltaPosition)},\"deltaRot\":{Q4(anim.deltaRotation)},\"pivotWeight\":{F(anim.pivotWeight)},\"hipsPos\":{V3(hips.position)},\"hipsRot\":{Q4(hips.rotation)}}}");
        }
        graph.Destroy();
        DestroyImmediate(go);
    }

    void RecordGenericPartial(string name, string clipName)
    {
        var clip = Resources.Load<AnimationClip>(clipName);
        var ctrl = Resources.Load<RuntimeAnimatorController>(clipName);
        Row($"{{\"case\":\"{name}.stats\",\"hasMotionCurves\":{B(clip.hasMotionCurves)},\"hasMotionFloatCurves\":{B(clip.hasMotionFloatCurves)},\"hasRootCurves\":{B(clip.hasRootCurves)},\"humanMotion\":{B(clip.humanMotion)},\"avgSpeed\":{V3(clip.averageSpeed)},\"avgAngSpeed\":{F(clip.averageAngularSpeed)}}}");

        var go = new GameObject(name);
        go.transform.SetPositionAndRotation(new Vector3(0.5f, 0f, 0f), Quaternion.identity);
        var anim = go.AddComponent<Animator>();
        anim.applyRootMotion = true;
        anim.runtimeAnimatorController = ctrl;
        anim.Rebind();

        float[] dts = { 0f, 0.25f, 0.35f };
        for (int i = 0; i < dts.Length; i++)
        {
            anim.Update(dts[i]);
            Row($"{{\"case\":\"{name}.step{i}\",\"rootPos\":{V3(go.transform.position)},\"rootRot\":{Q4(go.transform.rotation)},\"deltaPos\":{V3(anim.deltaPosition)},\"deltaRot\":{Q4(anim.deltaRotation)}}}");
        }
        DestroyImmediate(go);
    }

    void RecordAutoMapAvatar(string name, string resourceName)
    {
        var prefab = Resources.Load<GameObject>(resourceName);
        var go = Instantiate(prefab);
        var anim = go.GetComponent<Animator>();
        var avatar = anim != null ? anim.avatar : null;
        bool hasAvatar = avatar != null;
        bool isValid = hasAvatar && avatar.isValid;
        bool isHuman = hasAvatar && avatar.isHuman;

        var desc = hasAvatar ? avatar.humanDescription : default;
        var pairs = new List<string>();
        if (desc.human != null)
        {
            foreach (var hb in desc.human)
                pairs.Add($"{hb.humanName}={hb.boneName}");
            pairs.Sort(StringComparer.Ordinal);
        }
        var mappedTransforms = new List<string>();
        if (isHuman)
        {
            for (int b = 0; b < (int)HumanBodyBones.LastBone; b++)
            {
                var t = anim.GetBoneTransform((HumanBodyBones)b);
                if (t != null) mappedTransforms.Add($"{(HumanBodyBones)b}={t.name}");
            }
        }
        var sb = new StringBuilder();
        sb.Append($"{{\"case\":\"{name}.avatar\",\"hasAvatar\":{B(hasAvatar)},\"isValid\":{B(isValid)},\"isHuman\":{B(isHuman)},\"humanScale\":{F(anim.humanScale)},\"leftFootH\":{F(anim.leftFeetBottomHeight)},\"rightFootH\":{F(anim.rightFeetBottomHeight)},\"humanCount\":{(desc.human?.Length ?? 0)},\"skelCount\":{(desc.skeleton?.Length ?? 0)},\"mapped\":\"{Esc(string.Join(",", pairs))}\",\"bones\":\"{Esc(string.Join(",", mappedTransforms))}\"}}");
        Row(sb.ToString());

        if (isHuman)
        {
            var walkCtrl = Resources.Load<RuntimeAnimatorController>("HumanAWalk");
            anim.applyRootMotion = true;
            anim.runtimeAnimatorController = walkCtrl;
            anim.Rebind();
            anim.Update(0f);
            anim.Update(0.4f);
            var hips = anim.GetBoneTransform(HumanBodyBones.Hips);
            var head = anim.GetBoneTransform(HumanBodyBones.Head);
            var lhand = anim.GetBoneTransform(HumanBodyBones.LeftHand);
            var lfoot = anim.GetBoneTransform(HumanBodyBones.LeftFoot);
            Row($"{{\"case\":\"{name}.pose\",\"rootPos\":{V3(go.transform.position)},\"rootRot\":{Q4(go.transform.rotation)},\"hipsPos\":{V3(hips.position)},\"hipsRot\":{Q4(hips.rotation)},\"headPos\":{V3(head.position)},\"lhandPos\":{V3(lhand.position)},\"lfootPos\":{V3(lfoot.position)}}}");

            // Skinned models default to CullUpdateTransforms (holding bone writes offscreen);
            // also verify AlwaysAnimate so A-pose-to-T-pose animated retargeting is compared.
            if (anim.cullingMode != AnimatorCullingMode.AlwaysAnimate)
            {
                var goAlways = Instantiate(prefab);
                var animAlways = goAlways.GetComponent<Animator>();
                animAlways.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animAlways.applyRootMotion = true;
                animAlways.runtimeAnimatorController = walkCtrl;
                animAlways.Rebind();
                animAlways.Update(0f);
                animAlways.Update(0.4f);
                var h2 = animAlways.GetBoneTransform(HumanBodyBones.Hips);
                var hd2 = animAlways.GetBoneTransform(HumanBodyBones.Head);
                var lh2 = animAlways.GetBoneTransform(HumanBodyBones.LeftHand);
                var lf2 = animAlways.GetBoneTransform(HumanBodyBones.LeftFoot);
                Row($"{{\"case\":\"{name}.poseAlways\",\"rootPos\":{V3(goAlways.transform.position)},\"rootRot\":{Q4(goAlways.transform.rotation)},\"hipsPos\":{V3(h2.position)},\"hipsRot\":{Q4(h2.rotation)},\"headPos\":{V3(hd2.position)},\"lhandPos\":{V3(lh2.position)},\"lfootPos\":{V3(lf2.position)}}}");
                DestroyImmediate(goAlways);
            }
        }
        DestroyImmediate(go);
    }
}
