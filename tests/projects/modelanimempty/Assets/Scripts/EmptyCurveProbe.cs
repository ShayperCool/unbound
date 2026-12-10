using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Records imported clip bindings and curve samples for FBX models containing empty
/// AnimationCurveNodes, 0-key AnimationCurves, single-axis curves, out-of-span curves,
/// multi-layer stacks, pivoted nodes, blendshapes, user properties, and humanoid extra bones,
/// plus a runtime control playing imported clips onto a second rig with shifted rest transforms.
/// </summary>
public class EmptyCurveProbe : MonoBehaviour
{
    public static bool Finished;
    static readonly StringBuilder s_Output = new StringBuilder();

    static readonly string[] Models =
    {
        "ChannelsGenericOff",
        "ChannelsGenericReduced",
        "ChannelsGenericOptimal",
        "ChannelsGenericRemoveConstScale",
        "ChannelsLegacyOff",
        "ChannelsLegacyOptimal",
        "ChannelsLegacyRemoveConstScale",
        "MultiLayer",
        "Pivoted",
        "Extras",
        "HumanMaskNone",
        "HumanMaskModel",
        "AllEmptyTake",
    };

    static readonly string[] GenericControllers =
    {
        "ChannelsGenericOff",
        "ChannelsGenericReduced",
        "ChannelsGenericOptimal",
        "ChannelsGenericRemoveConstScale",
    };

    static string F(float f) => f.ToString("R", CultureInfo.InvariantCulture);
    static string V(Vector3 v) => "[" + F(v.x) + "," + F(v.y) + "," + F(v.z) + "]";
    static string Q(Quaternion q) => "[" + F(q.x) + "," + F(q.y) + "," + F(q.z) + "," + F(q.w) + "]";
    static string S(string s) => "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";

    static void Record(string key, string value) =>
        s_Output.Append("{\"k\":").Append(S(key)).Append(",\"v\":").Append(value).Append("}\n");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void Boot()
    {
        if (Environment.GetEnvironmentVariable("MODEL_ANIM_EMPTY_OUT") == null) return;
        Application.runInBackground = true;
        DontDestroyOnLoad(new GameObject("EmptyCurveProbe").AddComponent<EmptyCurveProbe>().gameObject);
        Application.logMessageReceived += (message, stack, kind) =>
        {
            if ((kind == LogType.Error || kind == LogType.Exception) && !stack.Contains("UnityEditor."))
                Record("error", S(message));
        };
    }

    static void Walk(Transform t, string path, List<(string Path, Transform T)> into)
    {
        into.Add((path, t));
        foreach (Transform child in t)
            Walk(child, path.Length == 0 ? child.name : path + "/" + child.name, into);
    }

    static List<(string Path, Transform T)> Nodes(GameObject root)
    {
        var nodes = new List<(string, Transform)>();
        Walk(root.transform, "", nodes);
        return nodes;
    }

    static string Pose(GameObject instance)
    {
        var fields = Nodes(instance).Select(n =>
            S(n.Path) + ":{\"p\":" + V(n.T.localPosition) + ",\"r\":" + Q(n.T.localRotation) + ",\"s\":" + V(n.T.localScale) + "}");
        return "{" + string.Join(",", fields) + "}";
    }

