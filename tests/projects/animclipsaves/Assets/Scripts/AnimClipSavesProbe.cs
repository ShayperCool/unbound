using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;

/// <summary>
/// Records AnimationClip dirtying (real and no-op edits), range updates on loaded/ranged clips,
/// hasGenericRootTransform vs serialized m_HasGenericRootTransform across SetCurve/ClearCurves/
/// Animator playback, partial Transform m_EditorCurves edits, float-curve overwrite order, and
/// MonoBehaviour.m_Enabled binding customType against Unity 6000.0.71f1.
/// </summary>
public static class AnimClipSavesProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("ANIMCLIPSAVES_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("fatal", e.GetType().Name + ": " + e.Message); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":");
        switch (value)
        {
            case null: s_Rows.Append("null"); break;
            case bool b: s_Rows.Append(b ? "true" : "false"); break;
            case int i: s_Rows.Append(i.ToString(CultureInfo.InvariantCulture)); break;
            case float f: s_Rows.Append(f.ToString("R", CultureInfo.InvariantCulture)); break;
            default: s_Rows.Append('"').Append(Escape(value.ToString())).Append('"'); break;
        }
        s_Rows.Append("}\n");
    }

    static string Escape(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    static string FormatRange(AnimationClip clip)
    {
        var s = AnimationUtility.GetAnimationClipSettings(clip);
        return string.Format(CultureInfo.InvariantCulture, "{0:0.###}|{1:0.###}|{2:0.###}", clip.length, s.startTime, s.stopTime);
    }

    static string FieldLine(string assetPath, string field)
    {
        var line = File.ReadAllLines(assetPath).FirstOrDefault(l => l.Contains(field));
        return line?.Trim() ?? "<none>";
    }

    static string PositionKeyTimes(string assetPath)
    {
        var lines = File.ReadAllLines(assetPath);
        int start = Array.FindIndex(lines, l => l.Contains("m_PositionCurves:"));
        int end = Array.FindIndex(lines, l => l.Contains("m_ScaleCurves:"));
        if (start < 0 || end <= start) return "<none>";
        var times = new List<string>();
        for (int i = start; i < end; i++)
        {
            var trimmed = lines[i].Trim();
            if (trimmed.StartsWith("time: ", StringComparison.Ordinal))
                times.Add(trimmed.Substring("time: ".Length));
        }
        return string.Join(",", times);
    }

    static string BindingCustomType(string assetPath, int typeId)
    {
        var lines = File.ReadAllLines(assetPath);
        int start = Array.FindIndex(lines, l => l.Contains("genericBindings:"));
        if (start < 0) return "<none>";
        string curType = null, curCustom = null;
        for (int i = start + 1; i < lines.Length; i++)
        {
            var t = lines[i].Trim();
            if (t.StartsWith("pptrCurveMapping:", StringComparison.Ordinal)) break;
            if (t.StartsWith("- ", StringComparison.Ordinal)) { curType = null; curCustom = null; }
            if (t.StartsWith("typeID: ", StringComparison.Ordinal)) curType = t.Substring("typeID: ".Length);
            if (t.StartsWith("customType: ", StringComparison.Ordinal)) curCustom = t.Substring("customType: ".Length);
            if (curType == typeId.ToString(CultureInfo.InvariantCulture) && curCustom != null) return curCustom;
        }
        return "<none>";
    }

    static void Record()
    {
        // 1. Dirtying matrix on a loaded clip (actual edits, no-op same-value edits, non-dirtying APIs).
        AssetDatabase.CopyAsset("Assets/Clips/Move.anim", "Assets/Clips/DirtyCheck.anim");
        var d = AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/DirtyCheck.anim");
        Row("dirty.loaded", EditorUtility.IsDirty(d));
        void CheckDirty(string name, Action edit)
        {
            EditorUtility.ClearDirty(d);
            edit();
            Row("dirty." + name, EditorUtility.IsDirty(d));
        }
        CheckDirty("frameRate.same", () => d.frameRate = d.frameRate);
        CheckDirty("frameRate.changed", () => d.frameRate = 30f);
        CheckDirty("wrapMode.same", () => d.wrapMode = d.wrapMode);
        CheckDirty("wrapMode.changed", () => d.wrapMode = WrapMode.Loop);
        CheckDirty("localBounds.same", () => d.localBounds = d.localBounds);
        CheckDirty("localBounds.changed", () => d.localBounds = new Bounds(Vector3.one, Vector3.one * 2f));
        CheckDirty("ensureQuat.noQuat", () => d.EnsureQuaternionContinuity());
        CheckDirty("setSettings.same", () => AnimationUtility.SetAnimationClipSettings(d, AnimationUtility.GetAnimationClipSettings(d)));
        CheckDirty("setSettings.changed", () =>
        {
            var s = AnimationUtility.GetAnimationClipSettings(d);
            s.loopTime = true;
            AnimationUtility.SetAnimationClipSettings(d, s);
        });
        CheckDirty("setAdditivePose.noopNull", () => AnimationUtility.SetAdditiveReferencePose(d, null, 0f));
        CheckDirty("setAdditivePose.timeChanged", () => AnimationUtility.SetAdditiveReferencePose(d, null, 0.5f));
        CheckDirty("setCurve", () => d.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f)));
        CheckDirty("setEditorCurve", () => AnimationUtility.SetEditorCurve(d, EditorCurveBinding.FloatCurve("", typeof(Light), "m_Range"), AnimationCurve.Linear(0f, 1f, 1f, 2f)));
        CheckDirty("setObjectRefCurve", () => AnimationUtility.SetObjectReferenceCurve(d, EditorCurveBinding.PPtrCurve("", typeof(SpriteRenderer), "m_Sprite"), new[] { new ObjectReferenceKeyframe { time = 0f, value = null } }));
        CheckDirty("setEvents", () => AnimationUtility.SetAnimationEvents(d, new[] { new AnimationEvent { time = 0.25f, functionName = "OnHit" } }));
        CheckDirty("clearCurves", () => d.ClearCurves());
        CheckDirty("addEvent", () => d.AddEvent(new AnimationEvent { time = 0.1f, functionName = "Tick" }));
        CheckDirty("eventsSetter", () => d.events = Array.Empty<AnimationEvent>());
        CheckDirty("legacySetter", () => d.legacy = true);
        EditorUtility.ClearDirty(d);

        // 2. Range updates on loaded AddStart.anim (m_StartTime: 0.25, m_StopTime: 1), ranged clip, and Pose.anim (m_StopTime: 0).
        var add1 = UnityEngine.Object.Instantiate(AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/AddStart.anim"));
        Row("range.addStart.loaded", FormatRange(add1));
        add1.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 2f));
        Row("range.addStart.afterSetCurve", FormatRange(add1));
        UnityEngine.Object.DestroyImmediate(add1);

        var add2 = UnityEngine.Object.Instantiate(AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/AddStart.anim"));
        AnimationUtility.SetEditorCurve(add2, EditorCurveBinding.FloatCurve("", typeof(Light), "m_Range"), AnimationCurve.Linear(0f, 1f, 2f, 2f));
        Row("range.addStart.afterSetEditorCurve", FormatRange(add2));
        UnityEngine.Object.DestroyImmediate(add2);

        var add3 = UnityEngine.Object.Instantiate(AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/AddStart.anim"));
        AnimationUtility.SetObjectReferenceCurve(add3, EditorCurveBinding.PPtrCurve("", typeof(SpriteRenderer), "m_Sprite"),
            new[] { new ObjectReferenceKeyframe { time = 0f, value = null }, new ObjectReferenceKeyframe { time = 2f, value = null } });
        Row("range.addStart.afterSetObjectRef", FormatRange(add3));
        UnityEngine.Object.DestroyImmediate(add3);

        var ranged = new AnimationClip();
        ranged.SetCurve("", typeof(Light), "m_Intensity", AnimationCurve.Linear(0f, 0f, 1f, 1f));
        var rs = AnimationUtility.GetAnimationClipSettings(ranged);
        rs.startTime = 0.25f;
        rs.stopTime = 0.75f;
        AnimationUtility.SetAnimationClipSettings(ranged, rs);
        Row("range.ranged.beforeSetCurve", FormatRange(ranged));
        ranged.SetCurve("", typeof(Light), "m_Range", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        Row("range.ranged.afterSetCurve", FormatRange(ranged));
        UnityEngine.Object.DestroyImmediate(ranged);

        var pose = UnityEngine.Object.Instantiate(AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/Pose.anim"));
        Row("range.pose.loaded", FormatRange(pose));
        pose.ClearCurves();
        Row("range.pose.afterClear", FormatRange(pose));
        UnityEngine.Object.DestroyImmediate(pose);

        // 3. hasGenericRootTransform & saved m_HasGenericRootTransform across load, SetCurve, ClearCurves, Animator, and SetEditorCurve.
        AssetDatabase.CopyAsset("Assets/Clips/Move.anim", "Assets/Clips/MoveScale.anim");
        var ms = AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/MoveScale.anim");
        Row("root.move.loaded", ms.hasGenericRootTransform);
        ms.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f));
        Row("root.move.afterSetCurveScale", ms.hasGenericRootTransform);
        AssetDatabase.SaveAssets();
        Row("root.move.afterSetCurveScale.saved", FieldLine("Assets/Clips/MoveScale.anim", "m_HasGenericRootTransform"));

        AssetDatabase.CopyAsset("Assets/Clips/Move.anim", "Assets/Clips/MoveRemoved.anim");
        var mr = AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/MoveRemoved.anim");
        mr.SetCurve("", typeof(Transform), "m_LocalPosition", null);
        Row("root.move.removeRootPos", mr.hasGenericRootTransform);
        AssetDatabase.SaveAssets();
        Row("root.move.removeRootPos.saved", FieldLine("Assets/Clips/MoveRemoved.anim", "m_HasGenericRootTransform"));

        var clearAfter = new AnimationClip();
        clearAfter.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
        AnimationUtility.SetAnimationEvents(clearAfter, Array.Empty<AnimationEvent>());
        Row("root.clearAfterBuild.beforeClear", clearAfter.hasGenericRootTransform);
        clearAfter.ClearCurves();
        Row("root.clearAfterBuild.afterClear", clearAfter.hasGenericRootTransform);
        AssetDatabase.CreateAsset(clearAfter, "Assets/Clips/ClearedAfterBuild.anim");
        Row("root.clearAfterBuild.saved", FieldLine("Assets/Clips/ClearedAfterBuild.anim", "m_HasGenericRootTransform"));

        AssetDatabase.CopyAsset("Assets/Clips/Editor.anim", "Assets/Clips/EditorSetCurve.anim");
        var edSc = AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/EditorSetCurve.anim");
        edSc.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 3f));
        Row("root.editor.afterSetCurve.dirty", EditorUtility.IsDirty(edSc));
        Row("root.editor.afterSetCurve.genericRoot", edSc.hasGenericRootTransform);
        AssetDatabase.SaveAssets();
        var edScText = File.ReadAllText("Assets/Clips/EditorSetCurve.anim");
        Row("root.editor.afterSetCurve.emptyEditorCurves", edScText.Contains("  m_EditorCurves: []"));
        Row("root.editor.afterSetCurve.emptyBindings", edScText.Contains("    genericBindings: []"));
        Row("root.editor.afterSetCurve.savedGenRoot", FieldLine("Assets/Clips/EditorSetCurve.anim", "m_HasGenericRootTransform"));
        Row("root.editor.afterSetCurve.stopTime", FieldLine("Assets/Clips/EditorSetCurve.anim", "m_StopTime:"));

        AssetDatabase.CopyAsset("Assets/Clips/Editor.anim", "Assets/Clips/EditorSetEditorCurve.anim");
        var edEc = AssetDatabase.LoadAssetAtPath<AnimationClip>("Assets/Clips/EditorSetEditorCurve.anim");
        AnimationUtility.SetEditorCurve(edEc, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.z"), AnimationCurve.Linear(0f, 0f, 2f, 8f));
        AssetDatabase.SaveAssets();
        Row("root.editor.afterSetEditorCurve.posKeyTimes", PositionKeyTimes("Assets/Clips/EditorSetEditorCurve.anim"));
        Row("root.editor.afterSetEditorCurve.stopTime", FieldLine("Assets/Clips/EditorSetEditorCurve.anim", "m_StopTime:"));

        var animClip = new AnimationClip();
        animClip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
        var go = new GameObject("AnimClipSavesRunner");
        var anim = go.AddComponent<Animator>();
        var ac = AnimatorController.CreateAnimatorControllerAtPathWithClip("Assets/Clips/TestAC.controller", animClip);
        anim.runtimeAnimatorController = ac;
        anim.Update(0.1f);
        Row("root.animatorPlayed.genericRoot", animClip.hasGenericRootTransform);
        AssetDatabase.CreateAsset(animClip, "Assets/Clips/AnimatorPlayed.anim");
        Row("root.animatorPlayed.saved", FieldLine("Assets/Clips/AnimatorPlayed.anim", "m_HasGenericRootTransform"));
        UnityEngine.Object.DestroyImmediate(go);

        // 4. Overwriting an existing non-Transform float curve via SetCurve preserves insertion order.
        var ov = new AnimationClip();
        ov.SetCurve("Z", typeof(Light), "m_Range", AnimationCurve.Linear(0f, 1f, 1f, 2f));
        ov.SetCurve("A", typeof(Light), "m_Intensity", AnimationCurve.Linear(0f, 1f, 1f, 2f));
        ov.SetCurve("Z", typeof(Light), "m_Range", AnimationCurve.Linear(0f, 5f, 1f, 6f));
        Row("order.overwriteFloat", string.Join("; ", AnimationUtility.GetCurveBindings(ov).Select(b => b.path + "|" + b.propertyName)));
        UnityEngine.Object.DestroyImmediate(ov);

        // 5. MonoBehaviour.m_Enabled binding customType (24) vs regular script field (0).
        var monoClip = new AnimationClip();
        AnimationUtility.SetEditorCurve(monoClip, EditorCurveBinding.FloatCurve("", typeof(AnimClipSavesDummy), "m_Enabled"), AnimationCurve.Constant(0f, 1f, 1f));
        AssetDatabase.CreateAsset(monoClip, "Assets/Clips/MonoEnabled.anim");
        Row("binding.monoEnabled.customType", BindingCustomType("Assets/Clips/MonoEnabled.anim", 114));
    }
}
