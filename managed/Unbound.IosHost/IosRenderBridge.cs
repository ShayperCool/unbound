using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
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
    internal struct IosLocalLight
    {
        public float PosX, PosY, PosZ, Range;
        public float ColR, ColG, ColB, LightType;
        public float DirX, DirY, DirZ, CosOuter;
    }

    /// <summary>Matches <c>IosSceneLighting</c> (416 bytes, std140) in <c>crates/unbound-ios/src/gfx.rs</c>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct IosSceneLighting
    {
        public float CamX, CamY, CamZ, CamW;
        public float AmbSkyR, AmbSkyG, AmbSkyB, AmbMode;
        public float AmbEqR, AmbEqG, AmbEqB, AmbEqW;
        public float AmbGndR, AmbGndG, AmbGndB, AmbGndW;
        public float DirX, DirY, DirZ, DirEnabled;
        public float DirColR, DirColG, DirColB, ShadowStrength;
        public float FogR, FogG, FogB, FogMode;
        public float FogStart, FogEnd, FogDensity, LocalLightCount;
        public fixed float ShadowVp[16];
        public float ShadowBias, ShadowNormalBias, ShadowInvSize, ShadowsEnabled;
        public IosLocalLight Local0;
        public IosLocalLight Local1;
        public IosLocalLight Local2;
        public IosLocalLight Local3;
        public float SpotInner0, SpotInner1, SpotInner2, SpotInner3;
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

    internal sealed class PackedMaterialInfo
    {
        public string Name;
        public string ShaderName;
        public string ShaderKind;
        public Color Color;
        public Color Emission;
        public bool EmissionEnabled;
        public float Metallic;
        public float Smoothness;
        public string MainTexGuid;
        public Vector4 MainTexSt;
        public string BumpTexGuid;
        public float BumpScale = 1f;
        public float Cutoff;
        public bool AlphaTest;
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
    /// scene components (`Camera`, `Light`, `MeshRenderer`, `SkinnedMeshRenderer`, `SpriteRenderer`,
    /// `ParticleSystemRenderer`, `TrailRenderer`, `LineRenderer`, `Canvas`/`CanvasRenderer`/`Mask`)
    /// into `crates/unbound-ios` multi-pass Metal rendering with zero per-frame allocations.
    /// </summary>
    internal static unsafe class IosRenderBridge
    {
        const uint ClearNone = 0;
        const uint ClearDepthOnly = 1;
        const uint ClearColorAndDepth = 2;

        const uint DrawModeLit3D = 0;
        const uint DrawModeUnlit2D = 1;
        const uint DrawModeTmpSdf = 2;
        const uint DrawModeAlphaFont = 3;
        const uint DrawModePremul2D = 4;
        const uint DrawModePackedUi = 5;
        const uint DrawModeSkyboxProcedural = 6;
        const uint DrawModeSkyboxSixSided = 7;
        const uint DrawModeSkyboxPanoramic = 8;

        const ulong BlendAlpha = 0;
        const ulong BlendOpaque = 1;
        const ulong BlendPremul = 2;
        const ulong BlendAdditive = 3;
        const ulong BlendPremulAdditive = 4;
        const ulong BlendMultiply = 5;
        const ulong BlendScreen = 6;

        const ulong StateDepthWrite = 1UL << 3;
        const int StateDepthCompShift = 4;
        const ulong StateColorWriteOff = 1UL << 8;
        const int StateStencilCompShift = 9;
        const int StateStencilOpShift = 13;
        const int StateStencilRefShift = 17;
        const int StateStencilReadShift = 25;
        const int StateStencilWriteShift = 33;
        const ulong StateHasStencilMasks = 1UL << 41;
        const ulong StateDoubleSided = 1UL << 42;
        const ulong StateLit3DPipeline = 1UL << 44;
        const ulong StateCastShadows = 1UL << 45;
        const ulong StateReceiveShadows = 1UL << 46;

        static readonly int s_PropColor = Shader.PropertyToID("_Color");
        static readonly int s_PropBaseColor = Shader.PropertyToID("_BaseColor");
        static readonly int s_PropTintColor = Shader.PropertyToID("_TintColor");
        static readonly int s_PropMainTex = Shader.PropertyToID("_MainTex");
        static readonly int s_PropBaseMap = Shader.PropertyToID("_BaseMap");
        static readonly int s_PropMetallic = Shader.PropertyToID("_Metallic");
        static readonly int s_PropSmoothness = Shader.PropertyToID("_Smoothness");
        static readonly int s_PropGlossiness = Shader.PropertyToID("_Glossiness");
        static readonly int s_PropShininess = Shader.PropertyToID("_Shininess");
        static readonly int s_PropBumpMap = Shader.PropertyToID("_BumpMap");
        static readonly int s_PropBumpScale = Shader.PropertyToID("_BumpScale");
        static readonly int s_PropEmissionColor = Shader.PropertyToID("_EmissionColor");
        static readonly int s_PropCutoff = Shader.PropertyToID("_Cutoff");

        static bool TryGetMaterialFloat(Material mat, int propId, out float value)
        {
            if (mat.m_Floats.TryGetValue(propId, out value))
                return true;
            if (mat.HasProperty(propId))
            {
                value = mat.GetFloat(propId);
                return true;
            }
            value = 0f;
            return false;
        }

        static bool TryGetMaterialColor(Material mat, int propId, out Color color)
        {
            if (mat.m_Vectors.TryGetValue(propId, out var v))
            {
                color = new Color(v.x, v.y, v.z, v.w);
                return true;
            }
            if (mat.HasProperty(propId))
            {
                color = mat.GetColor(propId);
                return true;
            }
            color = default;
            return false;
        }

        static Texture TryGetMaterialTexture(Material mat, int propId)
        {
            if (mat.m_Textures.TryGetValue(propId, out var slot))
                return slot.Texture ? slot.Texture : null;
            return null;
        }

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
        static extern void unbound_ios_gfx_set_pass_lighting(IosSceneLighting* lighting);

        [DllImport("__Internal")]
        static extern void unbound_ios_gfx_mark_pass_overlay();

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

        static string s_DataDir = "";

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
        static readonly string[] s_SkyFacePropNames =
        {
            "_FrontTex", "_BackTex", "_LeftTex", "_RightTex", "_UpTex", "_DownTex"
        };

        // Transient dynamic mesh ID pool (100..999) reused every frame for particles, trails, and lines.
        const uint DynamicMeshIdBase = 100;
        static uint s_FrameDynamicMeshCursor;

        enum DrawEntryKind : byte
        {
            Sprite,
            MeshSubmesh,
            Particle,
            LineStrip,
            Canvas,
        }

        struct SortGroupLevel
        {
            public int Id;
            public int SortingLayer;
            public int SortingOrder;
            public float Distance;
        }

        struct DrawEntry
        {
            public DrawEntryKind Kind;
            public SpriteRenderer Sprite;
            public Mesh Mesh;
            public int Submesh;
            public bool CastShadows;
            public bool ReceiveShadows;
            public ParticleSystemRenderer.Geometry ParticleGeom;
            public LineStrip Strip;
            public Canvas Canvas;
            public Material Material;
            public Matrix4x4 Model;
            public Color Color;
            public int Queue;
            public int SortingLayer;
            public int SortingOrder;
            public float Distance;
            public int Sequence;
            public byte GroupDepth;
            public SortGroupLevel Group0;
            public SortGroupLevel Group1;
        }

        // Reusable per-frame staging buffers (zero per-frame allocations after warm-up).
        static IosLightData[] s_LightBuf = new IosLightData[8];
        static IosDrawItem[] s_DrawBuf = new IosDrawItem[128];
        static IosVertex[] s_VertScratch = new IosVertex[256];
        static uint[] s_IdxScratch = new uint[512];
        static byte[] s_PixelScratch = new byte[256];
        static Camera[] s_CameraScratch = new Camera[8];
        static Camera[] s_OffscreenCameraScratch = new Camera[4];
        static readonly List<Renderer> s_ActiveRenderers = new(256);
        static readonly List<SkinnedMeshRenderer> s_SkinnedBatchScratch = new(32);
        static readonly Light[] s_LocalLightScratch = new Light[4];
        static readonly float[] s_LocalLightDistScratch = new float[4];
        static readonly List<Mesh> s_DirtyMeshesThisFrame = new(64);
        static readonly List<DrawEntry> s_OpaqueDraws = new(64);
        static readonly List<DrawEntry> s_TransparentDraws = new(256);
        static readonly List<SortingGroup> s_GroupWalkScratch = new(8);
        static readonly List<Canvas> s_OverlayScratch = new(16);
        static readonly Comparison<DrawEntry> s_CompareOpaque = CompareOpaqueDraws;
        static readonly Comparison<DrawEntry> s_CompareTransparent = CompareTransparentDraws;
        static readonly Comparison<Canvas> s_CompareOverlayCanvases = CompareOverlayCanvases;
        static bool s_LoggedSceneDraws;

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
                        var bMin = hasMin ? ReadVec3(bMinEl, Vector3.zero) : Vector3.zero;
                        var bMax = hasMax ? ReadVec3(bMaxEl, Vector3.zero) : Vector3.zero;
                        bool hasBounds = hasMin && hasMax && (bMin != Vector3.zero || bMax != Vector3.zero);
                        s_MeshesByKey[prop.Name] = new PackedMeshInfo
                        {
                            Name = v.TryGetProperty("name", out var n) ? n.GetString() ?? prop.Name : prop.Name,
                            PackPath = v.TryGetProperty("pack_path", out var p) ? p.GetString() ?? "" : "",
                            VertexCount = v.TryGetProperty("vertex_count", out var vc) && vc.TryGetInt32(out var vci) ? Math.Max(0, vci) : 0,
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
                mat.SetFloat(s_PropMetallic, info.Metallic);
                mat.SetFloat(s_PropGlossiness, info.Smoothness);
                if (!string.IsNullOrEmpty(info.BumpTexGuid))
                {
                    var bumpTex = ResolveTexture(info.BumpTexGuid);
                    if (bumpTex != null) mat.SetTexture(s_PropBumpMap, bumpTex);
                }
                if (info.BumpScale != 1f) mat.SetFloat(s_PropBumpScale, info.BumpScale);
                if (info.Cutoff > 0f) mat.SetFloat(s_PropCutoff, info.Cutoff);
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
                    mat.SetColor(s_PropEmissionColor, info.Emission);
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

        internal static void SubmitFrame()
        {
            float w = Math.Max(1f, Screen.width);
            float h = Math.Max(1f, Screen.height);
            float aspect = w / h;
            s_FrameDynamicMeshCursor = DynamicMeshIdBase;
            PruneReleasedRenderTargets();

            // Collect active lights (up to 8).
            int lightCount = CollectLights();
            var ambColor = RenderSettings.ambientLight.linear;
            float* ambient = stackalloc float[4];
            ambient[0] = Math.Max(ambColor.r, 0.16f);
            ambient[1] = Math.Max(ambColor.g, 0.18f);
            ambient[2] = Math.Max(ambColor.b, 0.22f);
            ambient[3] = 1f;

            fixed (IosLightData* lightsPtr = s_LightBuf)
                unbound_ios_gfx_begin_frame(lightsPtr, (uint)lightCount, ambient);

            // Collect and sort active offscreen RenderTexture cameras (rendered first so screen
            // cameras & UI RawImages sample fresh pixels) and display cameras by ascending depth.
            int offscreenCount = 0;
            int camCount = 0;
            var enabledCams = Camera.s_Enabled;
            for (int i = 0; i < enabledCams.Count; i++)
            {
                var c = enabledCams[i];
                if (c == null || !c.isActiveAndEnabled) continue;
                var rt = c.targetTexture;
                if (rt != null)
                {
                    if (rt.m_Destroyed) continue;
                    if (offscreenCount >= s_OffscreenCameraScratch.Length)
                        Array.Resize(ref s_OffscreenCameraScratch, s_OffscreenCameraScratch.Length * 2);
                    s_OffscreenCameraScratch[offscreenCount++] = c;
                }
                else
                {
                    if (camCount >= s_CameraScratch.Length)
                        Array.Resize(ref s_CameraScratch, s_CameraScratch.Length * 2);
                    s_CameraScratch[camCount++] = c;
                }
            }
            SortCamerasByDepth(s_OffscreenCameraScratch, offscreenCount);
            SortCamerasByDepth(s_CameraScratch, camCount);

            // Gather active renderers once per frame (zero allocations).
            s_ActiveRenderers.Clear();
            var renderers = RenderRegistry.Renderers;
            int slotCap = renderers.SlotCapacity;
            for (int i = 0; i < slotCap; i++)
            {
                var r = renderers.SlotAt(i);
                if (r == null || !r.enabled || r.m_Destroyed) continue;
                var go = r.m_GameObject;
                if (go == null || !go.activeInHierarchy) continue;
                if (r is MeshRenderer or SkinnedMeshRenderer or SpriteRenderer or ParticleSystemRenderer or LineRenderer or TrailRenderer)
                    s_ActiveRenderers.Add(r);
            }

            float* clearBuf = stackalloc float[4];
            float* vpBuf = stackalloc float[16];
            float* camPosBuf = stackalloc float[4];
            int totalDraws = 0;
            int worldDraws = 0;
            int overlayDraws = 0;

            // 1. Offscreen RenderTexture camera passes (flipped-Y projection for Unity bottom-up UV parity).
            for (int ci = 0; ci < offscreenCount; ci++)
            {
                var cam = s_OffscreenCameraScratch[ci];
                var rt = cam.targetTexture;
                if (rt == null || rt.m_Destroyed) continue;
                uint rtId = EnsureRenderTarget(rt);
                if (rtId == 0) continue;
                int rtW = Math.Max(1, rt.width);
                int rtH = Math.Max(1, rt.height);
                float rtAspect = (float)rtW / rtH;
                uint clearFlags = cam.clearFlags switch
                {
                    CameraClearFlags.Nothing => ClearNone,
                    CameraClearFlags.Depth => ClearDepthOnly,
                    _ => ClearColorAndDepth,
                };
                var bg = cam.backgroundColor;
                clearBuf[0] = bg.r; clearBuf[1] = bg.g; clearBuf[2] = bg.b; clearBuf[3] = bg.a;
                var vp = BuildViewProj(cam, rtAspect, flipY: true);
                WriteMatrix(vp, vpBuf);
                var pos = cam.transform.position;
                camPosBuf[0] = pos.x; camPosBuf[1] = pos.y; camPosBuf[2] = pos.z; camPosBuf[3] = 1f;
                unbound_ios_gfx_begin_pass_target(rtId, (uint)rtW, (uint)rtH, clearFlags, clearBuf, vpBuf, camPosBuf);

                int passDraws = SubmitCameraPass(cam, in vp, rtW, rtH);
                worldDraws += passDraws;
                totalDraws += passDraws;
            }

            // 2. Display camera passes.
            if (camCount == 0)
            {
                clearBuf[0] = 0.192f; clearBuf[1] = 0.302f; clearBuf[2] = 0.475f; clearBuf[3] = 1f;
                WriteMatrix(Matrix4x4.identity, vpBuf);
                camPosBuf[0] = 0f; camPosBuf[1] = 0f; camPosBuf[2] = -10f; camPosBuf[3] = 1f;
                unbound_ios_gfx_begin_pass(ClearColorAndDepth, clearBuf, vpBuf, camPosBuf);
            }
            else
            {
                for (int ci = 0; ci < camCount; ci++)
                {
                    var cam = s_CameraScratch[ci];
                    uint clearFlags = cam.clearFlags switch
                    {
                        CameraClearFlags.Nothing => ClearNone,
                        CameraClearFlags.Depth => ClearDepthOnly,
                        _ => ClearColorAndDepth,
                    };
                    if (ci == 0 && (clearFlags == ClearNone || clearFlags == ClearDepthOnly))
                        clearFlags = ClearColorAndDepth;

                    var bg = cam.backgroundColor;
                    clearBuf[0] = bg.r; clearBuf[1] = bg.g; clearBuf[2] = bg.b; clearBuf[3] = bg.a;
                    var vp = BuildViewProj(cam, aspect, flipY: false);
                    WriteMatrix(vp, vpBuf);
                    var pos = cam.transform.position;
                    camPosBuf[0] = pos.x; camPosBuf[1] = pos.y; camPosBuf[2] = pos.z; camPosBuf[3] = 1f;
                    unbound_ios_gfx_begin_pass(clearFlags, clearBuf, vpBuf, camPosBuf);

                    int passDraws = SubmitCameraPass(cam, in vp, (int)w, (int)h);
                    worldDraws += passDraws;
                    totalDraws += passDraws;
                }
            }

            // Final pass: ScreenSpaceOverlay canvases (and ScreenSpaceCamera canvases with null camera).
            overlayDraws = SubmitOverlayPass(w, h, clearBuf, vpBuf, camPosBuf);
            totalDraws += overlayDraws;

            if (!s_LoggedSceneDraws && totalDraws > 5)
            {
                s_LoggedSceneDraws = true;
                string firstName = camCount > 0 ? (s_CameraScratch[0]?.name ?? "") : "none";
                Debug.Log($"[IosRenderBridge] Multi-pass frame: cams={camCount} first='{firstName}' activeR={s_ActiveRenderers.Count} opq={s_OpaqueDraws.Count} trn={s_TransparentDraws.Count} world={worldDraws} overlay={overlayDraws} total={totalDraws}");
            }

            for (int i = 0; i < s_DirtyMeshesThisFrame.Count; i++)
                s_DirtyMeshesThisFrame[i].m_Dirty = false;
            s_DirtyMeshesThisFrame.Clear();

            unbound_ios_gfx_finish_frame();
        }

        static int CollectLights()
        {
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
            return lightCount;
        }

        static float ComputeCameraDistance(
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            Vector3 worldPos)
        {
            var delta = worldPos - camPos;
            return sortMode switch
            {
                TransparencySortMode.Orthographic => Vector3.Dot(delta, camForward),
                TransparencySortMode.CustomAxis => Vector3.Dot(worldPos, sortAxis),
                TransparencySortMode.Perspective => delta.sqrMagnitude,
                _ => cam.orthographic ? Vector3.Dot(delta, camForward) : delta.sqrMagnitude,
            };
        }

        static void PopulateSortingGroups(
            Renderer renderer,
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            ref DrawEntry entry)
        {
            entry.GroupDepth = 0;
            if (!SortingGroup.HasAnyLive) return;
            var enclosing = SortingGroup.Enclosing(renderer);
            if (enclosing == null) return;

            s_GroupWalkScratch.Clear();
            for (var g = enclosing; g != null; g = SortingGroup.NearestFrom(g.transform.m_Parent))
                s_GroupWalkScratch.Add(g);

            int count = s_GroupWalkScratch.Count;
            for (int i = count - 1; i >= 0 && entry.GroupDepth < 2; i--)
            {
                var g = s_GroupWalkScratch[i];
                var lvl = new SortGroupLevel
                {
                    Id = g.GetInstanceID(),
                    SortingLayer = SortingLayer.GetLayerValueFromID(g.m_SortingLayerID),
                    SortingOrder = g.m_SortingOrder,
                    Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, g.transform.position),
                };
                if (entry.GroupDepth == 0) entry.Group0 = lvl;
                else entry.Group1 = lvl;
                entry.GroupDepth++;
            }
        }

        static bool IsUnderDisabledCanvas(Canvas c)
        {
            for (var p = c.transform.m_Parent; p != null; p = p.m_Parent)
            {
                var comps = p.m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is Canvas parentCanvas && !parentCanvas.m_Destroyed && !parentCanvas.m_Enabled)
                        return true;
                }
            }
            return false;
        }

        static int SubmitCameraPass(Camera cam, in Matrix4x4 camViewProj, int screenWidth, int screenHeight)
        {
            int mask = cam.cullingMask;
            var camPos = cam.transform.position;
            var camForward = cam.transform.forward;
            var sortMode = cam.transparencySortMode != TransparencySortMode.Default
                ? cam.transparencySortMode
                : GraphicsSettings.transparencySortMode;
            var sortAxis = cam.transparencySortMode == TransparencySortMode.CustomAxis
                ? cam.transparencySortAxis
                : GraphicsSettings.transparencySortAxis;

            s_OpaqueDraws.Clear();
            s_TransparentDraws.Clear();
            s_SkinnedBatchScratch.Clear();
            int seq = 0;

            // Pre-skin visible SkinnedMeshRenderers in one zero-alloc batch before geometry emission.
            for (int ri = 0; ri < s_ActiveRenderers.Count; ri++)
            {
                if (s_ActiveRenderers[ri] is not SkinnedMeshRenderer smr) continue;
                if ((mask & (1 << smr.m_GameObject.m_Layer)) == 0) continue;
                var smesh = smr.sharedMesh;
                if (smesh == null) continue;
                EnsurePackedMeshLoadedOnCpu(smesh);
                if (smesh.m_DeferredModel) smesh.EnsureModelLoaded();
                if (smr.NeedsSkinForCurrentPass)
                    s_SkinnedBatchScratch.Add(smr);
            }
            if (s_SkinnedBatchScratch.Count > 0)
                SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(s_SkinnedBatchScratch));

            bool hasShadowBounds = false;
            Vector3 shadowMin = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
            Vector3 shadowMax = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);
            float maxShadowDist = QualitySettings.shadowDistance > 1f ? QualitySettings.shadowDistance : 60f;

            for (int ri = 0; ri < s_ActiveRenderers.Count; ri++)
            {
                var r = s_ActiveRenderers[ri];
                if ((mask & (1 << r.m_GameObject.m_Layer)) == 0) continue;

                int sortingLayer = SortingLayer.GetLayerValueFromID(r.m_SortingLayerID);
                int sortingOrder = r.m_SortingOrder;

                if (r is SpriteRenderer sr)
                {
                    var sp = sr.sprite;
                    if (sp == null || sp.texture == null || sr.color.a <= 0.001f) continue;
                    var mat = sr.sharedMaterial;
                    int queue = mat != null ? mat.renderQueue : 3000;
                    var entry = new DrawEntry
                    {
                        Kind = DrawEntryKind.Sprite,
                        Sprite = sr,
                        Material = mat,
                        Color = sr.color,
                        Queue = queue,
                        SortingLayer = sortingLayer,
                        SortingOrder = sortingOrder,
                        Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, sr.transform.position),
                        Sequence = seq++,
                    };
                    PopulateSortingGroups(sr, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                    AddSortedEntry(in entry);
                }
                else if (r is MeshRenderer mr)
                {
                    var mf = mr.m_GameObject.GetComponent<MeshFilter>();
                    var mesh = mf != null ? mf.sharedMesh : null;
                    if (mesh == null) continue;
                    // Keep single-submesh packed .umesh on the direct GPU upload path (bounds are
                    // already populated from index.json; CPU readers / MeshCollider still hydrate
                    // lazily through Mesh.DeferredMeshHydrator).
                    if (mesh.m_DeferredModel && !s_PackedMeshPathsByInstanceId.ContainsKey(mesh.GetInstanceID()))
                        mesh.EnsureModelLoaded();
                    mr.ResolveStaticBatchDraw(mesh, out var drawModel, out int localSubCount, out bool usesCombined);
                    bool castShadows = mr.shadowCastingMode != ShadowCastingMode.Off;
                    if (EnqueueMeshRendererDraws(
                        mr, mesh, in drawModel, castShadows, mr.receiveShadows,
                        localSubCount, usesCombined,
                        mr.m_Materials, mr.sharedMaterial,
                        cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref seq))
                    {
                        AccumulateShadowCasterBounds(mr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                    }
                }
                else if (r is SkinnedMeshRenderer smr)
                {
                    var srcMesh = smr.sharedMesh;
                    if (srcMesh == null) continue;
                    EnsurePackedMeshLoadedOnCpu(srcMesh);
                    if (srcMesh.m_DeferredModel) srcMesh.EnsureModelLoaded();
                    var drawMesh = smr.DrawGeometry(out var drawModel);
                    if (drawMesh == null || drawMesh.m_Vertices == null || drawMesh.m_Vertices.Length == 0) continue;
                    bool castShadows = smr.shadowCastingMode != ShadowCastingMode.Off;
                    if (EnqueueMeshRendererDraws(
                        smr, drawMesh, in drawModel, castShadows, smr.receiveShadows,
                        Math.Max(1, drawMesh.m_SubMeshes.Count), usesCombined: false,
                        smr.m_Materials, smr.sharedMaterial,
                        cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref seq))
                    {
                        AccumulateShadowCasterBounds(smr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                    }
                }
                else if (r is ParticleSystemRenderer psr)
                {
                    var mat = psr.sharedMaterial;
                    if (psr.BuildDirectGeometry(cam, out var geom))
                    {
                        int queue = mat != null ? mat.renderQueue : 3000;
                        float dist = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, geom.Center);
                        if (psr.sortingFudge != 0f)
                            dist += cam.orthographic ? psr.sortingFudge : psr.sortingFudge * psr.sortingFudge;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.Particle,
                            ParticleGeom = geom,
                            Material = mat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = dist,
                            Sequence = seq++,
                        };
                        PopulateSortingGroups(psr, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                        AddSortedEntry(in entry);
                    }
                    if (psr.BuildDirectTrailsGeometry(cam, out var trailGeom))
                    {
                        var trailMat = psr.trailMaterial ?? mat;
                        int queue = trailMat != null ? trailMat.renderQueue : 3000;
                        float dist = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, trailGeom.Center);
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.Particle,
                            ParticleGeom = trailGeom,
                            Material = trailMat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = dist,
                            Sequence = seq++,
                        };
                        PopulateSortingGroups(psr, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                        AddSortedEntry(in entry);
                    }
                }
                else if (r is LineRenderer lr)
                {
                    if (lr.BuildDirectStrip(cam, out var strip))
                    {
                        var mat = lr.sharedMaterial;
                        int queue = mat != null ? mat.renderQueue : 3000;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.LineStrip,
                            Strip = strip,
                            Material = mat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, lr.transform.position),
                            Sequence = seq++,
                        };
                        PopulateSortingGroups(lr, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                        AddSortedEntry(in entry);
                    }
                }
                else if (r is TrailRenderer tr)
                {
                    if (tr.StepAndBuildDirectStrip(cam, out var strip))
                    {
                        var mat = tr.sharedMaterial;
                        int queue = mat != null ? mat.renderQueue : 3000;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.LineStrip,
                            Strip = strip,
                            Material = mat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, tr.transform.position),
                            Sequence = seq++,
                        };
                        PopulateSortingGroups(tr, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                        AddSortedEntry(in entry);
                    }
                }
            }

            // Collect WorldSpace and ScreenSpaceCamera canvases belonging to this camera so they
            // interleave cleanly with sprites, Spine skeletons, and VFX via SortingLayer & SortingOrder.
            var allCanvases = CanvasSystem.AllCanvases;
            for (int i = 0; i < allCanvases.Count; i++)
            {
                var c = allCanvases[i];
                if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
                if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
                var root = c.rootCanvas ?? c;
                if (root.m_RenderMode == RenderMode.ScreenSpaceOverlay) continue;
                if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != cam) continue;
                if ((mask & (1 << c.m_GameObject.m_Layer)) == 0) continue;
                if (IsUnderDisabledCanvas(c)) continue;

                var entry = new DrawEntry
                {
                    Kind = DrawEntryKind.Canvas,
                    Canvas = c,
                    Queue = 3000,
                    SortingLayer = c.cachedSortingLayerValue,
                    SortingOrder = c.sortingOrder,
                    Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, c.transform.position),
                    Sequence = seq++,
                };
                s_TransparentDraws.Add(entry);
            }

            if (s_OpaqueDraws.Count > 1) s_OpaqueDraws.Sort(s_CompareOpaque);
            if (s_TransparentDraws.Count > 1) s_TransparentDraws.Sort(s_CompareTransparent);

            // Submit per-pass 3D PBR scene lighting, ambient, fog, and directional shadow frustum.
            BuildAndSubmitPassLighting(cam, mask, hasShadowBounds, shadowMin, shadowMax);

            int drawCount = 0;
            for (int i = 0; i < s_OpaqueDraws.Count; i++)
                EmitDrawEntry(s_OpaqueDraws[i], in camViewProj, screenWidth, screenHeight, ref drawCount);
            if (cam.clearFlags == CameraClearFlags.Skybox)
                EmitCameraSkybox(cam, ref drawCount);
            for (int i = 0; i < s_TransparentDraws.Count; i++)
                EmitDrawEntry(s_TransparentDraws[i], in camViewProj, screenWidth, screenHeight, ref drawCount);

            if (drawCount > 0)
            {
                fixed (IosDrawItem* ptr = s_DrawBuf)
                    unbound_ios_gfx_submit_pass_draws(ptr, (uint)drawCount);
            }
            return drawCount;
        }

        static int SubmitOverlayPass(float w, float h, float* clearBuf, float* vpBuf, float* camPosBuf)
        {
            s_OverlayScratch.Clear();
            var allCanvases = CanvasSystem.AllCanvases;
            for (int i = 0; i < allCanvases.Count; i++)
            {
                var c = allCanvases[i];
                if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
                if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
                var root = c.rootCanvas ?? c;
                if (root.m_TargetDisplay != 0) continue;
                bool isOverlayMode = root.m_RenderMode == RenderMode.ScreenSpaceOverlay
                    || (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == null);
                if (!isOverlayMode) continue;
                if (IsUnderDisabledCanvas(c)) continue;
                s_OverlayScratch.Add(c);
            }
            if (s_OverlayScratch.Count == 0)
                return 0;

            if (s_OverlayScratch.Count > 1)
                s_OverlayScratch.Sort(s_CompareOverlayCanvases);

            // Screen-space orthographic projection mapping Unity bottom-left [0..w] x [0..h] to NDC [-1..1].
            Matrix4x4 ortho = default;
            ortho.m00 = 2f / Math.Max(1f, w);
            ortho.m03 = -1f;
            ortho.m11 = 2f / Math.Max(1f, h);
            ortho.m13 = -1f;
            ortho.m22 = 0f;
            ortho.m23 = 0.5f;
            ortho.m33 = 1f;

            clearBuf[0] = 0f; clearBuf[1] = 0f; clearBuf[2] = 0f; clearBuf[3] = 0f;
            WriteMatrix(ortho, vpBuf);
            camPosBuf[0] = w * 0.5f; camPosBuf[1] = h * 0.5f; camPosBuf[2] = -10f; camPosBuf[3] = 1f;
            unbound_ios_gfx_begin_pass(ClearDepthOnly, clearBuf, vpBuf, camPosBuf);
            unbound_ios_gfx_mark_pass_overlay();

            int drawCount = 0;
            for (int i = 0; i < s_OverlayScratch.Count; i++)
                CollectCanvasDraws(s_OverlayScratch[i], isOverlay: true, in ortho, (int)w, (int)h, ref drawCount);

            if (drawCount > 0)
            {
                fixed (IosDrawItem* ptr = s_DrawBuf)
                    unbound_ios_gfx_submit_pass_draws(ptr, (uint)drawCount);
            }
            return drawCount;
        }

        static int CompareOverlayCanvases(Canvas a, Canvas b)
        {
            int c = a.sortingOrder.CompareTo(b.sortingOrder);
            return c != 0 ? c : a.GetInstanceID().CompareTo(b.GetInstanceID());
        }

        static void AccumulateShadowCasterBounds(
            Bounds b,
            Vector3 camPos,
            float maxDist,
            ref bool hasBounds,
            ref Vector3 min,
            ref Vector3 max)
        {
            Vector3 bMin = b.min;
            Vector3 bMax = b.max;
            if (!float.IsFinite(bMin.x) || !float.IsFinite(bMax.x)) return;
            float halfSpan = Math.Clamp(maxDist, 10f, 80f);
            bMin.x = Math.Clamp(bMin.x, camPos.x - halfSpan, camPos.x + halfSpan);
            bMin.y = Math.Clamp(bMin.y, camPos.y - halfSpan, camPos.y + halfSpan);
            bMin.z = Math.Clamp(bMin.z, camPos.z - halfSpan, camPos.z + halfSpan);
            bMax.x = Math.Clamp(bMax.x, camPos.x - halfSpan, camPos.x + halfSpan);
            bMax.y = Math.Clamp(bMax.y, camPos.y - halfSpan, camPos.y + halfSpan);
            bMax.z = Math.Clamp(bMax.z, camPos.z - halfSpan, camPos.z + halfSpan);
            if (!hasBounds)
            {
                min = bMin;
                max = bMax;
                hasBounds = true;
            }
            else
            {
                if (bMin.x < min.x) min.x = bMin.x;
                if (bMin.y < min.y) min.y = bMin.y;
                if (bMin.z < min.z) min.z = bMin.z;
                if (bMax.x > max.x) max.x = bMax.x;
                if (bMax.y > max.y) max.y = bMax.y;
                if (bMax.z > max.z) max.z = bMax.z;
            }
        }

        static bool CanMaterialCastShadows(Material mat, int queue)
        {
            if (queue > 2500) return false;
            PackedMaterialInfo meta = null;
            if (mat != null) s_MaterialMetaByInstanceId.TryGetValue(mat.GetInstanceID(), out meta);
            var shader = mat?.shader;
            string shaderName = shader != null ? (shader.name ?? "") : (meta?.ShaderName ?? "");
            var ps = shader != null ? shader.m_PassState : default;

            // Mirror ResolveMaterialAndState: TMP/font/premultiplied shaders stay on the 2D uber
            // pipeline and never set StateCastShadows, so exclude them from shadow caster bounds.
            if (mat != null
                && shaderName.IndexOf("Sprite", StringComparison.OrdinalIgnoreCase) < 0
                && shaderName.IndexOf("Bitmap", StringComparison.OrdinalIgnoreCase) < 0
                && (shaderName.IndexOf("TextMeshPro", StringComparison.OrdinalIgnoreCase) >= 0
                    || shaderName.IndexOf("Distance Field", StringComparison.OrdinalIgnoreCase) >= 0
                    || (mat.HasProperty("_FaceDilate") && mat.HasProperty("_FaceColor"))))
            {
                return false;
            }

            bool metaAlphaFallback = meta != null && (meta.AlphaBlend || meta.ShaderKind == "sprite");
            ulong blendMode = ShaderLab.ResolveMobileBlendMode(
                shaderName, ps, mat, queue: 2000, isCanvas: false, isParticleOrTrail: false, metaAlphaFallback);
            if (blendMode == BlendPremul || blendMode == BlendPremulAdditive)
                return false;

            if (ShaderLab.IsLit3DShader(shaderName, ps, isCanvas: false))
                return true;
            return !ps.Parsed && !ps.LightingOff && meta != null && meta.ShaderKind == "lit" && !meta.AlphaBlend;
        }

        static void BuildAndSubmitPassLighting(
            Camera cam,
            int camMask,
            bool hasShadowBounds,
            Vector3 shadowMin,
            Vector3 shadowMax)
        {
            IosSceneLighting lighting = default;
            Vector3 camPos = cam.transform.position;
            lighting.CamX = camPos.x;
            lighting.CamY = camPos.y;
            lighting.CamZ = camPos.z;
            lighting.CamW = 1f;

            // 1. Ambient lighting from RenderSettings (converted to linear space).
            float ambIntensity = Math.Max(RenderSettings.ambientIntensity, 0f);
            AmbientMode ambMode = RenderSettings.ambientMode;
            Color skyLin = RenderSettings.ambientSkyColor.linear;
            Color eqLin = RenderSettings.ambientEquatorColor.linear;
            Color gndLin = RenderSettings.ambientGroundColor.linear;
            if (ambMode == AmbientMode.Flat)
            {
                lighting.AmbSkyR = skyLin.r;
                lighting.AmbSkyG = skyLin.g;
                lighting.AmbSkyB = skyLin.b;
                lighting.AmbMode = 0f;
                lighting.AmbEqR = skyLin.r;
                lighting.AmbEqG = skyLin.g;
                lighting.AmbEqB = skyLin.b;
                lighting.AmbGndR = skyLin.r;
                lighting.AmbGndG = skyLin.g;
                lighting.AmbGndB = skyLin.b;
            }
            else if (ambMode == AmbientMode.Trilight)
            {
                lighting.AmbSkyR = skyLin.r;
                lighting.AmbSkyG = skyLin.g;
                lighting.AmbSkyB = skyLin.b;
                lighting.AmbMode = 1f;
                lighting.AmbEqR = eqLin.r;
                lighting.AmbEqG = eqLin.g;
                lighting.AmbEqB = eqLin.b;
                lighting.AmbGndR = gndLin.r;
                lighting.AmbGndG = gndLin.g;
                lighting.AmbGndB = gndLin.b;
            }
            else
            {
                lighting.AmbSkyR = skyLin.r * ambIntensity;
                lighting.AmbSkyG = skyLin.g * ambIntensity;
                lighting.AmbSkyB = skyLin.b * ambIntensity;
                lighting.AmbMode = 2f;
                lighting.AmbEqR = eqLin.r * ambIntensity;
                lighting.AmbEqG = eqLin.g * ambIntensity;
                lighting.AmbEqB = eqLin.b * ambIntensity;
                lighting.AmbGndR = gndLin.r * ambIntensity;
                lighting.AmbGndG = gndLin.g * ambIntensity;
                lighting.AmbGndB = gndLin.b * ambIntensity;
            }

            // 2. Primary directional light (RenderSettings.sun else brightest enabled directional light)
            //    plus up to 4 closest enabled point/spot lights (zero allocations).
            Light primaryDir = null;
            float bestDirIntensity = -1f;
            var sun = RenderSettings.sun;
            if (sun != null && sun.isActiveAndEnabled && sun.type == LightType.Directional
                && !sun.IsFullyBaked && (sun.cullingMask & camMask) != 0)
            {
                primaryDir = sun;
            }

            int localCount = 0;
            for (int i = 0; i < 4; i++)
            {
                s_LocalLightScratch[i] = null;
                s_LocalLightDistScratch[i] = float.PositiveInfinity;
            }

            var enabledLights = Light.s_Enabled;
            Vector3 focusPos = camPos + cam.transform.forward * 8f;
            for (int i = 0; i < enabledLights.Count; i++)
            {
                var l = enabledLights[i];
                if (l == null || !l.isActiveAndEnabled || l.IsFullyBaked || l.intensity <= 0.0001f) continue;
                if ((l.cullingMask & camMask) == 0) continue;

                if (l.type == LightType.Directional)
                {
                    if (primaryDir == null && l.intensity > bestDirIntensity)
                    {
                        bestDirIntensity = l.intensity;
                        primaryDir = l;
                    }
                }
                else if (l.type is LightType.Point or LightType.Spot)
                {
                    if (l.range <= 0.001f) continue;
                    float sqrDist = (l.transform.position - focusPos).sqrMagnitude;
                    int insertAt = -1;
                    int limit = Math.Min(localCount + 1, 4);
                    for (int slot = 0; slot < limit; slot++)
                    {
                        if (sqrDist < s_LocalLightDistScratch[slot])
                        {
                            insertAt = slot;
                            break;
                        }
                    }
                    if (insertAt >= 0)
                    {
                        for (int shift = Math.Min(localCount, 3); shift > insertAt; shift--)
                        {
                            s_LocalLightScratch[shift] = s_LocalLightScratch[shift - 1];
                            s_LocalLightDistScratch[shift] = s_LocalLightDistScratch[shift - 1];
                        }
                        s_LocalLightScratch[insertAt] = l;
                        s_LocalLightDistScratch[insertAt] = sqrDist;
                        if (localCount < 4) localCount++;
                    }
                }
            }

            Matrix4x4 shadowVp = Matrix4x4.identity;
            if (primaryDir != null)
            {
                Vector3 toLight = -primaryDir.transform.forward;
                float len = toLight.magnitude;
                toLight = len > 1e-5f ? (toLight / len) : new Vector3(0.45f, 0.80f, 0.40f).normalized;
                Color dirCol = primaryDir.FinalColor(linear: true);
                lighting.DirX = toLight.x;
                lighting.DirY = toLight.y;
                lighting.DirZ = toLight.z;
                lighting.DirEnabled = 1f;
                lighting.DirColR = dirCol.r;
                lighting.DirColG = dirCol.g;
                lighting.DirColB = dirCol.b;

                bool wantShadows = primaryDir.shadows != LightShadows.None
                    && primaryDir.shadowStrength > 0.001f
                    && hasShadowBounds;
                if (wantShadows)
                {
                    lighting.ShadowStrength = Math.Clamp(primaryDir.shadowStrength, 0f, 1f);
                    lighting.ShadowBias = Math.Clamp(primaryDir.shadowBias * 0.04f, 0.0005f, 0.01f);
                    lighting.ShadowNormalBias = Math.Clamp(primaryDir.shadowNormalBias * 0.08f, 0.0f, 0.25f);
                    lighting.ShadowInvSize = 1f / 2048f;
                    lighting.ShadowsEnabled = 1f;
                    shadowVp = BuildDirectionalShadowMatrix(toLight, shadowMin, shadowMax);
                }
            }
            WriteMatrix(in shadowVp, lighting.ShadowVp);

            lighting.LocalLightCount = localCount;
            for (int i = 0; i < localCount; i++)
            {
                var l = s_LocalLightScratch[i];
                Vector3 pos = l.transform.position;
                Color col = l.FinalColor(linear: true);
                Vector3 fwd = l.transform.forward;
                float fwdLen = fwd.magnitude;
                fwd = fwdLen > 1e-5f ? (fwd / fwdLen) : Vector3.forward;
                float outerHalfRad = Math.Clamp(l.spotAngle * 0.5f, 1f, 89f) * Mathf.Deg2Rad;
                float innerDeg = l.innerSpotAngle > 0f && l.innerSpotAngle < l.spotAngle
                    ? l.innerSpotAngle
                    : l.spotAngle * 0.7f;
                float innerHalfRad = Math.Clamp(innerDeg * 0.5f, 0.5f, outerHalfRad * Mathf.Rad2Deg - 0.1f) * Mathf.Deg2Rad;

                var ll = new IosLocalLight
                {
                    PosX = pos.x,
                    PosY = pos.y,
                    PosZ = pos.z,
                    Range = l.range,
                    ColR = col.r,
                    ColG = col.g,
                    ColB = col.b,
                    LightType = l.type == LightType.Spot ? 1f : 0f,
                    DirX = fwd.x,
                    DirY = fwd.y,
                    DirZ = fwd.z,
                    CosOuter = MathF.Cos(outerHalfRad),
                };
                float cosInner = MathF.Cos(innerHalfRad);
                switch (i)
                {
                    case 0: lighting.Local0 = ll; lighting.SpotInner0 = cosInner; break;
                    case 1: lighting.Local1 = ll; lighting.SpotInner1 = cosInner; break;
                    case 2: lighting.Local2 = ll; lighting.SpotInner2 = cosInner; break;
                    case 3: lighting.Local3 = ll; lighting.SpotInner3 = cosInner; break;
                }
            }

            // 3. Distance fog (Unity RenderSettings.fog).
            if (RenderSettings.fog)
            {
                Color fogLin = RenderSettings.fogColor.linear;
                lighting.FogR = fogLin.r;
                lighting.FogG = fogLin.g;
                lighting.FogB = fogLin.b;
                lighting.FogMode = RenderSettings.fogMode switch
                {
                    FogMode.Linear => 1f,
                    FogMode.Exponential => 2f,
                    _ => 3f,
                };
                lighting.FogStart = RenderSettings.fogStartDistance;
                lighting.FogEnd = RenderSettings.fogEndDistance;
                lighting.FogDensity = RenderSettings.fogDensity;
            }

            unbound_ios_gfx_set_pass_lighting(&lighting);
        }

        /// <summary>Builds a tightly-fitted column-major orthographic shadow view-projection matrix
        /// (clip Z in [0, 1]) enclosing the shadow-casting world AABB along <paramref name="dirToLight"/>.</summary>
        static Matrix4x4 BuildDirectionalShadowMatrix(Vector3 dirToLight, Vector3 boundsMin, Vector3 boundsMax)
        {
            Vector3 center = (boundsMin + boundsMax) * 0.5f;
            Vector3 extents = (boundsMax - boundsMin) * 0.5f;
            float radius = MathF.Max(extents.magnitude, 2f);

            Vector3 up = MathF.Abs(dirToLight.y) > 0.95f ? Vector3.forward : Vector3.up;
            Vector3 right = Vector3.Cross(up, dirToLight).normalized;
            Vector3 orthoUp = Vector3.Cross(dirToLight, right).normalized;

            Vector3 eye = center + dirToLight * (radius + 10f);
            Matrix4x4 view = new Matrix4x4();
            view.m00 = right.x; view.m01 = right.y; view.m02 = right.z; view.m03 = -Vector3.Dot(right, eye);
            view.m10 = orthoUp.x; view.m11 = orthoUp.y; view.m12 = orthoUp.z; view.m13 = -Vector3.Dot(orthoUp, eye);
            view.m20 = dirToLight.x; view.m21 = dirToLight.y; view.m22 = dirToLight.z; view.m23 = -Vector3.Dot(dirToLight, eye);
            view.m33 = 1f;

            float minX = float.PositiveInfinity, maxX = float.NegativeInfinity;
            float minY = float.PositiveInfinity, maxY = float.NegativeInfinity;
            float minZ = float.PositiveInfinity, maxZ = float.NegativeInfinity;
            for (int cx = 0; cx < 2; cx++)
            {
                float px = cx == 0 ? boundsMin.x : boundsMax.x;
                for (int cy = 0; cy < 2; cy++)
                {
                    float py = cy == 0 ? boundsMin.y : boundsMax.y;
                    for (int cz = 0; cz < 2; cz++)
                    {
                        float pz = cz == 0 ? boundsMin.z : boundsMax.z;
                        Vector3 lp = view.MultiplyPoint3x4(new Vector3(px, py, pz));
                        if (lp.x < minX) minX = lp.x;
                        if (lp.x > maxX) maxX = lp.x;
                        if (lp.y < minY) minY = lp.y;
                        if (lp.y > maxY) maxY = lp.y;
                        if (lp.z < minZ) minZ = lp.z;
                        if (lp.z > maxZ) maxZ = lp.z;
                    }
                }
            }

            float pad = MathF.Max(1.0f, radius * 0.08f);
            minX -= pad; maxX += pad;
            minY -= pad; maxY += pad;
            float near = MathF.Max(0.1f, -maxZ - pad * 4f);
            float far = MathF.Max(near + 1f, -minZ + pad * 2f);

            Matrix4x4 proj = new Matrix4x4();
            float invW = 1f / MathF.Max(maxX - minX, 0.01f);
            float invH = 1f / MathF.Max(maxY - minY, 0.01f);
            float invD = 1f / (near - far);
            proj.m00 = 2f * invW;
            proj.m03 = -(maxX + minX) * invW;
            proj.m11 = 2f * invH;
            proj.m13 = -(maxY + minY) * invH;
            proj.m22 = invD;
            proj.m23 = near * invD;
            proj.m33 = 1f;

            return proj * view;
        }

        static bool EnqueueMeshRendererDraws(
            Renderer renderer,
            Mesh mesh,
            in Matrix4x4 model,
            bool castShadows,
            bool receiveShadows,
            int localSubCount,
            bool usesCombined,
            Material[] mats,
            Material fallbackMat,
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            int sortingLayer,
            int sortingOrder,
            ref int seq)
        {
            int iid = mesh.GetInstanceID();
            bool isPacked = s_PackedMeshPathsByInstanceId.ContainsKey(iid);
            int subCount = isPacked ? 1 : Math.Max(1, localSubCount);
            float dist = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, renderer.transform.position);
            int matLen = mats != null ? mats.Length : 0;
            bool anyShadowCaster = false;

            for (int localSub = 0; localSub < subCount; localSub++)
            {
                int sub = isPacked ? 0 : renderer.ResolveSubmeshIndex(mesh, localSub, usesCombined);
                if (!isPacked)
                {
                    if (sub >= mesh.m_SubMeshes.Count) continue;
                    var indices = mesh.m_SubMeshes[sub]?.Indices;
                    if (indices == null || indices.Length < 3) continue;
                }
                var mat = (matLen > 0 && localSub < matLen && mats[localSub] != null) ? mats[localSub] : (matLen > 0 ? mats[matLen - 1] : fallbackMat);
                int queue = mat != null ? mat.renderQueue : 2000;
                bool subCastShadows = castShadows && CanMaterialCastShadows(mat, queue);
                if (subCastShadows) anyShadowCaster = true;
                var entry = new DrawEntry
                {
                    Kind = DrawEntryKind.MeshSubmesh,
                    Mesh = mesh,
                    Submesh = sub,
                    CastShadows = subCastShadows,
                    ReceiveShadows = receiveShadows,
                    Material = mat,
                    Model = model,
                    Color = Color.white,
                    Queue = queue,
                    SortingLayer = sortingLayer,
                    SortingOrder = sortingOrder,
                    Distance = dist,
                    Sequence = seq++,
                };
                PopulateSortingGroups(renderer, cam, camPos, camForward, sortMode, sortAxis, ref entry);
                AddSortedEntry(in entry);
            }
            return anyShadowCaster;
        }

        static void AddSortedEntry(in DrawEntry entry)
        {
            if (entry.Queue <= 2500)
                s_OpaqueDraws.Add(entry);
            else
                s_TransparentDraws.Add(entry);
        }

        static int CompareOpaqueDraws(DrawEntry a, DrawEntry b)
        {
            int c = a.Queue.CompareTo(b.Queue);
            if (c != 0) return c;
            c = a.Distance.CompareTo(b.Distance);
            if (c != 0) return c;
            return a.Sequence.CompareTo(b.Sequence);
        }

        static int CompareTransparentDraws(DrawEntry a, DrawEntry b)
        {
            for (int level = 0; ; level++)
            {
                bool groupA = level < a.GroupDepth;
                bool groupB = level < b.GroupDepth;
                var gA = level == 0 ? a.Group0 : a.Group1;
                var gB = level == 0 ? b.Group0 : b.Group1;
                if (groupA && groupB && gA.Id == gB.Id) continue;

                int layerA = groupA ? gA.SortingLayer : a.SortingLayer;
                int layerB = groupB ? gB.SortingLayer : b.SortingLayer;
                int c = layerA.CompareTo(layerB);
                if (c != 0) return c;

                int orderA = groupA ? gA.SortingOrder : a.SortingOrder;
                int orderB = groupB ? gB.SortingOrder : b.SortingOrder;
                c = orderA.CompareTo(orderB);
                if (c != 0) return c;

                float distA = groupA ? gA.Distance : a.Distance;
                float distB = groupB ? gB.Distance : b.Distance;
                c = distB.CompareTo(distA); // Back-to-front
                if (c != 0) return c;

                if (groupA && groupB && gA.Id != gB.Id)
                    return gA.Id.CompareTo(gB.Id);

                break;
            }
            int qc = a.Queue.CompareTo(b.Queue);
            if (qc != 0) return qc;
            return a.Sequence.CompareTo(b.Sequence);
        }

        static void EmitDrawEntry(
            in DrawEntry entry,
            in Matrix4x4 camViewProj,
            int screenWidth,
            int screenHeight,
            ref int drawCount)
        {
            switch (entry.Kind)
            {
                case DrawEntryKind.Sprite:
                    EmitSpriteDraw(entry.Sprite, entry.Material, ref drawCount);
                    break;
                case DrawEntryKind.MeshSubmesh:
                    EmitMeshSubmeshDraw(entry, ref drawCount);
                    break;
                case DrawEntryKind.Particle:
                    EmitParticleDraw(entry.ParticleGeom, entry.Material, ref drawCount);
                    break;
                case DrawEntryKind.LineStrip:
                    EmitLineStripDraw(entry.Strip, entry.Material, ref drawCount);
                    break;
                case DrawEntryKind.Canvas:
                    CollectCanvasDraws(entry.Canvas, isOverlay: false, in camViewProj, screenWidth, screenHeight, ref drawCount);
                    break;
            }
        }

        static void EmitSpriteDraw(SpriteRenderer sr, Material mat, ref int drawCount)
        {
            var sp = sr.sprite;
            if (sp == null || sp.texture == null) return;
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

            ResolveMaterialAndState(
                mat,
                tex,
                sr.color,
                isOverlay: false,
                isCanvas: false,
                defaultQueue: 3000,
                allowLit3D: false,
                out uint texId,
                out uint mode,
                out ulong stateFlags,
                out Color tint,
                out Color outOrEmis,
                out Vector4 modeParams);

            float tw = Math.Max(1f, tex.width);
            float th = Math.Max(1f, tex.height);
            EnsureDrawCapacity(drawCount + 1);
            ref var item = ref s_DrawBuf[drawCount++];
            WriteDrawItem(
                ref item,
                in model,
                tint,
                outOrEmis,
                new Vector4(sp.rect.width / tw, sp.rect.height / th, sp.rect.x / tw, sp.rect.y / th),
                mode,
                modeParams,
                s_SpriteQuadMeshId,
                texId,
                stateFlags | StateDoubleSided,
                hasClip: false,
                0f, 0f, 0f, 0f);
        }

        static void EmitMeshSubmeshDraw(in DrawEntry entry, ref int drawCount)
        {
            var mesh = entry.Mesh;
            int subIdx = entry.Submesh;
            var mat = entry.Material;
            uint meshId = EnsureMeshUploaded(mesh, subIdx);
            if (meshId == 0) return;

            ResolveMaterialAndState(
                mat,
                overrideTex: null,
                Color.white,
                isOverlay: false,
                isCanvas: false,
                defaultQueue: 2000,
                allowLit3D: true,
                out uint texId,
                out uint mode,
                out ulong stateFlags,
                out Color tint,
                out Color outOrEmis,
                out Vector4 modeParams);

            uint bumpTexId = 0;
            Vector4 pbrExtra = Vector4.zero;
            if (mode == DrawModeLit3D)
            {
                PackedMaterialInfo meta = null;
                if (mat != null) s_MaterialMetaByInstanceId.TryGetValue(mat.GetInstanceID(), out meta);
                string shaderName = mat?.shader != null ? (mat.shader.name ?? "") : (meta?.ShaderName ?? "");
                bool isLegacyBlinn = ShaderLab.IsLegacyBlinnPhongShader(shaderName);

                float metallic = meta?.Metallic ?? 0f;
                float smoothness = meta?.Smoothness ?? 0.5f;
                float normalScale = meta?.BumpScale ?? 1f;
                float alphaCutoff = 0f;

                if (mat != null)
                {
                    if (TryGetMaterialFloat(mat, s_PropMetallic, out float mVal))
                        metallic = Math.Clamp(mVal, 0f, 1f);
                    if (TryGetMaterialFloat(mat, s_PropSmoothness, out float sVal))
                        smoothness = Math.Clamp(sVal, 0f, 1f);
                    else if (TryGetMaterialFloat(mat, s_PropGlossiness, out float gVal))
                        smoothness = Math.Clamp(gVal, 0f, 1f);
                    else if (TryGetMaterialFloat(mat, s_PropShininess, out float shVal))
                        smoothness = Math.Clamp(shVal, 0.05f, 1f);

                    var bumpTex = TryGetMaterialTexture(mat, s_PropBumpMap) as Texture2D;
                    if (bumpTex != null)
                    {
                        bumpTexId = EnsureTextureUploaded(bumpTex);
                        if (TryGetMaterialFloat(mat, s_PropBumpScale, out float bs))
                            normalScale = bs;
                    }

                    // Gate emission strictly on _EMISSION keyword so non-emissive Standard materials do not glow.
                    outOrEmis = Color.clear;
                    if (mat.IsKeywordEnabled("_EMISSION") && TryGetMaterialColor(mat, s_PropEmissionColor, out Color em))
                    {
                        if (em.r > 0.001f || em.g > 0.001f || em.b > 0.001f)
                        {
                            Color emLin = em.maxColorComponent > 1f ? em : em.linear;
                            outOrEmis = new Color(emLin.r, emLin.g, emLin.b, 1f);
                        }
                    }

                    bool isCutout = (entry.Queue >= 2400 && entry.Queue < 2600)
                        || mat.IsKeywordEnabled("_ALPHATEST_ON")
                        || (meta != null && meta.AlphaTest);
                    if (isCutout)
                    {
                        if (TryGetMaterialFloat(mat, s_PropCutoff, out float cVal))
                            alphaCutoff = Math.Clamp(cVal, 0.001f, 0.999f);
                        else if (meta != null && meta.Cutoff > 0f)
                            alphaCutoff = Math.Clamp(meta.Cutoff, 0.001f, 0.999f);
                        else
                            alphaCutoff = 0.5f;
                    }
                }
                else if (meta != null && meta.AlphaTest)
                {
                    alphaCutoff = meta.Cutoff > 0f ? Math.Clamp(meta.Cutoff, 0.001f, 0.999f) : 0.5f;
                }

                modeParams = new Vector4(0f, metallic, smoothness, normalScale);
                pbrExtra = new Vector4(
                    entry.ReceiveShadows ? 1f : 0f,
                    bumpTexId != 0 ? 1f : 0f,
                    alphaCutoff,
                    isLegacyBlinn ? 1f : 0f);

                stateFlags |= StateLit3DPipeline;
                if (entry.CastShadows && entry.Queue <= 2500)
                    stateFlags |= StateCastShadows;
                if (entry.ReceiveShadows)
                    stateFlags |= StateReceiveShadows;
            }

            Vector4 st = new Vector4(1f, 1f, 0f, 0f);
            if (mat != null)
            {
                var sc = mat.mainTextureScale;
                var of = mat.mainTextureOffset;
                st = new Vector4(sc.x != 0f ? sc.x : 1f, sc.y != 0f ? sc.y : 1f, of.x, of.y);
            }

            EnsureDrawCapacity(drawCount + 1);
            ref var item = ref s_DrawBuf[drawCount++];
            WriteDrawItem(
                ref item,
                in entry.Model,
                tint,
                outOrEmis,
                st,
                mode,
                modeParams,
                meshId,
                texId,
                stateFlags,
                hasClip: false,
                0f, 0f, 0f, 0f,
                bumpTexId,
                pbrExtra);

            int iid = mesh.GetInstanceID();
            if (mesh.m_Dirty && !s_PackedMeshPathsByInstanceId.ContainsKey(iid))
                s_DirtyMeshesThisFrame.Add(mesh);
        }

        static void EnsureSkyboxMeshesUploaded()
        {
            if (s_SkyboxCubeMeshId != 0) return;

            var allVerts = new IosVertex[24];
            var allIdx = new uint[36];
            void SetFace(int face,
                float x0, float y0, float z0,
                float x1, float y1, float z1,
                float x2, float y2, float z2,
                float x3, float y3, float z3)
            {
                void Put(int vi, float x, float y, float z, float u, float v)
                {
                    allVerts[face * 4 + vi] = new IosVertex
                    {
                        Px = x, Py = y, Pz = z,
                        Nx = x, Ny = y, Nz = z,
                        U = u, V = v,
                        Cr = 1f, Cg = 1f, Cb = 1f, Ca = 1f,
                    };
                }
                Put(0, x0, y0, z0, 0f, 0f);
                Put(1, x1, y1, z1, 1f, 0f);
                Put(2, x2, y2, z2, 1f, 1f);
                Put(3, x3, y3, z3, 0f, 1f);

                uint b = (uint)(face * 4);
                int o = face * 6;
                allIdx[o] = b; allIdx[o + 1] = b + 2; allIdx[o + 2] = b + 1;
                allIdx[o + 3] = b; allIdx[o + 4] = b + 3; allIdx[o + 5] = b + 2;
            }
            SetFace(0, -1f, -1f, 1f, 1f, -1f, 1f, 1f, 1f, 1f, -1f, 1f, 1f);
            SetFace(1, 1f, -1f, -1f, -1f, -1f, -1f, -1f, 1f, -1f, 1f, 1f, -1f);
            SetFace(2, 1f, -1f, 1f, 1f, -1f, -1f, 1f, 1f, -1f, 1f, 1f, 1f);
            SetFace(3, -1f, -1f, -1f, -1f, -1f, 1f, -1f, 1f, 1f, -1f, 1f, -1f);
            SetFace(4, -1f, 1f, 1f, 1f, 1f, 1f, 1f, 1f, -1f, -1f, 1f, -1f);
            SetFace(5, -1f, -1f, -1f, 1f, -1f, -1f, 1f, -1f, 1f, -1f, -1f, 1f);

            s_SkyboxCubeMeshId = s_NextNativeMeshId++;
            fixed (IosVertex* vp = allVerts)
            fixed (uint* ip = allIdx)
                unbound_ios_gfx_upload_mesh(s_SkyboxCubeMeshId, vp, 24, ip, 36);

            uint* faceIdx = stackalloc uint[6];
            faceIdx[0] = 0; faceIdx[1] = 2; faceIdx[2] = 1;
            faceIdx[3] = 0; faceIdx[4] = 3; faceIdx[5] = 2;
            fixed (IosVertex* allPtr = allVerts)
            {
                for (int f = 0; f < 6; f++)
                {
                    uint fid = s_NextNativeMeshId++;
                    unbound_ios_gfx_upload_mesh(fid, allPtr + f * 4, 4, faceIdx, 6);
                    s_SkyboxFaceMeshIds[f] = fid;
                }
            }
        }

        static void EmitCameraSkybox(Camera cam, ref int drawCount)
        {
            var sky = Skybox.Of(cam);
            if (sky == null) return;
            var kind = ShaderLab.ClassifySkyboxKind(sky);
            if (kind == MobileSkyboxKind.None) return;

            EnsureSkyboxMeshesUploaded();
            const ulong skyFlags = BlendOpaque | (4UL << StateDepthCompShift) | StateDoubleSided;
            float scale = MathF.Max(1f, cam.nearClipPlane * 2f);
            var camPos = cam.transform.position;

            if (kind == MobileSkyboxKind.Procedural)
            {
                var model = Matrix4x4.TRS(camPos, Quaternion.identity, new Vector3(scale, scale, scale));
                var skyTint = sky.HasProperty("_SkyTint") ? sky.GetColor("_SkyTint") : new Color(0.5f, 0.5f, 0.5f, 1f);
                var groundCol = sky.HasProperty("_GroundColor") ? sky.GetColor("_GroundColor") : new Color(0.369f, 0.349f, 0.341f, 1f);
                float exposure = sky.HasProperty("_Exposure") ? sky.GetFloat("_Exposure") : 1.3f;
                float atm = sky.HasProperty("_AtmosphereThickness") ? sky.GetFloat("_AtmosphereThickness") : 1f;
                float sunDisk = sky.HasProperty("_SunDisk") ? sky.GetFloat("_SunDisk") : 2f;
                if (sky.IsKeywordEnabled("_SUNDISK_NONE")) sunDisk = 0f;
                float sunSize = sky.HasProperty("_SunSize") ? sky.GetFloat("_SunSize") : 0.04f;
                float sunConv = sky.HasProperty("_SunSizeConvergence") ? sky.GetFloat("_SunSizeConvergence") : 5f;

                var sun = RenderSettings.sun;
                Vector3 toSun = new Vector3(0.32f, 0.76f, -0.56f).normalized;
                float sunIntensity = 0f;
                if (sun != null && sun.isActiveAndEnabled && sun.type == LightType.Directional)
                {
                    toSun = (-sun.transform.forward).normalized;
                    sunIntensity = Math.Max(sun.intensity, 0f);
                }

                EnsureDrawCapacity(drawCount + 1);
                ref var item = ref s_DrawBuf[drawCount++];
                WriteDrawItem(
                    ref item,
                    in model,
                    new Color(skyTint.r, skyTint.g, skyTint.b, exposure),
                    new Color(groundCol.r, groundCol.g, groundCol.b, atm),
                    new Vector4(toSun.x, toSun.y, toSun.z, sunSize),
                    DrawModeSkyboxProcedural,
                    new Vector4(0f, sunDisk, sunConv, sunIntensity),
                    s_SkyboxCubeMeshId,
                    0u,
                    skyFlags,
                    hasClip: false,
                    0f, 0f, 0f, 0f);
                return;
            }

            float rotDeg = sky.HasProperty("_Rotation") ? sky.GetFloat("_Rotation") : 0f;
            var rotModel = Matrix4x4.TRS(camPos, Quaternion.Euler(0f, -rotDeg, 0f), new Vector3(scale, scale, scale));
            var tint = sky.HasProperty("_Tint") ? sky.GetColor("_Tint") : new Color(0.5f, 0.5f, 0.5f, 1f);
            float texExposure = sky.HasProperty("_Exposure") ? sky.GetFloat("_Exposure") : 1f;

            if (kind == MobileSkyboxKind.SixSided)
            {
                for (int f = 0; f < 6; f++)
                {
                    Texture faceTex = sky.HasProperty(s_SkyFacePropNames[f]) ? sky.GetTexture(s_SkyFacePropNames[f]) : null;
                    uint faceTexId = faceTex != null ? EnsureTextureUploaded(faceTex) : 0u;
                    EnsureDrawCapacity(drawCount + 1);
                    ref var item = ref s_DrawBuf[drawCount++];
                    WriteDrawItem(
                        ref item,
                        in rotModel,
                        new Color(tint.r, tint.g, tint.b, 1f),
                        Color.clear,
                        new Vector4(1f, 1f, 0f, 0f),
                        DrawModeSkyboxSixSided,
                        new Vector4(0f, texExposure, 0f, 0f),
                        s_SkyboxFaceMeshIds[f],
                        faceTexId,
                        skyFlags,
                        hasClip: false,
                        0f, 0f, 0f, 0f);
                }
                return;
            }

            Texture panoTex = null;
            if (kind == MobileSkyboxKind.Cubemap)
            {
                if (sky.HasProperty("_Tex")) panoTex = sky.GetTexture("_Tex");
                if (panoTex == null && sky.HasProperty("_MainTex")) panoTex = sky.GetTexture("_MainTex");
            }
            else
            {
                if (sky.HasProperty("_MainTex")) panoTex = sky.GetTexture("_MainTex");
                if (panoTex == null && sky.HasProperty("_Tex")) panoTex = sky.GetTexture("_Tex");
            }
            uint panoTexId = panoTex != null ? EnsureTextureUploaded(panoTex) : 0u;
            if (panoTexId == 0u) return;

            EnsureDrawCapacity(drawCount + 1);
            ref var panoItem = ref s_DrawBuf[drawCount++];
            WriteDrawItem(
                ref panoItem,
                in rotModel,
                new Color(tint.r, tint.g, tint.b, 1f),
                Color.clear,
                new Vector4(1f, 1f, 0f, 0f),
                DrawModeSkyboxPanoramic,
                new Vector4(0f, texExposure, 0f, 0f),
                s_SkyboxCubeMeshId,
                panoTexId,
                skyFlags,
                hasClip: false,
                0f, 0f, 0f, 0f);
        }

        static void EmitParticleDraw(ParticleSystemRenderer.Geometry geom, Material mat, ref int drawCount)
        {
            uint meshId = UploadDynamicParticleGeometry(geom);
            if (meshId == 0) return;

            ResolveMaterialAndState(
                mat,
                overrideTex: geom.Texture,
                Color.white,
                isOverlay: false,
                isCanvas: false,
                defaultQueue: 3000,
                allowLit3D: false,
                out uint texId,
                out uint mode,
                out ulong stateFlags,
                out Color tint,
                out Color outOrEmis,
                out Vector4 modeParams,
                isParticleOrTrail: true);

            var identity = Matrix4x4.identity;
            EnsureDrawCapacity(drawCount + 1);
            ref var item = ref s_DrawBuf[drawCount++];
            WriteDrawItem(
                ref item,
                in identity,
                tint,
                outOrEmis,
                new Vector4(1f, 1f, 0f, 0f),
                mode,
                modeParams,
                meshId,
                texId,
                stateFlags | StateDoubleSided,
                hasClip: false,
                0f, 0f, 0f, 0f);
        }

        static void EmitLineStripDraw(LineStrip strip, Material mat, ref int drawCount)
        {
            uint meshId = UploadDynamicLineStrip(strip);
            if (meshId == 0) return;

            ResolveMaterialAndState(
                mat,
                overrideTex: null,
                Color.white,
                isOverlay: false,
                isCanvas: false,
                defaultQueue: 3000,
                allowLit3D: false,
                out uint texId,
                out uint mode,
                out ulong stateFlags,
                out Color tint,
                out Color outOrEmis,
                out Vector4 modeParams,
                isParticleOrTrail: true);

            var identity = Matrix4x4.identity;
            EnsureDrawCapacity(drawCount + 1);
            ref var item = ref s_DrawBuf[drawCount++];
            WriteDrawItem(
                ref item,
                in identity,
                tint,
                outOrEmis,
                new Vector4(1f, 1f, 0f, 0f),
                mode,
                modeParams,
                meshId,
                texId,
                stateFlags | StateDoubleSided,
                hasClip: false,
                0f, 0f, 0f, 0f);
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

        static void CollectCanvasDraws(
            Canvas canvas,
            bool isOverlay,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight,
            ref int drawCount)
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
            WalkCanvasTransform(
                canvas.transform,
                isCanvasRoot: true,
                isOverlay,
                in rootMatrix,
                in viewProj,
                screenWidth,
                screenHeight,
                parentAlpha,
                ref drawCount);
        }

        static void WalkCanvasTransform(
            Transform t,
            bool isCanvasRoot,
            bool isOverlay,
            in Matrix4x4 rootCanvasMatrix,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight,
            float parentAlpha,
            ref int drawCount)
        {
            var go = t.m_GameObject;
            if (go == null || !go.m_IsActive) return;

            var comps = go.m_Components;
            int compCount = comps.Count;
            float localAlpha = 1f;
            bool ignoreParentGroups = false;
            bool stopGroups = false;
            CanvasRenderer cr = null;

            for (int i = 0; i < compCount; i++)
            {
                var c = comps[i];
                if (!isCanvasRoot && c is Canvas nested && !nested.m_Destroyed)
                {
                    if (!nested.m_Enabled || nested.m_OverrideSorting) return;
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
                else if (c is CanvasRenderer found && !found.m_Destroyed)
                {
                    cr = found;
                }
            }

            float groupAlpha = ignoreParentGroups ? localAlpha : parentAlpha * localAlpha;
            if (cr != null && !cr.m_Cull && cr.m_Mesh != null && cr.m_MaterialCount > 0)
            {
                EmitCanvasRendererDraw(
                    cr,
                    t,
                    isOverlay,
                    in rootCanvasMatrix,
                    in viewProj,
                    screenWidth,
                    screenHeight,
                    groupAlpha,
                    usePopMaterials: false,
                    ref drawCount);
            }

            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
            {
                WalkCanvasTransform(
                    children[i],
                    isCanvasRoot: false,
                    isOverlay,
                    in rootCanvasMatrix,
                    in viewProj,
                    screenWidth,
                    screenHeight,
                    groupAlpha,
                    ref drawCount);
            }

            // Emit uGUI Mask pop materials after children so stencil state is restored cleanly for siblings.
            if (cr != null && !cr.m_Cull && cr.m_Mesh != null && cr.m_PopMaterialCount > 0)
            {
                EmitCanvasRendererDraw(
                    cr,
                    t,
                    isOverlay,
                    in rootCanvasMatrix,
                    in viewProj,
                    screenWidth,
                    screenHeight,
                    groupAlpha,
                    usePopMaterials: true,
                    ref drawCount);
            }
        }

        static void EmitCanvasRendererDraw(
            CanvasRenderer cr,
            Transform t,
            bool isOverlay,
            in Matrix4x4 rootCanvasMatrix,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight,
            float groupAlpha,
            bool usePopMaterials,
            ref int drawCount)
        {
            float alpha = cr.m_Color.a * groupAlpha;
            if (!usePopMaterials)
            {
                if (alpha <= 0.0001f) return;
                if (cr.m_CullTransparentMesh && cr.IsMeshAllTransparent()) return;
            }

            uint meshId = EnsureCanvasMeshUploaded(cr);
            if (meshId == 0) return;

            bool hasClip = cr.m_HasRectClipping;
            float clipMinX = -1e9f, clipMinY = -1e9f, clipMaxX = 1e9f, clipMaxY = 1e9f;
            if (hasClip)
            {
                var r = cr.m_ClipRect;
                if (isOverlay)
                {
                    var p0 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMin, r.yMin, 0f));
                    var p1 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMax, r.yMax, 0f));
                    clipMinX = Math.Min(p0.x, p1.x);
                    clipMinY = Math.Min(p0.y, p1.y);
                    clipMaxX = Math.Max(p0.x, p1.x);
                    clipMaxY = Math.Max(p0.y, p1.y);
                }
                else
                {
                    var mvp = viewProj * rootCanvasMatrix;
                    ProjectClipCorner(in mvp, r.xMin, r.yMin, screenWidth, screenHeight, out float sx0, out float sy0);
                    ProjectClipCorner(in mvp, r.xMax, r.yMin, screenWidth, screenHeight, out float sx1, out float sy1);
                    ProjectClipCorner(in mvp, r.xMax, r.yMax, screenWidth, screenHeight, out float sx2, out float sy2);
                    ProjectClipCorner(in mvp, r.xMin, r.yMax, screenWidth, screenHeight, out float sx3, out float sy3);
                    clipMinX = Math.Min(Math.Min(sx0, sx1), Math.Min(sx2, sx3));
                    clipMinY = Math.Min(Math.Min(sy0, sy1), Math.Min(sy2, sy3));
                    clipMaxX = Math.Max(Math.Max(sx0, sx1), Math.Max(sx2, sx3));
                    clipMaxY = Math.Max(Math.Max(sy0, sy1), Math.Max(sy2, sy3));
                }
            }

            var baseCol = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, alpha);
            var matArray = usePopMaterials ? cr.m_PopMaterials : cr.m_Materials;
            int matCount = usePopMaterials ? cr.m_PopMaterialCount : cr.m_MaterialCount;
            var model = t.localToWorldMatrix;

            for (int mi = 0; mi < matCount; mi++)
            {
                var held = (matArray != null && mi < matArray.Length) ? matArray[mi] : null;
                if (usePopMaterials && held == null) continue;
                if (!ReferenceEquals(held, null) && held == null) continue;
                var mat = held ?? CanvasSystem.DefaultMaterial;

                ResolveMaterialAndState(
                    mat,
                    cr.m_Texture,
                    baseCol,
                    isOverlay,
                    isCanvas: true,
                    defaultQueue: 3000,
                    allowLit3D: false,
                    out uint texId,
                    out uint mode,
                    out ulong stateFlags,
                    out Color tint,
                    out Color outOrEmis,
                    out Vector4 modeParams);

                EnsureDrawCapacity(drawCount + 1);
                ref var item = ref s_DrawBuf[drawCount++];
                WriteDrawItem(
                    ref item,
                    in model,
                    tint,
                    outOrEmis,
                    new Vector4(1f, 1f, 0f, 0f),
                    mode,
                    modeParams,
                    meshId,
                    texId,
                    stateFlags | StateDoubleSided,
                    hasClip,
                    clipMinX,
                    clipMinY,
                    clipMaxX,
                    clipMaxY);
            }
        }

        static void ProjectClipCorner(in Matrix4x4 mvp, float x, float y, int w, int h, out float sx, out float sy)
        {
            float cx = mvp.m00 * x + mvp.m01 * y + mvp.m03;
            float cy = mvp.m10 * x + mvp.m11 * y + mvp.m13;
            float cw = mvp.m30 * x + mvp.m31 * y + mvp.m33;
            float invW = MathF.Abs(cw) > 1e-6f ? 1f / cw : 1f;
            sx = (cx * invW * 0.5f + 0.5f) * w;
            sy = (cy * invW * 0.5f + 0.5f) * h;
        }

        static void ResolveMaterialAndState(
            Material mat,
            Texture overrideTex,
            Color baseTint,
            bool isOverlay,
            bool isCanvas,
            int defaultQueue,
            bool allowLit3D,
            out uint texId,
            out uint mode,
            out ulong stateFlags,
            out Color tint,
            out Color outOrEmis,
            out Vector4 modeParams,
            bool isParticleOrTrail = false)
        {
            texId = 0;
            tint = baseTint;
            outOrEmis = Color.clear;
            modeParams = Vector4.zero;

            PackedMaterialInfo meta = null;
            if (mat != null) s_MaterialMetaByInstanceId.TryGetValue(mat.GetInstanceID(), out meta);

            var shader = mat?.shader;
            string shaderName = shader != null ? (shader.name ?? "") : (meta?.ShaderName ?? "");
            var ps = shader != null ? shader.m_PassState : default;
            int queue = mat != null ? mat.renderQueue : defaultQueue;
            bool isOpaqueQueue = queue <= 2500;

            // 1. Resolve albedo texture (supports Texture2D, RenderTexture, and ShaderGraph properties without logging missing `_MainTex` errors).
            Texture tex = overrideTex;
            if (tex == null && mat != null)
                tex = mat.ResolveMobileAlbedoTexture();

            // 2. Resolve blend mode via shared mobile ShaderLab classifier (supports URP & Legacy Particles).
            bool metaAlphaFallback = meta != null && (meta.AlphaBlend || meta.ShaderKind == "sprite");
            byte blendByte = ShaderLab.ResolveMobileBlendMode(
                shaderName, ps, mat, queue, isCanvas, isParticleOrTrail, metaAlphaFallback);
            ulong blendMode = blendByte;

            // 3. Resolve shader draw mode and material tint.
            // Exclude TextMeshPro/Sprite (inline full-color sprite icons) and Bitmap shaders from SDF mode.
            bool isTmp = mat != null
                && shaderName.IndexOf("Sprite", StringComparison.OrdinalIgnoreCase) < 0
                && shaderName.IndexOf("Bitmap", StringComparison.OrdinalIgnoreCase) < 0
                && (shaderName.IndexOf("TextMeshPro", StringComparison.OrdinalIgnoreCase) >= 0
                    || shaderName.IndexOf("Distance Field", StringComparison.OrdinalIgnoreCase) >= 0
                    || (mat.HasProperty("_FaceDilate") && mat.HasProperty("_FaceColor")));
            bool isPackedUi = isCanvas && (
                ps.UsesPackedUv
                || shaderName.IndexOf("UIShiny", StringComparison.OrdinalIgnoreCase) >= 0
                || shaderName.IndexOf("UIEffect", StringComparison.OrdinalIgnoreCase) >= 0
                || (mat != null && mat.HasProperty("_ParamTex")));

            if (isTmp)
            {
                mode = DrawModeTmpSdf;
                if (mat.HasProperty("_FaceColor"))
                {
                    var fc = mat.GetColor("_FaceColor");
                    tint = new Color(tint.r * fc.r, tint.g * fc.g, tint.b * fc.b, tint.a * fc.a);
                }
                if (mat.HasProperty("_OutlineColor"))
                    outOrEmis = mat.GetColor("_OutlineColor");
                float dilate = mat.HasProperty("_FaceDilate") ? mat.GetFloat("_FaceDilate") : 0f;
                float ratioA = mat.HasProperty("_ScaleRatioA") ? mat.GetFloat("_ScaleRatioA") : 1f;
                float outlineW = mat.HasProperty("_OutlineWidth") ? mat.GetFloat("_OutlineWidth") : 0f;
                float softness = mat.HasProperty("_OutlineSoftness") ? mat.GetFloat("_OutlineSoftness") : 0f;
                modeParams = new Vector4(0f, dilate * ratioA, outlineW * ratioA, softness);
            }
            else if (isPackedUi)
            {
                mode = DrawModePackedUi;
                if (mat != null && mat.HasProperty("_Color"))
                {
                    var mc = mat.GetColor("_Color");
                    tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
                }
                float loc = mat != null && mat.HasProperty("_Location") ? mat.GetFloat("_Location") : 0.5f;
                float width = mat != null && mat.HasProperty("_Width") ? mat.GetFloat("_Width") : 0.25f;
                float bright = mat != null && mat.HasProperty("_Brightness") ? mat.GetFloat("_Brightness") : 0f;
                modeParams = new Vector4(0f, loc, width, bright);
            }
            else
            {
                if (mat != null)
                {
                    bool isUrp = shaderName.StartsWith("Universal Render Pipeline/", StringComparison.OrdinalIgnoreCase);
                    Color mc;
                    if (isUrp && TryGetMaterialColor(mat, s_PropBaseColor, out var cBaseUrp))
                    {
                        mc = cBaseUrp;
                    }
                    else if (!isUrp && TryGetMaterialColor(mat, s_PropTintColor, out var cTint))
                    {
                        mc = new Color(MathF.Min(cTint.r * 2f, 2f), MathF.Min(cTint.g * 2f, 2f), MathF.Min(cTint.b * 2f, 2f), MathF.Min(cTint.a * 2f, 1f));
                    }
                    else if (TryGetMaterialColor(mat, s_PropBaseColor, out var cBase))
                    {
                        mc = cBase;
                    }
                    else if (TryGetMaterialColor(mat, s_PropColor, out var c0))
                    {
                        mc = c0;
                    }
                    else
                    {
                        mc = meta?.Color ?? Color.white;
                    }
                    tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
                }

                bool isPremulBlend = blendMode == BlendPremul || blendMode == BlendPremulAdditive;
                bool isSpineShader = shaderName.StartsWith("Spine/", StringComparison.OrdinalIgnoreCase);
                bool straightAlphaTex = !isSpineShader
                    || shaderName.IndexOf("Straight", StringComparison.OrdinalIgnoreCase) >= 0
                    || (mat != null && mat.HasProperty("_StraightAlphaInput") && mat.GetFloat("_StraightAlphaInput") > 0.5f)
                    || (mat != null && mat.IsKeywordEnabled("_STRAIGHT_ALPHA_INPUT"));

                if (tex is Texture2D fontTex && (fontTex.format == TextureFormat.Alpha8 || fontTex.format == TextureFormat.R8)
                    && shaderName.IndexOf("Font", StringComparison.OrdinalIgnoreCase) >= 0)
                {
                    mode = DrawModeAlphaFont;
                }
                else if (isPremulBlend)
                {
                    mode = DrawModePremul2D;
                    modeParams = new Vector4(0f, straightAlphaTex ? 1f : 0f, 0f, 0f);
                }
                else
                {
                    bool isLit3D = allowLit3D && !isParticleOrTrail && (ShaderLab.IsLit3DShader(shaderName, ps, isCanvas)
                        || (!isCanvas && !ps.Parsed && !ps.LightingOff && meta != null && meta.ShaderKind == "lit" && !meta.AlphaBlend && isOpaqueQueue));
                    if (isLit3D)
                    {
                        mode = DrawModeLit3D;
                        modeParams = new Vector4(0f, meta?.Metallic ?? 0f, meta?.Smoothness ?? 0.5f, meta?.BumpScale ?? 1f);
                    }
                    else
                    {
                        mode = DrawModeUnlit2D;
                        bool unlitCutout = (queue >= 2400 && queue < 2600)
                            || (mat != null && mat.IsKeywordEnabled("_ALPHATEST_ON"))
                            || (meta != null && meta.AlphaTest);
                        float cutoff = (unlitCutout && mat != null && TryGetMaterialFloat(mat, s_PropCutoff, out float cf))
                            ? cf
                            : 0f;
                        float noAlphaDiscard = blendMode == BlendOpaque ? 1f : 0f;
                        modeParams = new Vector4(0f, 0f, cutoff, noAlphaDiscard);
                    }
                }
            }

            if (tex != null) texId = EnsureTextureUploaded(tex);

            // 4. Resolve depth write, depth compare, color mask, and stencil state -> packed `stateFlags`.
            var (depthWrite, depthCompByte) = ShaderLab.ResolveMobileDepthState(
                ps, mat, queue, blendByte, isOverlay, isCanvas, isParticleOrTrail);
            ulong depthComp = depthCompByte;

            bool colorWriteOff = ps.Parsed && ps.ColorMaskZero;
            if (!colorWriteOff && mat != null && mat.HasProperty("_ColorMask") && mat.GetFloat("_ColorMask") == 0f)
                colorWriteOff = true;

            ulong stencilComp = 8UL; // Always
            ulong stencilOp = 0UL;   // Keep
            ulong stencilRef = 0UL;
            ulong stencilRead = 255UL;
            ulong stencilWrite = 255UL;
            bool hasCustomMasks = false;

            if (mat != null)
            {
                if (mat.HasProperty("_StencilComp"))
                    stencilComp = (ulong)Math.Clamp((int)mat.GetFloat("_StencilComp"), 0, 8);
                else if (ps.Parsed && ps.HasStencil && ps.StencilComp != 0)
                    stencilComp = ps.StencilComp;

                if (mat.HasProperty("_StencilOp"))
                    stencilOp = (ulong)Math.Clamp((int)mat.GetFloat("_StencilOp"), 0, 7);
                else if (ps.Parsed && ps.HasStencil && ps.StencilOp != 0)
                    stencilOp = ps.StencilOp;

                if (mat.HasProperty("_Stencil"))
                    stencilRef = (ulong)Math.Clamp((int)mat.GetFloat("_Stencil"), 0, 255);
                else if (mat.HasProperty("_StencilRef"))
                    stencilRef = (ulong)Math.Clamp((int)mat.GetFloat("_StencilRef"), 0, 255);
                else if (ps.Parsed && ps.HasStencil)
                    stencilRef = ps.StencilRef;

                if (mat.HasProperty("_StencilReadMask"))
                {
                    stencilRead = (ulong)Math.Clamp((int)mat.GetFloat("_StencilReadMask"), 0, 255);
                    hasCustomMasks = true;
                }
                if (mat.HasProperty("_StencilWriteMask"))
                {
                    stencilWrite = (ulong)Math.Clamp((int)mat.GetFloat("_StencilWriteMask"), 0, 255);
                    hasCustomMasks = true;
                }
            }
            else if (ps.Parsed && ps.HasStencil)
            {
                stencilComp = ps.StencilComp != 0 ? (ulong)ps.StencilComp : 8UL;
                stencilOp = ps.StencilOp;
                stencilRef = ps.StencilRef;
            }
            if (stencilComp == 0UL) stencilComp = 8UL;
            bool stencilActive = stencilComp != 8UL || stencilOp != 0UL;

            bool doubleSided = isCanvas || mode != DrawModeLit3D || blendMode != BlendOpaque;

            stateFlags = (blendMode & 0x7UL)
                | (depthWrite ? StateDepthWrite : 0UL)
                | ((depthComp & 0xFUL) << StateDepthCompShift)
                | (colorWriteOff ? StateColorWriteOff : 0UL)
                | ((stencilComp & 0xFUL) << StateStencilCompShift)
                | ((stencilOp & 0xFUL) << StateStencilOpShift)
                | ((stencilRef & 0xFFUL) << StateStencilRefShift)
                | (doubleSided ? StateDoubleSided : 0UL);
            if (hasCustomMasks && stencilActive && (stencilRead != 255UL || stencilWrite != 255UL))
            {
                stateFlags |= StateHasStencilMasks
                    | ((stencilRead & 0xFFUL) << StateStencilReadShift)
                    | ((stencilWrite & 0xFFUL) << StateStencilWriteShift);
            }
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
                WriteMatrix(model, dst);
            var lin = tint.linear;
            item.BaseR = lin.r;
            item.BaseG = lin.g;
            item.BaseB = lin.b;
            item.BaseA = tint.a;

            if (mode == DrawModeTmpSdf)
            {
                var linOut = outOrEmis.linear;
                item.OutOrEmisR = linOut.r;
                item.OutOrEmisG = linOut.g;
                item.OutOrEmisB = linOut.b;
                item.OutOrEmisA = outOrEmis.a;
            }
            else if (mode == DrawModeLit3D)
            {
                // Emission RGB is already linear when supplied by EmitMeshSubmeshDraw; A = enabled flag (0/1).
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
            item.ParamY = modeParams.y;
            item.ParamZ = modeParams.z;
            item.ParamW = modeParams.w;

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

        static void SortCamerasByDepth(Camera[] cams, int count)
        {
            for (int i = 1; i < count; i++)
            {
                var key = cams[i];
                int j = i - 1;
                while (j >= 0 && cams[j].depth > key.depth)
                {
                    cams[j + 1] = cams[j];
                    j--;
                }
                cams[j + 1] = key;
            }
        }

        static Matrix4x4 BuildViewProj(Camera cam, float aspect, bool flipY = false)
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
            if (flipY)
            {
                proj.m11 = -proj.m11;
                proj.m13 = -proj.m13;
            }
            return proj * cam.worldToCameraMatrix;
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
