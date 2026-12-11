using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        // ── Section 10: AnimationClip & AnimatorController Authoring ──────────────────────────

        static JsonNode HandleAnimationClipGet(JsonElement args)
        {
            string path = ValidateProjectAssetPath(RequireString(args, "path"));
            var clip = AssetDatabase.LoadAssetAtPath<AnimationClip>(path);
            if (clip == null)
                throw new McpError("not_found", $"AnimationClip asset '{path}' was not found.");
            return BuildAnimationClipSummary(clip, path);
        }

        static JsonNode HandleAnimationClipSetCurve(JsonElement args)
        {
            RequireEditMode("animation_clip_set_curve");
            string path = ValidateProjectAssetPath(RequireString(args, "path"));
            if (!path.EndsWith(".anim", StringComparison.OrdinalIgnoreCase))
                throw new McpError("invalid_argument", "AnimationClip path must end with '.anim'.");

            bool createIfMissing = GetBool(args, "createIfMissing") ?? true;
            bool clearExisting = GetBool(args, "clearExisting") ?? false;
            bool save = GetBool(args, "save") ?? true;

            var clip = AssetDatabase.LoadAssetAtPath<AnimationClip>(path);
            bool createdNow = false;
            if (clip == null)
            {
                if (!createIfMissing)
                    throw new McpError("not_found", $"AnimationClip asset '{path}' does not exist (pass createIfMissing: true to create it).");
                EnsureParentFolderExists(path);
                clip = new AnimationClip { name = Path.GetFileNameWithoutExtension(path) };
                AssetDatabase.CreateAsset(clip, path);
                createdNow = true;
            }

            // Collect all curve edits up front and validate before mutating the clip.
            var curveEdits = ParseCurveEditRequests(args);
            float? sampleRate = GetFloat(args, "sampleRate") ?? GetFloat(args, "frameRate");
            if (sampleRate.HasValue && (!float.IsFinite(sampleRate.Value) || sampleRate.Value <= 0f))
                throw new McpError("invalid_argument", "'sampleRate'/'frameRate' must be a positive finite number.");

            WrapMode? wrapMode = null;
            if (GetString(args, "wrapMode") is string wrapStr && !string.IsNullOrEmpty(wrapStr))
            {
                if (!Enum.TryParse<WrapMode>(wrapStr, ignoreCase: true, out var parsedWrap))
                    throw new McpError("invalid_argument", $"Unknown wrapMode '{wrapStr}'. Expected Default, Once, Loop, PingPong, or ClampForever.");
                wrapMode = parsedWrap;
            }
            bool? loopTime = GetBool(args, "loopTime");
            bool? loopBlend = GetBool(args, "loopBlend");
            bool? legacy = GetBool(args, "legacy");

            Undo.RecordObject(clip, "Edit AnimationClip");

            if (clearExisting)
                clip.ClearCurves();

            if (sampleRate.HasValue)
                clip.frameRate = sampleRate.Value;
            if (wrapMode.HasValue)
                clip.wrapMode = wrapMode.Value;
            if (legacy.HasValue)
                clip.legacy = legacy.Value;

            for (int i = 0; i < curveEdits.Count; i++)
            {
                var edit = curveEdits[i];
                var binding = EditorCurveBinding.FloatCurve(edit.RelativePath, edit.ComponentType, edit.PropertyName);
                AnimationUtility.SetEditorCurve(clip, binding, edit.Curve);
            }

            if (loopTime.HasValue || loopBlend.HasValue)
            {
                var settings = AnimationUtility.GetAnimationClipSettings(clip);
                if (loopTime.HasValue) settings.loopTime = loopTime.Value;
                if (loopBlend.HasValue) settings.loopBlend = loopBlend.Value;
                AnimationUtility.SetAnimationClipSettings(clip, settings);
            }

            if (AnimationClipFiles.Unwritable(clip) is string unwritableReason)
                throw new McpError("unsupported_clip_curve", $"Cannot serialize AnimationClip '{path}': {unwritableReason}.");

            EditorUtility.SetDirty(clip);
            if (save)
            {
                if (createdNow) AssetDatabase.SaveAssets();
                else AssetDatabase.SaveAssetIfDirty(clip);
            }

            var summary = BuildAnimationClipSummary(clip, path);
            summary["created"] = createdNow;
            summary["saved"] = save;
            return summary;
        }

        readonly struct CurveEditRequest
        {
            internal readonly string RelativePath;
            internal readonly Type ComponentType;
            internal readonly string PropertyName;
            internal readonly AnimationCurve Curve;

            internal CurveEditRequest(string relativePath, Type componentType, string propertyName, AnimationCurve curve)
            {
                RelativePath = relativePath;
                ComponentType = componentType;
                PropertyName = propertyName;
                Curve = curve;
            }
        }

        static List<CurveEditRequest> ParseCurveEditRequests(JsonElement args)
        {
            var edits = new List<CurveEditRequest>();
            if (TryProp(args, "curves", out var curvesEl) && curvesEl.ValueKind != JsonValueKind.Null)
            {
                if (curvesEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'curves' must be an array of curve specifications.");
                foreach (var item in curvesEl.EnumerateArray())
                {
                    if (item.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each element of 'curves' must be an object.");
                    edits.Add(ParseSingleCurveEdit(item));
                }
            }

            bool hasTopLevelCurve = HasProp(args, "propertyName") || HasProp(args, "componentType") || HasProp(args, "keys");
            if (hasTopLevelCurve)
                edits.Add(ParseSingleCurveEdit(args));

            return edits;
        }

        static CurveEditRequest ParseSingleCurveEdit(JsonElement spec)
        {
            string relativePath = GetString(spec, "relativePath", "") ?? "";
            string typeName = RequireString(spec, "componentType");
            string rawProp = RequireString(spec, "propertyName");
            var compType = ResolveAnimationBindingType(typeName);
            string propertyName = NormalizeClipPropertyName(compType, rawProp);

            bool remove = GetBool(spec, "remove") ?? false;
            if (remove)
                return new CurveEditRequest(relativePath, compType, propertyName, null);

            if (!TryProp(spec, "keys", out var keysEl) || keysEl.ValueKind == JsonValueKind.Null)
                return new CurveEditRequest(relativePath, compType, propertyName, null);

            if (keysEl.ValueKind != JsonValueKind.Array)
                throw new McpError("type_mismatch", $"'keys' for '{propertyName}' must be an array of keyframes or null.");

            string defaultTangentMode = GetString(spec, "tangentMode");
            var curve = BuildAnimationCurveFromJson(keysEl, defaultTangentMode, propertyName);
            return new CurveEditRequest(relativePath, compType, propertyName, curve);
        }

        static Type ResolveAnimationBindingType(string typeName)
        {
            if (string.Equals(typeName, "GameObject", StringComparison.OrdinalIgnoreCase)
                || string.Equals(typeName, "UnityEngine.GameObject", StringComparison.OrdinalIgnoreCase))
                return typeof(GameObject);
            return ResolveType(typeName, typeof(Object));
        }

        static string NormalizeClipPropertyName(Type componentType, string prop)
        {
            if (componentType != typeof(Transform) || string.IsNullOrEmpty(prop))
                return prop;
            if (prop.StartsWith("localPosition.", StringComparison.Ordinal))
                return "m_LocalPosition." + prop.Substring("localPosition.".Length);
            if (prop.StartsWith("localRotation.", StringComparison.Ordinal))
                return "m_LocalRotation." + prop.Substring("localRotation.".Length);
            if (prop.StartsWith("localScale.", StringComparison.Ordinal))
                return "m_LocalScale." + prop.Substring("localScale.".Length);
            if (prop.StartsWith("localEulerAngles.", StringComparison.Ordinal))
                return "localEulerAnglesRaw." + prop.Substring("localEulerAngles.".Length);
            return prop;
        }

        static AnimationCurve BuildAnimationCurveFromJson(JsonElement keysEl, string defaultTangentMode, string label)
        {
            int count = keysEl.GetArrayLength();
            if (count == 0)
                throw new McpError("invalid_argument", $"'keys' for '{label}' must contain at least one keyframe (or pass remove: true / keys: null to remove the curve).");

            var rawKeys = new List<(Keyframe Key, string TangentMode, bool ExplicitTangents)>(count);
            for (int i = 0; i < count; i++)
            {
                var kEl = keysEl[i];
                if (kEl.ValueKind != JsonValueKind.Object)
                    throw new McpError("type_mismatch", $"Keyframe [{i}] for '{label}' must be an object with 'time' and 'value'.");
                float time = GetFloat(kEl, "time")
                    ?? throw new McpError("invalid_argument", $"Keyframe [{i}] for '{label}' is missing required 'time'.");
                float value = GetFloat(kEl, "value")
                    ?? throw new McpError("invalid_argument", $"Keyframe [{i}] for '{label}' is missing required 'value'.");
                if (!float.IsFinite(time) || !float.IsFinite(value))
                    throw new McpError("invalid_argument", $"Keyframe [{i}] for '{label}' must have finite 'time' and 'value'.");

                float? inTan = GetFloat(kEl, "inTangent");
                float? outTan = GetFloat(kEl, "outTangent");
                float? inWeight = GetFloat(kEl, "inWeight");
                float? outWeight = GetFloat(kEl, "outWeight");
                string mode = GetString(kEl, "tangentMode") ?? defaultTangentMode;

                bool explicitTangents = inTan.HasValue || outTan.HasValue;
                var kf = new Keyframe(time, value, inTan ?? 0f, outTan ?? 0f);
                if (inWeight.HasValue) kf.inWeight = inWeight.Value;
                if (outWeight.HasValue) kf.outWeight = outWeight.Value;
                if (inWeight.HasValue || outWeight.HasValue)
                    kf.weightedMode = WeightedMode.Both;

                rawKeys.Add((kf, mode, explicitTangents));
            }

            rawKeys.Sort((a, b) => a.Key.time.CompareTo(b.Key.time));
            var keyframes = new Keyframe[rawKeys.Count];
            for (int i = 0; i < rawKeys.Count; i++)
                keyframes[i] = rawKeys[i].Key;

            var curve = new AnimationCurve(keyframes);
            for (int i = 0; i < rawKeys.Count; i++)
            {
                string modeStr = rawKeys[i].TangentMode;
                if (string.IsNullOrEmpty(modeStr))
                {
                    if (rawKeys[i].ExplicitTangents) continue;
                    modeStr = "clampedAuto";
                }
                var tm = ParseTangentMode(modeStr);
                AnimationUtility.SetKeyLeftTangentMode(curve, i, tm);
                AnimationUtility.SetKeyRightTangentMode(curve, i, tm);
            }
            return curve;
        }

        static AnimationUtility.TangentMode ParseTangentMode(string mode)
        {
            return (mode ?? "").Trim().ToLowerInvariant() switch
            {
                "free" => AnimationUtility.TangentMode.Free,
                "auto" => AnimationUtility.TangentMode.Auto,
                "linear" => AnimationUtility.TangentMode.Linear,
                "constant" => AnimationUtility.TangentMode.Constant,
                "clampedauto" or "clamped_auto" => AnimationUtility.TangentMode.ClampedAuto,
                _ => throw new McpError("invalid_argument", $"Unknown tangentMode '{mode}'. Expected 'clampedAuto', 'auto', 'linear', 'constant', or 'free'."),
            };
        }

        static JsonObject BuildAnimationClipSummary(AnimationClip clip, string path)
        {
            var settings = AnimationUtility.GetAnimationClipSettings(clip);
            var bindings = AnimationUtility.GetCurveBindings(clip);
            var curvesArr = new JsonArray();
            for (int i = 0; i < bindings.Length; i++)
            {
                var b = bindings[i];
                var curve = AnimationUtility.GetEditorCurve(clip, b);
                var keysArr = new JsonArray();
                if (curve != null)
                {
                    var keys = curve.keys;
                    for (int k = 0; k < keys.Length; k++)
                    {
                        var kf = keys[k];
                        keysArr.Add(new JsonObject
                        {
                            ["time"] = kf.time,
                            ["value"] = kf.value,
                            ["inTangent"] = float.IsFinite(kf.inTangent) ? kf.inTangent : 0f,
                            ["outTangent"] = float.IsFinite(kf.outTangent) ? kf.outTangent : 0f,
                            ["inWeight"] = kf.inWeight,
                            ["outWeight"] = kf.outWeight,
                            ["weightedMode"] = kf.weightedMode.ToString(),
                        });
                    }
                }
                curvesArr.Add(new JsonObject
                {
                    ["relativePath"] = b.path ?? "",
                    ["componentType"] = b.type?.FullName ?? b.type?.Name ?? "",
                    ["shortType"] = b.type?.Name ?? "",
                    ["propertyName"] = b.propertyName ?? "",
                    ["isDiscrete"] = b.isDiscreteCurve,
                    ["preWrapMode"] = curve != null ? curve.preWrapMode.ToString() : WrapMode.Default.ToString(),
                    ["postWrapMode"] = curve != null ? curve.postWrapMode.ToString() : WrapMode.Default.ToString(),
                    ["keys"] = keysArr,
                });
            }

            var eventsArr = new JsonArray();
            foreach (var ev in AnimationUtility.GetAnimationEvents(clip))
            {
                eventsArr.Add(new JsonObject
                {
                    ["time"] = ev.time,
                    ["functionName"] = ev.functionName ?? "",
                    ["stringParameter"] = ev.stringParameter ?? "",
                    ["floatParameter"] = ev.floatParameter,
                    ["intParameter"] = ev.intParameter,
                });
            }

            return new JsonObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["name"] = clip.name ?? "",
                ["length"] = clip.length,
                ["frameRate"] = clip.frameRate,
                ["sampleRate"] = clip.frameRate,
                ["loopTime"] = settings.loopTime,
                ["loopBlend"] = settings.loopBlend,
                ["legacy"] = clip.legacy,
                ["wrapMode"] = clip.wrapMode.ToString(),
                ["settings"] = new JsonObject
                {
                    ["loopTime"] = settings.loopTime,
                    ["loopBlend"] = settings.loopBlend,
                    ["startTime"] = settings.startTime,
                    ["stopTime"] = settings.stopTime,
                    ["cycleOffset"] = settings.cycleOffset,
                    ["mirror"] = settings.mirror,
                },
                ["curveCount"] = curvesArr.Count,
                ["curves"] = curvesArr,
                ["events"] = eventsArr,
            };
        }

        // ── AnimatorController Create / Inspect / Edit ────────────────────────────────────────

        static JsonNode HandleAnimatorControllerCreate(JsonElement args)
        {
            RequireEditMode("animator_controller_create");
            string path = ValidateProjectAssetPath(RequireString(args, "path"));
            if (!path.EndsWith(".controller", StringComparison.OrdinalIgnoreCase))
                throw new McpError("invalid_argument", "AnimatorController path must end with '.controller'.");

            bool overwrite = GetBool(args, "overwrite") ?? false;
            if (AssetDatabase.AssetPathExists(path))
            {
                if (!overwrite)
                    throw new McpError("already_exists", $"AnimatorController '{path}' already exists. Pass overwrite: true to replace it.");
                AssetDatabase.DeleteAsset(path);
            }

            EnsureParentFolderExists(path);
            var controller = AnimatorController.CreateAnimatorControllerAtPath(path);
            if (controller == null)
                throw new McpError("save_failed", $"Failed to create AnimatorController at '{path}'.");

            if (TryProp(args, "parameters", out var paramsEl) && paramsEl.ValueKind != JsonValueKind.Null)
            {
                if (paramsEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'parameters' must be an array.");
                foreach (var pEl in paramsEl.EnumerateArray())
                    ApplyAddParameter(controller, pEl);
            }

            if (TryProp(args, "layers", out var layersEl) && layersEl.ValueKind != JsonValueKind.Null)
            {
                if (layersEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'layers' must be an array.");
                int idx = 0;
                foreach (var lEl in layersEl.EnumerateArray())
                {
                    if (lEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each layer specification must be an object.");
                    string layerName = GetString(lEl, "name", idx == 0 ? "Base Layer" : $"Layer {idx}");
                    if (idx == 0)
                    {
                        var existingLayers = controller.layers;
                        existingLayers[0].name = layerName;
                        if (existingLayers[0].stateMachine != null)
                            existingLayers[0].stateMachine.name = layerName;
                        ApplyLayerSettings(existingLayers[0], lEl);
                        controller.layers = existingLayers;
                    }
                    else
                    {
                        controller.AddLayer(layerName);
                        var updated = controller.layers;
                        ApplyLayerSettings(updated[updated.Length - 1], lEl);
                        controller.layers = updated;
                    }

                    var layerSm = controller.layers[idx].stateMachine;
                    ApplyLayerContentSpec(controller, layerSm, lEl);
                    idx++;
                }
            }

            // Base-layer shorthand fields (`states`, `defaultState`, `transitions`).
            if (controller.layers.Length > 0)
            {
                var baseSm = controller.layers[0].stateMachine;
                ApplyLayerContentSpec(controller, baseSm, args);
            }

            EditorUtility.SetDirty(controller);
            AssetDatabase.SaveAssets();

            var summary = BuildAnimatorControllerSummary(controller, path);
            summary["created"] = true;
            return summary;
        }

        static JsonNode HandleAnimatorControllerInspect(JsonElement args)
        {
            string path = ValidateProjectAssetPath(RequireString(args, "path"));
            var controller = AssetDatabase.LoadAssetAtPath<AnimatorController>(path);
            if (controller == null)
                throw new McpError("not_found", $"AnimatorController asset '{path}' was not found.");
            return BuildAnimatorControllerSummary(controller, path);
        }

        static JsonNode HandleAnimatorControllerEdit(JsonElement args)
        {
            RequireEditMode("animator_controller_edit");
            string path = ValidateProjectAssetPath(RequireString(args, "path"));
            var controller = AssetDatabase.LoadAssetAtPath<AnimatorController>(path);
            if (controller == null)
                throw new McpError("not_found", $"AnimatorController asset '{path}' was not found.");

            // Adopt controllers loaded from disk so subsequent edits and SaveAssets write cleanly.
            AssetDatabase.AddsObjectsTo(controller);

            var ops = new List<JsonElement>();
            if (TryProp(args, "operations", out var opsEl) && opsEl.ValueKind != JsonValueKind.Null)
            {
                if (opsEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'operations' must be an array of operation objects.");
                foreach (var item in opsEl.EnumerateArray())
                {
                    if (item.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each entry in 'operations' must be an object.");
                    ops.Add(item);
                }
            }
            if (HasProp(args, "op"))
                ops.Add(args);

            if (ops.Count == 0)
                throw new McpError("invalid_argument", "Provide 'operations' array or a single 'op' to edit the AnimatorController.");

            for (int i = 0; i < ops.Count; i++)
                ApplyControllerOperation(controller, ops[i]);

            EditorUtility.SetDirty(controller);
            bool save = GetBool(args, "save") ?? true;
            if (save)
                AssetDatabase.SaveAssets();

            var summary = BuildAnimatorControllerSummary(controller, path);
            summary["saved"] = save;
            summary["operationsApplied"] = ops.Count;
            return summary;
        }

        static void ApplyControllerOperation(AnimatorController controller, JsonElement spec)
        {
            string op = RequireString(spec, "op").Trim().ToLowerInvariant();
            switch (op)
            {
                case "add_parameter":
                    ApplyAddParameter(controller, spec);
                    break;
                case "remove_parameter":
                {
                    string name = RequireString(spec, "name");
                    var ps = controller.parameters;
                    int idx = Array.FindIndex(ps, p => string.Equals(p.name, name, StringComparison.Ordinal));
                    if (idx < 0)
                        throw new McpError("not_found", $"Parameter '{name}' not found on AnimatorController '{controller.name}'.");
                    controller.RemoveParameter(idx);
                    break;
                }
                case "add_layer":
                {
                    string name = RequireString(spec, "name");
                    controller.AddLayer(name);
                    var layers = controller.layers;
                    ApplyLayerSettings(layers[layers.Length - 1], spec);
                    controller.layers = layers;
                    break;
                }
                case "remove_layer":
                {
                    int layerIdx = ResolveLayerIndex(controller, spec);
                    if (controller.layers.Length <= 1)
                        throw new McpError("invalid_operation", "Cannot remove the last remaining layer of an AnimatorController.");
                    controller.RemoveLayer(layerIdx);
                    break;
                }
                case "add_state":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    ApplyAddState(sm, spec);
                    break;
                }
                case "edit_state":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    string stateName = RequireString(spec, "name");
                    var state = FindStateByName(sm, stateName)
                        ?? throw new McpError("not_found", $"State '{stateName}' not found in layer.");
                    if (GetString(spec, "newName") is string newName && !string.IsNullOrEmpty(newName))
                        state.name = newName;
                    ApplyStateProperties(state, spec);
                    if (GetBool(spec, "setDefault") == true)
                        sm.defaultState = state;
                    break;
                }
                case "remove_state":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    string stateName = RequireString(spec, "name");
                    var state = FindStateByName(sm, stateName)
                        ?? throw new McpError("not_found", $"State '{stateName}' not found in layer.");
                    sm.RemoveState(state);
                    break;
                }
                case "set_default_state":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    string stateName = RequireString(spec, "name");
                    var state = FindStateByName(sm, stateName)
                        ?? throw new McpError("not_found", $"State '{stateName}' not found in layer.");
                    sm.defaultState = state;
                    break;
                }
                case "add_transition":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    ApplyAddTransition(controller, sm, spec);
                    break;
                }
                case "remove_transition":
                {
                    var sm = ResolveLayerStateMachine(controller, spec);
                    ApplyRemoveTransition(sm, spec);
                    break;
                }
                default:
                    throw new McpError("invalid_argument", $"Unknown AnimatorController edit op '{op}'. Expected add_parameter, remove_parameter, add_layer, remove_layer, add_state, edit_state, remove_state, set_default_state, add_transition, or remove_transition.");
            }
        }

        static void ApplyAddParameter(AnimatorController controller, JsonElement spec)
        {
            if (spec.ValueKind != JsonValueKind.Object)
                throw new McpError("type_mismatch", "Parameter specification must be an object.");
            string name = RequireString(spec, "name");
            string typeStr = RequireString(spec, "type");
            if (!Enum.TryParse<AnimatorControllerParameterType>(typeStr, ignoreCase: true, out var paramType))
                throw new McpError("invalid_argument", $"Unknown parameter type '{typeStr}'. Expected Float, Int, Bool, or Trigger.");

            var p = new AnimatorControllerParameter
            {
                name = name,
                type = paramType,
                defaultFloat = GetFloat(spec, "defaultFloat") ?? 0f,
                defaultInt = GetInt(spec, "defaultInt") ?? 0,
                defaultBool = GetBool(spec, "defaultBool") ?? false,
            };

            // Replace if parameter with same name exists so repeated edits stay idempotent.
            var existing = controller.parameters;
            int idx = Array.FindIndex(existing, x => string.Equals(x.name, name, StringComparison.Ordinal));
            if (idx >= 0)
            {
                existing[idx] = p;
                controller.parameters = existing;
            }
            else
            {
                controller.AddParameter(p);
            }
        }

        static void ApplyLayerSettings(AnimatorControllerLayer layer, JsonElement spec)
        {
            if (GetFloat(spec, "defaultWeight") is float w)
                layer.defaultWeight = Mathf.Clamp01(w);
            if (GetBool(spec, "ikPass") is bool ik)
                layer.iKPass = ik;
            if (GetString(spec, "blendingMode") is string bm && !string.IsNullOrEmpty(bm))
            {
                if (!Enum.TryParse<AnimatorLayerBlendingMode>(bm, ignoreCase: true, out var parsed))
                    throw new McpError("invalid_argument", $"Unknown blendingMode '{bm}'. Expected Override or Additive.");
                layer.blendingMode = parsed;
            }
        }

        static void ApplyLayerContentSpec(AnimatorController controller, AnimatorStateMachine sm, JsonElement spec)
        {
            if (TryProp(spec, "states", out var statesEl) && statesEl.ValueKind != JsonValueKind.Null)
            {
                if (statesEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'states' must be an array.");
                foreach (var sEl in statesEl.EnumerateArray())
                {
                    if (sEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each state specification must be an object.");
                    ApplyAddState(sm, sEl);
                }
            }

            if (GetString(spec, "defaultState") is string defState && !string.IsNullOrEmpty(defState))
            {
                var found = FindStateByName(sm, defState)
                    ?? throw new McpError("not_found", $"defaultState '{defState}' was not found in layer '{sm.name}'.");
                sm.defaultState = found;
            }

            if (TryProp(spec, "transitions", out var transEl) && transEl.ValueKind != JsonValueKind.Null)
            {
                if (transEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'transitions' must be an array.");
                foreach (var tEl in transEl.EnumerateArray())
                {
                    if (tEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each transition specification must be an object.");
                    ApplyAddTransition(controller, sm, tEl);
                }
            }
        }

        static AnimatorState ApplyAddState(AnimatorStateMachine sm, JsonElement spec)
        {
            string name = RequireString(spec, "name");
            AnimatorState state;
            if (GetVector3(spec, "position") is Vector3 pos3)
                state = sm.AddState(name, pos3);
            else if (GetVector2(spec, "position") is Vector2 pos2)
                state = sm.AddState(name, new Vector3(pos2.x, pos2.y, 0f));
            else
                state = sm.AddState(name);

            ApplyStateProperties(state, spec);
            if (GetBool(spec, "setDefault") == true)
                sm.defaultState = state;
            return state;
        }

        static void ApplyStateProperties(AnimatorState state, JsonElement spec)
        {
            if (TryProp(spec, "motionPath", out var motionEl))
            {
                if (motionEl.ValueKind == JsonValueKind.Null || (motionEl.ValueKind == JsonValueKind.String && string.IsNullOrEmpty(motionEl.GetString())))
                {
                    state.motion = null;
                }
                else if (motionEl.ValueKind == JsonValueKind.String)
                {
                    string motionPath = ValidateProjectAssetPath(motionEl.GetString(), "motionPath");
                    var motion = AssetDatabase.LoadAssetAtPath<Motion>(motionPath);
                    if (motion == null)
                        throw new McpError("not_found", $"AnimationClip/Motion asset '{motionPath}' was not found.");
                    state.motion = motion;
                }
                else
                {
                    throw new McpError("type_mismatch", "'motionPath' must be a project-relative asset path string or null.");
                }
            }

            if (GetFloat(spec, "speed") is float speed) state.speed = speed;
            if (GetFloat(spec, "cycleOffset") is float cycleOffset) state.cycleOffset = cycleOffset;
            if (GetBool(spec, "writeDefaultValues") is bool wdv) state.writeDefaultValues = wdv;
            if (GetBool(spec, "mirror") is bool mirror) state.mirror = mirror;
            if (GetString(spec, "tag") is string tag) state.tag = tag;
        }

        static void ApplyAddTransition(AnimatorController controller, AnimatorStateMachine sm, JsonElement spec)
        {
            string from = RequireString(spec, "from");
            string to = RequireString(spec, "to");

            bool fromAny = string.Equals(from, "AnyState", StringComparison.OrdinalIgnoreCase);
            bool fromEntry = string.Equals(from, "Entry", StringComparison.OrdinalIgnoreCase);
            bool toExit = string.Equals(to, "Exit", StringComparison.OrdinalIgnoreCase);

            AnimatorState dstState = toExit ? null : FindStateByName(sm, to);
            if (!toExit && dstState == null)
                throw new McpError("not_found", $"Destination state '{to}' was not found in layer '{sm.name}'.");

            AnimatorTransitionBase transition;
            if (fromEntry)
            {
                if (toExit)
                    throw new McpError("invalid_argument", "Cannot create a transition directly from 'Entry' to 'Exit'.");
                transition = sm.AddEntryTransition(dstState);
            }
            else if (fromAny)
            {
                if (toExit)
                    throw new McpError("invalid_argument", "Cannot create an AnyState transition to 'Exit'.");
                transition = sm.AddAnyStateTransition(dstState);
            }
            else
            {
                var srcState = FindStateByName(sm, from)
                    ?? throw new McpError("not_found", $"Source state '{from}' was not found in layer '{sm.name}'.");
                transition = toExit ? srcState.AddExitTransition() : srcState.AddTransition(dstState);
            }

            int conditionCount = 0;
            if (TryProp(spec, "conditions", out var condsEl) && condsEl.ValueKind != JsonValueKind.Null)
            {
                if (condsEl.ValueKind != JsonValueKind.Array)
                    throw new McpError("type_mismatch", "'conditions' must be an array.");
                foreach (var cEl in condsEl.EnumerateArray())
                {
                    if (cEl.ValueKind != JsonValueKind.Object)
                        throw new McpError("type_mismatch", "Each condition must be an object with 'parameter' and 'mode'.");
                    string paramName = RequireString(cEl, "parameter");
                    if (!controller.HasParameter(paramName))
                        throw new McpError("not_found", $"Transition condition references unknown parameter '{paramName}'. Add the parameter first.");
                    string modeStr = RequireString(cEl, "mode");
                    var condMode = ParseConditionMode(modeStr);
                    float threshold = GetFloat(cEl, "threshold") ?? 0f;
                    transition.AddCondition(condMode, threshold, paramName);
                    conditionCount++;
                }
            }

            if (GetBool(spec, "solo") is bool solo) transition.solo = solo;
            if (GetBool(spec, "mute") is bool mute) transition.mute = mute;

            if (transition is AnimatorStateTransition st)
            {
                bool? hasExitTime = GetBool(spec, "hasExitTime");
                if (hasExitTime.HasValue)
                    st.hasExitTime = hasExitTime.Value;
                else
                    st.hasExitTime = !fromAny && conditionCount == 0;

                if (GetFloat(spec, "exitTime") is float exitTime) st.exitTime = exitTime;
                if (GetFloat(spec, "duration") is float duration) st.duration = duration;
                if (GetBool(spec, "hasFixedDuration") is bool fixedDur) st.hasFixedDuration = fixedDur;
                if (GetFloat(spec, "offset") is float offset) st.offset = offset;
                if (GetBool(spec, "canTransitionToSelf") is bool toSelf) st.canTransitionToSelf = toSelf;
            }
        }

        static void ApplyRemoveTransition(AnimatorStateMachine sm, JsonElement spec)
        {
            string from = RequireString(spec, "from");
            string to = GetString(spec, "to");
            int? index = GetInt(spec, "index");

            if (string.Equals(from, "AnyState", StringComparison.OrdinalIgnoreCase))
            {
                var list = sm.anyStateTransitions;
                var target = SelectTransitionToRemove(list, to, index, "AnyState");
                sm.RemoveAnyStateTransition(target);
            }
            else if (string.Equals(from, "Entry", StringComparison.OrdinalIgnoreCase))
            {
                var list = sm.entryTransitions;
                var target = SelectTransitionToRemove(list, to, index, "Entry");
                sm.RemoveEntryTransition(target);
            }
            else
            {
                var src = FindStateByName(sm, from)
                    ?? throw new McpError("not_found", $"Source state '{from}' was not found in layer '{sm.name}'.");
                var list = src.transitions;
                var target = SelectTransitionToRemove(list, to, index, from);
                src.RemoveTransition(target);
            }
        }

        static T SelectTransitionToRemove<T>(T[] list, string to, int? index, string fromLabel) where T : AnimatorTransitionBase
        {
            if (index.HasValue)
            {
                if (index.Value < 0 || index.Value >= list.Length)
                    throw new McpError("not_found", $"Transition index {index.Value} out of range (count {list.Length}) on '{fromLabel}'.");
                return list[index.Value];
            }
            if (!string.IsNullOrEmpty(to))
            {
                bool matchExit = string.Equals(to, "Exit", StringComparison.OrdinalIgnoreCase);
                for (int i = 0; i < list.Length; i++)
                {
                    var t = list[i];
                    if (matchExit && t.isExit) return t;
                    if (!matchExit && t.destinationState != null && string.Equals(t.destinationState.name, to, StringComparison.Ordinal))
                        return t;
                }
                throw new McpError("not_found", $"No transition from '{fromLabel}' to '{to}' was found.");
            }
            throw new McpError("invalid_argument", "Provide 'to' or 'index' to remove a transition.");
        }

        static AnimatorConditionMode ParseConditionMode(string mode)
        {
            return (mode ?? "").Trim().ToLowerInvariant() switch
            {
                "if" or "true" => AnimatorConditionMode.If,
                "ifnot" or "if_not" or "false" => AnimatorConditionMode.IfNot,
                "greater" or ">" => AnimatorConditionMode.Greater,
                "less" or "<" => AnimatorConditionMode.Less,
                "equals" or "==" or "equal" => AnimatorConditionMode.Equals,
                "notequal" or "not_equal" or "!=" => AnimatorConditionMode.NotEqual,
                _ => throw new McpError("invalid_argument", $"Unknown condition mode '{mode}'. Expected If, IfNot, Greater, Less, Equals, or NotEqual."),
            };
        }

        static int ResolveLayerIndex(AnimatorController controller, JsonElement spec)
        {
            var layers = controller.layers;
            if (!TryProp(spec, "layer", out var layerEl) || layerEl.ValueKind == JsonValueKind.Null)
            {
                if (layers.Length == 0)
                    throw new McpError("not_found", $"AnimatorController '{controller.name}' has no layers.");
                return 0;
            }
            if (layerEl.ValueKind == JsonValueKind.Number && layerEl.TryGetInt32(out int idx))
            {
                if (idx < 0 || idx >= layers.Length)
                    throw new McpError("not_found", $"Layer index {idx} out of range (0..{layers.Length - 1}).");
                return idx;
            }
            if (layerEl.ValueKind == JsonValueKind.String)
            {
                string name = layerEl.GetString() ?? "";
                for (int i = 0; i < layers.Length; i++)
                    if (string.Equals(layers[i].name, name, StringComparison.Ordinal))
                        return i;
                throw new McpError("not_found", $"Layer '{name}' not found on AnimatorController '{controller.name}'.");
            }
            throw new McpError("type_mismatch", "'layer' must be a layer index integer or layer name string.");
        }

        static AnimatorStateMachine ResolveLayerStateMachine(AnimatorController controller, JsonElement spec)
        {
            int idx = ResolveLayerIndex(controller, spec);
            var sm = controller.layers[idx].stateMachine;
            if (sm == null)
                throw new McpError("invalid_operation", $"Layer {idx} has no stateMachine.");
            return sm;
        }

        static AnimatorState FindStateByName(AnimatorStateMachine sm, string name)
        {
            foreach (var cs in sm.states)
                if (cs.state != null && string.Equals(cs.state.name, name, StringComparison.Ordinal))
                    return cs.state;
            return null;
        }

        static JsonObject BuildAnimatorControllerSummary(AnimatorController controller, string path)
        {
            var paramsArr = new JsonArray();
            foreach (var p in controller.parameters)
            {
                paramsArr.Add(new JsonObject
                {
                    ["name"] = p.name ?? "",
                    ["type"] = p.type.ToString(),
                    ["defaultFloat"] = p.defaultFloat,
                    ["defaultInt"] = p.defaultInt,
                    ["defaultBool"] = p.defaultBool,
                });
            }

            var layersArr = new JsonArray();
            var layers = controller.layers;
            for (int li = 0; li < layers.Length; li++)
            {
                var layer = layers[li];
                var sm = layer.stateMachine;
                var statesArr = new JsonArray();
                var anyTransArr = new JsonArray();
                var entryTransArr = new JsonArray();

                if (sm != null)
                {
                    foreach (var cs in sm.states)
                    {
                        var st = cs.state;
                        if (st == null) continue;
                        string motionPath = st.motion != null ? AssetDatabase.GetAssetPath(st.motion) : null;
                        var stTrans = new JsonArray();
                        foreach (var tr in st.transitions)
                            if (tr != null) stTrans.Add(SerializeTransition(tr));

                        statesArr.Add(new JsonObject
                        {
                            ["name"] = st.name ?? "",
                            ["motionPath"] = string.IsNullOrEmpty(motionPath) ? null : motionPath,
                            ["motionName"] = st.motion != null ? (st.motion.name ?? "") : null,
                            ["speed"] = st.speed,
                            ["cycleOffset"] = st.cycleOffset,
                            ["writeDefaultValues"] = st.writeDefaultValues,
                            ["mirror"] = st.mirror,
                            ["tag"] = st.tag ?? "",
                            ["position"] = ToJson(cs.position),
                            ["transitions"] = stTrans,
                        });
                    }
                    foreach (var tr in sm.anyStateTransitions)
                        if (tr != null) anyTransArr.Add(SerializeTransition(tr));
                    foreach (var tr in sm.entryTransitions)
                        if (tr != null) entryTransArr.Add(SerializeTransition(tr));
                }

                layersArr.Add(new JsonObject
                {
                    ["index"] = li,
                    ["name"] = layer.name ?? "",
                    ["defaultWeight"] = layer.defaultWeight,
                    ["blendingMode"] = layer.blendingMode.ToString(),
                    ["ikPass"] = layer.iKPass,
                    ["syncedLayerIndex"] = layer.syncedLayerIndex,
                    ["defaultState"] = sm?.defaultState?.name,
                    ["states"] = statesArr,
                    ["anyStateTransitions"] = anyTransArr,
                    ["entryTransitions"] = entryTransArr,
                });
            }

            return new JsonObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["name"] = controller.name ?? "",
                ["parameterCount"] = paramsArr.Count,
                ["parameters"] = paramsArr,
                ["layerCount"] = layersArr.Count,
                ["layers"] = layersArr,
            };
        }

        static JsonObject SerializeTransition(AnimatorTransitionBase tr)
        {
            var condsArr = new JsonArray();
            foreach (var c in tr.conditions)
            {
                condsArr.Add(new JsonObject
                {
                    ["parameter"] = c.parameter ?? "",
                    ["mode"] = c.mode.ToString(),
                    ["threshold"] = c.threshold,
                });
            }

            var obj = new JsonObject
            {
                ["to"] = tr.isExit ? "Exit" : (tr.destinationState?.name ?? tr.destinationStateMachine?.name ?? ""),
                ["isExit"] = tr.isExit,
                ["solo"] = tr.solo,
                ["mute"] = tr.mute,
                ["conditions"] = condsArr,
            };

            if (tr is AnimatorStateTransition st)
            {
                obj["hasExitTime"] = st.hasExitTime;
                obj["exitTime"] = st.exitTime;
                obj["duration"] = st.duration;
                obj["hasFixedDuration"] = st.hasFixedDuration;
                obj["offset"] = st.offset;
                obj["canTransitionToSelf"] = st.canTransitionToSelf;
            }
            return obj;
        }
    }
}