    static string ClipRecord(AnimationClip clip, bool isHuman)
    {
        var fields = new List<string>
        {
            "\"name\":" + S(clip.name),
            "\"length\":" + F(clip.length),
            "\"empty\":" + (clip.empty ? 1 : 0),
            "\"legacy\":" + (clip.legacy ? 1 : 0),
        };
#if UNITY_EDITOR
        var bindings = UnityEditor.AnimationUtility.GetCurveBindings(clip)
            .OrderBy(b => b.path, StringComparer.Ordinal)
            .ThenBy(b => b.type != null ? b.type.Name : "", StringComparer.Ordinal)
            .ThenBy(b => b.propertyName, StringComparer.Ordinal)
            .ToArray();
        if (isHuman)
        {
            // For humanoid clips, record Animator curve count and full transform curve list/values.
            var animCount = bindings.Count(b => b.type == typeof(Animator));
            var xform = bindings.Where(b => b.type != typeof(Animator)).ToArray();
            fields.Add("\"animatorCurves\":" + animCount);
            fields.Add("\"bindings\":[" + string.Join(",", xform.Select(b =>
                S(b.path + "|" + (b.type != null ? b.type.Name : "") + "." + b.propertyName))) + "]");
            foreach (var b in xform)
            {
                var curve = UnityEditor.AnimationUtility.GetEditorCurve(clip, b);
                fields.Add(S(b.path + "|" + b.propertyName) + ":[" + F(curve.Evaluate(0f)) + "," +
                           F(curve.Evaluate(0.5f)) + "," + F(curve.Evaluate(1f)) + "]");
            }
        }
        else
        {
            fields.Add("\"bindings\":[" + string.Join(",", bindings.Select(b =>
                S(b.path + "|" + (b.type != null ? b.type.Name : "") + "." + b.propertyName))) + "]");
            foreach (var b in bindings)
            {
                var curve = UnityEditor.AnimationUtility.GetEditorCurve(clip, b);
                fields.Add(S(b.path + "|" + b.propertyName) + ":[" + F(curve.Evaluate(0f)) + "," +
                           F(curve.Evaluate(0.5f)) + "," + F(curve.Evaluate(1f)) + "]");
            }
        }
#endif
        return "{" + string.Join(",", fields) + "}";
    }

    void Start()
    {
        try
        {
            foreach (var name in Models)
            {
                var clips = Resources.LoadAll<AnimationClip>("Models/" + name)
                    .Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                    .OrderBy(c => c.name, StringComparer.Ordinal)
                    .ToArray();
                Record("clips." + name, "[" + string.Join(",", clips.Select(c => S(c.name))) + "]");
                bool isHuman = name.StartsWith("Human", StringComparison.Ordinal);
                foreach (var clip in clips)
                    Record("clip." + name + "." + clip.name, ClipRecord(clip, isHuman));
            }

            // Instantiated prefab rest poses for models with empty/partial curve nodes.
            foreach (var restName in new[] { "ChannelsGenericOff", "AllEmptyTake" })
            {
                var prefab = Resources.Load<GameObject>("Models/" + restName);
                var inst = Object.Instantiate(prefab);
                Record("rest." + restName, Pose(inst));
                Object.Destroy(inst);
            }

            // Runtime control: play imported clips on TargetRig (different bone rest offsets).
            var targetPrefab = Resources.Load<GameObject>("Models/TargetRig");
            var rest = Object.Instantiate(targetPrefab);
            Record("target.rest", Pose(rest));
            Object.Destroy(rest);

            foreach (var ctrlName in GenericControllers)
            {
                var controller = Resources.Load<RuntimeAnimatorController>("C_" + ctrlName);
                var instance = Object.Instantiate(targetPrefab);
                var animator = instance.GetComponent<Animator>();
                if (animator == null) animator = instance.AddComponent<Animator>();
                animator.runtimeAnimatorController = controller;
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.Update(0f);
                Record("target.play." + ctrlName + ".0", Pose(instance));
                animator.Update(0.5f);
                Record("target.play." + ctrlName + ".1", Pose(instance));
                Object.Destroy(instance);
            }

            foreach (var legName in new[] { "ChannelsLegacyOptimal", "ChannelsLegacyRemoveConstScale" })
            {
                var clip = Resources.LoadAll<AnimationClip>("Models/" + legName)
                    .First(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal));
                var instance = Object.Instantiate(targetPrefab);
                var anim = instance.AddComponent<Animation>();
                anim.AddClip(clip, "c");
                anim.Play("c");
                anim["c"].time = 0f;
                anim.Sample();
                Record("target.play." + legName + ".0", Pose(instance));
                anim["c"].time = 0.5f;
                anim.Sample();
                Record("target.play." + legName + ".1", Pose(instance));
                Object.Destroy(instance);
            }
        }
        catch (Exception e)
        {
            Record("error", S(e.ToString()));
        }
        Record("complete", "true");
        File.WriteAllText(Environment.GetEnvironmentVariable("MODEL_ANIM_EMPTY_OUT"), s_Output.ToString());
        Finished = true;
    }
}
