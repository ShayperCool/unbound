using System;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        // ── Section 13: Scene Lighting & RenderSettings ───────────────────────────────────────

        static JsonNode HandleRenderSettingsGet(JsonElement args)
        {
            var activeScene = SceneRegistry.Active;
            var skybox = RenderSettings.skybox;
            var explicitSun = RenderSettings.NamedSun;
            var effectiveSun = RenderSettings.sun;

            JsonObject skyboxNode = null;
            if (skybox != null && !skybox.m_Destroyed)
            {
                string skyPath = AssetDatabase.GetAssetPath(skybox);
                string skyGuid = !string.IsNullOrEmpty(skyPath) ? AssetDatabase.AssetPathToGUID(skyPath) : null;
                skyboxNode = new JsonObject
                {
                    ["name"] = skybox.name ?? "",
                    ["assetPath"] = string.IsNullOrEmpty(skyPath) ? null : skyPath,
                    ["guid"] = string.IsNullOrEmpty(skyGuid) ? null : skyGuid,
                };
            }

            JsonObject sunNode = null;
            if (effectiveSun != null && !effectiveSun.m_Destroyed)
            {
                sunNode = new JsonObject
                {
                    ["id"] = MakeHandle(effectiveSun),
                    ["gameObjectId"] = MakeHandle(effectiveSun.gameObject),
                    ["name"] = effectiveSun.gameObject != null ? effectiveSun.gameObject.name : effectiveSun.name,
                    ["isExplicit"] = explicitSun != null && ReferenceEquals(explicitSun, effectiveSun),
                };
            }

            return new JsonObject
            {
                ["scene"] = activeScene != null ? (string.IsNullOrEmpty(activeScene.Path) ? activeScene.Name : activeScene.Path) : "",
                ["ambientMode"] = RenderSettings.ambientMode.ToString(),
                ["ambientLight"] = ToJson(RenderSettings.ambientLight),
                ["ambientSkyColor"] = ToJson(RenderSettings.ambientSkyColor),
                ["ambientEquatorColor"] = ToJson(RenderSettings.ambientEquatorColor),
                ["ambientGroundColor"] = ToJson(RenderSettings.ambientGroundColor),
                ["ambientIntensity"] = SafeFiniteFloat(RenderSettings.ambientIntensity),
                ["fog"] = RenderSettings.fog,
                ["fogMode"] = RenderSettings.fogMode.ToString(),
                ["fogColor"] = ToJson(RenderSettings.fogColor),
                ["fogDensity"] = SafeFiniteFloat(RenderSettings.fogDensity),
                ["fogStartDistance"] = SafeFiniteFloat(RenderSettings.fogStartDistance),
                ["fogEndDistance"] = SafeFiniteFloat(RenderSettings.fogEndDistance),
                ["skybox"] = skyboxNode,
                ["sun"] = sunNode,
                ["subtractiveShadowColor"] = ToJson(RenderSettings.subtractiveShadowColor),
                ["reflectionIntensity"] = SafeFiniteFloat(RenderSettings.reflectionIntensity),
                ["reflectionBounces"] = RenderSettings.reflectionBounces,
            };
        }

        static JsonNode HandleRenderSettingsSet(JsonElement args)
        {
            // Validate every requested field up front so invalid arguments never leave partial changes.
            AmbientMode? ambientMode = null;
            if (TryProp(args, "ambientMode", out var ambModeEl) && ambModeEl.ValueKind != JsonValueKind.Null)
                ambientMode = ParseEnumArg<AmbientMode>(ambModeEl, "ambientMode");

            Color? ambientLight = GetColor(args, "ambientLight");
            Color? ambientSkyColor = GetColor(args, "ambientSkyColor");
            if (ambientLight.HasValue && ambientSkyColor.HasValue && ambientLight.Value != ambientSkyColor.Value)
            {
                throw new McpError(
                    "invalid_argument",
                    "Specify either 'ambientLight' or 'ambientSkyColor' (they alias the same underlying color), or pass matching values.");
            }
            Color? ambientEquatorColor = GetColor(args, "ambientEquatorColor");
            Color? ambientGroundColor = GetColor(args, "ambientGroundColor");
            float? ambientIntensity = GetFloat(args, "ambientIntensity");
            if (ambientIntensity.HasValue && ambientIntensity.Value < 0f)
                throw new McpError("invalid_argument", "Parameter 'ambientIntensity' must be >= 0.");

            bool? fog = GetBool(args, "fog");
            FogMode? fogMode = null;
            if (TryProp(args, "fogMode", out var fogModeEl) && fogModeEl.ValueKind != JsonValueKind.Null)
                fogMode = ParseEnumArg<FogMode>(fogModeEl, "fogMode");
            Color? fogColor = GetColor(args, "fogColor");
            float? fogDensity = GetFloat(args, "fogDensity");
            if (fogDensity.HasValue && fogDensity.Value < 0f)
                throw new McpError("invalid_argument", "Parameter 'fogDensity' must be >= 0.");
            float? fogStartDistance = GetFloat(args, "fogStartDistance");
            float? fogEndDistance = GetFloat(args, "fogEndDistance");

            Color? subtractiveShadowColor = GetColor(args, "subtractiveShadowColor");
            float? reflectionIntensity = GetFloat(args, "reflectionIntensity");
            if (reflectionIntensity.HasValue && reflectionIntensity.Value < 0f)
                throw new McpError("invalid_argument", "Parameter 'reflectionIntensity' must be >= 0.");
            int? reflectionBounces = GetInt(args, "reflectionBounces");
            if (reflectionBounces.HasValue && (reflectionBounces.Value < 1 || reflectionBounces.Value > 5))
                throw new McpError("invalid_argument", "Parameter 'reflectionBounces' must be between 1 and 5.");

            bool setSkybox = false;
            Material skyboxMat = null;
            if (TryProp(args, "skybox", out var skyEl))
            {
                setSkybox = true;
                if (skyEl.ValueKind == JsonValueKind.Null)
                {
                    skyboxMat = null;
                }
                else if (skyEl.ValueKind == JsonValueKind.String)
                {
                    string skyPath = skyEl.GetString()?.Replace('\\', '/') ?? "";
                    if (string.IsNullOrEmpty(skyPath))
                    {
                        skyboxMat = null;
                    }
                    else
                    {
                        skyboxMat = AssetDatabase.LoadAssetAtPath<Material>(skyPath);
                        if (skyboxMat == null && string.Equals(skyPath, "Default-Skybox.mat", StringComparison.OrdinalIgnoreCase))
                            skyboxMat = AssetDatabase.GetBuiltinExtraResource<Material>("Default-Skybox.mat");
                        if (skyboxMat == null)
                            throw new McpError("not_found", $"Skybox Material '{skyPath}' could not be loaded.");
                    }
                }
                else
                {
                    throw new McpError("type_mismatch", "Parameter 'skybox' must be a Material asset path string or null.");
                }
            }

            bool setSun = false;
            Light sunLight = null;
            if (TryProp(args, "sun", out var sunEl))
            {
                setSun = true;
                if (sunEl.ValueKind == JsonValueKind.Null)
                {
                    sunLight = null;
                }
                else if (sunEl.ValueKind == JsonValueKind.String)
                {
                    string sunId = sunEl.GetString() ?? "";
                    if (string.IsNullOrEmpty(sunId))
                    {
                        sunLight = null;
                    }
                    else
                    {
                        var resolved = RequireObject(sunId, "sun");
                        if (resolved is Light l)
                            sunLight = l;
                        else if (resolved is GameObject go)
                            sunLight = go.GetComponent<Light>()
                                ?? throw new McpError("type_mismatch", $"GameObject '{go.name}' does not have a Light component.");
                        else
                            throw new McpError("type_mismatch", $"Parameter 'sun' resolved to {resolved.GetType().Name}, expected a Light or GameObject with a Light.");
                    }
                }
                else
                {
                    throw new McpError("type_mismatch", "Parameter 'sun' must be a Light/GameObject handle string or null.");
                }
            }

            var activeScene = SceneRegistry.Active ?? SceneRegistry.EnsureActive();
            // Ensure newly created scenes (not yet loaded from disk) bind their RenderSettings so scene_save persists them.
            RenderSettings.BindToScene(activeScene);

            if (ambientMode.HasValue) RenderSettings.ambientMode = ambientMode.Value;
            if (ambientSkyColor.HasValue) RenderSettings.ambientSkyColor = ambientSkyColor.Value;
            else if (ambientLight.HasValue) RenderSettings.ambientLight = ambientLight.Value;
            if (ambientEquatorColor.HasValue) RenderSettings.ambientEquatorColor = ambientEquatorColor.Value;
            if (ambientGroundColor.HasValue) RenderSettings.ambientGroundColor = ambientGroundColor.Value;
            if (ambientIntensity.HasValue) RenderSettings.ambientIntensity = ambientIntensity.Value;
            if (fog.HasValue) RenderSettings.fog = fog.Value;
            if (fogMode.HasValue) RenderSettings.fogMode = fogMode.Value;
            if (fogColor.HasValue) RenderSettings.fogColor = fogColor.Value;
            if (fogDensity.HasValue) RenderSettings.fogDensity = fogDensity.Value;
            if (fogStartDistance.HasValue) RenderSettings.fogStartDistance = fogStartDistance.Value;
            if (fogEndDistance.HasValue) RenderSettings.fogEndDistance = fogEndDistance.Value;
            if (subtractiveShadowColor.HasValue) RenderSettings.subtractiveShadowColor = subtractiveShadowColor.Value;
            if (reflectionIntensity.HasValue) RenderSettings.reflectionIntensity = reflectionIntensity.Value;
            if (reflectionBounces.HasValue) RenderSettings.reflectionBounces = reflectionBounces.Value;
            if (setSkybox) RenderSettings.skybox = skyboxMat;
            if (setSun) RenderSettings.sun = sunLight;

            if (activeScene != null && !activeScene.IsPreview && !EditorSession.IsPlaying)
                EditorSceneManager.Dirty(activeScene);

            return HandleRenderSettingsGet(default);
        }

        static TEnum ParseEnumArg<TEnum>(JsonElement el, string paramName) where TEnum : struct, Enum
        {
            if (el.ValueKind == JsonValueKind.String)
            {
                string s = el.GetString() ?? "";
                if (Enum.TryParse<TEnum>(s, ignoreCase: true, out var parsed) && Enum.IsDefined(typeof(TEnum), parsed))
                    return parsed;
                throw new McpError("invalid_argument", $"Invalid value '{s}' for '{paramName}'. Expected one of: {string.Join(", ", Enum.GetNames(typeof(TEnum)))}.");
            }
            if (el.ValueKind == JsonValueKind.Number && el.TryGetInt32(out int num))
            {
                var boxed = (TEnum)Enum.ToObject(typeof(TEnum), num);
                if (Enum.IsDefined(typeof(TEnum), boxed))
                    return boxed;
                throw new McpError("invalid_argument", $"Integer value {num} is not a valid {typeof(TEnum).Name} for '{paramName}'.");
            }
            throw new McpError("type_mismatch", $"Parameter '{paramName}' must be a string enum name or integer.");
        }
    }
}
