using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.IosHost
{
    internal sealed class PackedResourceEntry
    {
        public string ResourcePath;
        public string Guid;
        public string AssetPath;
        public string Kind;
    }

    internal sealed class PackedAssetEntry
    {
        public string Guid;
        public string Path;
        public string Kind;
        public long MainFileId;
        public string DocPath;
        public string RawPath;
    }

    internal sealed class PackedSceneEntry
    {
        public string Name;
        public string Path;
        public string Guid;
        public int BuildIndex;
        public string DocPath;
    }

    /// <summary>
    /// Offline `Resources.Load*`, `AssetDatabaseRuntime`, `YBinary` `.udoc` document, and scene
    /// loader for `Unbound.IosHost`. Serves host-packed prefabs, ScriptableObjects, TextAssets,
    /// Textures, Sprites, Fonts, AudioClips, and build scenes from `Data/unbound/` without
    /// requiring a desktop native bridge connection.
    /// </summary>
    internal static unsafe class IosResourceLoader
    {
        static string s_DataDir = "";

        [DllImport("__Internal")]
        static extern int unbound_ios_native_call(
            byte* methodUtf8,
            int methodLen,
            byte* requestUtf8,
            int requestLen,
            byte** outPtr,
            int* outLen);

        [DllImport("__Internal")]
        static extern int unbound_ios_bundle_load_documents(
            byte* keyUtf8,
            int keyLen,
            byte** outPtr,
            int* outLen);

        [DllImport("__Internal")]
        static extern void unbound_ios_free_rust_buffer(byte* ptr, int len);
        static readonly List<PackedResourceEntry> s_Resources = new();
        static readonly Dictionary<string, PackedAssetEntry> s_AssetsByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedSceneEntry> s_ScenesByPath = new(StringComparer.OrdinalIgnoreCase);
        static readonly List<PackedSceneEntry> s_Scenes = new();
        static readonly List<(string Guid, long FileId)> s_PreloadedAssets = new();
        static readonly List<Object> s_PreloadedObjects = new();
        static readonly HashSet<string> s_ProjectShaderNames = new(StringComparer.Ordinal);
        static readonly Dictionary<string, string> s_ShaderNameByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, string> s_ShaderHeaders = new(StringComparer.Ordinal);
        static readonly Dictionary<string, Shader> s_ProjectShaders = new(StringComparer.Ordinal);
        static Texture2D s_BuiltinWhiteTex;
        static Texture2D s_BuiltinParticleTex;
        static Sprite s_BuiltinUiSprite;
        static Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> s_ScriptMap = new(StringComparer.OrdinalIgnoreCase);
        static Dictionary<string, string> s_PluginDllByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, Dictionary<long, Type>> s_PluginScriptCache = new(StringComparer.OrdinalIgnoreCase);

        internal static IReadOnlyList<PackedSceneEntry> Scenes => s_Scenes;

        internal static void Initialize(
            string dataDir,
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap,
            Dictionary<string, string> pluginDllByGuid)
        {
            s_DataDir = dataDir ?? "";
            s_Resources.Clear();
            s_AssetsByGuid.Clear();
            s_ScenesByPath.Clear();
            s_Scenes.Clear();
            s_PreloadedAssets.Clear();
            s_PreloadedObjects.Clear();
            s_ProjectShaderNames.Clear();
            s_ShaderNameByGuid.Clear();
            s_ShaderHeaders.Clear();
            s_ProjectShaders.Clear();
            s_BuiltinMaterials.Clear();
            s_BuiltinWhiteTex = null;
            s_BuiltinParticleTex = null;
            s_BuiltinUiSprite = null;
            s_PluginScriptCache.Clear();
            s_ScriptMap = scriptMap ?? new Dictionary<string, (string, string, int)>(StringComparer.OrdinalIgnoreCase);
            s_PluginDllByGuid = pluginDllByGuid ?? new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

            LoadResourcesIndex(s_DataDir);

            // Install offline overrides so Resources.Load*, ObjectGraphBuilder, and SceneManager
            // never attempt to invoke the desktop native bridge.
            Resources.PackedFinder = FindPackedResources;
            AssetDatabaseRuntime.InfoOverride = LookupAssetInfo;
            Native.CallOverride = HandleIosNativeCall;
            Native.DocumentLoaderOverride = LoadPackedDocuments;
            GameDomain.ResolveScriptOverride = ResolvePackedScript;

            AssetImporters.EnsureRegistered();
            AssetDatabaseRuntime.Importers["texture"] = ImportPackedTexture;
            AssetDatabaseRuntime.Importers["text"] = ImportPackedText;
            AssetDatabaseRuntime.Importers["font"] = ImportPackedFont;
            AssetDatabaseRuntime.Importers["audio"] = ImportPackedAudio;
            AssetDatabaseRuntime.Importers["model"] = ImportPackedModel;
            AssetDatabaseRuntime.Importers["shader"] = ImportPackedShader;

            // Seed standard Unity built-in extra shader IDs (`0000000000000000f000000000000000`).
            static void SeedExtraShader(long fid, string shName)
            {
                BuiltinShaders.ExtraNames[fid] = shName;
                BuiltinObjects.ExtraClasses[fid] = 48;
            }
            SeedExtraShader(46, "Standard");
            SeedExtraShader(103, "Skybox/Cubemap");
            SeedExtraShader(104, "Skybox/6 Sided");
            SeedExtraShader(105, "Skybox/Panoramic");
            SeedExtraShader(106, "Skybox/Procedural");
            SeedExtraShader(200, "Particles/Standard Unlit");
            SeedExtraShader(201, "Particles/Standard Surface");
            SeedExtraShader(10750, "Unlit/Texture");
            SeedExtraShader(10751, "Unlit/Transparent");
            SeedExtraShader(10752, "Unlit/Transparent Cutout");
            SeedExtraShader(10753, "Sprites/Default");
            SeedExtraShader(10755, "Sprites/Mask");
            SeedExtraShader(10770, "UI/Default");
            SeedExtraShader(10771, "UI/DefaultETC1");
            SeedExtraShader(10782, "UI/Default Font");

            // Seed standard Unity built-in resource paths and IDs for Resources.GetBuiltinResource<T>().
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

            // Provide offline built-in textures, sprites, materials (`Sprites-Default`,
            // `Default-Particle`, `Default-Line`, `UI-Default`, etc.) and project shader lookup
            // without requiring a desktop Editor host.
            BuiltinSpriteData.TextureOverride = ResolveBuiltinTexture;
            BuiltinSpriteData.SpriteOverride = ResolveBuiltinSprite;
            BuiltinSpriteData.MaterialOverride = ResolveBuiltinMaterial;
            ProjectShaders.FindOverride = ResolveProjectShader;

            // Seed standard Unity default InputManager axes so uGUI StandaloneInputModule does not
            // throw on `Submit`/`Cancel`/`Horizontal`/`Vertical` when InputManager.asset is absent.
            Input.ConfigureAxes(new[]
            {
                new Input.InputAxis { Name = "Horizontal", Negative = "left", Positive = "right", AltNegative = "a", AltPositive = "d", Gravity = 3f, Dead = 0.001f, Sensitivity = 3f, Snap = true, Type = 0 },
                new Input.InputAxis { Name = "Vertical", Negative = "down", Positive = "up", AltNegative = "s", AltPositive = "w", Gravity = 3f, Dead = 0.001f, Sensitivity = 3f, Snap = true, Type = 0 },
                new Input.InputAxis { Name = "Fire1", Positive = "left ctrl", AltPositive = "mouse 0", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
                new Input.InputAxis { Name = "Fire2", Positive = "left alt", AltPositive = "mouse 1", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
                new Input.InputAxis { Name = "Fire3", Positive = "left shift", AltPositive = "mouse 2", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
                new Input.InputAxis { Name = "Jump", Positive = "space", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
                new Input.InputAxis { Name = "Mouse X", Sensitivity = 0.1f, Type = 1, Axis = 0 },
                new Input.InputAxis { Name = "Mouse Y", Sensitivity = 0.1f, Type = 1, Axis = 1 },
                new Input.InputAxis { Name = "Mouse ScrollWheel", Sensitivity = 0.1f, Type = 1, Axis = 2 },
                new Input.InputAxis { Name = "Submit", Positive = "return", AltPositive = "joystick button 0", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
                new Input.InputAxis { Name = "Cancel", Positive = "escape", AltPositive = "joystick button 1", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            });

            // Ensure ProjectInfo.Features enables legacy UnityEngine.UI GUID remapping.
            ProjectInfo.Features.Add("ImplicitUguiReferences");
        }

        static Shader ResolveProjectShader(string name)
        {
            if (string.IsNullOrEmpty(name)) return null;
            if (s_ProjectShaders.TryGetValue(name, out var cached) && cached != null)
                return cached;
            bool known = s_ProjectShaderNames.Contains(name)
                || name.StartsWith("UI/", StringComparison.Ordinal)
                || name.StartsWith("TextMeshPro/", StringComparison.Ordinal)
                || name.StartsWith("Spine/", StringComparison.Ordinal)
                || name.StartsWith("Particles/", StringComparison.Ordinal)
                || name.StartsWith("Sprites/", StringComparison.Ordinal)
                || name.StartsWith("Hidden/", StringComparison.Ordinal)
                || name.StartsWith("Unlit/", StringComparison.Ordinal)
                || name.StartsWith("Mobile/", StringComparison.Ordinal)
                || name.StartsWith("Legacy Shaders/", StringComparison.Ordinal)
                || name.StartsWith("Custom/", StringComparison.Ordinal)
                || name.StartsWith("CustomShaders/", StringComparison.Ordinal)
                || name == "Standard";
            if (!known) return null;
            var shader = Shader.Create(name, BuiltinShaders.DefaultQueue(name));
            ApplyShaderHeaderState(shader, name);
            shader.IsPersistentAsset = true;
            s_ProjectShaders[name] = shader;
            return shader;
        }

        internal static void ApplyShaderHeaderState(Shader shader, string name)
        {
            if (shader == null || string.IsNullOrEmpty(name)) return;
            if (s_ShaderHeaders.TryGetValue(name, out var header) && !string.IsNullOrEmpty(header))
            {
                int q = ShaderLab.Queue(header);
                if (q > 0) shader.m_RenderQueue = q;
                shader.m_PassState = ShaderLab.ParsePassState(header);
            }
        }

        static Texture2D GetBuiltinWhiteTexture(string name)
        {
            if (s_BuiltinWhiteTex != null) return s_BuiltinWhiteTex;
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false)
            {
                name = string.IsNullOrEmpty(name) ? "UnityWhite" : name,
                IsPersistentAsset = true,
            };
            var px = new Color32[16];
            for (int i = 0; i < px.Length; i++) px[i] = new Color32(255, 255, 255, 255);
            tex.SetPixels32(px);
            tex.Apply(false, false);
            s_BuiltinWhiteTex = tex;
            return tex;
        }

        static Texture2D GetBuiltinParticleTexture()
        {
            if (s_BuiltinParticleTex != null) return s_BuiltinParticleTex;
            const int size = 64;
            var tex = new Texture2D(size, size, TextureFormat.RGBA32, false)
            {
                name = "Default-Particle",
                wrapMode = TextureWrapMode.Clamp,
                filterMode = FilterMode.Bilinear,
                IsPersistentAsset = true,
            };
            var pixels = new Color32[size * size];
            float half = (size - 1) * 0.5f;
            float invHalf = 1f / half;
            for (int y = 0; y < size; y++)
            {
                float dy = (y - half) * invHalf;
                for (int x = 0; x < size; x++)
                {
                    float dx = (x - half) * invHalf;
                    float r = Mathf.Sqrt(dx * dx + dy * dy);
                    float t = Mathf.Clamp01(1f - r);
                    float a = t * t * (3f - 2f * t);
                    pixels[y * size + x] = new Color32(255, 255, 255, (byte)Mathf.RoundToInt(a * 255f));
                }
            }
            tex.SetPixels32(pixels);
            tex.Apply(false, false);
            s_BuiltinParticleTex = tex;
            return tex;
        }

        static Texture2D ResolveBuiltinTexture(string guid, long fileId, string name)
        {
            if (name == "Default-Particle" || name == "Default-ParticleSystem")
                return GetBuiltinParticleTexture();
            return GetBuiltinWhiteTexture(name);
        }

        static Sprite ResolveBuiltinSprite(string guid, long fileId, string name)
        {
            if (s_BuiltinUiSprite != null) return s_BuiltinUiSprite;
            var tex = GetBuiltinWhiteTexture("UISprite");
            var sp = Sprite.FromImport(
                tex,
                string.IsNullOrEmpty(name) ? "UISprite" : name,
                new Rect(0f, 0f, tex.width, tex.height),
                new Vector2(0.5f, 0.5f),
                Vector4.zero,
                100f,
                0,
                null,
                null,
                null,
                null,
                null);
            sp.IsPersistentAsset = true;
            s_BuiltinUiSprite = sp;
            return sp;
        }

        static readonly Dictionary<(string Guid, long FileId), Material> s_BuiltinMaterials = new();

        static Material ResolveBuiltinMaterial(string guid, long fileId, string name)
        {
            var key = (guid ?? "", fileId);
            if (s_BuiltinMaterials.TryGetValue(key, out var cached) && cached != null)
                return cached;
            bool isDefaultParticle = name == "Default-Particle" || name == "Default-ParticleSystem";
            string shaderName = name switch
            {
                "Sprites-Default" or "Default-Line" => "Sprites/Default",
                "Sprites-Mask" => "Sprites/Mask",
                "Default-Particle" or "Default-ParticleSystem" => "Mobile/Particles/Alpha Blended",
                "Default-Diffuse" => "Legacy Shaders/Diffuse",
                "Default-UI-Material" or "UI-Default" => "UI/Default",
                _ => fileId == 10754 ? "Sprites/Default" : "Standard",
            };
            var shader = Shader.Find(shaderName)
                ?? (isDefaultParticle ? Shader.Find("Particles/Standard Unlit") ?? Shader.Find("Sprites/Default") : null)
                ?? Shader.Find("Sprites/Default")
                ?? Shader.Find("Standard");
            var mat = shader != null ? new Material(shader) : new Material();
            mat.name = string.IsNullOrEmpty(name) ? $"Builtin-{fileId}" : name;
            mat.SetColor("_Color", Color.white);
            if (isDefaultParticle)
                mat.mainTexture = GetBuiltinParticleTexture();
            mat.IsPersistentAsset = true;
            s_BuiltinMaterials[key] = mat;
            return mat;
        }

        static void LoadResourcesIndex(string dataDir)
        {
            string indexPath = Path.Combine(dataDir, "unbound", "resources.json");
            if (!File.Exists(indexPath))
                return;

            try
            {
                string json = File.ReadAllText(indexPath);
                using var doc = JsonDocument.Parse(json);
                var root = doc.RootElement;

                if (root.TryGetProperty("resources", out var resArr) && resArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in resArr.EnumerateArray())
                    {
                        string resPath = el.TryGetProperty("resource_path", out var rp) ? rp.GetString() ?? "" : "";
                        string guid = el.TryGetProperty("guid", out var g) ? g.GetString() ?? "" : "";
                        string assetPath = el.TryGetProperty("asset_path", out var ap) ? ap.GetString() ?? "" : "";
                        string kind = el.TryGetProperty("kind", out var k) ? k.GetString() ?? "" : "";
                        if (!string.IsNullOrEmpty(resPath) && !string.IsNullOrEmpty(guid))
                        {
                            s_Resources.Add(new PackedResourceEntry
                            {
                                ResourcePath = resPath.Replace('\\', '/').Trim('/'),
                                Guid = guid,
                                AssetPath = assetPath,
                                Kind = kind,
                            });
                        }
                    }
                }

                if (root.TryGetProperty("assets", out var assetsObj) && assetsObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in assetsObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        var entry = new PackedAssetEntry
                        {
                            Guid = prop.Name,
                            Path = v.TryGetProperty("path", out var p) ? p.GetString() ?? "" : "",
                            Kind = v.TryGetProperty("kind", out var k) ? k.GetString() ?? "" : "",
                            MainFileId = v.TryGetProperty("main_file_id", out var m) && m.TryGetInt64(out var mv) ? mv : 0,
                            DocPath = v.TryGetProperty("doc_path", out var d) ? d.GetString() ?? "" : "",
                            RawPath = v.TryGetProperty("raw_path", out var r) ? r.GetString() ?? "" : "",
                        };
                        s_AssetsByGuid[entry.Guid] = entry;
                    }
                }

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
                        {
                            s_Scenes.Add(scene);
                            if (!string.IsNullOrEmpty(scene.Path))
                                s_ScenesByPath[scene.Path] = scene;
                            if (!string.IsNullOrEmpty(scene.Guid))
                                s_ScenesByPath[scene.Guid] = scene;
                        }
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
                if (root.TryGetProperty("shader_names", out var shaderArr) && shaderArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in shaderArr.EnumerateArray())
                    {
                        string sn = el.GetString() ?? "";
                        if (!string.IsNullOrEmpty(sn))
                            s_ProjectShaderNames.Add(sn);
                    }
                }
                if (root.TryGetProperty("shader_guids", out var shaderGuidObj) && shaderGuidObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in shaderGuidObj.EnumerateObject())
                    {
                        string sn = prop.Value.GetString() ?? "";
                        if (!string.IsNullOrEmpty(prop.Name) && !string.IsNullOrEmpty(sn))
                        {
                            s_ShaderNameByGuid[prop.Name] = sn;
                            s_ProjectShaderNames.Add(sn);
                        }
                    }
                }
                if (root.TryGetProperty("shader_headers", out var shaderHdrObj) && shaderHdrObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in shaderHdrObj.EnumerateObject())
                    {
                        string hdr = prop.Value.GetString() ?? "";
                        if (!string.IsNullOrEmpty(prop.Name) && !string.IsNullOrEmpty(hdr))
                        {
                            s_ShaderHeaders[prop.Name] = hdr;
                            s_ProjectShaderNames.Add(prop.Name);
                            var existing = Shader.Find(prop.Name);
                            if (existing != null)
                                ApplyShaderHeaderState(existing, prop.Name);
                        }
                    }
                }
                if (root.TryGetProperty("project_settings", out var psObj) && psObj.ValueKind == JsonValueKind.Object)
                {
                    ApplyPackedProjectSettings(psObj);
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed loading resources index: {e.Message}");
            }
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
            if (ps.TryGetProperty("transparency_sort_mode", out var tsm) && tsm.TryGetInt32(out var tsmv))
                UnityEngine.Rendering.GraphicsSettings.transparencySortMode = (TransparencySortMode)tsmv;
            if (ps.TryGetProperty("transparency_sort_axis", out var tsa) && tsa.ValueKind == JsonValueKind.Array && tsa.GetArrayLength() == 3)
            {
                UnityEngine.Rendering.GraphicsSettings.transparencySortAxis = new Vector3(
                    tsa[0].GetSingle(), tsa[1].GetSingle(), tsa[2].GetSingle());
            }
        }

        internal static void PreloadPlayerAssets()
        {
            UnityEditor.PlayerSettings.s_PreloadedRefs.Clear();
            UnityEditor.PlayerSettings.ClearPreloadedCache();
            s_PreloadedObjects.Clear();
            for (int i = 0; i < s_PreloadedAssets.Count; i++)
            {
                var (guid, fileId) = s_PreloadedAssets[i];
                UnityEditor.PlayerSettings.s_PreloadedRefs.Add((guid, fileId));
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
        }

        static List<(string Guid, string Path)> FindPackedResources(string path, bool folder)
        {
            var results = new List<(string Guid, string Path)>();
            string query = (path ?? "").Replace('\\', '/').Trim('/');
            string prefix = string.IsNullOrEmpty(query) ? "" : query + "/";

            for (int i = 0; i < s_Resources.Count; i++)
            {
                var r = s_Resources[i];
                if (!folder)
                {
                    if (string.Equals(r.ResourcePath, query, StringComparison.OrdinalIgnoreCase))
                        results.Add((r.Guid, r.AssetPath));
                }
                else
                {
                    if (string.IsNullOrEmpty(query)
                        || string.Equals(r.ResourcePath, query, StringComparison.OrdinalIgnoreCase)
                        || r.ResourcePath.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                    {
                        results.Add((r.Guid, r.AssetPath));
                    }
                }
            }
            return results;
        }

        static AssetDatabaseRuntime.AssetInfo LookupAssetInfo(string guid)
        {
            if (string.IsNullOrEmpty(guid))
                throw new InvalidOperationException("empty asset guid");

            if (s_ShaderNameByGuid.TryGetValue(guid, out var directShaderName))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = directShaderName,
                    File = "",
                    Kind = "shader",
                    MainFileId = 4800000,
                };
            }

            if (s_AssetsByGuid.TryGetValue(guid, out var entry))
            {
                string fileOnDisk = "";
                if (!string.IsNullOrEmpty(entry.RawPath))
                    fileOnDisk = ResolveUnboundFile(entry.RawPath);
                else if (!string.IsNullOrEmpty(entry.DocPath))
                    fileOnDisk = ResolveUnboundFile(entry.DocPath);

                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = entry.Guid,
                    Path = entry.Path,
                    File = fileOnDisk,
                    Kind = entry.Kind,
                    MainFileId = entry.MainFileId,
                };
            }

            // Fallback for textures/materials/meshes known only in assets/index.json.
            if (IosRenderBridge.HasPackedTexture(guid))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = guid,
                    File = "",
                    Kind = "texture",
                };
            }
            if (IosRenderBridge.HasPackedMaterial(guid))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = guid,
                    File = "",
                    Kind = "material",
                };
            }
            if (IosRenderBridge.HasPackedMesh(guid))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = guid,
                    File = "",
                    Kind = "model",
                };
            }
            if (s_ShaderNameByGuid.TryGetValue(guid, out var shaderName))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = shaderName,
                    File = "",
                    Kind = "shader",
                    MainFileId = 4800000,
                };
            }

            throw new InvalidOperationException($"packed asset '{guid}' not found");
        }

        internal static string HandleIosNativeCall(string method, string request)
        {
            if (method != "bundle-open" && method != "bundle-close" && method != "bundle-cache-form"
                && method != "audio-settings" && method != "audio-load-clip" && method != "audio-unload-clip"
                && method != "audio-reset")
                return null;

            byte[] mBytes = Encoding.UTF8.GetBytes(method);
            byte[] rBytes = Encoding.UTF8.GetBytes(request ?? "");
            byte* outPtr = null;
            int outLen = 0;
            int rc;
            fixed (byte* mp = mBytes)
            fixed (byte* rp = rBytes)
            {
                rc = unbound_ios_native_call(mp, mBytes.Length, rp, rBytes.Length, &outPtr, &outLen);
            }
            try
            {
                string text = (outPtr != null && outLen > 0)
                    ? Encoding.UTF8.GetString(outPtr, outLen)
                    : "";
                if (rc != 0)
                    throw new InvalidOperationException($"native `{method}` failed: {text}");
                return text;
            }
            finally
            {
                if (outPtr != null && outLen > 0)
                    unbound_ios_free_rust_buffer(outPtr, outLen);
            }
        }

        internal static List<YDocument> LoadPackedDocuments(string pathOrGuid)
        {
            if (string.IsNullOrEmpty(pathOrGuid)) return null;
            string key = pathOrGuid;
            if (key.StartsWith("bundle:", StringComparison.Ordinal))
                return LoadBundleDocuments(key);
            if (key.StartsWith("raw:", StringComparison.Ordinal))
                key = key.Substring(4);

            string docRel = null;
            if (s_AssetsByGuid.TryGetValue(key, out var asset) && !string.IsNullOrEmpty(asset.DocPath))
            {
                docRel = asset.DocPath;
            }
            else if (s_ScenesByPath.TryGetValue(key.Replace('\\', '/'), out var scene) && !string.IsNullOrEmpty(scene.DocPath))
            {
                docRel = scene.DocPath;
            }
            else if (key.EndsWith(".udoc", StringComparison.OrdinalIgnoreCase))
            {
                docRel = key;
            }

            if (string.IsNullOrEmpty(docRel))
                return null;

            string fullPath = ResolveUnboundFile(docRel);
            if (!File.Exists(fullPath))
                return null;

            byte[] bytes = File.ReadAllBytes(fullPath);
            if (bytes.Length == 0) return new List<YDocument>();
            fixed (byte* ptr = bytes)
                return YBinary.DecodeDocuments(ptr, bytes.Length);
        }

        static List<YDocument> LoadBundleDocuments(string bundleKey)
        {
            byte[] kBytes = Encoding.UTF8.GetBytes(bundleKey);
            byte* outPtr = null;
            int outLen = 0;
            int rc;
            fixed (byte* kp = kBytes)
            {
                rc = unbound_ios_bundle_load_documents(kp, kBytes.Length, &outPtr, &outLen);
            }
            try
            {
                if (rc != 0)
                {
                    string err = (outPtr != null && outLen > 0)
                        ? Encoding.UTF8.GetString(outPtr, outLen)
                        : "unknown bundle error";
                    throw new InvalidOperationException($"loading {bundleKey}: {err}");
                }
                if (outPtr == null || outLen <= 0)
                    return new List<YDocument>();
                return YBinary.DecodeDocuments(outPtr, outLen);
            }
            finally
            {
                if (outPtr != null && outLen > 0)
                    unbound_ios_free_rust_buffer(outPtr, outLen);
            }
        }

        static Type ResolvePackedScript(string guid, long fileId)
        {
            if (string.IsNullOrEmpty(guid)) return null;

            if (s_ScriptMap.TryGetValue(guid, out var meta))
            {
                var t = IosScriptRegistry.Resolve(guid, meta.FullName, meta.Assembly);
                if (t != null)
                {
                    if (meta.ExecutionOrder != 0)
                        ScriptMessages.SetExecutionOrder(t, meta.ExecutionOrder);
                    return t;
                }
            }

            var direct = IosScriptRegistry.Resolve(guid, "", "");
            if (direct != null) return direct;

            // Resolve precompiled plugin DLL script references (`{fileID: md4_hash, guid: dll_guid}`).
            if (fileId != 0 && fileId != 11500000 && s_PluginDllByGuid.TryGetValue(guid, out var pluginAsmName))
            {
                var table = GetOrBuildPluginScriptTable(pluginAsmName);
                if (table.TryGetValue(fileId, out var pluginType))
                    return pluginType;
            }

            return null;
        }

        static Dictionary<long, Type> GetOrBuildPluginScriptTable(string assemblyName)
        {
            if (s_PluginScriptCache.TryGetValue(assemblyName, out var existing))
                return existing;

            var map = new Dictionary<long, Type>();
            try
            {
                var asm = GameDomain.Find(assemblyName) ?? Assembly.Load(assemblyName);
                if (asm != null)
                {
                    GameDomain.RegisterStandaloneAssembly(asm);
                    Type[] types;
                    try { types = asm.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = Array.FindAll(e.Types, t => t != null); }
                    foreach (var t in types)
                    {
                        if (t == null || t.IsAbstract || t.IsGenericTypeDefinition) continue;
                        if (!typeof(MonoBehaviour).IsAssignableFrom(t) && !typeof(ScriptableObject).IsAssignableFrom(t))
                            continue;
                        long fid = GameDomain.PluginScriptFileId(t);
                        map.TryAdd(fid, t);
                    }
                }
            }
            catch
            {
                // Assembly may have been trimmed if unused.
            }
            s_PluginScriptCache[assemblyName] = map;
            return map;
        }

        static LoadedFile ImportPackedTexture(AssetDatabaseRuntime.AssetInfo info)
        {
            var tex = IosRenderBridge.ResolveTexture(info.Guid);
            if (tex == null) return null;
            tex.IsPersistentAsset = true;
            var file = new LoadedFile { MainObject = tex };
            file.Objects[2800000] = tex;
            if (IosRenderBridge.IsPackedCubemap(info.Guid))
            {
                var cube = IosRenderBridge.ResolveCubemap(info.Guid);
                if (cube != null)
                {
                    cube.IsPersistentAsset = true;
                    file.MainObject = cube;
                    file.Objects[8900000] = cube;
                }
            }
            foreach (var (spriteFileId, sprite) in IosRenderBridge.ResolveAllSpritesForTexture(info.Guid))
            {
                if (sprite == null) continue;
                sprite.IsPersistentAsset = true;
                file.Objects[spriteFileId] = sprite;
            }
            return file;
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

        static LoadedFile ImportPackedFont(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            Font font;
            using (ObjectRegistry.AsAssets())
            {
                font = new Font(name);
                font.IsPersistentAsset = true;
            }
            var file = new LoadedFile { MainObject = font };
            file.Objects[12800000] = font;
            return file;
        }

        static LoadedFile ImportPackedAudio(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            AudioClip clip = null;
            if (Native.HasAudio && !string.IsNullOrEmpty(info.Guid))
            {
                try
                {
                    clip = AudioClip.FromImport(info.Guid, name);
                }
                catch
                {
                    clip = null;
                }
            }
            if (clip == null)
            {
                using (ObjectRegistry.AsAssets())
                {
                    clip = AudioClip.Create(name, 1, 1, 44100, stream: false);
                    clip.IsPersistentAsset = true;
                }
            }
            var file = new LoadedFile { MainObject = clip };
            file.Objects[8300000] = clip;
            return file;
        }

        static LoadedFile ImportPackedModel(AssetDatabaseRuntime.AssetInfo info)
        {
            var meshes = IosRenderBridge.ResolveAllMeshesForGuid(info.Guid);
            if (meshes.Count == 0) return null;
            var file = new LoadedFile { MainObject = meshes[0].Mesh };
            for (int i = 0; i < meshes.Count; i++)
            {
                var (fid, mesh) = meshes[i];
                if (mesh == null) continue;
                mesh.IsPersistentAsset = true;
                file.Objects[fid] = mesh;
            }
            if (!file.Objects.ContainsKey(4300000))
                file.Objects[4300000] = meshes[0].Mesh;
            return file;
        }

        static LoadedFile ImportPackedShader(AssetDatabaseRuntime.AssetInfo info)
        {
            string shaderName = !string.IsNullOrEmpty(info.Path) ? info.Path : info.Guid;
            if (s_ShaderNameByGuid.TryGetValue(info.Guid, out var mapped) && !string.IsNullOrEmpty(mapped))
                shaderName = mapped;
            var shader = ResolveProjectShader(shaderName) ?? Shader.Find(shaderName);
            if (shader == null)
            {
                shader = Shader.Create(shaderName, BuiltinShaders.DefaultQueue(shaderName));
                shader.IsPersistentAsset = true;
                s_ProjectShaders[shaderName] = shader;
            }
            var file = new LoadedFile { MainObject = shader };
            file.Objects[4800000] = shader;
            return file;
        }

        static string ResolveUnboundFile(string relPath)
        {
            string clean = (relPath ?? "").TrimStart('/');
            string underUnbound = Path.Combine(s_DataDir, "unbound", clean);
            if (File.Exists(underUnbound)) return underUnbound;
            return Path.Combine(s_DataDir, clean);
        }
    }
}
