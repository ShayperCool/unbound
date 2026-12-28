using System;
using System.Collections.Generic;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public sealed partial class QualitySettings : Object
    {
        internal static ColorSpace s_ColorSpace = ColorSpace.Gamma;

        public static ColorSpace activeColorSpace => s_ColorSpace;
        public static ColorSpace desiredColorSpace => s_ColorSpace;
        public static int vSyncCount { get; set; } = 1;
        public static int antiAliasing { get; set; }
        public static int pixelLightCount { get; set; } = 4;
        public static float lodBias { get; set; } = 1f;
        public static int maximumLODLevel { get; set; }
        public static ShadowQuality shadows { get; set; } = ShadowQuality.All;
        public static float shadowDistance { get; set; } = 50f;
        public static ShadowProjection shadowProjection { get; set; } = ShadowProjection.StableFit;
        public static int shadowCascades { get; set; } = 4;
        public static ShadowResolution shadowResolution { get; set; } = ShadowResolution.High;
        public static ShadowmaskMode shadowmaskMode { get; set; } = ShadowmaskMode.DistanceShadowmask;
        // Mipmap streaming's settings of the active quality level (a script's value stays until
        // the next level is applied; tests/projects/mipstreaming).
        static bool s_StreamingMipmapsActive;
        static float s_StreamingMipmapsMemoryBudget = 512f;
        static int s_StreamingMipmapsMaxLevelReduction = 2;

        public static bool streamingMipmapsActive
        {
            get => s_StreamingMipmapsActive;
            set
            {
                s_StreamingMipmapsActive = value;
                TextureStreamingManager.SetFeatureEnabled(value);
            }
        }

        public static float streamingMipmapsMemoryBudget
        {
            get => s_StreamingMipmapsMemoryBudget;
            set
            {
                s_StreamingMipmapsMemoryBudget = value;
                TextureStreamingManager.SetMemoryBudget(value);
            }
        }

        public static int streamingMipmapsRenderersPerFrame { get; set; } = 512;

        public static int streamingMipmapsMaxLevelReduction
        {
            get => s_StreamingMipmapsMaxLevelReduction;
            set
            {
                s_StreamingMipmapsMaxLevelReduction = value;
                TextureStreamingManager.SetMaxLevelReduction(value);
            }
        }

        public static bool streamingMipmapsAddAllCameras { get; set; } = true;
        public static int streamingMipmapsMaxFileIORequests { get; set; } = 1024;
        public static float shadowNearPlaneOffset { get; set; } = 3f;
        public static float shadowCascade2Split { get; set; } = 1f / 3f;
        public static Vector3 shadowCascade4Split { get; set; } = new Vector3(0.06666667f, 0.2f, 0.46666667f);
        static int s_GlobalTextureMipmapLimit;

        /// <summary>How many top mips the textures that follow the limit drop (each at most its
        /// own <see cref="Texture2D.activeMipmapLimit"/>). A negative limit reads 0, and a limit a
        /// script sets is kept by the active level: selecting that level again gives it back
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/mipmaplimit limitNeg,
        /// afterSetLevel1; other settings' setters are not measured so).</summary>
        internal static System.Text.Json.JsonElement MakeIntJsonElement(int value)
        {
            using var doc = System.Text.Json.JsonDocument.Parse(value.ToString(System.Globalization.CultureInfo.InvariantCulture));
            return doc.RootElement.Clone();
        }

        public static int globalTextureMipmapLimit
        {
            get => s_GlobalTextureMipmapLimit;
            set
            {
                int clamped = Math.Max(0, value);
                s_GlobalTextureMipmapLimit = clamped;
                if (s_LevelSettings != null && s_Level >= 0 && s_Level < s_LevelSettings.Count && s_LevelSettings[s_Level] is { } level)
                {
                    if (!level.TryGetValue("globalTextureMipmapLimit", out var existing)
                        || existing.ValueKind != System.Text.Json.JsonValueKind.Number
                        || !existing.TryGetInt32(out int existingInt)
                        || existingInt != clamped)
                    {
                        level["globalTextureMipmapLimit"] = MakeIntJsonElement(clamped);
                    }
                }
                Texture.SetActiveMipmapLimit(s_GlobalTextureMipmapLimit);
            }
        }

        [global::System.@ObsoleteAttribute("masterTextureLimit has been deprecated. Use globalTextureMipmapLimit instead (UnityUpgradable) -> globalTextureMipmapLimit", false)]
        public static int masterTextureLimit { get => globalTextureMipmapLimit; set => globalTextureMipmapLimit = value; }
        public static AnisotropicFiltering anisotropicFiltering { get => Texture.anisotropicFiltering; set => Texture.anisotropicFiltering = value; }
        public static bool softParticles { get; set; }
        public static bool softVegetation { get; set; }
        public static bool realtimeReflectionProbes { get; set; }
        public static bool billboardsFaceCameraPosition { get; set; }
        /// <summary>Details at random points of their samples instead of the R2 sequence's.</summary>
        public static bool useLegacyDetailDistribution { get; set; }
        /// <summary>Which terrain settings the level overrides for terrains that do not ignore
        /// quality settings, and the values it gives them.</summary>
        public static TerrainQualityOverrides terrainQualityOverrides { get; set; }
        public static float terrainPixelError { get; set; } = 1f;
        public static float terrainDetailDensityScale { get; set; } = 1f;
        public static float terrainBasemapDistance { get; set; } = 1000f;
        public static float terrainDetailDistance { get; set; } = 80f;
        public static float terrainTreeDistance { get; set; } = 5000f;
        public static float terrainBillboardStart { get; set; } = 50f;
        public static float terrainFadeLength { get; set; } = 5f;
        public static float terrainMaxTrees { get; set; } = 50f;
        public static int particleRaycastBudget { get; set; } = 4096;
        public static int realtimeGICPUUsage { get; set; } = 25;
        public static SkinWeights skinWeights { get; set; } = SkinWeights.FourBones;
        public static int asyncUploadTimeSlice { get; set; } = 2;
        public static int asyncUploadBufferSize { get; set; } = 16;
        public static bool asyncUploadPersistentBuffer { get; set; } = true;
        public static float resolutionScalingFixedDPIFactor { get; set; } = 1f;
        static string[] s_Names = { "Default" };
        public static string[] names => s_Names;
        internal static void Internal_SetNames(string[] value) => s_Names = value;
        public static int count => names.Length;
        static int s_Level;

        /// <summary>Per level, its settings as the project's QualitySettings asset has them.</summary>
        internal static List<Dictionary<string, System.Text.Json.JsonElement>> s_LevelSettings;

        public static event Action<int, int> activeQualityLevelChanged;

        public static int GetQualityLevel() => s_Level;

        public static void SetQualityLevel(int index) => SetQualityLevel(index, true);

        /// <summary>Selects the project's initial quality level during host boot before game
        /// assemblies are loaded, without resolving render pipeline assets.</summary>
        internal static void Internal_SetInitialQualityLevel(int index)
        {
            s_Level = Mathf.Clamp(index, 0, names.Length - 1);
            ApplyLevel(s_Level);
        }

        /// <summary>Selects a level and takes its settings; the change is announced when the level
        /// differs.</summary>
        public static void SetQualityLevel(int index, [Internal.DefaultValue("true")] bool applyExpensiveChanges)
        {
            int previous = s_Level;
            s_Level = Mathf.Clamp(index, 0, names.Length - 1);
            ApplyLevel(s_Level);
            Unbound.Runtime.GfxStream.SyncDefaultRenderingLayer();
            Unbound.Runtime.PlayerLoopDriver.SyncPacingToNative();
            if (previous != s_Level) activeQualityLevelChanged?.Invoke(previous, s_Level);
        }

        static void ApplyLevel(int level)
        {
            if (s_LevelSettings == null || level < 0 || level >= s_LevelSettings.Count || s_LevelSettings[level] == null) return;
            var d = s_LevelSettings[level];
            float F(string key, float fallback) =>
                d.TryGetValue(key, out var v) && v.ValueKind == System.Text.Json.JsonValueKind.Number ? v.GetSingle() : fallback;
            int I(string key, int fallback) => (int)F(key, fallback);
            bool B(string key, bool fallback) => F(key, fallback ? 1 : 0) != 0;
            pixelLightCount = I("pixelLightCount", pixelLightCount);
            shadows = (ShadowQuality)I("shadows", (int)shadows);
            shadowResolution = (ShadowResolution)I("shadowResolution", (int)shadowResolution);
            shadowProjection = (ShadowProjection)I("shadowProjection", (int)shadowProjection);
            shadowCascades = I("shadowCascades", shadowCascades);
            shadowDistance = F("shadowDistance", shadowDistance);
            shadowNearPlaneOffset = F("shadowNearPlaneOffset", shadowNearPlaneOffset);
            shadowCascade2Split = F("shadowCascade2Split", shadowCascade2Split);
            if (d.TryGetValue("shadowCascade4Split", out var split) && split.ValueKind == System.Text.Json.JsonValueKind.Array && split.GetArrayLength() == 3)
                shadowCascade4Split = new Vector3(split[0].GetSingle(), split[1].GetSingle(), split[2].GetSingle());
            shadowmaskMode = (ShadowmaskMode)I("shadowmaskMode", (int)shadowmaskMode);
            streamingMipmapsActive = B("streamingMipmapsActive", streamingMipmapsActive);
            streamingMipmapsMemoryBudget = F("streamingMipmapsMemoryBudget", streamingMipmapsMemoryBudget);
            streamingMipmapsRenderersPerFrame = I("streamingMipmapsRenderersPerFrame", streamingMipmapsRenderersPerFrame);
            streamingMipmapsMaxLevelReduction = I("streamingMipmapsMaxLevelReduction", streamingMipmapsMaxLevelReduction);
            streamingMipmapsAddAllCameras = B("streamingMipmapsAddAllCameras", streamingMipmapsAddAllCameras);
            streamingMipmapsMaxFileIORequests = I("streamingMipmapsMaxFileIORequests", streamingMipmapsMaxFileIORequests);
            skinWeights = (SkinWeights)I("skinWeights", (int)skinWeights);
            globalTextureMipmapLimit = I("globalTextureMipmapLimit", I("textureQuality", globalTextureMipmapLimit));
            if (d.TryGetValue("textureMipmapLimitSettings", out var groups) && groups.ValueKind == System.Text.Json.JsonValueKind.Array && groups.GetArrayLength() > 0
                && !Unbound.Runtime.Compat.MipmapLimitGroupsMeasured)
            {
                Unbound.Runtime.Stubs.Ignored("QualitySettings texture mipmap limit groups", "are not modelled: a texture of a group follows the global texture mipmap limit");
            }
            anisotropicFiltering = (AnisotropicFiltering)I("anisotropicTextures", (int)anisotropicFiltering);
            antiAliasing = I("antiAliasing", antiAliasing);
            softParticles = B("softParticles", softParticles);
            softVegetation = B("softVegetation", softVegetation);
            realtimeReflectionProbes = B("realtimeReflectionProbes", realtimeReflectionProbes);
            billboardsFaceCameraPosition = B("billboardsFaceCameraPosition", billboardsFaceCameraPosition);
            useLegacyDetailDistribution = B("useLegacyDetailDistribution", useLegacyDetailDistribution);
            terrainQualityOverrides = (TerrainQualityOverrides)I("terrainQualityOverrides", (int)terrainQualityOverrides);
            terrainPixelError = F("terrainPixelError", terrainPixelError);
            terrainDetailDensityScale = F("terrainDetailDensityScale", terrainDetailDensityScale);
            terrainBasemapDistance = F("terrainBasemapDistance", terrainBasemapDistance);
            terrainDetailDistance = F("terrainDetailDistance", terrainDetailDistance);
            terrainTreeDistance = F("terrainTreeDistance", terrainTreeDistance);
            terrainBillboardStart = F("terrainBillboardStart", terrainBillboardStart);
            terrainFadeLength = F("terrainFadeLength", terrainFadeLength);
            terrainMaxTrees = F("terrainMaxTrees", terrainMaxTrees);
            vSyncCount = I("vSyncCount", vSyncCount);
            realtimeGICPUUsage = I("realtimeGICPUUsage", realtimeGICPUUsage);
            lodBias = F("lodBias", lodBias);
            maximumLODLevel = I("maximumLODLevel", maximumLODLevel);
            particleRaycastBudget = I("particleRaycastBudget", particleRaycastBudget);
            asyncUploadTimeSlice = I("asyncUploadTimeSlice", asyncUploadTimeSlice);
            asyncUploadBufferSize = I("asyncUploadBufferSize", asyncUploadBufferSize);
            asyncUploadPersistentBuffer = B("asyncUploadPersistentBuffer", asyncUploadPersistentBuffer);
            resolutionScalingFixedDPIFactor = F("resolutionScalingFixedDPIFactor", resolutionScalingFixedDPIFactor);
        }

        static readonly Dictionary<int, RenderPipelineAsset> s_Pipelines = new Dictionary<int, RenderPipelineAsset>();

        internal static void ClearPipelineCache() => s_Pipelines.Clear();

        /// <summary>The current level's pipeline asset (null: the default one).</summary>
        public static RenderPipelineAsset renderPipeline
        {
            get => s_Level < names.Length ? GetRenderPipelineAssetAt(s_Level) : null;
            set
            {
                s_Pipelines[s_Level] = value;
                Unbound.Runtime.GfxStream.SyncDefaultRenderingLayer();
            }
        }

        public static RenderPipelineAsset GetRenderPipelineAssetAt(int index)
        {
            if (index < 0 || index >= names.Length) throw new IndexOutOfRangeException($"{nameof(index)} is out of range [0..{names.Length}[");
            if (!s_Pipelines.TryGetValue(index, out var asset))
            {
                var levels = GraphicsSettings.Project.QualityLevels;
                asset = index < levels.Count ? GraphicsSettings.LoadRef<RenderPipelineAsset>(levels[index]) : null;
                s_Pipelines[index] = asset;
            }
            return asset;
        }

        public static void IncreaseLevel() => SetQualityLevel(s_Level + 1);
        public static void IncreaseLevel([Internal.DefaultValue("false")] bool applyExpensiveChanges) => IncreaseLevel();
        public static void DecreaseLevel() => SetQualityLevel(s_Level - 1);
        public static void DecreaseLevel([Internal.DefaultValue("false")] bool applyExpensiveChanges) => DecreaseLevel();

        /// <summary>Every quality level from ProjectSettings/QualitySettings.asset (including those
        /// excluded for the current platform), used by platform-wide queries.</summary>
        internal static List<(string Name, (string Guid, long FileId)? Pipeline, string[] ExcludedPlatforms)> s_AllLevels;

        internal static void Internal_SetAllLevels(List<(string Name, (string Guid, long FileId)? Pipeline, string[] ExcludedPlatforms)> levels) =>
            s_AllLevels = levels;

        static bool IsExcludedForPlatform(string[] excluded, string buildTargetGroupName)
        {
            if (excluded == null || excluded.Length == 0 || string.IsNullOrEmpty(buildTargetGroupName)) return false;
            for (int i = 0; i < excluded.Length; i++)
                if (string.Equals(excluded[i], buildTargetGroupName, StringComparison.Ordinal))
                    return true;
            return false;
        }

        static int AllLevelCount => s_AllLevels != null ? s_AllLevels.Count : names.Length;

        static bool LevelActiveForPlatform(int index, string buildTargetGroupName) =>
            s_AllLevels == null || !IsExcludedForPlatform(s_AllLevels[index].ExcludedPlatforms, buildTargetGroupName);

        /// <summary>Indices of all quality levels active for <paramref name="buildTargetGroupName"/>
        /// (those whose excludedTargetPlatforms do not contain that exact name).</summary>
        public static int[] GetActiveQualityLevelsForPlatform(string buildTargetGroupName)
        {
            int total = AllLevelCount;
            var active = new List<int>(total);
            for (int i = 0; i < total; i++)
                if (LevelActiveForPlatform(i, buildTargetGroupName)) active.Add(i);
            return active.ToArray();
        }

        /// <summary>Count of quality levels active for <paramref name="buildTargetGroupName"/>
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/graphicscore qs.count.*).</summary>
        public static int GetActiveQualityLevelsForPlatformCount(string buildTargetGroupName)
        {
            int total = AllLevelCount;
            int active = 0;
            for (int i = 0; i < total; i++)
                if (LevelActiveForPlatform(i, buildTargetGroupName)) active++;
            return active;
        }

        internal static ScriptableObject[] InternalGetRenderPipelineAssetsForPlatform(string buildTargetGroupName)
        {
            int total = AllLevelCount;
            var result = new List<ScriptableObject>(total);
            for (int i = 0; i < total; i++)
            {
                if (!LevelActiveForPlatform(i, buildTargetGroupName)) continue;
                RenderPipelineAsset asset;
                if (s_AllLevels != null)
                {
                    asset = GraphicsSettings.LoadRef<RenderPipelineAsset>(s_AllLevels[i].Pipeline);
                }
                else
                {
                    var levels = GraphicsSettings.Project.QualityLevels;
                    asset = i < levels.Count ? GraphicsSettings.LoadRef<RenderPipelineAsset>(levels[i]) : null;
                }
                result.Add(asset);
            }
            return result.ToArray();
        }

        public static void GetRenderPipelineAssetsForPlatform<T>(string buildTargetGroupName, out HashSet<T> uniqueRenderPipelineAssets) where T : RenderPipelineAsset =>
            GetRenderPipelineAssetsForPlatform(buildTargetGroupName, out uniqueRenderPipelineAssets, out _);

        /// <summary>Unique render pipeline assets of type <typeparamref name="T"/> across all quality
        /// levels active for <paramref name="buildTargetGroupName"/>, and whether every active level
        /// overrides with a non-null <typeparamref name="T"/> (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/graphicscore qs.rp*).</summary>
        public static void GetRenderPipelineAssetsForPlatform<T>(string buildTargetGroupName, out HashSet<T> uniqueRenderPipelineAssets, out bool allLevelsAreOverridden) where T : RenderPipelineAsset
        {
            allLevelsAreOverridden = true;
            uniqueRenderPipelineAssets = new HashSet<T>();
            foreach (var asset in InternalGetRenderPipelineAssetsForPlatform(buildTargetGroupName))
            {
                if (asset is T typed && typed != null) uniqueRenderPipelineAssets.Add(typed);
                else allLevelsAreOverridden = false;
            }
        }
    }

}
