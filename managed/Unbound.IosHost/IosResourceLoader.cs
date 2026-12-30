using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text.Json;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.IosHost
{
    internal sealed class PackedSceneEntry
    {
        public string Name;
        public string Path;
        public string Guid;
        public int BuildIndex;
        public string DocPath;
    }

    /// <summary>
    /// Packed iOS scene/asset setup and custom importers for <c>Unbound.IosHost</c>.
    /// All asset/resource/shader/document queries run through the unified <see cref="NativeApi"/>
    /// table installed by <see cref="IosHost.Boot"/> (no static override patches).
    /// </summary>
    internal static class IosResourceLoader
    {
        static readonly List<PackedSceneEntry> s_Scenes = new();
        static readonly List<(string Guid, long FileId)> s_PreloadedAssets = new();
        static readonly List<Object> s_PreloadedObjects = new();

        internal static IReadOnlyList<PackedSceneEntry> Scenes => s_Scenes;

        internal static void Initialize(
            string dataDir,
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap,
            Dictionary<string, string> pluginDllByGuid)
        {
            s_Scenes.Clear();
            s_PreloadedAssets.Clear();
            s_PreloadedObjects.Clear();
            PackedShaderRegistry.Reset();

            // Register all AOT script GUIDs and precompiled plugin assemblies directly with GameDomain.
            RegisterStandaloneScripts(scriptMap, pluginDllByGuid);

            // Seed release-profile built-in resource tables (`unity_builtin_extra` + `unity default resources`)
            // via Native.Call("builtin-resources", "{}") matching desktop and Android.
            SeedBuiltinResources();

            // Register packed importers before loading resources.json so shader header lookups
            // resolve through PackedShaderRegistry.ImportPackedShader cleanly.
            AssetImporters.EnsureRegistered();
            AssetDatabaseRuntime.Importers["text"] = ImportPackedText;
            AssetDatabaseRuntime.Importers["audio"] = ImportPackedAudio;
            AssetDatabaseRuntime.Importers["shader"] = PackedShaderRegistry.ImportPackedShader;
            AssetDatabaseRuntime.Importers["compute"] = ComputeShaderImporter.Import;

            // Seed standard Unity default InputManager axes first so uGUI StandaloneInputModule
            // does not throw on `Submit`/`Cancel`/`Horizontal`/`Vertical` when InputManager.asset
            // is absent; packed `project_settings.input_axes` in `resources.json` replaces these.
            StandaloneHostRuntime.SeedDefaultInputAxes(
                submitAltPositive: "joystick button 0",
                cancelAltPositive: "joystick button 1");

            if (!LoadResourcesIndex(dataDir ?? ""))
                StandaloneHostRuntime.SyncActiveColorSpace();

            // Ensure ProjectInfo.Features enables legacy UnityEngine.UI GUID remapping.
            ProjectInfo.Features.Add("ImplicitUguiReferences");
        }

        static void RegisterStandaloneScripts(
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap,
            Dictionary<string, string> pluginDllByGuid)
        {
            if (scriptMap != null)
            {
                foreach (var kv in scriptMap)
                {
                    var t = IosScriptRegistry.Resolve(kv.Key, kv.Value.FullName, kv.Value.Assembly);
                    if (t == null) continue;
                    GameDomain.RegisterStandaloneScript(kv.Key, t);
                    if (kv.Value.ExecutionOrder != 0)
                        ScriptMessages.SetExecutionOrder(t, kv.Value.ExecutionOrder);
                }
            }
            if (pluginDllByGuid != null)
            {
                foreach (var kv in pluginDllByGuid)
                {
                    if (string.IsNullOrEmpty(kv.Key) || string.IsNullOrEmpty(kv.Value)) continue;
                    try
                    {
                        var asm = GameDomain.Find(kv.Value) ?? Assembly.Load(kv.Value);
                        if (asm != null)
                            GameDomain.RegisterStandalonePluginAssembly(kv.Key, asm);
                    }
                    catch
                    {
                        // Assembly may have been trimmed if unused.
                    }
                }
            }
        }

        static void SeedBuiltinResources()
        {
            bool seeded = false;
            try
            {
                seeded = StandaloneHostRuntime.SeedBuiltinResourcesFromJson(
                    Native.Call("builtin-resources", "{}"));
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed loading builtin-resources table: {e.Message}");
            }

            if (!seeded)
            {
                static void SeedExtraShader(long fid, string shName)
                {
                    BuiltinShaders.ExtraNames[fid] = shName;
                    BuiltinObjects.ExtraClasses[fid] = 48;
                }
                SeedExtraShader(6, "Legacy Shaders/VertexLit");
                SeedExtraShader(7, "Legacy Shaders/Diffuse");
                SeedExtraShader(40, "Legacy Shaders/Lightmapped/VertexLit");
                SeedExtraShader(45, "Standard (Specular setup)");
                SeedExtraShader(46, "Standard");
                SeedExtraShader(47, "Autodesk Interactive");
                SeedExtraShader(103, "Skybox/Cubemap");
                SeedExtraShader(104, "Skybox/6 Sided");
                SeedExtraShader(105, "Hidden/Internal-Halo");
                SeedExtraShader(106, "Skybox/Procedural");
                SeedExtraShader(108, "Skybox/Panoramic");
                SeedExtraShader(200, "Legacy Shaders/Particles/Additive");
                SeedExtraShader(201, "Legacy Shaders/Particles/~Additive-Multiply");
                SeedExtraShader(202, "Legacy Shaders/Particles/Additive (Soft)");
                SeedExtraShader(203, "Legacy Shaders/Particles/Alpha Blended");
                SeedExtraShader(205, "Legacy Shaders/Particles/Multiply");
                SeedExtraShader(206, "Legacy Shaders/Particles/Multiply (Double)");
                SeedExtraShader(207, "Legacy Shaders/Particles/Alpha Blended Premultiply");
                SeedExtraShader(208, "Legacy Shaders/Particles/VertexLit Blended");
                SeedExtraShader(209, "Legacy Shaders/Particles/Anim Alpha Blended");
                SeedExtraShader(210, "Particles/Standard Surface");
                SeedExtraShader(211, "Particles/Standard Unlit");
                SeedExtraShader(10500, "Hidden/TerrainEngine/Details/Vertexlit");
                SeedExtraShader(10703, "Mobile/Diffuse");
                SeedExtraShader(10704, "Mobile/Bumped Diffuse");
                SeedExtraShader(10720, "Mobile/Particles/Additive");
                SeedExtraShader(10721, "Mobile/Particles/Alpha Blended");
                SeedExtraShader(10750, "Unlit/Transparent");
                SeedExtraShader(10751, "Unlit/Transparent Cutout");
                SeedExtraShader(10752, "Unlit/Texture");
                SeedExtraShader(10753, "Sprites/Default");
                SeedExtraShader(10755, "Unlit/Color");
                SeedExtraShader(10757, "Sprites/Mask");
                SeedExtraShader(10770, "UI/Default");
                SeedExtraShader(10782, "UI/Default Font");
                SeedExtraShader(10783, "UI/DefaultETC1");
                SeedExtraShader(10800, "Sprites/Diffuse");

                BuiltinResources.DefaultPaths[("LegacyRuntime.ttf", 128)] = 10102;
                BuiltinShaders.DefaultNames[10102] = "LegacyRuntime";
                BuiltinObjects.DefaultClasses[10102] = 128;
                BuiltinResources.DefaultPaths[("Cube.fbx", 43)] = 10202;
                BuiltinShaders.DefaultNames[10202] = "Cube";
                BuiltinObjects.DefaultClasses[10202] = 43;
                BuiltinResources.DefaultPaths[("Cylinder.fbx", 43)] = 10206;
                BuiltinShaders.DefaultNames[10206] = "Cylinder";
                BuiltinObjects.DefaultClasses[10206] = 43;
                BuiltinResources.DefaultPaths[("New-Sphere.fbx", 43)] = 10207;
                BuiltinResources.DefaultPaths[("Sphere.fbx", 43)] = 10207;
                BuiltinShaders.DefaultNames[10207] = "Sphere";
                BuiltinObjects.DefaultClasses[10207] = 43;
                BuiltinResources.DefaultPaths[("New-Capsule.fbx", 43)] = 10208;
                BuiltinShaders.DefaultNames[10208] = "Capsule";
                BuiltinObjects.DefaultClasses[10208] = 43;
                BuiltinResources.DefaultPaths[("Plane.fbx", 43)] = 10209;
                BuiltinShaders.DefaultNames[10209] = "Plane";
                BuiltinObjects.DefaultClasses[10209] = 43;
                BuiltinResources.DefaultPaths[("Quad.fbx", 43)] = 10210;
                BuiltinShaders.DefaultNames[10210] = "Quad";
                BuiltinObjects.DefaultClasses[10210] = 43;
            }
        }

        internal static void ApplyShaderHeaderState(Shader shader, string name) =>
            PackedShaderRegistry.ApplyShaderHeaderState(shader, name);

        static bool LoadResourcesIndex(string dataDir)
        {
            string indexPath = Path.Combine(dataDir, "unbound", "resources.json");
            if (!File.Exists(indexPath))
                return false;

            bool appliedProjectSettings = false;
            try
            {
                string json = File.ReadAllText(indexPath);
                using var doc = JsonDocument.Parse(json);
                var root = doc.RootElement;

                if (root.TryGetProperty("scenes", out var scenesArr) && scenesArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in scenesArr.EnumerateArray())
                    {
                        var scene = new PackedSceneEntry
                        {
                            Name = el.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "",
                            Path = el.TryGetProperty("path", out var p) ? (p.GetString() ?? "").Replace('\\', '/') : "",
                            Guid = el.TryGetProperty("guid", out var g) ? g.GetString() ?? "" : "",
                            BuildIndex = el.TryGetProperty("build_index", out var bi) && bi.TryGetInt32(out var biv) ? biv : s_Scenes.Count,
                            DocPath = el.TryGetProperty("doc_path", out var d) ? d.GetString() ?? "" : "",
                        };
                        if (!string.IsNullOrEmpty(scene.DocPath))
                            s_Scenes.Add(scene);
                    }
                }
                if (root.TryGetProperty("preloaded_assets", out var preArr) && preArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in preArr.EnumerateArray())
                    {
                        string guid = el.TryGetProperty("guid", out var g) ? g.GetString() ?? "" : "";
                        long fileId = el.TryGetProperty("file_id", out var f) && f.TryGetInt64(out var fv) ? fv : 0;
                        if (!string.IsNullOrEmpty(guid) && fileId != 0)
                            s_PreloadedAssets.Add((guid, fileId));
                    }
                }
                if (root.TryGetProperty("shader_guids", out var shaderGuidObj) && shaderGuidObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in shaderGuidObj.EnumerateObject())
                        PackedShaderRegistry.AddShaderGuid(prop.Name, prop.Value.GetString() ?? "");
                }
                if (root.TryGetProperty("shader_headers", out var shaderHdrObj) && shaderHdrObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in shaderHdrObj.EnumerateObject())
                        PackedShaderRegistry.AddShaderHeader(prop.Name, prop.Value.GetString() ?? "");
                    PackedShaderRegistry.EnablePackedSourceLookup();
                }
                if (root.TryGetProperty("project_settings", out var psObj) && psObj.ValueKind == JsonValueKind.Object)
                {
                    ApplyPackedProjectSettings(psObj);
                    appliedProjectSettings = true;
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed loading resources index: {e.Message}");
            }
            return appliedProjectSettings;
        }

        static void ApplyPackedProjectSettings(JsonElement ps)
        {
            if (ps.TryGetProperty("tags", out var tagsEl) && tagsEl.ValueKind == JsonValueKind.Array)
            {
                var tags = new List<string>();
                foreach (var t in tagsEl.EnumerateArray())
                    if (t.ValueKind == JsonValueKind.String) tags.Add(t.GetString() ?? "");
                if (tags.Count > 0) TagManager.SetProjectTags(tags);
            }
            if (ps.TryGetProperty("layers", out var layersEl) && layersEl.ValueKind == JsonValueKind.Array)
            {
                var layers = new List<string>();
                foreach (var l in layersEl.EnumerateArray())
                    if (l.ValueKind == JsonValueKind.String) layers.Add(l.GetString() ?? "");
                if (layers.Count > 0) TagManager.SetProjectLayers(layers);
            }
            if (ps.TryGetProperty("sorting_layers", out var slEl) && slEl.ValueKind == JsonValueKind.Array)
            {
                int added = 0;
                foreach (var sl in slEl.EnumerateArray())
                {
                    if (sl.ValueKind != JsonValueKind.Object) continue;
                    if (added == 0) SortingLayer.s_Layers.Clear();
                    string slName = sl.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
                    int slId = sl.TryGetProperty("id", out var id) && id.TryGetInt32(out var iv) ? iv : 0;
                    bool slLocked = sl.TryGetProperty("locked", out var lk) && lk.ValueKind == JsonValueKind.True;
                    SortingLayer.AddProjectLayer(slName, slId, slLocked);
                    added++;
                }
            }
            if (ps.TryGetProperty("fixed_delta_time", out var fdt) && fdt.TryGetSingle(out var fdtv) && fdtv > 0f)
                Time.SetFixedDeltaTime(fdtv);
            if (ps.TryGetProperty("maximum_delta_time", out var mdt) && mdt.TryGetSingle(out var mdtv) && mdtv > 0f)
                Time.s_MaximumDeltaTime = mdtv;
            if (ps.TryGetProperty("time_scale", out var ts) && ts.TryGetSingle(out var tsv) && tsv >= 0f)
                Time.s_TimeScale = tsv;
            if (ps.TryGetProperty("color_space", out var cs) && cs.TryGetInt32(out var csv))
                QualitySettings.s_ColorSpace = csv == 1 ? ColorSpace.Linear : ColorSpace.Gamma;
            StandaloneHostRuntime.SyncActiveColorSpace();
            if (ps.TryGetProperty("transparency_sort_mode", out var tsm) && tsm.TryGetInt32(out var tsmv))
                UnityEngine.Rendering.GraphicsSettings.transparencySortMode = (TransparencySortMode)tsmv;
            if (ps.TryGetProperty("transparency_sort_axis", out var tsa) && tsa.ValueKind == JsonValueKind.Array && tsa.GetArrayLength() == 3)
            {
                UnityEngine.Rendering.GraphicsSettings.transparencySortAxis = new Vector3(
                    tsa[0].GetSingle(), tsa[1].GetSingle(), tsa[2].GetSingle());
            }
            if (ps.TryGetProperty("tier_use_hdr", out var tuh) && tuh.ValueKind == JsonValueKind.Array && tuh.GetArrayLength() == 3)
            {
                UnityEngine.Rendering.GraphicsSettings.SetActivePlatformTierHDR(
                    tuh[0].GetBoolean(), tuh[1].GetBoolean(), tuh[2].GetBoolean());
            }
            else
            {
                UnityEngine.Rendering.GraphicsSettings.SetActivePlatformTierHDR(false, false, false);
            }
            if (ps.TryGetProperty("input_axes", out var axesEl) && axesEl.ValueKind == JsonValueKind.Array)
            {
                var axes = new List<Input.InputAxis>();
                foreach (var a in axesEl.EnumerateArray())
                {
                    if (a.ValueKind != JsonValueKind.Object) continue;
                    string name = a.TryGetProperty("name", out var nEl) && nEl.ValueKind == JsonValueKind.String ? nEl.GetString() ?? "" : "";
                    if (string.IsNullOrEmpty(name)) continue;
                    axes.Add(new Input.InputAxis
                    {
                        Name = name,
                        Negative = a.TryGetProperty("negative", out var neg) && neg.ValueKind == JsonValueKind.String ? neg.GetString() ?? "" : "",
                        Positive = a.TryGetProperty("positive", out var pos) && pos.ValueKind == JsonValueKind.String ? pos.GetString() ?? "" : "",
                        AltNegative = a.TryGetProperty("alt_negative", out var aneg) && aneg.ValueKind == JsonValueKind.String ? aneg.GetString() ?? "" : "",
                        AltPositive = a.TryGetProperty("alt_positive", out var apos) && apos.ValueKind == JsonValueKind.String ? apos.GetString() ?? "" : "",
                        Gravity = a.TryGetProperty("gravity", out var g) && g.TryGetSingle(out var gv) ? gv : 0f,
                        Dead = a.TryGetProperty("dead", out var d) && d.TryGetSingle(out var dv) ? dv : 0f,
                        Sensitivity = a.TryGetProperty("sensitivity", out var s) && s.TryGetSingle(out var sv) ? sv : 0f,
                        Snap = a.TryGetProperty("snap", out var sn) && sn.ValueKind == JsonValueKind.True,
                        Invert = a.TryGetProperty("invert", out var inv) && inv.ValueKind == JsonValueKind.True,
                        Type = a.TryGetProperty("kind", out var k) && k.TryGetInt32(out var kv) ? kv : 0,
                        Axis = a.TryGetProperty("axis", out var ax) && ax.TryGetInt32(out var axv) ? axv : 0,
                        JoyNum = a.TryGetProperty("joy_num", out var jn) && jn.TryGetInt32(out var jnv) ? jnv : 0,
                    });
                }
                if (axes.Count > 0)
                    Input.ConfigureAxes(axes);
            }
        }

        internal static void PreloadPlayerAssets()
        {
            PreloadedAssets.Refs.Clear();
            PreloadedAssets.ClearCache();
            s_PreloadedObjects.Clear();
            for (int i = 0; i < s_PreloadedAssets.Count; i++)
            {
                var (guid, fileId) = s_PreloadedAssets[i];
                PreloadedAssets.Refs.Add((guid, fileId));
                try
                {
                    var obj = AssetDatabaseRuntime.Load(guid, fileId, typeof(Object));
                    if (obj != null)
                        s_PreloadedObjects.Add(obj);
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound iOS: failed preloading asset {guid}:{fileId}: {e.Message}");
                }
            }
            PreloadedAssets.Loaded = s_PreloadedObjects.ToArray();
        }

        static LoadedFile ImportPackedText(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            long size = !string.IsNullOrEmpty(info.File) && File.Exists(info.File)
                ? new FileInfo(info.File).Length
                : 0;
            TextAsset asset;
            using (ObjectRegistry.AsAssets())
            {
                asset = !string.IsNullOrEmpty(info.File) && File.Exists(info.File)
                    ? new TextAsset(info.File, name, size)
                    : new TextAsset("") { name = name };
                asset.IsPersistentAsset = true;
                asset.hideFlags = HideFlags.NotEditable;
            }
            var file = new LoadedFile { MainObject = asset };
            file.Objects[4900000] = asset;
            return file;
        }

        static LoadedFile ImportPackedAudio(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            if (!Native.HasAudio)
                throw new InvalidOperationException(
                    $"Unbound iOS: cannot import AudioClip '{info.Path}' (guid={info.Guid}): native audio backend is unavailable.");
            if (string.IsNullOrEmpty(info.Guid))
                throw new InvalidOperationException(
                    $"Unbound iOS: cannot import AudioClip '{info.Path}': missing asset GUID.");
            var clip = AudioClip.FromImport(info.Guid, name);
            var file = new LoadedFile { MainObject = clip };
            file.Objects[AudioClipImporter.AudioClipFileId] = clip;
            return file;
        }
    }
}
