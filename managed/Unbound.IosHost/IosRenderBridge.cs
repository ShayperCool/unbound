using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Unbound.MobileHost;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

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
        public float OutOrEmisR, OutOrEmisG, OutOrEmisB, OutOrEmisA;
        public float StX, StY, StZ, StW;
        public float ParamX, ParamY, ParamZ, ParamW;
        public float ClipMinX, ClipMinY, ClipMaxX, ClipMaxY;
        public float PbrExtraX, PbrExtraY, PbrExtraZ, PbrExtraW;
        public uint MeshId;
        public uint TextureId;
        public uint BumpTextureId;
        public uint Pad;
        public ulong StateFlags;
    }

    internal sealed class PackedTextureInfo
    {
        public string Name;
        public string PackPath;
        public int Width;
        public int Height;
        public bool Srgb;
        public bool IsCubemap;
        public Texture2D ManagedTexture;
        public Cubemap ManagedCubemap;
    }

    internal sealed class PackedMeshInfo
    {
        public string Name;
        public string PackPath;
        public int VertexCount;
        public int SubmeshCount = 1;
        public bool HasBones;
        public bool HasBounds;
        public Vector3 BoundsMin;
        public Vector3 BoundsMax;
        public Mesh ManagedMesh;
    }

    internal sealed class PackedMaterialInfo : MobilePackedMaterialMeta
    {
        public string Name;
        public string MainTexGuid;
        public Vector4 MainTexSt;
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
    /// scene components (`Camera`, `Light`, `MeshRenderer`, `SkinnedMeshRenderer`, `SpriteRenderer`,
    /// `ParticleSystemRenderer`, `TrailRenderer`, `LineRenderer`, `Canvas`/`CanvasRenderer`/`Mask`)
    /// into `crates/unbound-ios` multi-pass Metal rendering with zero per-frame allocations.
    /// </summary>
    internal static unsafe class IosRenderBridge
    {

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
        static extern void unbound_ios_gfx_ensure_render_target(
            uint texId,
            uint width,
            uint height,
            uint wrapMode,
            uint filterMode);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_release_texture(uint texId);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_begin_frame(
            IosLightData* lights,
            uint lightCount,
            float* ambientRgba);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_begin_pass(
            uint clearFlags,
            float* clearRgba,
            float* viewProj16,
            float* cameraPos4);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_begin_pass_target(
            uint targetTextureId,
            uint targetWidth,
            uint targetHeight,
            uint clearFlags,
            float* clearRgba,
            float* viewProj16,
            float* cameraPos4);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_submit_pass_draws(
            IosDrawItem* draws,
            uint drawCount);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_finish_frame();

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_ensure_skybox_meshes(uint fullCubeId, uint faceMeshBaseId);

        [DllImport("__Internal")]
        static extern void unbound_ios_sort_draw_keys(
            MobileDrawSortKey* keys,
            int count,
            uint* outOpaque,
            int* outOpaqueCount,
            uint* outTransparent,
            int* outTransparentCount);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_mark_pass_overlay();

        [DllImport("__Internal")]
        static extern void unbound_ios_build_and_set_pass_lighting(
            MobileSceneLightingInput* input,
            MobileRawSceneLight* lights,
            int lightCount);

        [DllImport("__Internal")]
        static extern int unbound_ios_pack_lights(
            MobileRawSceneLight* raw,
            int rawCount,
            IosLightData* outLights,
            int maxOut);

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

        struct RtCacheEntry
        {
            public uint NativeId;
            public int Width;
            public int Height;
            public uint Wrap;
            public uint Filter;
        }

        static readonly Dictionary<(int MeshId, int SubMesh), UploadedMeshEntry> s_UploadedMeshes = new();
        static readonly Dictionary<int, (uint NativeId, int Version)> s_UploadedCanvasMeshes = new();
        static readonly Dictionary<int, uint> s_UploadedTextures = new();
        static readonly Dictionary<int, RtCacheEntry> s_RenderTargets = new();
        static readonly List<RenderTexture> s_TrackedRenderTextures = new(8);
        static readonly Dictionary<int, string> s_PackedMeshPathsByInstanceId = new();
        static readonly Dictionary<int, string> s_PackedTexPathsByInstanceId = new();
        static readonly Dictionary<int, PackedMaterialInfo> s_MaterialMetaByInstanceId = new();
        static readonly Dictionary<long, Mesh> s_BuiltinPrimitiveMeshes = new();

        static uint s_NextNativeMeshId = 1000;
        static uint s_NextNativeTexId = 10;
        static uint s_SpriteQuadMeshId;
        static Mesh s_SpriteQuadMesh;
        static uint s_SkyboxCubeMeshId;
        static readonly uint[] s_SkyboxFaceMeshIds = new uint[6];

        // Transient dynamic mesh ID pool (100..999) reused every frame for particles, trails, and lines.
        const uint DynamicMeshIdBase = 100;
        static uint s_FrameDynamicMeshCursor;

        // Reusable per-frame staging buffers (zero per-frame allocations after warm-up).
        static IosLightData[] s_LightBuf = new IosLightData[8];
        static IosDrawItem[] s_DrawBuf = new IosDrawItem[128];
        static int s_PassDrawCount;
        static IosVertex[] s_VertScratch = new IosVertex[256];
        static uint[] s_IdxScratch = new uint[512];
        static byte[] s_PixelScratch = new byte[256];
        static readonly List<Mesh> s_DirtyMeshesThisFrame = new(64);
        static readonly IosRenderBackend s_RenderBackend = new();
        static bool s_LoggedSceneDraws;
        static string s_DataDir = "";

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
            s_RenderTargets.Clear();
            s_TrackedRenderTextures.Clear();
            s_PackedMeshPathsByInstanceId.Clear();
            s_PackedTexPathsByInstanceId.Clear();
            s_MaterialMetaByInstanceId.Clear();
            s_BuiltinPrimitiveMeshes.Clear();
            s_SpriteQuadMeshId = 0;
            s_SpriteQuadMesh = null;
            s_SkyboxCubeMeshId = 0;
            Array.Clear(s_SkyboxFaceMeshIds, 0, s_SkyboxFaceMeshIds.Length);
            s_LoggedSceneDraws = false;
        }

        internal static void LoadAssetIndex(string dataDir)
        {
            Reset();
            s_DataDir = dataDir ?? "";
            Mesh.DeferredMeshHydrator = EnsurePackedMeshLoadedOnCpu;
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
                            IsCubemap = v.TryGetProperty("is_cubemap", out var ic) && ic.ValueKind == JsonValueKind.True,
                        };
                    }
                }

                if (root.TryGetProperty("meshes", out var meshObj) && meshObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in meshObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        bool hasMin = v.TryGetProperty("bounds_min", out var bMinEl);
                        bool hasMax = v.TryGetProperty("bounds_max", out var bMaxEl);
                        Vector3 bMin = hasMin ? ReadVec3(bMinEl, Vector3.zero) : Vector3.zero;
                        Vector3 bMax = hasMax ? ReadVec3(bMaxEl, Vector3.zero) : Vector3.zero;
                        bool hasBounds = hasMin && hasMax && (bMin != Vector3.zero || bMax != Vector3.zero);
                        s_MeshesByKey[prop.Name] = new PackedMeshInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            PackPath = v.TryGetProperty("pack_path", out var p) ? p.GetString() ?? "" : "",
                            VertexCount = v.TryGetProperty("vertex_count", out var vc) && vc.TryGetInt32(out var vci) ? vci : 0,
                            SubmeshCount = v.TryGetProperty("submesh_count", out var sc) && sc.TryGetInt32(out var sci) ? Math.Max(1, sci) : 1,
                            HasBones = v.TryGetProperty("has_bones", out var hb) && hb.ValueKind == JsonValueKind.True,
                            HasBounds = hasBounds,
                            BoundsMin = bMin,
                            BoundsMax = bMax,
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
                            EmissionEnabled = v.TryGetProperty("emission_enabled", out var ee) && ee.ValueKind == JsonValueKind.True,
                            Metallic = v.TryGetProperty("metallic", out var mt) && mt.TryGetSingle(out var mv) ? mv : 0f,
                            Smoothness = v.TryGetProperty("smoothness", out var sm) && sm.TryGetSingle(out var smv) ? smv : 0.5f,
                            MainTexGuid = v.TryGetProperty("main_tex_guid", out var tg) ? tg.GetString() ?? "" : "",
                            MainTexSt = v.TryGetProperty("main_tex_st", out var st) ? ReadVec4(st, new Vector4(1, 1, 0, 0)) : new Vector4(1, 1, 0, 0),
                            BumpTexGuid = v.TryGetProperty("bump_tex_guid", out var bg) ? bg.GetString() ?? "" : "",
                            BumpScale = v.TryGetProperty("bump_scale", out var bs) && bs.TryGetSingle(out var bsv) ? bsv : 1f,
                            Cutoff = v.TryGetProperty("cutoff", out var co) && co.TryGetSingle(out var cov) ? cov : 0f,
                            AlphaTest = v.TryGetProperty("alpha_test", out var at) && at.ValueKind == JsonValueKind.True,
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
            Ensure("Standard (Specular setup)", 2000);
            Ensure("Unlit/Texture", 2000);
            Ensure("Unlit/Color", 2000);
            Ensure("Unlit/Transparent", 3000);
            Ensure("Unlit/Transparent Cutout", 2450);
            Ensure("Sprites/Default", 3000);
            Ensure("Sprites/Diffuse", 3000);
            Ensure("Sprites/Mask", 3000);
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
            Ensure("Mobile/Bumped Diffuse", 2000);
            Ensure("Legacy Shaders/Diffuse", 2000);
            Ensure("Legacy Shaders/Specular", 2000);
            Ensure("Legacy Shaders/Bumped Diffuse", 2000);
            Ensure("Universal Render Pipeline/Lit", 2000);
            Ensure("Universal Render Pipeline/Simple Lit", 2000);
            Ensure("Universal Render Pipeline/Complex Lit", 2000);
            Ensure("Universal Render Pipeline/Unlit", 2000);
            Ensure("Universal Render Pipeline/Particles/Unlit", 3000);
            Ensure("Universal Render Pipeline/Particles/Lit", 3000);
            Ensure("Universal Render Pipeline/Particles/Simple Lit", 3000);
            Ensure("Skybox/Procedural", 1000);
            Ensure("Skybox/6 Sided", 1000);
            Ensure("Skybox/Cubemap", 1000);
            Ensure("Skybox/Panoramic", 1000);
        }

        internal static Mesh ResolveMesh(string guid, long fileId)
        {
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
                info.ManagedMesh = CreateManagedPackedMesh(info);
            return info.ManagedMesh;
        }

        static Mesh CreateManagedPackedMesh(PackedMeshInfo info)
        {
            var mesh = new Mesh { name = info.Name };
            if (info.HasBounds)
            {
                var b = new Bounds();
                b.SetMinMax(info.BoundsMin, info.BoundsMax);
                mesh.bounds = b;
            }
            mesh.m_DeferredModel = true;
            mesh.m_DeferredVertexCount = info.VertexCount;
            s_PackedMeshPathsByInstanceId[mesh.GetInstanceID()] = info.PackPath;
            if (info.HasBones || info.SubmeshCount > 1)
                mesh.EnsureModelLoaded();
            return mesh;
        }

        internal static bool EnsurePackedMeshLoadedOnCpu(Mesh mesh)
        {
            if (mesh == null) return false;
            int iid = mesh.GetInstanceID();
            if (!s_PackedMeshPathsByInstanceId.TryGetValue(iid, out string relPath) || string.IsNullOrEmpty(relPath))
                return mesh.m_Vertices != null && mesh.m_Vertices.Length > 0;

            string clean = relPath.TrimStart('/');
            string fullPath = Path.Combine(s_DataDir, "unbound", clean);
            if (!File.Exists(fullPath))
                fullPath = Path.Combine(s_DataDir, clean);
            if (!File.Exists(fullPath))
                return false;

            try
            {
                byte[] bytes = File.ReadAllBytes(fullPath);
                if (!PopulateMeshFromUmesh(mesh, bytes))
                    return false;
                s_PackedMeshPathsByInstanceId.Remove(iid);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed hydrating .umesh '{relPath}': {e.Message}");
                return false;
            }
        }

        internal static bool PopulateMeshFromUmesh(Mesh mesh, byte[] bytes)
        {
            if (mesh == null || bytes == null || bytes.Length < 16) return false;
            if (bytes[0] != (byte)'U' || bytes[1] != (byte)'M' || bytes[2] != (byte)'S' || bytes[3] != (byte)'H')
                return false;

            uint version = BitConverter.ToUInt32(bytes, 4);
            int off;
            int vcount;
            int subCount;
            int bwCount = 0;
            int bpCount = 0;
            if (version == 1)
            {
                vcount = (int)BitConverter.ToUInt32(bytes, 8);
                subCount = 1;
                off = 16;
            }
            else if (version == 2)
            {
                if (bytes.Length < 24) return false;
                vcount = (int)BitConverter.ToUInt32(bytes, 8);
                subCount = (int)BitConverter.ToUInt32(bytes, 12);
                bwCount = (int)BitConverter.ToUInt32(bytes, 16);
                bpCount = (int)BitConverter.ToUInt32(bytes, 20);
                off = 24;
            }
            else
            {
                return false;
            }

            if (vcount < 0 || subCount < 0 || bwCount < 0 || bpCount < 0) return false;
            if (off + (long)vcount * 48L > bytes.Length) return false;

            var verts = new Vector3[vcount];
            var norms = new Vector3[vcount];
            var uvs = new Vector4[vcount];
            var cols = new Color32[vcount];
            for (int i = 0; i < vcount; i++)
            {
                verts[i] = new Vector3(
                    BitConverter.ToSingle(bytes, off),
                    BitConverter.ToSingle(bytes, off + 4),
                    BitConverter.ToSingle(bytes, off + 8));
                norms[i] = new Vector3(
                    BitConverter.ToSingle(bytes, off + 12),
                    BitConverter.ToSingle(bytes, off + 16),
                    BitConverter.ToSingle(bytes, off + 20));
                uvs[i] = new Vector4(
                    BitConverter.ToSingle(bytes, off + 24),
                    BitConverter.ToSingle(bytes, off + 28),
                    0f, 0f);
                float r = BitConverter.ToSingle(bytes, off + 32);
                float g = BitConverter.ToSingle(bytes, off + 36);
                float b = BitConverter.ToSingle(bytes, off + 40);
                float a = BitConverter.ToSingle(bytes, off + 44);
                cols[i] = new Color32(
                    (byte)Math.Clamp((int)MathF.Round(r * 255f), 0, 255),
                    (byte)Math.Clamp((int)MathF.Round(g * 255f), 0, 255),
                    (byte)Math.Clamp((int)MathF.Round(b * 255f), 0, 255),
                    (byte)Math.Clamp((int)MathF.Round(a * 255f), 0, 255));
                off += 48;
            }

            mesh.m_Vertices = verts;
            mesh.m_Normals = norms;
            mesh.m_UVs[0] = uvs;
            mesh.m_UVDimensions[0] = 2;
            mesh.m_Colors = cols;
            mesh.m_SubMeshes.Clear();

            if (version == 1)
            {
                int icount = (int)BitConverter.ToUInt32(bytes, 12);
                if (icount < 0 || off + (long)icount * 4L > bytes.Length) return false;
                var idxs = new int[icount];
                for (int i = 0; i < icount; i++)
                {
                    idxs[i] = (int)BitConverter.ToUInt32(bytes, off);
                    off += 4;
                }
                var sub = new Mesh.SubMesh { Indices = idxs };
                sub.Measure(verts);
                mesh.m_SubMeshes.Add(sub);
            }
            else
            {
                for (int s = 0; s < subCount; s++)
                {
                    if (off + 4 > bytes.Length) return false;
                    int icount = (int)BitConverter.ToUInt32(bytes, off);
                    off += 4;
                    if (icount < 0 || off + (long)icount * 4L > bytes.Length) return false;
                    var idxs = new int[icount];
                    for (int i = 0; i < icount; i++)
                    {
                        idxs[i] = (int)BitConverter.ToUInt32(bytes, off);
                        off += 4;
                    }
                    var sub = new Mesh.SubMesh { Indices = idxs };
                    sub.Measure(verts);
                    mesh.m_SubMeshes.Add(sub);
                }

                if (bwCount > 0)
                {
                    if (off + (long)bwCount * 32L > bytes.Length) return false;
                    var bws = new BoneWeight[bwCount];
                    for (int i = 0; i < bwCount; i++)
                    {
                        bws[i] = new BoneWeight
                        {
                            weight0 = BitConverter.ToSingle(bytes, off),
                            weight1 = BitConverter.ToSingle(bytes, off + 4),
                            weight2 = BitConverter.ToSingle(bytes, off + 8),
                            weight3 = BitConverter.ToSingle(bytes, off + 12),
                            boneIndex0 = BitConverter.ToInt32(bytes, off + 16),
                            boneIndex1 = BitConverter.ToInt32(bytes, off + 20),
                            boneIndex2 = BitConverter.ToInt32(bytes, off + 24),
                            boneIndex3 = BitConverter.ToInt32(bytes, off + 28),
                        };
                        off += 32;
                    }
                    mesh.m_BoneWeights = bws;
                }

                if (bpCount > 0)
                {
                    if (off + (long)bpCount * 64L > bytes.Length) return false;
                    var bps = new Matrix4x4[bpCount];
                    for (int i = 0; i < bpCount; i++)
                    {
                        Matrix4x4 m = default;
                        m.m00 = BitConverter.ToSingle(bytes, off);
                        m.m10 = BitConverter.ToSingle(bytes, off + 4);
                        m.m20 = BitConverter.ToSingle(bytes, off + 8);
                        m.m30 = BitConverter.ToSingle(bytes, off + 12);
                        m.m01 = BitConverter.ToSingle(bytes, off + 16);
                        m.m11 = BitConverter.ToSingle(bytes, off + 20);
                        m.m21 = BitConverter.ToSingle(bytes, off + 24);
                        m.m31 = BitConverter.ToSingle(bytes, off + 28);
                        m.m02 = BitConverter.ToSingle(bytes, off + 32);
                        m.m12 = BitConverter.ToSingle(bytes, off + 36);
                        m.m22 = BitConverter.ToSingle(bytes, off + 40);
                        m.m32 = BitConverter.ToSingle(bytes, off + 44);
                        m.m03 = BitConverter.ToSingle(bytes, off + 48);
                        m.m13 = BitConverter.ToSingle(bytes, off + 52);
                        m.m23 = BitConverter.ToSingle(bytes, off + 56);
                        m.m33 = BitConverter.ToSingle(bytes, off + 60);
                        bps[i] = m;
                        off += 64;
                    }
                    mesh.bindposes = bps;
                }
            }

            mesh.m_PositionsVersion++;
            mesh.m_IndicesVersion++;
            mesh.m_DeferredModel = false;
            mesh.m_DeformVersion++;
            mesh.m_Dirty = true;
            mesh.RecalculateBounds();
            return true;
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
                            info.ManagedMesh = CreateManagedPackedMesh(info);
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

        internal static bool IsPackedCubemap(string guid)
            => !string.IsNullOrEmpty(guid)
                && s_TexturesByGuid.TryGetValue(guid, out var info)
                && info.IsCubemap;

        internal static Cubemap ResolveCubemap(string guid)
        {
            if (string.IsNullOrEmpty(guid) || !s_TexturesByGuid.TryGetValue(guid, out var info))
                return null;
            if (info.ManagedCubemap == null)
            {
                var cube = new Cubemap(Math.Max(1, Math.Min(info.Width, info.Height)), TextureFormat.RGBA32, mipChain: false);
                cube.name = info.Name;
                info.ManagedCubemap = cube;
                s_PackedTexPathsByInstanceId[cube.GetInstanceID()] = info.PackPath;
            }
            return info.ManagedCubemap;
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
                mat.SetFloat(MobileMaterialResolver.PropMetallic, info.Metallic);
                mat.SetFloat(MobileMaterialResolver.PropGlossiness, info.Smoothness);
                if (!string.IsNullOrEmpty(info.BumpTexGuid))
                {
                    var bumpTex = ResolveTexture(info.BumpTexGuid);
                    if (bumpTex != null) mat.SetTexture(MobileMaterialResolver.PropBumpMap, bumpTex);
                }
                if (info.BumpScale != 1f) mat.SetFloat(MobileMaterialResolver.PropBumpScale, info.BumpScale);
                if (info.Cutoff > 0f) mat.SetFloat(MobileMaterialResolver.PropCutoff, info.Cutoff);
                if (info.AlphaTest)
                {
                    mat.EnableKeyword("_ALPHATEST_ON");
                    if (mat.renderQueue < 2400) mat.renderQueue = 2450;
                }
                if (info.AlphaBlend && mat.renderQueue < 3000)
                    mat.renderQueue = 3000;
                if (info.EmissionEnabled)
                {
                    mat.EnableKeyword("_EMISSION");
                    mat.SetColor(MobileMaterialResolver.PropEmissionColor, info.Emission);
                }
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
                    var (fid, _) = list[i];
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

        internal static void SubmitFrame() =>
            MobileFramePipeline.SubmitFrame(s_RenderBackend, Math.Max(1, Screen.width), Math.Max(1, Screen.height));

        sealed class IosRenderBackend : IMobileRenderBackend
        {
            public bool UseUberLitPacking => true;
            public bool SupportsPassLightingAndShadows => true;

            public void BeginFrame(int width, int height)
            {
                s_FrameDynamicMeshCursor = DynamicMeshIdBase;
                PruneReleasedRenderTargets();

                int rawCount = MobileFramePipeline.CollectRawLights(-1, filterByMaskAndBaked: false, out var rawLights);
                int lightCount;
                fixed (MobileRawSceneLight* rPtr = rawLights)
                fixed (IosLightData* lPtr = s_LightBuf)
                    lightCount = unbound_ios_pack_lights(rPtr, rawCount, lPtr, s_LightBuf.Length);

                var ambColor = RenderSettings.ambientLight.linear;
                float* ambient = stackalloc float[4];
                ambient[0] = Math.Max(ambColor.r, 0.16f);
                ambient[1] = Math.Max(ambColor.g, 0.18f);
                ambient[2] = Math.Max(ambColor.b, 0.22f);
                ambient[3] = 1f;

                fixed (IosLightData* lightsPtr = s_LightBuf)
                    unbound_ios_gfx_begin_frame(lightsPtr, (uint)lightCount, ambient);
            }

            public ulong EnsureRenderTarget(RenderTexture rt) => IosRenderBridge.EnsureRenderTarget(rt);

            public void BeginPass(
                ulong targetTexId,
                uint targetWidth,
                uint targetHeight,
                bool isOverlay,
                uint clearFlags,
                Color clearColor,
                float* viewProj16,
                Vector3 cameraPos)
            {
                s_PassDrawCount = 0;
                float* clearBuf = stackalloc float[4];
                clearBuf[0] = clearColor.r; clearBuf[1] = clearColor.g; clearBuf[2] = clearColor.b; clearBuf[3] = clearColor.a;
                float* camPosBuf = stackalloc float[4];
                camPosBuf[0] = cameraPos.x; camPosBuf[1] = cameraPos.y; camPosBuf[2] = cameraPos.z; camPosBuf[3] = 1f;

                if (targetTexId != 0)
                    unbound_ios_gfx_begin_pass_target((uint)targetTexId, targetWidth, targetHeight, clearFlags, clearBuf, viewProj16, camPosBuf);
                else
                    unbound_ios_gfx_begin_pass(clearFlags, clearBuf, viewProj16, camPosBuf);
                if (isOverlay)
                    unbound_ios_gfx_mark_pass_overlay();
            }

            public void EndPass()
            {
                if (s_PassDrawCount > 0)
                {
                    fixed (IosDrawItem* ptr = s_DrawBuf)
                        unbound_ios_gfx_submit_pass_draws(ptr, (uint)s_PassDrawCount);
                    s_PassDrawCount = 0;
                }
            }

            public void FinishFrame(
                int displayCameraCount,
                int activeRendererCount,
                int opaqueCount,
                int transparentCount,
                int worldDraws,
                int overlayDraws)
            {
                int totalDraws = worldDraws + overlayDraws;
                if (!s_LoggedSceneDraws && totalDraws > 5)
                {
                    s_LoggedSceneDraws = true;
                    Debug.Log($"[IosRenderBridge] Multi-pass frame: cams={displayCameraCount} activeR={activeRendererCount} opq={opaqueCount} trn={transparentCount} world={worldDraws} overlay={overlayDraws} total={totalDraws}");
                }

                for (int i = 0; i < s_DirtyMeshesThisFrame.Count; i++)
                    s_DirtyMeshesThisFrame[i].m_Dirty = false;
                s_DirtyMeshesThisFrame.Clear();

                unbound_ios_gfx_finish_frame();
            }

            public void SortDrawKeys(
                MobileDrawSortKey* keys,
                int count,
                uint* outOpaque,
                out int opaqueCount,
                uint* outTransparent,
                out int transparentCount)
            {
                int opq = 0, trn = 0;
                unbound_ios_sort_draw_keys(keys, count, outOpaque, &opq, outTransparent, &trn);
                opaqueCount = opq;
                transparentCount = trn;
            }

            public void SubmitPassLighting(in MobileSceneLightingInput input, MobileRawSceneLight* lights, int lightCount)
            {
                MobileSceneLightingInput copy = input;
                unbound_ios_build_and_set_pass_lighting(&copy, lights, lightCount);
            }

            public void PrepareMeshForCpu(Mesh mesh) => EnsurePackedMeshLoadedOnCpu(mesh);

            public bool IsPackedMesh(Mesh mesh) => s_PackedMeshPathsByInstanceId.ContainsKey(mesh.GetInstanceID());

            public MobilePackedMaterialMeta GetPackedMaterialMeta(Material mat) =>
                mat != null && s_MaterialMetaByInstanceId.TryGetValue(mat.GetInstanceID(), out var meta) ? meta : null;

            public int EmitSprite(SpriteRenderer sr, Material mat, in MobileMaterialResolution resolved)
            {
                var sp = sr.sprite;
                if (sp == null || sp.texture == null) return 0;
                EnsureSpriteQuadMesh();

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
                var model = sr.transform.localToWorldMatrix * local;

                uint texId = resolved.Texture != null ? EnsureTextureUploaded(resolved.Texture) : 0u;
                float tw = Math.Max(1f, tex.width);
                float th = Math.Max(1f, tex.height);
                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var item = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref item, in model, resolved.Tint, resolved.OutlineOrEmission,
                    new Vector4(sp.rect.width / tw, sp.rect.height / th, sp.rect.x / tw, sp.rect.y / th),
                    resolved.Mode, resolved.ModeParams, s_SpriteQuadMeshId, texId,
                    resolved.StateFlags & ~(3UL << MobileDrawState.StateCullModeShift),
                    hasClip: false, 0f, 0f, 0f, 0f);
                return 1;
            }

            public int EmitMeshSubmesh(
                Mesh mesh,
                int subMeshIndex,
                Material mat,
                Texture overrideTexture,
                Color color,
                in Matrix4x4 model,
                int queue,
                bool isDynamic,
                bool castShadows,
                bool receiveShadows,
                in MobileMaterialResolution resolved)
            {
                uint meshId = EnsureMeshUploaded(mesh, subMeshIndex);
                if (meshId == 0) return 0;
                uint texId = resolved.Texture != null ? EnsureTextureUploaded(resolved.Texture) : 0u;

                Vector4 st = new Vector4(1f, 1f, 0f, 0f);
                if (mat != null)
                {
                    var sc = mat.mainTextureScale;
                    var of = mat.mainTextureOffset;
                    st = new Vector4(sc.x != 0f ? sc.x : 1f, sc.y != 0f ? sc.y : 1f, of.x, of.y);
                }

                ulong stateFlags = resolved.StateFlags;
                Color outOrEmis = resolved.OutlineOrEmission;
                Vector4 modeParams = resolved.ModeParams;
                uint bumpTexId = 0;
                Vector4 pbrExtra = Vector4.zero;

                if (resolved.Mode == MobileDrawState.DrawModeLit3D)
                {
                    MobileMaterialResolver.ResolveLit3DPbr(mat, GetPackedMaterialMeta(mat), queue, out var pbr);
                    if (pbr.BumpMap != null)
                        bumpTexId = EnsureTextureUploaded(pbr.BumpMap);
                    outOrEmis = pbr.EmissionEnabled ? pbr.EmissionLinear : Color.clear;
                    modeParams = new Vector4(pbr.Metallic, pbr.Smoothness, pbr.NormalScale, 0f);
                    pbrExtra = new Vector4(
                        receiveShadows ? 1f : 0f,
                        bumpTexId != 0 ? 1f : 0f,
                        pbr.AlphaCutoff,
                        pbr.IsLegacyBlinn ? 1f : 0f);
                    stateFlags |= MobileDrawState.StateLit3DPipeline;
                    if (castShadows && queue <= 2500)
                        stateFlags |= MobileDrawState.StateCastShadows;
                    if (receiveShadows)
                        stateFlags |= MobileDrawState.StateReceiveShadows;
                }

                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var item = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref item, in model, resolved.Tint, outOrEmis, st,
                    resolved.Mode, modeParams, meshId, texId, stateFlags,
                    hasClip: false, 0f, 0f, 0f, 0f, bumpTexId, pbrExtra);

                int iid = mesh.GetInstanceID();
                if (mesh.m_Dirty && !s_PackedMeshPathsByInstanceId.ContainsKey(iid))
                    s_DirtyMeshesThisFrame.Add(mesh);
                return 1;
            }

            public int EmitParticleGeometry(ParticleSystemRenderer.Geometry geom, Material mat, in MobileMaterialResolution resolved)
            {
                uint meshId = UploadDynamicParticleGeometry(geom);
                if (meshId == 0) return 0;
                uint texId = resolved.Texture != null ? EnsureTextureUploaded(resolved.Texture) : 0u;
                var identity = Matrix4x4.identity;
                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var item = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref item, in identity, resolved.Tint, resolved.OutlineOrEmission,
                    new Vector4(1f, 1f, 0f, 0f), resolved.Mode, resolved.ModeParams, meshId, texId,
                    resolved.StateFlags & ~(3UL << MobileDrawState.StateCullModeShift),
                    hasClip: false, 0f, 0f, 0f, 0f);
                return 1;
            }

            public int EmitLineStrip(LineStrip strip, Material mat, in MobileMaterialResolution resolved)
            {
                uint meshId = UploadDynamicLineStrip(strip);
                if (meshId == 0) return 0;
                uint texId = resolved.Texture != null ? EnsureTextureUploaded(resolved.Texture) : 0u;
                var identity = Matrix4x4.identity;
                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var item = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref item, in identity, resolved.Tint, resolved.OutlineOrEmission,
                    new Vector4(1f, 1f, 0f, 0f), resolved.Mode, resolved.ModeParams, meshId, texId,
                    resolved.StateFlags & ~(3UL << MobileDrawState.StateCullModeShift),
                    hasClip: false, 0f, 0f, 0f, 0f);
                return 1;
            }

            public int EmitSkybox(in ShaderLab.MobileSkyboxParams sky)
            {
                EnsureSkyboxMeshesUploaded();
                var scaleVec = new Vector3(sky.CubeScale, sky.CubeScale, sky.CubeScale);

                if (sky.Kind == MobileSkyboxKind.Procedural)
                {
                    var model = Matrix4x4.TRS(sky.CameraPos, Quaternion.identity, scaleVec);
                    EnsureDrawCapacity(s_PassDrawCount + 1);
                    ref var item = ref s_DrawBuf[s_PassDrawCount++];
                    WriteDrawItem(
                        ref item, in model,
                        new Color(sky.SkyTint.r, sky.SkyTint.g, sky.SkyTint.b, sky.Exposure),
                        new Color(sky.GroundColor.r, sky.GroundColor.g, sky.GroundColor.b, sky.AtmosphereThickness),
                        new Vector4(sky.ToSun.x, sky.ToSun.y, sky.ToSun.z, sky.SunSize),
                        MobileDrawState.DrawModeSkyboxProcedural,
                        new Vector4(sky.SunDisk, sky.SunConvergence, sky.SunIntensity, 0f),
                        s_SkyboxCubeMeshId, 0u, MobileDrawState.SkyboxStateFlags,
                        hasClip: false, 0f, 0f, 0f, 0f);
                    return 1;
                }

                var rotModel = Matrix4x4.TRS(sky.CameraPos, Quaternion.Euler(0f, -sky.RotationDeg, 0f), scaleVec);
                if (sky.Kind == MobileSkyboxKind.SixSided)
                {
                    for (int f = 0; f < 6; f++)
                    {
                        Texture faceTex = ShaderLab.GetSkyboxFaceTexture(sky.Material, f);
                        uint faceTexId = faceTex != null ? EnsureTextureUploaded(faceTex) : 0u;
                        EnsureDrawCapacity(s_PassDrawCount + 1);
                        ref var item = ref s_DrawBuf[s_PassDrawCount++];
                        WriteDrawItem(
                            ref item, in rotModel,
                            new Color(sky.Tint.r, sky.Tint.g, sky.Tint.b, 1f),
                            Color.clear, new Vector4(1f, 1f, 0f, 0f),
                            MobileDrawState.DrawModeSkyboxSixSided,
                            new Vector4(sky.Exposure, 0f, 0f, 0f),
                            s_SkyboxFaceMeshIds[f], faceTexId, MobileDrawState.SkyboxStateFlags,
                            hasClip: false, 0f, 0f, 0f, 0f);
                    }
                    return 6;
                }

                uint panoTexId = sky.PanoramicTex != null ? EnsureTextureUploaded(sky.PanoramicTex) : 0u;
                if (panoTexId == 0u) return 0;
                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var panoItem = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref panoItem, in rotModel,
                    new Color(sky.Tint.r, sky.Tint.g, sky.Tint.b, 1f),
                    Color.clear, new Vector4(1f, 1f, 0f, 0f),
                    MobileDrawState.DrawModeSkyboxPanoramic,
                    new Vector4(sky.Exposure, 0f, 0f, 0f),
                    s_SkyboxCubeMeshId, panoTexId, MobileDrawState.SkyboxStateFlags,
                    hasClip: false, 0f, 0f, 0f, 0f);
                return 1;
            }

            public int EmitCanvasSubmesh(
                CanvasRenderer cr,
                Mesh mesh,
                int subMeshIndex,
                int[] indices,
                in Matrix4x4 model,
                in MobileMaterialResolution resolved,
                bool hasClip,
                float clipMinX,
                float clipMinY,
                float clipMaxX,
                float clipMaxY)
            {
                uint meshId = EnsureCanvasMeshUploaded(cr);
                if (meshId == 0) return 0;
                uint texId = resolved.Texture != null ? EnsureTextureUploaded(resolved.Texture) : 0u;
                EnsureDrawCapacity(s_PassDrawCount + 1);
                ref var item = ref s_DrawBuf[s_PassDrawCount++];
                WriteDrawItem(
                    ref item, in model, resolved.Tint, resolved.OutlineOrEmission,
                    new Vector4(1f, 1f, 0f, 0f), resolved.Mode, resolved.ModeParams, meshId, texId,
                    resolved.StateFlags & ~(3UL << MobileDrawState.StateCullModeShift),
                    hasClip, clipMinX, clipMinY, clipMaxX, clipMaxY);
                return 1;
            }
        }

        static void EnsureSkyboxMeshesUploaded()
        {
            if (s_SkyboxCubeMeshId != 0) return;
            s_SkyboxCubeMeshId = s_NextNativeMeshId++;
            uint faceBase = s_NextNativeMeshId;
            s_NextNativeMeshId += 6;
            for (int f = 0; f < 6; f++)
                s_SkyboxFaceMeshIds[f] = faceBase + (uint)f;
            unbound_ios_gfx_ensure_skybox_meshes(s_SkyboxCubeMeshId, faceBase);
        }

        static uint UploadDynamicParticleGeometry(ParticleSystemRenderer.Geometry geom)
        {
            int vLen = geom.VertexCount;
            int iLen = geom.IndexCount;
            if (vLen <= 0 || iLen < 3) return 0;

            var verts = geom.Positions;
            var normals = geom.Normals;
            var uvs = geom.Uvs;
            var cols = geom.Colors;
            var indices = geom.Indices;

            if (s_VertScratch.Length < vLen) s_VertScratch = new IosVertex[vLen];
            if (s_IdxScratch.Length < iLen) s_IdxScratch = new uint[iLen];

            var lut = s_SrgbByteToLinear;
            for (int i = 0; i < vLen; i++)
            {
                var v = verts[i];
                var n = (normals != null && i < normals.Length) ? normals[i] : Vector3.forward;
                Vector4 uv = (uvs != null && i < uvs.Length) ? uvs[i] : Vector4.zero;
                var c = (cols != null && i < cols.Length) ? cols[i] : new Color32(255, 255, 255, 255);
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = n.x, Ny = n.y, Nz = n.z,
                    U = uv.x, V = uv.y,
                    Cr = lut[c.r], Cg = lut[c.g], Cb = lut[c.b], Ca = c.a * (1f / 255f),
                };
            }
            for (int i = 0; i < iLen; i++)
                s_IdxScratch[i] = (uint)indices[i];

            uint meshId = AllocateFrameDynamicMeshId();
            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
                unbound_ios_gfx_upload_mesh(meshId, vp, (uint)vLen, ip, (uint)iLen);
            return meshId;
        }

        static uint UploadDynamicLineStrip(LineStrip strip)
        {
            int vLen = strip.VertexCount;
            int iLen = strip.IndexCount;
            if (vLen <= 0 || iLen < 3) return 0;

            var verts = strip.Positions;
            var normals = strip.Normals;
            var uvs = strip.Uvs;
            var cols = strip.Colors;
            var indices = strip.Indices;

            if (s_VertScratch.Length < vLen) s_VertScratch = new IosVertex[vLen];
            if (s_IdxScratch.Length < iLen) s_IdxScratch = new uint[iLen];

            var lut = s_SrgbByteToLinear;
            for (int i = 0; i < vLen; i++)
            {
                var v = verts[i];
                var n = (strip.Lighting && normals != null && i < normals.Length) ? normals[i] : Vector3.forward;
                var uv = (uvs != null && i < uvs.Length) ? uvs[i] : Vector2.zero;
                var c = (cols != null && i < cols.Length) ? cols[i] : new Color32(255, 255, 255, 255);
                s_VertScratch[i] = new IosVertex
                {
                    Px = v.x, Py = v.y, Pz = v.z,
                    Nx = n.x, Ny = n.y, Nz = n.z,
                    U = uv.x, V = uv.y,
                    Cr = lut[c.r], Cg = lut[c.g], Cb = lut[c.b], Ca = c.a * (1f / 255f),
                };
            }
            for (int i = 0; i < iLen; i++)
                s_IdxScratch[i] = (uint)indices[i];

            uint meshId = AllocateFrameDynamicMeshId();
            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
                unbound_ios_gfx_upload_mesh(meshId, vp, (uint)vLen, ip, (uint)iLen);
            return meshId;
        }

        static uint AllocateFrameDynamicMeshId()
        {
            uint id = s_FrameDynamicMeshCursor++;
            if (s_FrameDynamicMeshCursor >= 1000)
                s_FrameDynamicMeshCursor = DynamicMeshIdBase;
            return id;
        }

        static void WriteDrawItem(
            ref IosDrawItem item,
            in Matrix4x4 model,
            Color tint,
            Color outOrEmis,
            Vector4 uvSt,
            uint mode,
            Vector4 modeParams,
            uint meshId,
            uint texId,
            ulong stateFlags,
            bool hasClip,
            float clipMinX,
            float clipMinY,
            float clipMaxX,
            float clipMaxY,
            uint bumpTexId = 0,
            Vector4 pbrExtra = default)
        {
            item = default;
            fixed (float* dst = item.Model)
                MobileMath.WriteMatrixColumnMajor(in model, dst);
            var lin = tint.linear;
            item.BaseR = lin.r;
            item.BaseG = lin.g;
            item.BaseB = lin.b;
            item.BaseA = tint.a;

            if (mode == MobileDrawState.DrawModeTmpSdf)
            {
                var linOut = outOrEmis.linear;
                item.OutOrEmisR = linOut.r;
                item.OutOrEmisG = linOut.g;
                item.OutOrEmisB = linOut.b;
                item.OutOrEmisA = outOrEmis.a;
            }
            else if (mode == MobileDrawState.DrawModeLit3D)
            {
                // Emission RGB is already linear from MobileMaterialResolver.ResolveLit3DPbr; A = enabled flag (0/1).
                item.OutOrEmisR = outOrEmis.r;
                item.OutOrEmisG = outOrEmis.g;
                item.OutOrEmisB = outOrEmis.b;
                item.OutOrEmisA = outOrEmis.a;
            }
            else
            {
                var linEm = new Color(outOrEmis.r, outOrEmis.g, outOrEmis.b, 1f).linear;
                item.OutOrEmisR = linEm.r;
                item.OutOrEmisG = linEm.g;
                item.OutOrEmisB = linEm.b;
                item.OutOrEmisA = outOrEmis.a;
            }

            item.StX = uvSt.x;
            item.StY = uvSt.y;
            item.StZ = uvSt.z;
            item.StW = uvSt.w;

            item.ParamX = mode;
            item.ParamY = modeParams.x;
            item.ParamZ = modeParams.y;
            item.ParamW = modeParams.z;

            if (hasClip)
            {
                item.ClipMinX = clipMinX;
                item.ClipMinY = clipMinY;
                item.ClipMaxX = clipMaxX;
                item.ClipMaxY = clipMaxY;
            }
            else
            {
                item.ClipMinX = -1e9f;
                item.ClipMinY = -1e9f;
                item.ClipMaxX = 1e9f;
                item.ClipMaxY = 1e9f;
            }

            item.PbrExtraX = pbrExtra.x;
            item.PbrExtraY = pbrExtra.y;
            item.PbrExtraZ = pbrExtra.z;
            item.PbrExtraW = pbrExtra.w;

            item.MeshId = meshId;
            item.TextureId = texId;
            item.BumpTextureId = bumpTexId;
            item.Pad = 0;
            item.StateFlags = stateFlags;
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

            if (s_VertScratch.Length < vcount) s_VertScratch = new IosVertex[vcount];
            if (s_IdxScratch.Length < icount) s_IdxScratch = new uint[icount];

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
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)vcount, ip, (uint)icount);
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
            int vcount = mesh.m_StreamVertexCount >= 0
                ? Math.Min(mesh.m_StreamVertexCount, verts.Length)
                : verts.Length;
            int icount = mesh.m_StreamIndexCount >= 0 && subMeshIndex == 0
                ? Math.Min(mesh.m_StreamIndexCount, tris.Length)
                : (mesh.m_StreamVertexCount >= 0 && sub.StreamIndexCount >= 0
                    ? Math.Min(sub.StreamIndexCount, tris.Length)
                    : tris.Length);
            if (vcount <= 0 || icount <= 0)
                return 0;

            Renderer.ComputeSubmeshVertexSlice(mesh, subMeshIndex, vcount, icount, out int firstV, out int sliceV, out int idxOffset);
            if (s_VertScratch.Length < sliceV) s_VertScratch = new IosVertex[sliceV];
            if (s_IdxScratch.Length < icount) s_IdxScratch = new uint[icount];

            var lut = s_SrgbByteToLinear;
            for (int i = 0; i < sliceV; i++)
            {
                int vi = firstV + i;
                var v = verts[vi];
                var n = (norms != null && vi < norms.Length) ? norms[vi] : Vector3.up;
                float ux = 0f, uy = 0f;
                if (uvs != null && vi < uvs.Length)
                {
                    ux = uvs[vi].x;
                    uy = uvs[vi].y;
                }
                float crR = 1f, crG = 1f, crB = 1f, crA = 1f;
                if (cols != null && vi < cols.Length)
                {
                    var c = cols[vi];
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
            for (int i = 0; i < icount; i++)
                s_IdxScratch[i] = (uint)(tris[i] + idxOffset);

            fixed (IosVertex* vp = s_VertScratch)
            fixed (uint* ip = s_IdxScratch)
                unbound_ios_gfx_upload_mesh(nativeId, vp, (uint)sliceV, ip, (uint)icount);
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

        static void PruneReleasedRenderTargets()
        {
            for (int i = s_TrackedRenderTextures.Count - 1; i >= 0; i--)
            {
                var rt = s_TrackedRenderTextures[i];
                if (rt == null || rt.m_Destroyed || !rt.IsCreated())
                {
                    if (rt != null)
                    {
                        int iid = rt.GetInstanceID();
                        if (s_RenderTargets.Remove(iid, out var entry))
                            unbound_ios_gfx_release_texture(entry.NativeId);
                    }
                    int last = s_TrackedRenderTextures.Count - 1;
                    s_TrackedRenderTextures[i] = s_TrackedRenderTextures[last];
                    s_TrackedRenderTextures.RemoveAt(last);
                }
            }
        }

        static uint EnsureRenderTarget(RenderTexture rt)
        {
            if (rt == null || rt.m_Destroyed) return 0;
            if (!rt.IsCreated()) rt.Create();
            int iid = rt.GetInstanceID();
            int w = Math.Max(1, rt.width);
            int h = Math.Max(1, rt.height);
            uint wrap = rt.wrapMode == TextureWrapMode.Clamp ? 1u : 0u;
            uint filter = rt.filterMode == FilterMode.Point ? 0u : 1u;
            if (s_RenderTargets.TryGetValue(iid, out var entry))
            {
                if (entry.Width == w && entry.Height == h && entry.Wrap == wrap && entry.Filter == filter)
                    return entry.NativeId;
                entry.Width = w;
                entry.Height = h;
                entry.Wrap = wrap;
                entry.Filter = filter;
                s_RenderTargets[iid] = entry;
                unbound_ios_gfx_ensure_render_target(entry.NativeId, (uint)w, (uint)h, wrap, filter);
                return entry.NativeId;
            }

            uint nativeId = s_NextNativeTexId++;
            s_RenderTargets[iid] = new RtCacheEntry
            {
                NativeId = nativeId,
                Width = w,
                Height = h,
                Wrap = wrap,
                Filter = filter,
            };
            s_TrackedRenderTextures.Add(rt);
            unbound_ios_gfx_ensure_render_target(nativeId, (uint)w, (uint)h, wrap, filter);
            return nativeId;
        }

        static uint EnsureTextureUploaded(Texture genericTex)
        {
            if (genericTex == null) return 0;
            if (genericTex is RenderTexture rt)
                return EnsureRenderTarget(rt);

            int iid = genericTex.GetInstanceID();
            if (genericTex is not Texture2D tex)
            {
                if (s_UploadedTextures.TryGetValue(iid, out uint existingGeneric))
                    return existingGeneric;
                if (s_PackedTexPathsByInstanceId.TryGetValue(iid, out string relPathGeneric) && !string.IsNullOrEmpty(relPathGeneric))
                {
                    uint nativeIdGeneric = s_NextNativeTexId++;
                    var pathBytes = Encoding.UTF8.GetBytes(relPathGeneric + "\0");
                    fixed (byte* p = pathBytes)
                    {
                        if (unbound_ios_gfx_load_packed_texture(nativeIdGeneric, p) == 0)
                        {
                            s_UploadedTextures[iid] = nativeIdGeneric;
                            return nativeIdGeneric;
                        }
                    }
                }
                return 0;
            }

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
                unbound_ios_gfx_upload_texture_rgba(nativeId, (uint)w, (uint)h, isSrgb ? 1 : 0, wrap, filter, bp, (uint)byteLen);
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

        static Vector3 ReadVec3(JsonElement el, Vector3 fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 3) return fallback;
            return new Vector3(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle());
        }

        static Vector2 ReadVec2(JsonElement el, Vector2 fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 2) return fallback;
            return new Vector2(el[0].GetSingle(), el[1].GetSingle());
        }
    }
}
