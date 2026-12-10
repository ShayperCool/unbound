using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine;

namespace Unbound.IosHost
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct IosVertex
    {
        public float Px, Py, Pz;
        public float Nx, Ny, Nz;
        public float U, V;
        public float Cr, Cg, Cb, Ca;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct IosCameraData
    {
        public fixed float ViewProj[16];
        public float CamX, CamY, CamZ, CamW;
        public float ClearR, ClearG, ClearB, ClearA;
        public int ClearFlags;
        public int Pad0, Pad1, Pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct IosLightData
    {
        public float PosX, PosY, PosZ, Type;
        public float DirX, DirY, DirZ, Range;
        public float ColorR, ColorG, ColorB, SpotCos;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct IosDrawItem
    {
        public fixed float Model[16];
        public float BaseR, BaseG, BaseB, BaseA;
        public float EmisR, EmisG, EmisB, Metallic;
        public float StX, StY, StZ, StW;
        public uint MeshId;
        public uint TextureId;
        public uint ShaderKind;
        public uint Flags;
        public float Smoothness;
        public float AlphaCutoff;
        public int SortingOrder;
        public uint Pad;
    }

    internal sealed class PackedTextureInfo
    {
        public string Name;
        public string PackPath;
        public int Width;
        public int Height;
        public bool Srgb;
        public Texture2D ManagedTexture;
    }

    internal sealed class PackedMeshInfo
    {
        public string Name;
        public string PackPath;
        public Mesh ManagedMesh;
    }

    internal sealed class PackedMaterialInfo
    {
        public string Name;
        public string ShaderName;
        public string ShaderKind;
        public Color Color;
        public Color Emission;
        public float Metallic;
        public float Smoothness;
        public string MainTexGuid;
        public Vector4 MainTexSt;
        public bool AlphaBlend;
        public Material ManagedMaterial;
    }

    internal sealed class PackedSpriteInfo
    {
        public string Name;
        public string TextureGuid;
        public Rect Rect;
        public Vector2 Pivot;
        public float PixelsPerUnit;
        public Sprite ManagedSprite;
    }

    /// <summary>
    /// Bridges packed iOS assets (ASTC `.utex`, `.umesh`, `.mat`, sprites) and live UnityEngine
    /// scene components (`Camera`, `Light`, `MeshFilter`/`MeshRenderer`, `SpriteRenderer`) into
    /// `crates/unbound-ios` Metal rendering with zero per-frame allocations.
    /// </summary>
    internal static unsafe class IosRenderBridge
    {
        const uint ShaderKindLit3D = 0;
        const uint ShaderKindUnlit3D = 1;
        const uint ShaderKindSpriteTransparent = 2;
        const uint ShaderKindUiOverlay = 3;
        const uint DrawFlagDoubleSided = 1u << 0;
        const uint DrawFlagTmpSdf = 1u << 1;

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_upload_mesh(
            uint meshId,
            IosVertex* vertices,
            uint vertexCount,
            uint* indices,
            uint indexCount);

        [DllImport("__Internal")]
        static extern int unbound_ios_gfx_load_packed_mesh(uint meshId, byte* relPathUtf8);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_upload_texture_rgba(
            uint texId,
            uint width,
            uint height,
            int srgb,
            uint wrapMode,
            uint filterMode,
            byte* pixels,
            uint byteLen);

        [DllImport("__Internal")]
        static extern int unbound_ios_gfx_load_packed_texture(uint texId, byte* relPathUtf8);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_submit_frame(
            IosCameraData* camera,
            IosLightData* lights,
            uint lightCount,
            float* ambientRgba,
            IosDrawItem* draws,
            uint drawCount);

        static readonly Dictionary<string, PackedTextureInfo> s_TexturesByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedMeshInfo> s_MeshesByKey = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, string> s_MeshKeyByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedMaterialInfo> s_MaterialsByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedSpriteInfo> s_SpritesByKey = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, List<(long FileId, string Key)>> s_SpriteKeysByTextureGuid = new(StringComparer.OrdinalIgnoreCase);

        static readonly Dictionary<int, uint> s_UploadedMeshes = new();
        static readonly Dictionary<int, (uint NativeId, int Version)> s_UploadedCanvasMeshes = new();
        static readonly Dictionary<int, uint> s_UploadedTextures = new();
        static readonly Dictionary<int, string> s_PackedMeshPathsByInstanceId = new();
        static readonly Dictionary<int, string> s_PackedTexPathsByInstanceId = new();
        static readonly Dictionary<int, PackedMaterialInfo> s_MaterialMetaByInstanceId = new();
        static readonly Dictionary<long, Mesh> s_BuiltinPrimitiveMeshes = new();

        static uint s_NextNativeMeshId = 10;
        static uint s_NextNativeTexId = 10;
        static uint s_SpriteQuadMeshId;
        static Mesh s_SpriteQuadMesh;

        // Reusable per-frame staging buffers (zero per-frame allocations after warm-up).
        static IosLightData[] s_LightBuf = new IosLightData[8];
        static IosDrawItem[] s_DrawBuf = new IosDrawItem[64];
        static IosVertex[] s_VertScratch = new IosVertex[256];
        static uint[] s_IdxScratch = new uint[512];
        static byte[] s_PixelScratch = new byte[256];

        internal static void Reset()
        {
            s_TexturesByGuid.Clear();
            s_MeshesByKey.Clear();
            s_MeshKeyByGuid.Clear();
            s_MaterialsByGuid.Clear();
            s_SpritesByKey.Clear();
            s_SpriteKeysByTextureGuid.Clear();
            s_UploadedMeshes.Clear();
            s_UploadedCanvasMeshes.Clear();
            s_UploadedTextures.Clear();
            s_PackedMeshPathsByInstanceId.Clear();
            s_PackedTexPathsByInstanceId.Clear();
            s_MaterialMetaByInstanceId.Clear();
            s_BuiltinPrimitiveMeshes.Clear();
            s_SpriteQuadMeshId = 0;
            s_SpriteQuadMesh = null;
        }

        internal static void LoadAssetIndex(string dataDir)
        {
            Reset();
            RegisterBuiltinIosShaders();
            EnsureSpriteQuadMesh();

            string indexPath = Path.Combine(dataDir, "unbound", "assets", "index.json");
            if (!File.Exists(indexPath))
                return;

            try
            {
                string json = File.ReadAllText(indexPath);
                using var doc = JsonDocument.Parse(json);
                var root = doc.RootElement;

                if (root.TryGetProperty("textures", out var texObj) && texObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in texObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        s_TexturesByGuid[prop.Name] = new PackedTextureInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            PackPath = v.TryGetProperty("pack_path", out var p) ? p.GetString() ?? "" : "",
                            Width = v.TryGetProperty("width", out var w) && w.TryGetInt32(out var wi) ? wi : 1,
                            Height = v.TryGetProperty("height", out var h) && h.TryGetInt32(out var hi) ? hi : 1,
                            Srgb = !v.TryGetProperty("srgb", out var sr) || sr.GetBoolean(),
                        };
                    }
                }

                if (root.TryGetProperty("meshes", out var meshObj) && meshObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in meshObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        s_MeshesByKey[prop.Name] = new PackedMeshInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            PackPath = v.TryGetProperty("pack_path", out var p) ? p.GetString() ?? "" : "",
                        };
                    }
                }

                if (root.TryGetProperty("mesh_by_guid", out var mbg) && mbg.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in mbg.EnumerateObject())
                    {
                        if (prop.Value.ValueKind == JsonValueKind.String)
                            s_MeshKeyByGuid[prop.Name] = prop.Value.GetString() ?? "";
                    }
                }

                if (root.TryGetProperty("materials", out var matObj) && matObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in matObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        s_MaterialsByGuid[prop.Name] = new PackedMaterialInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            ShaderName = v.TryGetProperty("shader_name", out var sn) ? sn.GetString() ?? "Standard" : "Standard",
                            ShaderKind = v.TryGetProperty("shader_kind", out var sk) ? sk.GetString() ?? "lit" : "lit",
                            Color = v.TryGetProperty("color", out var c) ? ReadColor(c, Color.white) : Color.white,
                            Emission = v.TryGetProperty("emission", out var em) ? ReadColor3(em, Color.black) : Color.black,
                            Metallic = v.TryGetProperty("metallic", out var mt) && mt.TryGetSingle(out var mv) ? mv : 0f,
                            Smoothness = v.TryGetProperty("smoothness", out var sm) && sm.TryGetSingle(out var smv) ? smv : 0.5f,
                            MainTexGuid = v.TryGetProperty("main_tex_guid", out var tg) ? tg.GetString() ?? "" : "",
                            MainTexSt = v.TryGetProperty("main_tex_st", out var st) ? ReadVec4(st, new Vector4(1, 1, 0, 0)) : new Vector4(1, 1, 0, 0),
                            AlphaBlend = v.TryGetProperty("alpha_blend", out var ab) && ab.ValueKind == JsonValueKind.True,
                        };
                    }
                }

                if (root.TryGetProperty("sprites", out var spObj) && spObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in spObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        var rectArr = v.TryGetProperty("rect", out var re) ? ReadVec4(re, new Vector4(0, 0, 64, 64)) : new Vector4(0, 0, 64, 64);
                        var pivArr = v.TryGetProperty("pivot", out var pv) ? ReadVec2(pv, new Vector2(0.5f, 0.5f)) : new Vector2(0.5f, 0.5f);
                        s_SpritesByKey[prop.Name] = new PackedSpriteInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            TextureGuid = v.TryGetProperty("texture_guid", out var tg) ? tg.GetString() ?? "" : "",
                            Rect = new Rect(rectArr.x, rectArr.y, rectArr.z, rectArr.w),
                            Pivot = pivArr,
                            PixelsPerUnit = v.TryGetProperty("pixels_per_unit", out var ppu) && ppu.TryGetSingle(out var pv2) ? pv2 : 100f,
                        };
                        var spInfo = s_SpritesByKey[prop.Name];
                        if (!string.IsNullOrEmpty(spInfo.TextureGuid))
                        {
                            long spFileId = 21300000;
                            int colon = prop.Name.LastIndexOf(':');
                            if (colon >= 0 && long.TryParse(prop.Name.AsSpan(colon + 1), out var parsedFid))
                                spFileId = parsedFid;
                            if (!s_SpriteKeysByTextureGuid.TryGetValue(spInfo.TextureGuid, out var spList))
                            {
                                spList = new List<(long, string)>();
                                s_SpriteKeysByTextureGuid[spInfo.TextureGuid] = spList;
                            }
                            spList.Add((spFileId, prop.Name));
                        }
                    }
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed loading asset index: {e.Message}");
            }
        }

        static void RegisterBuiltinIosShaders()
        {
            static void Ensure(string name, int queue)
            {
                if (Shader.Find(name) == null)
                    Shader.Register(Shader.Create(name, queue));
            }
            Ensure("Standard", 2000);
            Ensure("Unlit/Texture", 2000);
            Ensure("Unlit/Color", 2000);
            Ensure("Unlit/Transparent", 3000);
            Ensure("Sprites/Default", 3000);
            Ensure("UI/Default", 3000);
            Ensure("UI/DefaultETC1", 3000);
            Ensure("UI/Lit/Transparent", 3000);
            Ensure("TextMeshPro/Distance Field", 3000);
            Ensure("TextMeshPro/Mobile/Distance Field", 3000);
            Ensure("TextMeshPro/Bitmap", 3000);
            Ensure("TextMeshPro/Mobile/Bitmap", 3000);
            Ensure("TextMeshPro/Sprite", 3000);
            Ensure("Hidden/Internal-Colored", 3000);
            Ensure("Mobile/Diffuse", 2000);
            Ensure("Legacy Shaders/Diffuse", 2000);
            Ensure("Universal Render Pipeline/Lit", 2000);
            Ensure("Universal Render Pipeline/Simple Lit", 2000);
            Ensure("Universal Render Pipeline/Unlit", 2000);
        }

        internal static Mesh ResolveMesh(string guid, long fileId)
        {
            // Unity built-in primitive meshes (unity default resources: 0000000000000000e000000000000000).
            if (string.IsNullOrEmpty(guid) || string.Equals(guid, "0000000000000000e000000000000000", StringComparison.OrdinalIgnoreCase))
            {
                string primName = fileId switch
                {
                    10202 => "Cube",
                    10206 => "Cylinder",
                    10207 => "Sphere",
                    10208 => "Capsule",
                    10209 => "Plane",
                    10210 => "Quad",
                    _ => null,
                };
                if (primName != null)
                {
                    if (!s_BuiltinPrimitiveMeshes.TryGetValue(fileId, out var builtin))
                    {
                        builtin = BuiltinMeshes.Create(primName);
                        if (builtin != null) s_BuiltinPrimitiveMeshes[fileId] = builtin;
                    }
                    return builtin;
                }
            }

            string key = $"{guid}:{fileId}";
            if (!s_MeshesByKey.TryGetValue(key, out var info))
            {
                if (!string.IsNullOrEmpty(guid) && s_MeshKeyByGuid.TryGetValue(guid, out var fallbackKey))
                    s_MeshesByKey.TryGetValue(fallbackKey, out info);
            }
            if (info == null) return null;

            if (info.ManagedMesh == null)
            {
                var mesh = new Mesh { name = info.Name };
                info.ManagedMesh = mesh;
                s_PackedMeshPathsByInstanceId[mesh.GetInstanceID()] = info.PackPath;
            }
            return info.ManagedMesh;
        }

        internal static Texture2D ResolveTexture(string guid)
        {
            if (string.IsNullOrEmpty(guid) || !s_TexturesByGuid.TryGetValue(guid, out var info))
                return null;
            if (info.ManagedTexture == null)
            {
                var tex = new Texture2D(Math.Max(1, info.Width), Math.Max(1, info.Height), TextureFormat.RGBA32, mipChain: false, linear: !info.Srgb);
                tex.name = info.Name;
                info.ManagedTexture = tex;
                s_PackedTexPathsByInstanceId[tex.GetInstanceID()] = info.PackPath;
            }
            return info.ManagedTexture;
        }

        internal static Material ResolveMaterial(string guid)
        {
            if (string.IsNullOrEmpty(guid) || !s_MaterialsByGuid.TryGetValue(guid, out var info))
                return null;
            if (info.ManagedMaterial == null)
            {
                var shader = Shader.Find(info.ShaderName)
                    ?? Shader.Find("Standard")
                    ?? Shader.Create(string.IsNullOrEmpty(info.ShaderName) ? "Standard" : info.ShaderName, info.AlphaBlend ? 3000 : 2000);
                var mat = new Material(shader);
                mat.name = info.Name;
                mat.color = info.Color;
                if (!string.IsNullOrEmpty(info.MainTexGuid))
                {
                    var tex = ResolveTexture(info.MainTexGuid);
                    if (tex != null) mat.mainTexture = tex;
                }
                mat.mainTextureScale = new Vector2(info.MainTexSt.x, info.MainTexSt.y);
                mat.mainTextureOffset = new Vector2(info.MainTexSt.z, info.MainTexSt.w);
                info.ManagedMaterial = mat;
                s_MaterialMetaByInstanceId[mat.GetInstanceID()] = info;
            }
            return info.ManagedMaterial;
        }

        internal static bool HasPackedTexture(string guid) =>
            !string.IsNullOrEmpty(guid) && s_TexturesByGuid.ContainsKey(guid);

        internal static bool HasPackedMaterial(string guid) =>
            !string.IsNullOrEmpty(guid) && s_MaterialsByGuid.ContainsKey(guid);

        internal static IEnumerable<(long FileId, Sprite Sprite)> ResolveAllSpritesForTexture(string textureGuid)
        {
            if (string.IsNullOrEmpty(textureGuid)) yield break;
            if (s_SpriteKeysByTextureGuid.TryGetValue(textureGuid, out var list) && list.Count > 0)
            {
                for (int i = 0; i < list.Count; i++)
                {
                    var (fid, key) = list[i];
                    var sp = ResolveSprite(textureGuid, fid);
                    if (sp != null) yield return (fid, sp);
                }
                yield break;
            }
            var fallback = ResolveSprite(textureGuid, 21300000);
            if (fallback != null) yield return (21300000, fallback);
        }

        internal static Sprite ResolveSprite(string guid, long fileId)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            string key = $"{guid}:{fileId}";
            if (!s_SpritesByKey.TryGetValue(key, out var info))
                s_SpritesByKey.TryGetValue($"{guid}:21300000", out info);

            if (info == null)
            {
                var fallbackTex = ResolveTexture(guid);
                if (fallbackTex == null) return null;
                return Sprite.Create(fallbackTex, new Rect(0, 0, fallbackTex.width, fallbackTex.height), new Vector2(0.5f, 0.5f), 100f);
            }

            if (info.ManagedSprite == null)
            {
                var tex = ResolveTexture(info.TextureGuid);
                if (tex == null) return null;
                info.ManagedSprite = Sprite.Create(tex, info.Rect, info.Pivot, info.PixelsPerUnit);
                info.ManagedSprite.name = info.Name;
            }
            return info.ManagedSprite;
        }

        internal static void SubmitFrame()
        {
            var cam = FindPrimaryCamera();
            IosCameraData camData = default;
            if (cam != null)
            {
                float w = Math.Max(1f, Screen.width);
                float h = Math.Max(1f, Screen.height);
                float aspect = w / h;
                var vp = BuildViewProj(cam, aspect);
                WriteMatrix(vp, camData.ViewProj);
                var pos = cam.transform.position;
                camData.CamX = pos.x;
                camData.CamY = pos.y;
                camData.CamZ = pos.z;
                camData.CamW = 1f;
                var bg = cam.backgroundColor;
                camData.ClearR = bg.r;
                camData.ClearG = bg.g;
                camData.ClearB = bg.b;
                camData.ClearA = bg.a;
                camData.ClearFlags = (int)cam.clearFlags;
            }
            else
            {
                WriteMatrix(Matrix4x4.identity, camData.ViewProj);
                camData.CamZ = -10f;
                camData.CamW = 1f;
                camData.ClearR = 0.192f;
                camData.ClearG = 0.302f;
                camData.ClearB = 0.475f;
                camData.ClearA = 1f;
                camData.ClearFlags = 1;
            }

            // Collect active lights (up to 8).
            int lightCount = 0;
            var enabledLights = Light.s_Enabled;
            for (int i = 0; i < enabledLights.Count && lightCount < 8; i++)
            {
                var l = enabledLights[i];
                if (l == null || !l.isActiveAndEnabled) continue;
                var tr = l.transform;
                var col = l.color.linear * l.intensity;
                IosLightData ld = default;
                ld.ColorR = col.r;
                ld.ColorG = col.g;
                ld.ColorB = col.b;
                if (l.type == LightType.Directional)
                {
                    // Vector pointing TOWARD the light source (opposite of transform.forward).
                    var dirToLight = -tr.forward;
                    ld.PosX = dirToLight.x;
                    ld.PosY = dirToLight.y;
                    ld.PosZ = dirToLight.z;
                    ld.Type = 0f;
                    ld.DirX = -dirToLight.x;
                    ld.DirY = -dirToLight.y;
                    ld.DirZ = -dirToLight.z;
                    ld.Range = 0f;
                    ld.SpotCos = -1f;
                }
                else
                {
                    var p = tr.position;
                    var fwd = tr.forward;
                    ld.PosX = p.x;
                    ld.PosY = p.y;
                    ld.PosZ = p.z;
                    ld.Type = l.type == LightType.Spot ? 2f : 1f;
                    ld.DirX = fwd.x;
                    ld.DirY = fwd.y;
                    ld.DirZ = fwd.z;
                    ld.Range = Math.Max(0.1f, l.range);
                    ld.SpotCos = Mathf.Cos(l.spotAngle * 0.5f * Mathf.Deg2Rad);
                }
                s_LightBuf[lightCount++] = ld;
            }

            // Provide a gentle default key light if the scene has no Light components.
            if (lightCount == 0)
            {
                var defaultDir = new Vector3(0.45f, 0.75f, -0.48f).normalized;
                s_LightBuf[0] = new IosLightData
                {
                    PosX = defaultDir.x,
                    PosY = defaultDir.y,
                    PosZ = defaultDir.z,
                    Type = 0f,
                    ColorR = 1.0f,
                    ColorG = 0.98f,
                    ColorB = 0.94f,
                    SpotCos = -1f,
                };
                lightCount = 1;
            }

            // Collect active renderers (MeshRenderer and SpriteRenderer) with zero per-frame allocs.
            int drawCount = 0;
            var renderers = RenderRegistry.Renderers;
            int slotCap = renderers.SlotCapacity;
            for (int i = 0; i < slotCap; i++)
            {
                var r = renderers.SlotAt(i);
                if (r == null || !r.enabled || r.m_Destroyed) continue;
                var go = r.m_GameObject;
                if (go == null || !go.activeInHierarchy) continue;

                if (r is MeshRenderer mr)
                {
                    var mf = go.GetComponent<MeshFilter>();
                    var mesh = mf != null ? mf.sharedMesh : null;
                    if (mesh == null) continue;
                    uint meshId = EnsureMeshUploaded(mesh);
                    if (meshId == 0) continue;

                    var mat = mr.m_Materials != null && mr.m_Materials.Length > 0 ? mr.m_Materials[0] : null;
                    EnsureDrawCapacity(drawCount + 1);
                    ref var item = ref s_DrawBuf[drawCount++];
                    FillMeshDrawItem(ref item, mr, meshId, mat);
                }
                else if (r is SkinnedMeshRenderer smr)
                {
                    var mesh = smr.sharedMesh;
                    if (mesh == null) continue;
                    uint meshId = EnsureMeshUploaded(mesh);
                    if (meshId == 0) continue;

                    var mat = smr.m_Materials != null && smr.m_Materials.Length > 0 ? smr.m_Materials[0] : null;
                    EnsureDrawCapacity(drawCount + 1);
                    ref var item = ref s_DrawBuf[drawCount++];
                    FillRendererMeshDrawItem(ref item, smr, meshId, mat);
                }
                else if (r is SpriteRenderer sr)
                {
                    var sp = sr.sprite;
                    if (sp == null || sp.texture == null) continue;
                    EnsureSpriteQuadMesh();
                    uint texId = EnsureTextureUploaded(sp.texture);
                    EnsureDrawCapacity(drawCount + 1);
                    ref var item = ref s_DrawBuf[drawCount++];
                    FillSpriteDrawItem(ref item, sr, sp, texId);
                }
            }

            // Collect active uGUI / TextMeshPro CanvasRenderer draws (camera/world canvases + overlay canvases).
            int uiOrder = 0;
            if (cam != null)
            {
                var camCanvases = CanvasSystem.DrawnCameraCanvases(cam);
                for (int ci = 0; ci < camCanvases.Count; ci++)
                {
                    var canvas = camCanvases[ci];
                    if (canvas == null || canvas.m_Destroyed || !canvas.isActiveAndEnabled) continue;
                    if ((cam.cullingMask & (1 << canvas.m_GameObject.m_Layer)) == 0) continue;
                    CollectCanvasDraws(canvas, isOverlay: false, ref drawCount, ref uiOrder);
                }
            }
            var overlayCanvases = CanvasSystem.OverlayCanvases();
            for (int ci = 0; ci < overlayCanvases.Count; ci++)
            {
                var canvas = overlayCanvases[ci];
                if (canvas == null || canvas.m_Destroyed || !canvas.isActiveAndEnabled) continue;
                var rootCanvas = canvas.rootCanvas;
                if ((rootCanvas != null ? rootCanvas : canvas).m_TargetDisplay != 0) continue;
                CollectCanvasDraws(canvas, isOverlay: true, ref drawCount, ref uiOrder);
            }

            var ambColor = RenderSettings.ambientLight.linear;
            float* ambient = stackalloc float[4];
            ambient[0] = Math.Max(ambColor.r, 0.16f);
            ambient[1] = Math.Max(ambColor.g, 0.18f);
            ambient[2] = Math.Max(ambColor.b, 0.22f);
            ambient[3] = 1f;

            fixed (IosLightData* lightsPtr = s_LightBuf)
            fixed (IosDrawItem* drawsPtr = s_DrawBuf)
            {
                unbound_ios_gfx_submit_frame(
                    &camData,
                    lightsPtr,
                    (uint)lightCount,
                    ambient,
                    drawCount > 0 ? drawsPtr : null,
                    (uint)drawCount);
            }
        }

        static Camera FindPrimaryCamera()
        {
            Camera best = null;
            float bestDepth = float.NegativeInfinity;
            var cams = Camera.s_Enabled;
            for (int i = 0; i < cams.Count; i++)
            {
                var c = cams[i];
                if (c == null || !c.isActiveAndEnabled) continue;
                if (best == null || c.depth >= bestDepth)
                {
                    best = c;
                    bestDepth = c.depth;
                }
            }
            return best;
        }

        static Matrix4x4 BuildViewProj(Camera cam, float aspect)
        {
            float near = Math.Max(0.01f, cam.nearClipPlane);
            float far = Math.Max(near + 0.1f, cam.farClipPlane);
            Matrix4x4 proj = default;
            if (cam.orthographic)
            {
                float hh = Math.Max(0.001f, cam.orthographicSize);
                float hw = hh * Math.Max(0.01f, aspect);
                proj.m00 = 1f / hw;
                proj.m11 = 1f / hh;
                proj.m22 = -1f / (far - near);
                proj.m23 = -near / (far - near);
                proj.m33 = 1f;
            }
            else
            {
                float fovRad = Mathf.Clamp(cam.fieldOfView, 1f, 179f) * Mathf.Deg2Rad;
                float f = 1f / Mathf.Tan(fovRad * 0.5f);
                proj.m00 = f / Math.Max(0.01f, aspect);
                proj.m11 = f;
                proj.m22 = -far / (far - near);
                proj.m23 = -(far * near) / (far - near);
                proj.m32 = -1f;
            }
            return proj * cam.worldToCameraMatrix;
        }

        static void FillMeshDrawItem(ref IosDrawItem item, MeshRenderer mr, uint meshId, Material mat) =>
            FillRendererMeshDrawItem(ref item, mr, meshId, mat);

        static void FillRendererMeshDrawItem(ref IosDrawItem item, Renderer mr, uint meshId, Material mat)
        {
            item = default;
            fixed (float* dst = item.Model)
                WriteMatrix(mr.transform.localToWorldMatrix, dst);
            item.MeshId = meshId;
            item.BaseR = 1f;
            item.BaseG = 1f;
            item.BaseB = 1f;
            item.BaseA = 1f;
            item.StX = 1f;
            item.StY = 1f;
            item.Smoothness = 0.45f;
            item.ShaderKind = ShaderKindLit3D;
            item.SortingOrder = mr.sortingOrder;

            if (mat == null) return;

            PackedMaterialInfo meta = null;
            s_MaterialMetaByInstanceId.TryGetValue(mat.GetInstanceID(), out meta);

            Color c = mat.HasProperty("_Color") ? mat.GetColor("_Color")
                : (mat.HasProperty("_BaseColor") ? mat.GetColor("_BaseColor") : (meta?.Color ?? Color.white));
            var linC = c.linear;
            item.BaseR = linC.r;
            item.BaseG = linC.g;
            item.BaseB = linC.b;
            item.BaseA = c.a;

            if (mat.HasProperty("_EmissionColor"))
            {
                var em = mat.GetColor("_EmissionColor").linear;
                item.EmisR = em.r;
                item.EmisG = em.g;
                item.EmisB = em.b;
            }
            else if (meta != null)
            {
                item.EmisR = meta.Emission.r;
                item.EmisG = meta.Emission.g;
                item.EmisB = meta.Emission.b;
            }

            item.Metallic = mat.HasProperty("_Metallic") ? mat.GetFloat("_Metallic") : (meta?.Metallic ?? 0f);
            item.Smoothness = mat.HasProperty("_Glossiness") ? mat.GetFloat("_Glossiness")
                : (mat.HasProperty("_Smoothness") ? mat.GetFloat("_Smoothness") : (meta?.Smoothness ?? 0.5f));

            var tex = mat.mainTexture as Texture2D;
            if (tex == null && mat.HasProperty("_BaseMap"))
                tex = mat.GetTexture("_BaseMap") as Texture2D;
            if (tex != null)
                item.TextureId = EnsureTextureUploaded(tex);

            var scale = mat.mainTextureScale;
            var offset = mat.mainTextureOffset;
            item.StX = scale.x != 0f ? scale.x : 1f;
            item.StY = scale.y != 0f ? scale.y : 1f;
            item.StZ = offset.x;
            item.StW = offset.y;

            string shaderName = mat.shader != null ? (mat.shader.name ?? "") : (meta?.ShaderName ?? "");
            bool isSpriteOrTransparent = (meta != null && (meta.AlphaBlend || meta.ShaderKind == "sprite"))
                || shaderName.IndexOf("Sprites", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("Transparent", StringComparison.OrdinalIgnoreCase) >= 0
                || item.BaseA < 0.999f;
            bool isUnlit = (meta != null && meta.ShaderKind == "unlit")
                || shaderName.IndexOf("Unlit", StringComparison.OrdinalIgnoreCase) >= 0;

            if (isSpriteOrTransparent)
            {
                item.ShaderKind = ShaderKindSpriteTransparent;
                item.Flags |= DrawFlagDoubleSided;
            }
            else if (isUnlit)
            {
                item.ShaderKind = ShaderKindUnlit3D;
            }
            else
            {
                item.ShaderKind = ShaderKindLit3D;
            }
        }

        static void FillSpriteDrawItem(ref IosDrawItem item, SpriteRenderer sr, Sprite sp, uint texId)
        {
            item = default;
            var tex = sp.texture;
            float ppu = Math.Max(1f, sp.pixelsPerUnit);
            float wUnits = sp.rect.width / ppu;
            float hUnits = sp.rect.height / ppu;
            float pivX = sp.rect.width > 0f ? sp.pivot.x / sp.rect.width : 0.5f;
            float pivY = sp.rect.height > 0f ? sp.pivot.y / sp.rect.height : 0.5f;
            float offsetX = (0.5f - pivX) * wUnits;
            float offsetY = (0.5f - pivY) * hUnits;

            var local = Matrix4x4.TRS(
                new Vector3(offsetX, offsetY, 0f),
                Quaternion.identity,
                new Vector3(sr.flipX ? -wUnits : wUnits, sr.flipY ? -hUnits : hUnits, 1f));
            fixed (float* dst = item.Model)
                WriteMatrix(sr.transform.localToWorldMatrix * local, dst);

            var col = sr.color;
            var lin = col.linear;
            item.BaseR = lin.r;
            item.BaseG = lin.g;
            item.BaseB = lin.b;
            item.BaseA = col.a;

            float tw = Math.Max(1f, tex.width);
            float th = Math.Max(1f, tex.height);
            item.StX = sp.rect.width / tw;
            item.StY = sp.rect.height / th;
            item.StZ = sp.rect.x / tw;
            item.StW = sp.rect.y / th;

            item.MeshId = s_SpriteQuadMeshId;
            item.TextureId = texId;
            item.ShaderKind = ShaderKindSpriteTransparent;
            item.Flags = DrawFlagDoubleSided;
            item.SortingOrder = sr.sortingOrder;
        }

        static void CollectCanvasDraws(Canvas canvas, bool isOverlay, ref int drawCount, ref int uiOrder)
        {
            float parentAlpha = 1f;
            for (var p = canvas.transform.m_Parent; p != null; p = p.m_Parent)
            {
                var comps = p.m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is CanvasGroup g && g.m_Enabled && !g.m_Destroyed)
                    {
                        parentAlpha *= g.m_Alpha;
                        if (g.m_IgnoreParentGroups) goto DoneParentAlpha;
                    }
                }
            }
        DoneParentAlpha:
            WalkCanvasTransform(canvas.transform, isCanvasRoot: true, isOverlay, parentAlpha, ref drawCount, ref uiOrder);
        }

        static void WalkCanvasTransform(
            Transform t,
            bool isCanvasRoot,
            bool isOverlay,
            float parentAlpha,
            ref int drawCount,
            ref int uiOrder)
        {
            var go = t.m_GameObject;
            if (go == null || !go.m_IsActive) return;

            var comps = go.m_Components;
            int compCount = comps.Count;
            float localAlpha = 1f;
            bool ignoreParentGroups = false;
            bool stopGroups = false;

            for (int i = 0; i < compCount; i++)
            {
                var c = comps[i];
                if (!isCanvasRoot && c is Canvas nested && !nested.m_Destroyed)
                {
                    if (!nested.m_Enabled) return;
                    if (nested.m_OverrideSorting) return;
                }
                else if (!stopGroups && c is CanvasGroup g && g.m_Enabled && !g.m_Destroyed)
                {
                    localAlpha *= g.m_Alpha;
                    if (g.m_IgnoreParentGroups)
                    {
                        ignoreParentGroups = true;
                        stopGroups = true;
                    }
                }
            }

            float groupAlpha = ignoreParentGroups ? localAlpha : parentAlpha * localAlpha;
            for (int i = 0; i < compCount; i++)
            {
                if (comps[i] is CanvasRenderer cr && !cr.m_Destroyed)
                    EmitCanvasRendererDraw(cr, t, isOverlay, groupAlpha, ref drawCount, ref uiOrder);
            }

            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
                WalkCanvasTransform(children[i], isCanvasRoot: false, isOverlay, groupAlpha, ref drawCount, ref uiOrder);
        }

        static void EmitCanvasRendererDraw(
            CanvasRenderer cr,
            Transform t,
            bool isOverlay,
            float groupAlpha,
            ref int drawCount,
            ref int uiOrder)
        {
            if (cr.m_Cull || cr.m_Mesh == null || cr.m_MaterialCount == 0) return;
            float alpha = cr.m_Color.a * groupAlpha;
            if (alpha <= 0.0001f) return;
            if (cr.m_CullTransparentMesh && cr.IsMeshAllTransparent()) return;

            uint meshId = EnsureCanvasMeshUploaded(cr);
            if (meshId == 0) return;

            int matCount = cr.m_MaterialCount;
            for (int mi = 0; mi < matCount; mi++)
            {
                var held = mi < cr.m_Materials.Length ? cr.m_Materials[mi] : null;
                if (!ReferenceEquals(held, null) && held == null) continue;
                var mat = held ?? CanvasSystem.DefaultMaterial;

                string shaderName = mat?.shader != null ? (mat.shader.name ?? "") : "";
                bool isSdf = shaderName.IndexOf("Distance Field", StringComparison.OrdinalIgnoreCase) >= 0
                    || shaderName.IndexOf("SDF", StringComparison.OrdinalIgnoreCase) >= 0
                    || (mat != null && mat.HasProperty("_FaceColor") && mat.HasProperty("_GradientScale"));

                Texture2D tex = cr.m_Texture as Texture2D;
                if (tex == null && mat != null)
                {
                    tex = mat.mainTexture as Texture2D;
                    if (tex == null && mat.HasProperty("_MainTex"))
                        tex = mat.GetTexture("_MainTex") as Texture2D;
                }

                uint texId = tex != null ? EnsureTextureUploaded(tex) : 0u;
                Color matColor = Color.white;
                if (mat != null)
                {
                    if (isSdf && mat.HasProperty("_FaceColor"))
                        matColor = mat.GetColor("_FaceColor");
                    else if (mat.HasProperty("_Color"))
                        matColor = mat.GetColor("_Color");
                }

                var combined = new Color(
                    cr.m_Color.r * matColor.r,
                    cr.m_Color.g * matColor.g,
                    cr.m_Color.b * matColor.b,
                    alpha * matColor.a);
                var lin = combined.linear;

                EnsureDrawCapacity(drawCount + 1);
                ref var item = ref s_DrawBuf[drawCount++];
                item = default;
                fixed (float* dst = item.Model)
                    WriteMatrix(t.localToWorldMatrix, dst);
                item.BaseR = lin.r;
                item.BaseG = lin.g;
                item.BaseB = lin.b;
                item.BaseA = combined.a;
                item.StX = 1f;
                item.StY = 1f;
                item.MeshId = meshId;
                item.TextureId = texId;
                item.ShaderKind = isOverlay ? ShaderKindUiOverlay : ShaderKindSpriteTransparent;
                item.Flags = DrawFlagDoubleSided | (isSdf ? DrawFlagTmpSdf : 0u);
                item.SortingOrder = isOverlay ? uiOrder++ : (10000 + uiOrder++);
            }
        }

        static uint EnsureCanvasMeshUploaded(CanvasRenderer cr)
        {
            var mesh = cr.m_Mesh;
            if (mesh == null) return 0;
            int crId = cr.GetInstanceID();
            int version = cr.m_MeshVersion;
            if (s_UploadedCanvasMeshes.TryGetValue(crId, out var entry) && entry.Version == version)
                return entry.NativeId;

            var verts = mesh.vertices;
            var tris = mesh.triangles;
            if (verts == null || verts.Length == 0 || tris == null || tris.Length == 0)
                return 0;

            var uvs = mesh.uv;
            var cols = mesh.colors;

            if (s_VertScratch.Length < verts.Length)
                s_VertScratch = new IosVertex[verts.Length];
            if (s_IdxScratch.Length < tris.Length)
                s_IdxScratch = new uint[tris.Length];

            for (int i = 0; i < verts.Length; i++)
            {
                var v = verts[i];
                var uv = (uvs != null && i < uvs.Length) ? uvs[i] : Vector2.zero;
                var c = (cols != null && i < cols.Length) ? cols[i] : Color.white;
                var lc = c.linear;
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = 0f, Ny = 0f, Nz = -1f,
                    U = uv.x, V = uv.y,
                    Cr = lc.r, Cg = lc.g, Cb = lc.b, Ca = c.a,
                };
            }
            for (int i = 0; i < tris.Length; i++)
                s_IdxScratch[i] = (uint)tris[i];

            uint nativeId = entry.NativeId != 0 ? entry.NativeId : s_NextNativeMeshId++;
            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
            {
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)verts.Length, ip, (uint)tris.Length);
            }
            s_UploadedCanvasMeshes[crId] = (nativeId, version);
            return nativeId;
        }

        static void EnsureSpriteQuadMesh()
        {
            if (s_SpriteQuadMeshId != 0) return;
            s_SpriteQuadMesh ??= BuiltinMeshes.Create("Quad");
            if (s_SpriteQuadMesh != null)
                s_SpriteQuadMeshId = EnsureMeshUploaded(s_SpriteQuadMesh);
        }

        static uint EnsureMeshUploaded(Mesh mesh)
        {
            int iid = mesh.GetInstanceID();
            if (s_UploadedMeshes.TryGetValue(iid, out uint existing))
                return existing;

            uint nativeId = s_NextNativeMeshId++;
            if (s_PackedMeshPathsByInstanceId.TryGetValue(iid, out string relPath) && !string.IsNullOrEmpty(relPath))
            {
                var pathBytes = Encoding.UTF8.GetBytes(relPath + "\0");
                fixed (byte* p = pathBytes)
                {
                    if (unbound_ios_gfx_load_packed_mesh(nativeId, p) == 0)
                    {
                        s_UploadedMeshes[iid] = nativeId;
                        return nativeId;
                    }
                }
            }

            var verts = mesh.vertices;
            var tris = mesh.triangles;
            if (verts == null || verts.Length == 0 || tris == null || tris.Length == 0)
                return 0;

            var norms = mesh.normals;
            var uvs = mesh.uv;
            var cols = mesh.colors;

            if (s_VertScratch.Length < verts.Length)
                s_VertScratch = new IosVertex[verts.Length];
            if (s_IdxScratch.Length < tris.Length)
                s_IdxScratch = new uint[tris.Length];

            for (int i = 0; i < verts.Length; i++)
            {
                var v = verts[i];
                var n = (norms != null && i < norms.Length) ? norms[i] : Vector3.up;
                var uv = (uvs != null && i < uvs.Length) ? uvs[i] : Vector2.zero;
                var c = (cols != null && i < cols.Length) ? cols[i] : Color.white;
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = n.x, Ny = n.y, Nz = n.z,
                    U = uv.x, V = uv.y,
                    Cr = c.r, Cg = c.g, Cb = c.b, Ca = c.a,
                };
            }
            for (int i = 0; i < tris.Length; i++)
                s_IdxScratch[i] = (uint)tris[i];

            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
            {
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)verts.Length, ip, (uint)tris.Length);
            }
            s_UploadedMeshes[iid] = nativeId;
            return nativeId;
        }

        static uint EnsureTextureUploaded(Texture2D tex)
        {
            if (tex == null) return 0;
            int iid = tex.GetInstanceID();
            if (s_UploadedTextures.TryGetValue(iid, out uint existing) && !tex.m_PixelsDirty)
                return existing;

            uint nativeId = existing != 0 ? existing : s_NextNativeTexId++;
            if (existing == 0 && s_PackedTexPathsByInstanceId.TryGetValue(iid, out string relPath) && !string.IsNullOrEmpty(relPath))
            {
                var pathBytes = Encoding.UTF8.GetBytes(relPath + "\0");
                fixed (byte* p = pathBytes)
                {
                    if (unbound_ios_gfx_load_packed_texture(nativeId, p) == 0)
                    {
                        s_UploadedTextures[iid] = nativeId;
                        tex.m_PixelsDirty = false;
                        return nativeId;
                    }
                }
            }

            int w = Math.Max(1, tex.width);
            int h = Math.Max(1, tex.height);
            Color32[] pixels = null;
            try
            {
                pixels = tex.GetPixels32();
            }
            catch
            {
                pixels = tex.m_Pixels;
            }
            if (pixels == null || pixels.Length < w * h)
                return 0;

            int byteLen = w * h * 4;
            if (s_PixelScratch.Length < byteLen)
                s_PixelScratch = new byte[byteLen];
            for (int i = 0; i < w * h; i++)
            {
                var p = pixels[i];
                int o = i * 4;
                s_PixelScratch[o] = p.r;
                s_PixelScratch[o + 1] = p.g;
                s_PixelScratch[o + 2] = p.b;
                s_PixelScratch[o + 3] = p.a;
            }
            uint wrap = tex.wrapMode == TextureWrapMode.Clamp ? 1u : 0u;
            uint filter = tex.filterMode == FilterMode.Point ? 0u : 1u;
            fixed (byte* bp = s_PixelScratch)
            {
                unbound_ios_gfx_upload_texture_rgba(nativeId, (uint)w, (uint)h, 1, wrap, filter, bp, (uint)byteLen);
            }
            s_UploadedTextures[iid] = nativeId;
            tex.m_PixelsDirty = false;
            return nativeId;
        }

        static void EnsureDrawCapacity(int needed)
        {
            if (needed <= s_DrawBuf.Length) return;
            int next = s_DrawBuf.Length * 2;
            while (next < needed) next *= 2;
            Array.Resize(ref s_DrawBuf, next);
        }

        static void WriteMatrix(in Matrix4x4 m, float* dst)
        {
            dst[0] = m.m00; dst[1] = m.m10; dst[2] = m.m20; dst[3] = m.m30;
            dst[4] = m.m01; dst[5] = m.m11; dst[6] = m.m21; dst[7] = m.m31;
            dst[8] = m.m02; dst[9] = m.m12; dst[10] = m.m22; dst[11] = m.m32;
            dst[12] = m.m03; dst[13] = m.m13; dst[14] = m.m23; dst[15] = m.m33;
        }

        static Color ReadColor(JsonElement el, Color fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 4) return fallback;
            return new Color(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle(), el[3].GetSingle());
        }

        static Color ReadColor3(JsonElement el, Color fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 3) return fallback;
            return new Color(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle(), 1f);
        }

        static Vector4 ReadVec4(JsonElement el, Vector4 fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 4) return fallback;
            return new Vector4(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle(), el[3].GetSingle());
        }

        static Vector2 ReadVec2(JsonElement el, Vector2 fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 2) return fallback;
            return new Vector2(el[0].GetSingle(), el[1].GetSingle());
        }
    }
}
