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
        public float ClipX, ClipY, ClipW, ClipH;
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
        public Vector4 Border;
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
        const uint DrawFlagBlendPremultiplied = 1u << 2;
        const uint DrawFlagBlendAdditive = 1u << 3;
        const uint DrawFlagClipRect = 1u << 4;

        static readonly float[] s_SrgbByteToLinear = BuildSrgbLut();

        static float[] BuildSrgbLut()
        {
            var lut = new float[256];
            for (int i = 0; i < 256; i++)
            {
                float s = i / 255f;
                lut[i] = s <= 0.04045f ? s / 12.92f : MathF.Pow((s + 0.055f) / 1.055f, 2.4f);
            }
            return lut;
        }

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
        static readonly Dictionary<string, List<(long FileId, string Key)>> s_MeshKeysByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedMaterialInfo> s_MaterialsByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedSpriteInfo> s_SpritesByKey = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, List<(long FileId, string Key)>> s_SpriteKeysByTextureGuid = new(StringComparer.OrdinalIgnoreCase);

        struct UploadedMeshEntry
        {
            public uint NativeId;
            public int PosVer;
            public int IdxVer;
            public int DefVer;
            public int SyncVer;
            public bool Packed;
        }

        static readonly Dictionary<(int MeshId, int SubMesh), UploadedMeshEntry> s_UploadedMeshes = new();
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
            s_MeshKeysByGuid.Clear();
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
                        int colon = prop.Name.LastIndexOf(':');
                        if (colon > 0)
                        {
                            string mGuid = prop.Name.Substring(0, colon);
                            long mFileId = long.TryParse(prop.Name.AsSpan(colon + 1), out var parsed) ? parsed : 4300000;
                            if (!s_MeshKeysByGuid.TryGetValue(mGuid, out var mlist))
                            {
                                mlist = new List<(long, string)>();
                                s_MeshKeysByGuid[mGuid] = mlist;
                            }
                            mlist.Add((mFileId, prop.Name));
                        }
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
                        var borderArr = v.TryGetProperty("border", out var br) ? ReadVec4(br, Vector4.zero) : Vector4.zero;
                        s_SpritesByKey[prop.Name] = new PackedSpriteInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            TextureGuid = v.TryGetProperty("texture_guid", out var tg) ? tg.GetString() ?? "" : "",
                            Rect = new Rect(rectArr.x, rectArr.y, rectArr.z, rectArr.w),
                            Pivot = pivArr,
                            PixelsPerUnit = v.TryGetProperty("pixels_per_unit", out var ppu) && ppu.TryGetSingle(out var pv2) ? pv2 : 100f,
                            Border = borderArr,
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
            Ensure("Sprites/Diffuse", 3000);
            Ensure("Spine/Skeleton", 3000);
            Ensure("Spine/SkeletonGraphic", 3000);
            Ensure("Spine/Skeleton Fill", 3000);
            Ensure("Spine/Skeleton Tint", 3000);
            Ensure("Spine/Skeleton Tint Black", 3000);
            Ensure("Spine/SkeletonPMATintBlack", 3000);
            Ensure("Spine/SkeletonGraphic Tint Black", 3000);
            Ensure("Spine/SkeletonGhost", 3000);
            Ensure("UI/Default", 3000);
            Ensure("UI/DefaultETC1", 3000);
            Ensure("UI/Lit/Transparent", 3000);
            Ensure("Particles/Standard Unlit", 3000);
            Ensure("Mobile/Particles/Additive", 3000);
            Ensure("Mobile/Particles/Alpha Blended", 3000);
            Ensure("Legacy Shaders/Particles/Additive", 3000);
            Ensure("Legacy Shaders/Particles/Alpha Blended", 3000);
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

        internal static bool HasPackedMesh(string guid)
            => !string.IsNullOrEmpty(guid)
                && (s_MeshKeysByGuid.ContainsKey(guid) || s_MeshKeyByGuid.ContainsKey(guid));

        internal static List<(long FileId, Mesh Mesh)> ResolveAllMeshesForGuid(string guid)
        {
            var result = new List<(long FileId, Mesh Mesh)>();
            if (string.IsNullOrEmpty(guid)) return result;
            if (s_MeshKeysByGuid.TryGetValue(guid, out var list))
            {
                for (int i = 0; i < list.Count; i++)
                {
                    var (fid, key) = list[i];
                    if (s_MeshesByKey.TryGetValue(key, out var info))
                    {
                        if (info.ManagedMesh == null)
                        {
                            var mesh = new Mesh { name = info.Name };
                            info.ManagedMesh = mesh;
                            s_PackedMeshPathsByInstanceId[mesh.GetInstanceID()] = info.PackPath;
                        }
                        result.Add((fid, info.ManagedMesh));
                    }
                }
            }
            else
            {
                var fallback = ResolveMesh(guid, 4300000);
                if (fallback != null)
                    result.Add((4300000, fallback));
            }
            return result;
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
                return Sprite.Create(
                    fallbackTex,
                    new Rect(0, 0, fallbackTex.width, fallbackTex.height),
                    new Vector2(0.5f, 0.5f),
                    100f,
                    0,
                    SpriteMeshType.FullRect,
                    Vector4.zero,
                    false);
            }

            if (info.ManagedSprite == null)
            {
                var tex = ResolveTexture(info.TextureGuid);
                if (tex == null) return null;
                float rx = Mathf.Clamp(info.Rect.x, 0f, Math.Max(0f, tex.width - 1f));
                float ry = Mathf.Clamp(info.Rect.y, 0f, Math.Max(0f, tex.height - 1f));
                float rw = Mathf.Clamp(info.Rect.width, 1f, Math.Max(1f, tex.width - rx));
                float rh = Mathf.Clamp(info.Rect.height, 1f, Math.Max(1f, tex.height - ry));
                var clampedRect = new Rect(rx, ry, rw, rh);
                info.ManagedSprite = Sprite.Create(
                    tex,
                    clampedRect,
                    info.Pivot,
                    info.PixelsPerUnit,
                    0,
                    SpriteMeshType.FullRect,
                    info.Border,
                    false);
                if (info.ManagedSprite != null)
                    info.ManagedSprite.name = info.Name;
            }
            return info.ManagedSprite;
        }

        static Camera[] s_CameraScratch = new Camera[8];
        static bool s_LoggedSceneDraws;

        internal static void SubmitFrame()
        {
            float w = Math.Max(1f, Screen.width);
            float h = Math.Max(1f, Screen.height);
            float aspect = w / h;

            // Collect and sort active display cameras by ascending depth (Unity render order).
            int camCount = 0;
            var enabledCams = Camera.s_Enabled;
            for (int i = 0; i < enabledCams.Count; i++)
            {
                var c = enabledCams[i];
                if (c == null || !c.isActiveAndEnabled || c.targetTexture != null) continue;
                if (camCount >= s_CameraScratch.Length)
                    Array.Resize(ref s_CameraScratch, s_CameraScratch.Length * 2);
                s_CameraScratch[camCount++] = c;
            }
            for (int i = 1; i < camCount; i++)
            {
                var key = s_CameraScratch[i];
                int j = i - 1;
                while (j >= 0 && s_CameraScratch[j].depth > key.depth)
                {
                    s_CameraScratch[j + 1] = s_CameraScratch[j];
                    j--;
                }
                s_CameraScratch[j + 1] = key;
            }

            // Pick the highest-depth color-clearing camera (Skybox or SolidColor) as the primary
            // world camera; overlay cameras (DepthOnly / Nothing, e.g. GUICamera) render on top.
            int primaryIdx = -1;
            for (int i = 0; i < camCount; i++)
            {
                var cf = s_CameraScratch[i].clearFlags;
                if (cf == CameraClearFlags.Skybox || cf == CameraClearFlags.SolidColor)
                    primaryIdx = i;
            }
            if (primaryIdx < 0 && camCount > 0)
                primaryIdx = 0;
            Camera primaryCam = primaryIdx >= 0 ? s_CameraScratch[primaryIdx] : null;

            IosCameraData camData = default;
            if (primaryCam != null)
            {
                var vp = BuildViewProj(primaryCam, aspect);
                WriteMatrix(vp, camData.ViewProj);
                var pos = primaryCam.transform.position;
                camData.CamX = pos.x;
                camData.CamY = pos.y;
                camData.CamZ = pos.z;
                camData.CamW = 1f;
                var bg = primaryCam.backgroundColor;
                camData.ClearR = bg.r;
                camData.ClearG = bg.g;
                camData.ClearB = bg.b;
                camData.ClearA = bg.a;
                camData.ClearFlags = (int)primaryCam.clearFlags;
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

            // Collect draws for the primary world camera and every higher-depth overlay camera
            // (e.g. GUICamera positioned at y=-20000 with cullingMask=UI) in ascending depth order.
            int drawCount = 0;
            int worldDraws = 0;
            int secondaryCamDraws = 0;
            int uiOrder = 0;
            var screenFromClip = Matrix4x4.TRS(
                new Vector3(w * 0.5f, h * 0.5f, 0f),
                Quaternion.identity,
                new Vector3(w * 0.5f, h * 0.5f, 1f));

            if (primaryCam != null)
            {
                EmitCameraRenderers(primaryCam.cullingMask, ref drawCount);
                var camCanvases = CanvasSystem.DrawnCameraCanvases(primaryCam);
                for (int ci = 0; ci < camCanvases.Count; ci++)
                {
                    var canvas = camCanvases[ci];
                    if (canvas == null || canvas.m_Destroyed || !canvas.isActiveAndEnabled) continue;
                    if ((primaryCam.cullingMask & (1 << canvas.m_GameObject.m_Layer)) == 0) continue;
                    CollectCanvasDraws(canvas, isOverlay: false, ref drawCount, ref uiOrder);
                }
                worldDraws = drawCount;

                int secondaryOrderBase = 200000;
                for (int ci = primaryIdx + 1; ci < camCount; ci++)
                {
                    var secCam = s_CameraScratch[ci];
                    int startDraw = drawCount;
                    EmitCameraRenderers(secCam.cullingMask, ref drawCount);
                    var secCanvases = CanvasSystem.DrawnCameraCanvases(secCam);
                    for (int k = 0; k < secCanvases.Count; k++)
                    {
                        var canvas = secCanvases[k];
                        if (canvas == null || canvas.m_Destroyed || !canvas.isActiveAndEnabled) continue;
                        if ((secCam.cullingMask & (1 << canvas.m_GameObject.m_Layer)) == 0) continue;
                        CollectCanvasDraws(canvas, isOverlay: false, ref drawCount, ref uiOrder);
                    }
                    if (drawCount > startDraw)
                    {
                        var secScreenFromWorld = screenFromClip * BuildViewProj(secCam, aspect);
                        ProjectDrawsToScreenOverlay(startDraw, drawCount, in secScreenFromWorld, secondaryOrderBase);
                        secondaryOrderBase += 100000;
                        secondaryCamDraws += drawCount - startDraw;
                    }
                }
            }
            else
            {
                EmitCameraRenderers(~0, ref drawCount);
                worldDraws = drawCount;
            }

            int overlayStart = drawCount;
            int overlayOrder = 1000000;
            var overlayCanvases = CanvasSystem.OverlayCanvases();
            for (int ci = 0; ci < overlayCanvases.Count; ci++)
            {
                var canvas = overlayCanvases[ci];
                if (canvas == null || canvas.m_Destroyed || !canvas.isActiveAndEnabled) continue;
                var rootCanvas = canvas.rootCanvas;
                if ((rootCanvas != null ? rootCanvas : canvas).m_TargetDisplay != 0) continue;
                CollectCanvasDraws(canvas, isOverlay: true, ref drawCount, ref overlayOrder);
            }
            int overlayDraws = drawCount - overlayStart;

            if (!s_LoggedSceneDraws && drawCount > 5)
            {
                s_LoggedSceneDraws = true;
                Debug.Log($"[IosRenderBridge] Multi-camera frame: cams={camCount} primary='{primaryCam?.name}' world={worldDraws} secCam={secondaryCamDraws} overlay={overlayDraws} total={drawCount}");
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

        static void EmitCameraRenderers(int cullingMask, ref int drawCount)
        {
            var renderers = RenderRegistry.Renderers;
            int slotCap = renderers.SlotCapacity;
            for (int i = 0; i < slotCap; i++)
            {
                var r = renderers.SlotAt(i);
                if (r == null || !r.enabled || r.m_Destroyed) continue;
                var go = r.m_GameObject;
                if (go == null || !go.activeInHierarchy) continue;
                if ((cullingMask & (1 << go.m_Layer)) == 0) continue;

                if (r is MeshRenderer mr)
                {
                    var mf = go.GetComponent<MeshFilter>();
                    var mesh = mf != null ? mf.sharedMesh : null;
                    if (mesh == null) continue;
                    EmitRendererSubmeshes(mr, mesh, ref drawCount);
                }
                else if (r is SkinnedMeshRenderer smr)
                {
                    var mesh = smr.sharedMesh;
                    if (mesh == null) continue;
                    EmitRendererSubmeshes(smr, mesh, ref drawCount);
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
        }

        static void ProjectDrawsToScreenOverlay(int startIdx, int endIdx, in Matrix4x4 screenFromWorld, int orderBase)
        {
            for (int i = startIdx; i < endIdx; i++)
            {
                ref var item = ref s_DrawBuf[i];
                Matrix4x4 model;
                fixed (float* src = item.Model)
                    model = ReadMatrix(src);
                var projected = screenFromWorld * model;
                fixed (float* dst = item.Model)
                    WriteMatrix(projected, dst);
                item.ShaderKind = ShaderKindUiOverlay;
                item.Flags |= DrawFlagDoubleSided;
                item.SortingOrder = orderBase + item.SortingOrder;
            }
        }

        static Matrix4x4 ReadMatrix(float* m)
        {
            Matrix4x4 mat = default;
            mat.m00 = m[0]; mat.m10 = m[1]; mat.m20 = m[2]; mat.m30 = m[3];
            mat.m01 = m[4]; mat.m11 = m[5]; mat.m21 = m[6]; mat.m31 = m[7];
            mat.m02 = m[8]; mat.m12 = m[9]; mat.m22 = m[10]; mat.m32 = m[11];
            mat.m03 = m[12]; mat.m13 = m[13]; mat.m23 = m[14]; mat.m33 = m[15];
            return mat;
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

        static void EmitRendererSubmeshes(Renderer renderer, Mesh mesh, ref int drawCount)
        {
            int iid = mesh.GetInstanceID();
            bool isPacked = s_PackedMeshPathsByInstanceId.ContainsKey(iid);
            int subCount = isPacked ? 1 : Math.Max(1, mesh.m_SubMeshes.Count);
            var mats = renderer.m_Materials;
            int matLen = mats != null ? mats.Length : 0;

            for (int subIdx = 0; subIdx < subCount; subIdx++)
            {
                uint meshId = EnsureMeshUploaded(mesh, subIdx);
                if (meshId == 0) continue;
                Material mat = matLen > 0 ? mats[subIdx < matLen ? subIdx : (matLen - 1)] : null;
                EnsureDrawCapacity(drawCount + 1);
                ref var item = ref s_DrawBuf[drawCount++];
                FillRendererMeshDrawItem(ref item, renderer, meshId, mat);
            }
            if (!isPacked)
                mesh.m_Dirty = false;
        }

        static uint DetectMaterialBlendFlags(Material mat, string shaderName)
        {
            if (shaderName.IndexOf("Additive", StringComparison.OrdinalIgnoreCase) >= 0)
                return DrawFlagBlendAdditive;
            if (mat != null)
            {
                if (mat.HasProperty("_DstBlend"))
                {
                    int dst = (int)mat.GetFloat("_DstBlend");
                    int src = mat.HasProperty("_SrcBlend") ? (int)mat.GetFloat("_SrcBlend") : 5;
                    if (dst == 1 && (src == 5 || src == 1))
                        return DrawFlagBlendAdditive;
                    if (src == 1 && dst == 10)
                        return DrawFlagBlendPremultiplied;
                }
            }
            bool isSpine = shaderName.IndexOf("Spine/", StringComparison.OrdinalIgnoreCase) >= 0;
            if (isSpine || shaderName.IndexOf("PMA", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("Premultiplied", StringComparison.OrdinalIgnoreCase) >= 0)
            {
                bool straightAlpha = shaderName.IndexOf("Straight", StringComparison.OrdinalIgnoreCase) >= 0
                    || (mat != null && mat.HasProperty("_StraightAlphaInput") && mat.GetFloat("_StraightAlphaInput") > 0.5f)
                    || (mat != null && mat.IsKeywordEnabled("_STRAIGHT_ALPHA_INPUT"));
                if (!straightAlpha)
                    return DrawFlagBlendPremultiplied;
            }
            return 0u;
        }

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
            uint blendFlags = DetectMaterialBlendFlags(mat, shaderName);
            bool isSpine = shaderName.IndexOf("Spine/", StringComparison.OrdinalIgnoreCase) >= 0;
            bool isSpriteOrTransparent = (meta != null && (meta.AlphaBlend || meta.ShaderKind == "sprite"))
                || blendFlags != 0
                || isSpine
                || shaderName.IndexOf("Sprites", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("Transparent", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("Particles", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("tk2d", StringComparison.OrdinalIgnoreCase) >= 0
                || mat.renderQueue >= 3000
                || item.BaseA < 0.999f;
            bool isUnlit = (meta != null && meta.ShaderKind == "unlit")
                || shaderName.IndexOf("Unlit", StringComparison.OrdinalIgnoreCase) >= 0;

            if (isSpriteOrTransparent)
            {
                item.ShaderKind = ShaderKindSpriteTransparent;
                item.Flags |= DrawFlagDoubleSided | blendFlags;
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
            var rootCanvas = canvas.rootCanvas ?? canvas;
            var rootMatrix = rootCanvas.transform.localToWorldMatrix;
            WalkCanvasTransform(canvas.transform, isCanvasRoot: true, isOverlay, in rootMatrix, parentAlpha, ref drawCount, ref uiOrder);
        }

        static void WalkCanvasTransform(
            Transform t,
            bool isCanvasRoot,
            bool isOverlay,
            in Matrix4x4 rootCanvasMatrix,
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
                    EmitCanvasRendererDraw(cr, t, isOverlay, in rootCanvasMatrix, groupAlpha, ref drawCount, ref uiOrder);
            }

            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
                WalkCanvasTransform(children[i], isCanvasRoot: false, isOverlay, in rootCanvasMatrix, groupAlpha, ref drawCount, ref uiOrder);
        }

        static void EmitCanvasRendererDraw(
            CanvasRenderer cr,
            Transform t,
            bool isOverlay,
            in Matrix4x4 rootCanvasMatrix,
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

            bool hasClip = isOverlay && cr.m_HasRectClipping;
            float clipX = 0f, clipY = 0f, clipW = 0f, clipH = 0f;
            if (hasClip)
            {
                var r = cr.m_ClipRect;
                var p0 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMin, r.yMin, 0f));
                var p1 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMax, r.yMax, 0f));
                clipX = Math.Min(p0.x, p1.x);
                clipY = Math.Min(p0.y, p1.y);
                clipW = Math.Abs(p1.x - p0.x);
                clipH = Math.Abs(p1.y - p0.y);
            }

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
                uint blendFlags = isSdf ? 0u : DetectMaterialBlendFlags(mat, shaderName);

                Texture2D tex = cr.m_Texture as Texture2D;
                if (tex == null && mat != null)
                {
                    tex = mat.mainTexture as Texture2D;
                    if (tex == null && mat.HasProperty("_MainTex"))
                        tex = mat.GetTexture("_MainTex") as Texture2D;
                }

                uint texId = tex != null ? EnsureTextureUploaded(tex) : 0u;
                Color matColor = Color.white;
                float sdfThreshold = 0.5f;
                float sdfSoftness = 0f;
                if (mat != null)
                {
                    if (isSdf && mat.HasProperty("_FaceColor"))
                        matColor = mat.GetColor("_FaceColor");
                    else if (mat.HasProperty("_Color"))
                        matColor = mat.GetColor("_Color");
                    if (isSdf)
                    {
                        float dilate = mat.HasProperty("_FaceDilate") ? mat.GetFloat("_FaceDilate") : 0f;
                        float ratioA = mat.HasProperty("_ScaleRatioA") ? mat.GetFloat("_ScaleRatioA") : 1f;
                        sdfThreshold = Mathf.Clamp(0.5f - dilate * ratioA * 0.5f, 0.1f, 0.9f);
                        if (mat.HasProperty("_OutlineSoftness"))
                            sdfSoftness = Math.Max(0f, mat.GetFloat("_OutlineSoftness") * 0.25f);
                    }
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
                item.Smoothness = isSdf ? sdfThreshold : 0.5f;
                item.AlphaCutoff = isSdf ? sdfSoftness : 0f;
                item.MeshId = meshId;
                item.TextureId = texId;
                item.ShaderKind = isOverlay ? ShaderKindUiOverlay : ShaderKindSpriteTransparent;
                item.Flags = DrawFlagDoubleSided | blendFlags
                    | (isSdf ? DrawFlagTmpSdf : 0u)
                    | (hasClip ? DrawFlagClipRect : 0u);
                item.SortingOrder = isOverlay ? uiOrder++ : (10000 + uiOrder++);
                item.ClipX = clipX;
                item.ClipY = clipY;
                item.ClipW = clipW;
                item.ClipH = clipH;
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

            var verts = mesh.m_Vertices;
            var sub = mesh.m_SubMeshes.Count > 0 ? mesh.m_SubMeshes[0] : null;
            var tris = sub?.Indices;
            if (verts == null || verts.Length == 0 || tris == null || tris.Length == 0)
                return 0;

            var uvs = mesh.m_UVs[0];
            var cols = mesh.m_Colors;
            int vcount = verts.Length;
            int icount = tris.Length;

            if (s_VertScratch.Length < vcount)
                s_VertScratch = new IosVertex[vcount];
            if (s_IdxScratch.Length < icount)
                s_IdxScratch = new uint[icount];

            var lut = s_SrgbByteToLinear;
            for (int i = 0; i < vcount; i++)
            {
                var v = verts[i];
                float ux = 0f, uy = 0f;
                if (uvs != null && i < uvs.Length)
                {
                    ux = uvs[i].x;
                    uy = uvs[i].y;
                }
                float crR = 1f, crG = 1f, crB = 1f, crA = 1f;
                if (cols != null && i < cols.Length)
                {
                    var c = cols[i];
                    crR = lut[c.r];
                    crG = lut[c.g];
                    crB = lut[c.b];
                    crA = c.a * (1f / 255f);
                }
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = 0f, Ny = 0f, Nz = -1f,
                    U = ux, V = uy,
                    Cr = crR, Cg = crG, Cb = crB, Ca = crA,
                };
            }
            for (int i = 0; i < icount; i++)
                s_IdxScratch[i] = (uint)tris[i];

            uint nativeId = entry.NativeId != 0 ? entry.NativeId : s_NextNativeMeshId++;
            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
            {
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)vcount, ip, (uint)icount);
            }
            s_UploadedCanvasMeshes[crId] = (nativeId, version);
            return nativeId;
        }

        static void EnsureSpriteQuadMesh()
        {
            if (s_SpriteQuadMeshId != 0) return;
            s_SpriteQuadMesh ??= BuiltinMeshes.Create("Quad");
            if (s_SpriteQuadMesh != null)
                s_SpriteQuadMeshId = EnsureMeshUploaded(s_SpriteQuadMesh, 0);
        }

        static uint EnsureMeshUploaded(Mesh mesh, int subMeshIndex = 0)
        {
            int iid = mesh.GetInstanceID();
            var key = (iid, subMeshIndex);
            bool hasEntry = s_UploadedMeshes.TryGetValue(key, out var entry);
            if (hasEntry)
            {
                if (entry.Packed)
                    return entry.NativeId;
                if (!mesh.m_Dirty
                    && entry.PosVer == mesh.m_PositionsVersion
                    && entry.IdxVer == mesh.m_IndicesVersion
                    && entry.DefVer == mesh.m_DeformVersion
                    && entry.SyncVer == mesh.m_SyncVersion)
                {
                    return entry.NativeId;
                }
            }

            uint nativeId = hasEntry ? entry.NativeId : s_NextNativeMeshId++;
            if (!hasEntry && subMeshIndex == 0
                && s_PackedMeshPathsByInstanceId.TryGetValue(iid, out string relPath)
                && !string.IsNullOrEmpty(relPath))
            {
                var pathBytes = Encoding.UTF8.GetBytes(relPath + "\0");
                fixed (byte* p = pathBytes)
                {
                    if (unbound_ios_gfx_load_packed_mesh(nativeId, p) == 0)
                    {
                        s_UploadedMeshes[key] = new UploadedMeshEntry { NativeId = nativeId, Packed = true };
                        return nativeId;
                    }
                }
            }

            var verts = mesh.m_Vertices;
            if (verts == null || verts.Length == 0 || subMeshIndex >= mesh.m_SubMeshes.Count)
                return 0;
            var sub = mesh.m_SubMeshes[subMeshIndex];
            var tris = sub?.Indices;
            if (tris == null || tris.Length == 0)
                return 0;

            var norms = mesh.m_Normals;
            var uvs = mesh.m_UVs[0];
            var cols = mesh.m_Colors;
            int vcount = verts.Length;
            int icount = tris.Length;

            if (s_VertScratch.Length < vcount)
                s_VertScratch = new IosVertex[vcount];
            if (s_IdxScratch.Length < icount)
                s_IdxScratch = new uint[icount];

            var lut = s_SrgbByteToLinear;
            for (int i = 0; i < vcount; i++)
            {
                var v = verts[i];
                var n = (norms != null && i < norms.Length) ? norms[i] : Vector3.up;
                float ux = 0f, uy = 0f;
                if (uvs != null && i < uvs.Length)
                {
                    ux = uvs[i].x;
                    uy = uvs[i].y;
                }
                float crR = 1f, crG = 1f, crB = 1f, crA = 1f;
                if (cols != null && i < cols.Length)
                {
                    var c = cols[i];
                    crR = lut[c.r];
                    crG = lut[c.g];
                    crB = lut[c.b];
                    crA = c.a * (1f / 255f);
                }
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = n.x, Ny = n.y, Nz = n.z,
                    U = ux, V = uy,
                    Cr = crR, Cg = crG, Cb = crB, Ca = crA,
                };
            }
            int baseV = sub.BaseVertex;
            for (int i = 0; i < icount; i++)
                s_IdxScratch[i] = (uint)(tris[i] + baseV);

            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
            {
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)vcount, ip, (uint)icount);
            }
            s_UploadedMeshes[key] = new UploadedMeshEntry
            {
                NativeId = nativeId,
                PosVer = mesh.m_PositionsVersion,
                IdxVer = mesh.m_IndicesVersion,
                DefVer = mesh.m_DeformVersion,
                SyncVer = mesh.m_SyncVersion,
                Packed = false,
            };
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
                if (tex.m_Pixels != null && tex.m_Pixels.Length >= w * h
                    && tex.format != TextureFormat.Alpha8 && tex.format != TextureFormat.R8)
                {
                    pixels = tex.m_Pixels;
                }
                else
                {
                    pixels = tex.EngineTexels32Window(0, 0, w, h);
                }
            }
            catch
            {
                pixels = tex.m_Pixels;
            }
            if (pixels == null || pixels.Length < w * h)
                return 0;

            bool isR8 = tex.format == TextureFormat.R8;
            bool isSrgb = !tex.m_Linear && tex.format != TextureFormat.Alpha8 && !isR8;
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
                s_PixelScratch[o + 3] = isR8 ? p.r : p.a;
            }
            uint wrap = tex.wrapMode == TextureWrapMode.Clamp ? 1u : 0u;
            uint filter = tex.filterMode == FilterMode.Point ? 0u : 1u;
            fixed (byte* bp = s_PixelScratch)
            {
                unbound_ios_gfx_upload_texture_rgba(nativeId, (uint)w, (uint)h, isSrgb ? 1 : 0, wrap, filter, bp, (uint)byteLen);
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
