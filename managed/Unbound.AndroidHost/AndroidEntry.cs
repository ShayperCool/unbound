using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.AndroidHost;

internal sealed class AndroidBootConfig
{
    public string DataDir { get; set; } = "";
    public string ManagedDir { get; set; } = "";
    public string FacadeDir { get; set; } = "";
    public string ProductName { get; set; } = "UnboundPlayer";
    public string CompanyName { get; set; } = "DefaultCompany";
    public string PackageName { get; set; } = "com.unbound.player";
    public string VersionName { get; set; } = "1.0";
    public string UnityVersion { get; set; } = "6000.0.71f1";
    public string GraphicsDevice { get; set; } = "Vulkan";
    public string GraphicsDeviceName { get; set; } = "";
    public string GraphicsDeviceVendor { get; set; } = "";
    public string GraphicsDeviceVersion { get; set; } = "";
    public int GraphicsDeviceVendorId { get; set; }
    public int GraphicsDeviceId { get; set; }
    public string OperatingSystem { get; set; } = "";
    public string DeviceModel { get; set; } = "";
    public string FirstScene { get; set; } = "";
    public int ScreenWidth { get; set; } = 1080;
    public int ScreenHeight { get; set; } = 1920;
    public List<AndroidSceneEntry> BuildScenes { get; set; } = new();
    public List<AndroidAssemblyEntry> Assemblies { get; set; } = new();
    public List<AndroidPreloadedAssetEntry> PreloadedAssets { get; set; } = new();
    public List<string> Tags { get; set; } = new();
    public List<string> Layers { get; set; } = new();
    public List<AndroidSortingLayerEntry> SortingLayers { get; set; } = new();
    public float FixedDeltaTime { get; set; } = 0.02f;
    public float MaximumDeltaTime { get; set; } = 0.33333334f;
    public float TimeScale { get; set; } = 1f;
    public int ColorSpace { get; set; }
    public int TransparencySortMode { get; set; }
    public float[] TransparencySortAxis { get; set; } = new[] { 0f, 0f, 1f };
    public Dictionary<string, Dictionary<string, AndroidBuiltinEntry>> Builtins { get; set; } = new();
}

internal sealed class AndroidBuiltinEntry
{
    public int Class { get; set; }
    public string Name { get; set; } = "";
    public string Path { get; set; } = "";
}

internal sealed class AndroidSortingLayerEntry
{
    public string Name { get; set; } = "";
    public int Id { get; set; }
    public bool Locked { get; set; }
}

internal sealed class AndroidPreloadedAssetEntry
{
    public string Guid { get; set; } = "";
    public long FileId { get; set; }
}

internal sealed class AndroidSceneEntry
{
    public string Path { get; set; } = "";
    public string PackPath { get; set; } = "";
}

internal sealed class AndroidAssemblyEntry
{
    public string Name { get; set; } = "";
    public string Dll { get; set; } = "";
    public string? PluginGuid { get; set; }
    public List<AndroidScriptEntry> Scripts { get; set; } = new();
}

internal sealed class AndroidScriptEntry
{
    public string FileName { get; set; } = "";
    public string? ClassName { get; set; }
    public string Guid { get; set; } = "";
    public string? Namespace { get; set; }
}

[StructLayout(LayoutKind.Sequential)]
internal struct AndroidTouchEvent
{
    public int FingerId;
    public int Phase;
    public float X;
    public float Y;
}

[StructLayout(LayoutKind.Sequential)]
internal struct AndroidKeyEvent
{
    public int KeyCode;
    public int Pressed;
}

[StructLayout(LayoutKind.Sequential)]
internal struct AndroidCutoutRect
{
    public float X;
    public float Y;
    public float Width;
    public float Height;
}

/// <summary>Matches <c>AndroidDisplayMetrics</c> in <c>crates/unbound-android/src/managed_host.rs</c>.</summary>
[StructLayout(LayoutKind.Sequential)]
internal struct AndroidDisplayMetrics
{
    public ulong Version;
    public float Dpi;
    public float SafeX;
    public float SafeY;
    public float SafeWidth;
    public float SafeHeight;
    public int Orientation;
    public int CutoutCount;
    public AndroidCutoutRect Cutout0;
    public AndroidCutoutRect Cutout1;
    public AndroidCutoutRect Cutout2;
    public AndroidCutoutRect Cutout3;
    public AndroidCutoutRect Cutout4;
    public AndroidCutoutRect Cutout5;
    public AndroidCutoutRect Cutout6;
    public AndroidCutoutRect Cutout7;
}

[StructLayout(LayoutKind.Sequential)]
internal struct AndroidLocalLight
{
    public float PosX, PosY, PosZ, Range;
    public float ColR, ColG, ColB, LightType;
    public float DirX, DirY, DirZ, CosOuter;
}

/// <summary>Matches <c>SceneLightingUniform</c> (416 bytes, std140) in <c>crates/unbound-android/src/managed_host.rs</c>.</summary>
[StructLayout(LayoutKind.Sequential)]
internal unsafe struct AndroidSceneLighting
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
    public AndroidLocalLight Local0;
    public AndroidLocalLight Local1;
    public AndroidLocalLight Local2;
    public AndroidLocalLight Local3;
    public float SpotInner0, SpotInner1, SpotInner2, SpotInner3;
}

/// <summary>
/// Native entry points invoked by <c>libunbound.so</c> via <c>coreclr_create_delegate</c>.
/// Boots Unbound's managed <c>UnityEngine</c> runtime on Android, enables the live JNI bridge,
/// real-time AAudio backend, texture/image/font importers, touch forwarding, and submits cameras,
/// 3D/skinned/Spine meshes, 2D sprites, particles, trails, lines, stencil/depth masks, and
/// uGUI/TextMeshPro canvases in unified Unity sort order to <c>unbound-android</c>'s <c>wgpu</c>
/// renderer.
/// </summary>
public static unsafe class AndroidEntry
{
    const string Lib = "unbound";
    const int VertexFloats = 12;

    // Shader modes matching `crates/unbound-android/src/managed_host.rs`.
    const uint DrawModeLit3D = 0;
    const uint DrawModeUnlit2D = 1;
    const uint DrawModeTmpSdf = 2;
    const uint DrawModeAlphaFont = 3;
    const uint DrawModePremul2D = 4;
    const uint DrawModePackedUi = 5;
    const uint DrawModeSkyboxProcedural = 6;
    const uint DrawModeSkyboxSixSided = 7;
    const uint DrawModeSkyboxPanoramic = 8;

    // Packed state_flags matching `draw_state` in `crates/unbound-android/src/managed_host.rs`.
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
    const ulong StateLit3DPipeline = 1UL << 42;
    const ulong StateCastShadows = 1UL << 43;
    const ulong StateReceiveShadows = 1UL << 44;

    const uint ClearNone = 0;
    const uint ClearColorAndDepth = 1;
    const uint ClearDepthOnly = 2;

    static readonly int s_PropMetallic = Shader.PropertyToID("_Metallic");
    static readonly int s_PropSmoothness = Shader.PropertyToID("_Smoothness");
    static readonly int s_PropGlossiness = Shader.PropertyToID("_Glossiness");
    static readonly int s_PropShininess = Shader.PropertyToID("_Shininess");
    static readonly int s_PropBumpMap = Shader.PropertyToID("_BumpMap");
    static readonly int s_PropBumpScale = Shader.PropertyToID("_BumpScale");
    static readonly int s_PropEmissionColor = Shader.PropertyToID("_EmissionColor");
    static readonly int s_PropCutoff = Shader.PropertyToID("_Cutoff");
    static readonly int s_PropSkyTint = Shader.PropertyToID("_SkyTint");
    static readonly int s_PropGroundColor = Shader.PropertyToID("_GroundColor");
    static readonly int s_PropAtmosphereThickness = Shader.PropertyToID("_AtmosphereThickness");
    static readonly int s_PropExposure = Shader.PropertyToID("_Exposure");
    static readonly int s_PropRotation = Shader.PropertyToID("_Rotation");
    static readonly int s_PropSunDisk = Shader.PropertyToID("_SunDisk");
    static readonly int s_PropSunSize = Shader.PropertyToID("_SunSize");
    static readonly int s_PropSunSizeConvergence = Shader.PropertyToID("_SunSizeConvergence");
    static readonly int s_PropTint = Shader.PropertyToID("_Tint");
    static readonly int s_PropTex = Shader.PropertyToID("_Tex");
    static readonly int s_PropMainTex = Shader.PropertyToID("_MainTex");
    static readonly int[] s_PropSkyFaceTex =
    {
        Shader.PropertyToID("_FrontTex"),
        Shader.PropertyToID("_BackTex"),
        Shader.PropertyToID("_LeftTex"),
        Shader.PropertyToID("_RightTex"),
        Shader.PropertyToID("_UpTex"),
        Shader.PropertyToID("_DownTex"),
    };
    const ulong SkyboxCubeMeshId = 0xFFFF_FFFF_0000_0001UL;
    static bool s_SkyboxCubeUploaded;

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

    static Texture? TryGetMaterialTexture(Material mat, int propId)
    {
        if (mat.m_Textures.TryGetValue(propId, out var slot))
            return slot.Texture ? slot.Texture : null;
        return null;
    }

    static readonly Dictionary<ulong, (int PosVer, int IdxVer, int SyncVer)> s_UploadedMeshes = new();
    static float[] s_VertexScratch = new float[VertexFloats * 256];
    static uint[] s_IndexScratch = new uint[512];
    static readonly byte[] s_KeyBitmap = new byte[64];
    static readonly AndroidKeyEvent[] s_RawKeyScratch = new AndroidKeyEvent[32];
    static readonly KeyEvent[] s_FrameKeyEventScratch = new KeyEvent[32];
    static bool s_HasFocus = true;
    static bool s_IsPaused;
    static readonly List<Camera> s_CameraScratch = new(8);
    static readonly List<Camera> s_OffscreenCameraScratch = new(4);
    static Camera[] s_CameraArrayScratch = new Camera[8];
    static readonly List<Canvas> s_CanvasScratch = new(16);
    static readonly List<Renderer> s_ActiveRenderers = new(128);
    static readonly List<SkinnedMeshRenderer> s_SkinnedBatchScratch = new(32);
    static readonly List<AndroidDrawEntry> s_OpaqueDraws = new(64);
    static readonly List<AndroidDrawEntry> s_TransparentDraws = new(256);
    static readonly Light?[] s_LocalLightScratch = new Light?[4];
    static readonly float[] s_LocalLightDistScratch = new float[4];
    static readonly List<SortingGroup> s_GroupWalkScratch = new(8);
    static readonly MobileTouchTracker s_TouchTracker = new();
    static readonly Touch[] s_TouchOutScratch = new Touch[MobileTouchTracker.MaxTouches];
    static readonly AndroidTouchEvent[] s_RawTouchScratch = new AndroidTouchEvent[32];
    static readonly Comparison<Camera> s_CompareCameras = CompareCameras;
    static readonly Comparison<AndroidDrawEntry> s_CompareOpaque = CompareOpaqueDraws;
    static readonly Comparison<AndroidDrawEntry> s_CompareTransparent = CompareTransparentDraws;
    static readonly Comparison<Canvas> s_CompareCanvases = CompareCanvases;
    static float s_LastPointerX;
    static float s_LastPointerY;
    static bool s_HasPointerPos;
    static ulong s_LastDisplayMetricsVersion = ulong.MaxValue;
    static int s_LastDisplayMetricsWidth;
    static int s_LastDisplayMetricsHeight;
    static bool s_Initialized;

    enum DrawEntryKind : byte
    {
        MeshSubmesh,
        Sprite,
        ParticleGeometry,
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

    struct AndroidDrawEntry
    {
        public DrawEntryKind Kind;
        public Mesh? Mesh;
        public ParticleSystemRenderer.Geometry? ParticleGeom;
        public LineStrip? Strip;
        public int Submesh;
        public bool IsDynamic;
        public bool CastShadows;
        public bool ReceiveShadows;
        public SpriteRenderer? Sprite;
        public Canvas? Canvas;
        public Material? Material;
        public Texture? OverrideTexture;
        public Matrix4x4 Model;
        public Color Color;
        public int Queue;
        public int SortingLayer;
        public int SortingOrder;
        public float Distance;
        public int Sequence;
        public int GroupDepth;
        public SortGroupLevel Group0;
        public SortGroupLevel Group1;
    }

    // ---- Native callbacks exported by libunbound.so ----

    [DllImport(Lib, EntryPoint = "unbound_android_register_host_callbacks", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeRegisterHostCallbacks(
        delegate* unmanaged<IntPtr, int, int> initFn,
        delegate* unmanaged<float, int, int, int> tickFn,
        delegate* unmanaged<IntPtr, IntPtr, IntPtr, void> deliverFn,
        delegate* unmanaged<void> shutdownFn);

    [DllImport(Lib, EntryPoint = "unbound_android_log", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeLog(int level, byte* text, int length);

    [DllImport(Lib, EntryPoint = "unbound_android_free_buffer", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeFreeBuffer(NativeBuffer buffer);

    [DllImport(Lib, EntryPoint = "unbound_android_call", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeCall(byte* method, int methodLen, byte* req, int reqLen, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_load_documents", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeLoadDocuments(byte* path, int length, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_import_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeImportTexture(ulong handle, byte* guid, int guidLen, ImportedTextureInfo* outInfo);

    [DllImport(Lib, EntryPoint = "unbound_android_upload_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeUploadTexture(ulong handle, TexturePacket* packet);

    [DllImport(Lib, EntryPoint = "unbound_android_release_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeReleaseTexture(ulong handle);

    [DllImport(Lib, EntryPoint = "unbound_android_image_decode", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeImageDecode(byte* bytes, int length, int* width, int* height, int* isJpeg, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_font_glyph", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeFontGlyph(ulong font, uint codepoint, float size, int style, GlyphInfo* outInfo, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_font_glyph_index", CallingConvention = CallingConvention.Cdecl)]
    static extern uint NativeFontGlyphIndex(ulong font, uint codepoint);

    [DllImport(Lib, EntryPoint = "unbound_android_font_render_glyph", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeFontRenderGlyph(ulong font, uint glyph, int pixelSize, int loadFlags, int renderMode, int padding, TextCoreGlyphInfo* outInfo, NativeBuffer* outBuf);

    // ---- Audio native callbacks exported by libunbound.so ----

    [DllImport(Lib, EntryPoint = "unbound_android_audio_import_clip", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioImportClip(ulong handle, byte* guid, int guidLen, AudioClipInfo* outInfo);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_decode_clip", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioDecodeClip(ulong handle, byte* data, int len, int audioType, int headerOnly, AudioClipInfo* outInfo);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_create_clip", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioCreateClip(ulong handle, int frames, int channels, int frequency, int stream);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_clip_data", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioClipData(ulong handle, int offsetFrames, float* data, int len, int write);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_release_clip", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioReleaseClip(ulong handle);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_update_source", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioUpdateSource(ulong handle, AudioSourcePacket* packet);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_source_command", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioSourceCommand(ulong handle, AudioSourceCommand* cmd);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_source_state", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioSourceState(ulong handle, AudioSourceState* outState);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_release_source", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioReleaseSource(ulong handle);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_update_group", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioUpdateGroup(ulong handle, float gain, float pitch);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_frame", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioFrame(AudioFramePacket* packet, AudioStatus* outStatus);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_dsp_time", CallingConvention = CallingConvention.Cdecl)]
    static extern double NativeAudioDspTime();

    [DllImport(Lib, EntryPoint = "unbound_android_audio_advance", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioAdvance(double realDelta);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_output_data", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeAudioOutputData(ulong handle, int channel, float* data, int len, int window);

    [DllImport(Lib, EntryPoint = "unbound_android_audio_set_callback", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeAudioSetCallback(delegate* unmanaged<int, ulong, float*, int, int, long, void> cb);

    // ---- Plugins, Jobs, World, Touch & Render native callbacks ----

    [DllImport(Lib, EntryPoint = "unbound_android_plugin_load", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativePluginLoad(void* loadFn);

    [DllImport(Lib, EntryPoint = "unbound_android_resolve_native_library", CallingConvention = CallingConvention.Cdecl)]
    static extern IntPtr NativeResolveNativeLibrary(byte* name, int length);

    [DllImport(Lib, EntryPoint = "unbound_android_jobs_api", CallingConvention = CallingConvention.Cdecl)]
    static extern void* NativeJobsApi();

    [DllImport(Lib, EntryPoint = "unbound_android_world_api", CallingConvention = CallingConvention.Cdecl)]
    static extern void* NativeWorldApi();

    [DllImport(Lib, EntryPoint = "unbound_android_poll_touches", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativePollTouches(AndroidTouchEvent* outEvents, int maxCount);

    [DllImport(Lib, EntryPoint = "unbound_android_poll_key_events", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativePollKeyEvents(AndroidKeyEvent* outEvents, int maxCount);

    [DllImport(Lib, EntryPoint = "unbound_android_set_back_button_leaves_app", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetBackButtonLeavesApp(int leaves);

    [DllImport(Lib, EntryPoint = "unbound_android_vibrate", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeVibrate();

    [DllImport(Lib, EntryPoint = "unbound_android_register_lifecycle_callback", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeRegisterLifecycleCallback(delegate* unmanaged<int, int, IntPtr, void> cb);

    [DllImport(Lib, EntryPoint = "unbound_android_get_display_metrics", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeGetDisplayMetrics(int screenWidth, int screenHeight, AndroidDisplayMetrics* outMetrics);

    [DllImport(Lib, EntryPoint = "unbound_android_set_target_frame_rate", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetTargetFrameRate(int fps);

    [DllImport(Lib, EntryPoint = "unbound_android_begin_frame", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginFrame();

    [DllImport(Lib, EntryPoint = "unbound_android_begin_pass", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginPass(int isOverlay, uint clearFlags, float r, float g, float b, float a, float* viewProj16);

    [DllImport(Lib, EntryPoint = "unbound_android_begin_pass_target", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginPassTarget(
        ulong targetTextureId,
        uint targetWidth,
        uint targetHeight,
        int isOverlay,
        uint clearFlags,
        float r,
        float g,
        float b,
        float a,
        float* viewProj16);

    [DllImport(Lib, EntryPoint = "unbound_android_set_pass_lighting", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetPassLighting(AndroidSceneLighting* lighting);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_draw", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitDraw(
        ulong meshId,
        ulong textureId,
        uint mode,
        ulong stateFlags,
        float* vertices,
        uint vertexCount,
        uint* indices,
        uint indexCount,
        float* model16,
        float* color4,
        float* outlineColor4,
        float* sdfParams4,
        float* clipRect4);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_draw_pbr", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitDrawPbr(
        ulong meshId,
        ulong textureId,
        ulong bumpTextureId,
        uint mode,
        ulong stateFlags,
        float* vertices,
        uint vertexCount,
        uint* indices,
        uint indexCount,
        float* model16,
        float* color4,
        float* emissionColor4,
        float* pbrParams4,
        float* pbrExtra4,
        float* clipRect4);

    // ---- UnmanagedCallersOnly trampolines for NativeApi ----

    [UnmanagedCallersOnly]
    static void LogTrampoline(int level, byte* text, int length) => NativeLog(level, text, length);

    [UnmanagedCallersOnly]
    static void FreeBufferTrampoline(NativeBuffer buf) => NativeFreeBuffer(buf);

    [UnmanagedCallersOnly]
    static int CallTrampoline(byte* method, int methodLen, byte* req, int reqLen, NativeBuffer* outBuf) =>
        NativeCall(method, methodLen, req, reqLen, outBuf);

    [UnmanagedCallersOnly]
    static int LoadDocumentsTrampoline(byte* path, int length, NativeBuffer* outBuf) =>
        NativeLoadDocuments(path, length, outBuf);

    [UnmanagedCallersOnly]
    static void SubmitCommandsTrampoline(byte* data, long length) { }

    [UnmanagedCallersOnly]
    static int ImportTextureTrampoline(ulong handle, byte* guid, int guidLen, ImportedTextureInfo* outInfo) =>
        NativeImportTexture(handle, guid, guidLen, outInfo);

    [UnmanagedCallersOnly]
    static void UploadTextureTrampoline(ulong handle, TexturePacket* packet) =>
        NativeUploadTexture(handle, packet);

    [UnmanagedCallersOnly]
    static void ReleaseTextureTrampoline(ulong handle) =>
        NativeReleaseTexture(handle);

    [UnmanagedCallersOnly]
    static int ImageDecodeTrampoline(byte* bytes, int length, int* width, int* height, int* isJpeg, NativeBuffer* outBuf) =>
        NativeImageDecode(bytes, length, width, height, isJpeg, outBuf);

    [UnmanagedCallersOnly]
    static int FontGlyphTrampoline(ulong font, uint codepoint, float size, int style, GlyphInfo* outInfo, NativeBuffer* outBuf) =>
        NativeFontGlyph(font, codepoint, size, style, outInfo, outBuf);

    [UnmanagedCallersOnly]
    static uint FontGlyphIndexTrampoline(ulong font, uint codepoint) =>
        NativeFontGlyphIndex(font, codepoint);

    [UnmanagedCallersOnly]
    static int FontRenderGlyphTrampoline(ulong font, uint glyph, int pixelSize, int loadFlags, int renderMode, int padding, TextCoreGlyphInfo* outInfo, NativeBuffer* outBuf) =>
        NativeFontRenderGlyph(font, glyph, pixelSize, loadFlags, renderMode, padding, outInfo, outBuf);

    [UnmanagedCallersOnly]
    static int AudioImportClipTrampoline(ulong handle, byte* guid, int guidLen, AudioClipInfo* outInfo) =>
        NativeAudioImportClip(handle, guid, guidLen, outInfo);

    [UnmanagedCallersOnly]
    static int AudioDecodeClipTrampoline(ulong handle, byte* data, int len, int audioType, int headerOnly, AudioClipInfo* outInfo) =>
        NativeAudioDecodeClip(handle, data, len, audioType, headerOnly, outInfo);

    [UnmanagedCallersOnly]
    static void AudioCreateClipTrampoline(ulong handle, int frames, int channels, int frequency, int stream) =>
        NativeAudioCreateClip(handle, frames, channels, frequency, stream);

    [UnmanagedCallersOnly]
    static int AudioClipDataTrampoline(ulong handle, int offsetFrames, float* data, int len, int write) =>
        NativeAudioClipData(handle, offsetFrames, data, len, write);

    [UnmanagedCallersOnly]
    static void AudioReleaseClipTrampoline(ulong handle) =>
        NativeAudioReleaseClip(handle);

    [UnmanagedCallersOnly]
    static int AudioUpdateSourceTrampoline(ulong handle, AudioSourcePacket* packet) =>
        NativeAudioUpdateSource(handle, packet);

    [UnmanagedCallersOnly]
    static int AudioSourceCommandTrampoline(ulong handle, AudioSourceCommand* cmd) =>
        NativeAudioSourceCommand(handle, cmd);

    [UnmanagedCallersOnly]
    static void AudioSourceStateTrampoline(ulong handle, AudioSourceState* outState) =>
        NativeAudioSourceState(handle, outState);

    [UnmanagedCallersOnly]
    static void AudioReleaseSourceTrampoline(ulong handle) =>
        NativeAudioReleaseSource(handle);

    [UnmanagedCallersOnly]
    static void AudioUpdateGroupTrampoline(ulong handle, float gain, float pitch) =>
        NativeAudioUpdateGroup(handle, gain, pitch);

    [UnmanagedCallersOnly]
    static void AudioFrameTrampoline(AudioFramePacket* packet, AudioStatus* outStatus) =>
        NativeAudioFrame(packet, outStatus);

    [UnmanagedCallersOnly]
    static double AudioDspTimeTrampoline() =>
        NativeAudioDspTime();

    [UnmanagedCallersOnly]
    static void AudioAdvanceTrampoline(double realDelta) =>
        NativeAudioAdvance(realDelta);

    [UnmanagedCallersOnly]
    static int AudioOutputDataTrampoline(ulong handle, int channel, float* data, int len, int window) =>
        NativeAudioOutputData(handle, channel, data, len, window);

    [UnmanagedCallersOnly]
    static void AudioSetCallbackTrampoline(delegate* unmanaged<int, ulong, float*, int, int, long, void> cb) =>
        NativeAudioSetCallback(cb);

    [UnmanagedCallersOnly]
    static void PluginLoadTrampoline(void* loadFn) => NativePluginLoad(loadFn);

    [UnmanagedCallersOnly]
    static void* JobsApiTrampoline() => NativeJobsApi();

    [UnmanagedCallersOnly]
    static void* WorldApiTrampoline() => NativeWorldApi();

    static void LogInfo(string msg)
    {
        var bytes = Encoding.UTF8.GetBytes(msg);
        fixed (byte* p = bytes) NativeLog((int)LogType.Log, p, bytes.Length);
    }

    static void LogError(string msg)
    {
        var bytes = Encoding.UTF8.GetBytes(msg);
        fixed (byte* p = bytes) NativeLog((int)LogType.Error, p, bytes.Length);
    }

    [UnmanagedCallersOnly]
    public static int RegisterCallbacks()
    {
        NativeRegisterHostCallbacks(&Initialize, &Tick, &DeliverMessage, &Shutdown);
        return 0;
    }

    [System.Diagnostics.CodeAnalysis.DynamicDependency(nameof(RegisterCallbacks), typeof(AndroidEntry))]
    public static int Main(string[] args)
    {
        NativeRegisterHostCallbacks(&Initialize, &Tick, &DeliverMessage, &Shutdown);
        return 0;
    }

    [UnmanagedCallersOnly]
    public static int Initialize(IntPtr configJsonPtr, int configJsonLen)
    {
        try
        {
            if (s_Initialized) return 0;

            AppDomain.CurrentDomain.UnhandledException += (_, args) =>
            {
                LogError($"Unbound.AndroidHost: UnhandledException (terminating={args.IsTerminating}): {args.ExceptionObject}");
            };
            System.Threading.Tasks.TaskScheduler.UnobservedTaskException += (_, args) =>
            {
                LogError($"Unbound.AndroidHost: UnobservedTaskException: {args.Exception}");
                args.SetObserved();
            };

            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion,
                Log = &LogTrampoline,
                Call = &CallTrampoline,
                FreeBuffer = &FreeBufferTrampoline,
                LoadDocuments = &LoadDocumentsTrampoline,
                SubmitCommands = &SubmitCommandsTrampoline,
                UploadTexture = &UploadTextureTrampoline,
                ImportTexture = &ImportTextureTrampoline,
                ReleaseTexture = &ReleaseTextureTrampoline,
                ImageDecode = &ImageDecodeTrampoline,
                FontGlyph = &FontGlyphTrampoline,
                FontGlyphIndex = &FontGlyphIndexTrampoline,
                FontRenderGlyph = &FontRenderGlyphTrampoline,
                AudioImportClip = &AudioImportClipTrampoline,
                AudioDecodeClip = &AudioDecodeClipTrampoline,
                AudioCreateClip = &AudioCreateClipTrampoline,
                AudioClipData = &AudioClipDataTrampoline,
                AudioReleaseClip = &AudioReleaseClipTrampoline,
                AudioUpdateSource = &AudioUpdateSourceTrampoline,
                AudioSourceCommand = &AudioSourceCommandTrampoline,
                AudioSourceState = &AudioSourceStateTrampoline,
                AudioReleaseSource = &AudioReleaseSourceTrampoline,
                AudioUpdateGroup = &AudioUpdateGroupTrampoline,
                AudioFrame = &AudioFrameTrampoline,
                AudioDspTime = &AudioDspTimeTrampoline,
                AudioAdvance = &AudioAdvanceTrampoline,
                AudioOutputData = &AudioOutputDataTrampoline,
                AudioSetCallback = &AudioSetCallbackTrampoline,
                PluginLoad = &PluginLoadTrampoline,
                JobsApi = &JobsApiTrampoline,
                WorldApi = &WorldApiTrampoline,
            };
            Native.Initialize(&api);

            string json = configJsonPtr != IntPtr.Zero && configJsonLen > 0
                ? Encoding.UTF8.GetString((byte*)configJsonPtr, configJsonLen)
                : "{}";
            var cfg = ParseBootConfig(json);

            ProjectInfo.IsAndroidPlayer = true;
            ProjectInfo.UnityVersion = string.IsNullOrEmpty(cfg.UnityVersion) ? Compat.Measured6000_0 : cfg.UnityVersion;
            ProjectInfo.ProductName = cfg.ProductName;
            ProjectInfo.CompanyName = cfg.CompanyName;
            ProjectInfo.Identifier = cfg.PackageName;
            ProjectInfo.BundleVersion = cfg.VersionName;
            ProjectInfo.ProjectPath = cfg.DataDir;
            ProjectInfo.ProjectRootPath = cfg.DataDir;
            ProjectInfo.UnboundDirectoryPath = cfg.DataDir;
            ProjectInfo.AssetsPath = Path.Combine(cfg.DataDir, "assets", "Assets");
            ProjectInfo.PersistentDataPath = Path.Combine(cfg.DataDir, "persistent");
            ProjectInfo.ReadOnly = true;
            Directory.CreateDirectory(ProjectInfo.PersistentDataPath);
            if (Directory.Exists(cfg.DataDir)) Directory.SetCurrentDirectory(cfg.DataDir);

            if (!string.IsNullOrEmpty(cfg.GraphicsDeviceName))
            {
                MachineIdentity.SetAndroidGpu(
                    cfg.GraphicsDeviceName,
                    cfg.GraphicsDeviceVendor,
                    cfg.GraphicsDeviceVersion,
                    cfg.GraphicsDeviceVendorId,
                    cfg.GraphicsDeviceId);
            }
            MachineIdentity.SetAndroidOs(cfg.OperatingSystem, cfg.DeviceModel);

            GraphicsDeviceProfile.Select(
                string.IsNullOrEmpty(cfg.GraphicsDevice) ? "Vulkan" : cfg.GraphicsDevice,
                "Direct");

            AndroidBridge.EnsureInitialized();
            Handheld.VibrateOverride = () => NativeVibrate();
            NativeRegisterLifecycleCallback(&OnLifecycle);

            // Apply packed ProjectSettings (tags, layers, sorting layers, time, color space, sort mode).
            if (cfg.Tags.Count > 0) TagManager.SetProjectTags(cfg.Tags);
            if (cfg.Layers.Count > 0) TagManager.SetProjectLayers(cfg.Layers);
            if (cfg.SortingLayers.Count > 0)
            {
                SortingLayer.s_Layers.Clear();
                for (int i = 0; i < cfg.SortingLayers.Count; i++)
                {
                    var sl = cfg.SortingLayers[i];
                    SortingLayer.AddProjectLayer(sl.Name, sl.Id, sl.Locked);
                }
            }
            Time.SetFixedDeltaTime(cfg.FixedDeltaTime > 0f ? cfg.FixedDeltaTime : 0.02f);
            Time.s_MaximumDeltaTime = cfg.MaximumDeltaTime > 0f ? cfg.MaximumDeltaTime : 0.33333334f;
            Time.s_TimeScale = cfg.TimeScale >= 0f ? cfg.TimeScale : 1f;
            QualitySettings.s_ColorSpace = cfg.ColorSpace == 1 ? ColorSpace.Linear : ColorSpace.Gamma;
            GraphicsSettings.transparencySortMode = (TransparencySortMode)cfg.TransparencySortMode;
            if (cfg.TransparencySortAxis.Length == 3)
                GraphicsSettings.transparencySortAxis = new Vector3(cfg.TransparencySortAxis[0], cfg.TransparencySortAxis[1], cfg.TransparencySortAxis[2]);

            int initW = Math.Max(cfg.ScreenWidth, 1);
            int initH = Math.Max(cfg.ScreenHeight, 1);
            Screen.SetInitialSize(initW, initH);
            SyncDisplayMetrics(initW, initH, force: true);
            SeedDefaultInputAxes();
            SeedBuiltinResources(cfg.Builtins);

            ProjectInfo.BuildScenes.Clear();
            foreach (var s in cfg.BuildScenes)
                ProjectInfo.BuildScenes.Add((s.Path, ""));

            UnityEditor.PlayerSettings.ClearPreloadedCache();
            UnityEditor.PlayerSettings.s_PreloadedRefs.Clear();
            foreach (var p in cfg.PreloadedAssets)
            {
                if (!string.IsNullOrEmpty(p.Guid) && p.FileId != 0)
                    UnityEditor.PlayerSettings.s_PreloadedRefs.Add((p.Guid, p.FileId));
            }

            var gameAssemblies = new List<GameAssembly>();
            foreach (var a in cfg.Assemblies)
            {
                if (string.IsNullOrEmpty(a.Dll) || !File.Exists(a.Dll)) continue;
                var ga = new GameAssembly
                {
                    Name = a.Name,
                    Dll = a.Dll,
                    PluginGuid = a.PluginGuid,
                    Editor = false,
                };
                foreach (var sc in a.Scripts)
                    ga.Scripts.Add((sc.ClassName ?? sc.FileName, sc.Guid, sc.Namespace, sc.FileName));
                gameAssemblies.Add(ga);
            }

            string facadeDir = Directory.Exists(cfg.FacadeDir) ? cfg.FacadeDir : cfg.ManagedDir;
            GameDomain.Load(gameAssemblies, facadeDir, collectible: false);
            InstallNativePluginResolvers();

            EditorSession.IsPlaying = true;
            PlayerLoopDriver.Boot(cfg.FirstScene);

            s_Initialized = true;
            LogInfo($"Unbound.AndroidHost: initialized ({cfg.ProductName}, assemblies={gameAssemblies.Count}, sortingLayers={SortingLayer.s_Layers.Count}, audio={Native.HasAudio}, physx={PhysicsWorld.IsNativeAvailable()}, scene='{cfg.FirstScene}', gpu='{SystemInfo.graphicsDeviceName}', jni={AndroidBridge.IsActive})");
            return 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Initialize failed: {e}");
            return 1;
        }
    }

    [UnmanagedCallersOnly]
    public static int Tick(float deltaTime, int screenWidth, int screenHeight)
    {
        if (!s_Initialized) return 0;
        try
        {
            AndroidBridge.DrainMainThreadActions();

            int w = Math.Max(screenWidth, 1);
            int h = Math.Max(screenHeight, 1);
            SyncDisplayMetrics(w, h, force: false);
            double dt = deltaTime > 0f && float.IsFinite(deltaTime) ? Math.Min(deltaTime, 0.25) : 1.0 / 60.0;

            PollAndApplyTouches(w, h, (float)dt, out float mouseX, out float mouseY, out uint mouseButtons, out int pointerKnown);
            int keyEventCount = PollKeyEvents();
            NativeSetBackButtonLeavesApp(Input.backButtonLeavesApp ? 1 : 0);

            fixed (byte* keysPtr = s_KeyBitmap)
            fixed (KeyEvent* keyEventsPtr = s_FrameKeyEventScratch)
            {
                var input = new FrameInput
                {
                    RealDeltaTime = dt,
                    ScreenWidth = w,
                    ScreenHeight = h,
                    MouseX = mouseX,
                    MouseY = mouseY,
                    MouseButtons = mouseButtons,
                    PointerKnown = pointerKnown,
                    Focused = s_HasFocus ? 1 : 0,
                    Keys = keysPtr,
                    KeyEvents = keyEventCount > 0 ? keyEventsPtr : null,
                    KeyEventCount = keyEventCount,
                    Paced = 1,
                };
                PlayerLoopDriver.Tick(&input);
            }

            NativeSetTargetFrameRate(Application.targetFrameRate);
            SubmitSceneForRender(w, h);
            return PlayerLoopDriver.QuitRequested ? 1 : 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Tick failed: {e}");
            return 0;
        }
    }

    static void SyncDisplayMetrics(int screenWidth, int screenHeight, bool force)
    {
        AndroidDisplayMetrics metrics = default;
        if (NativeGetDisplayMetrics(screenWidth, screenHeight, &metrics) == 0)
            return;
        if (!force
            && metrics.Version == s_LastDisplayMetricsVersion
            && screenWidth == s_LastDisplayMetricsWidth
            && screenHeight == s_LastDisplayMetricsHeight)
        {
            return;
        }
        s_LastDisplayMetricsVersion = metrics.Version;
        s_LastDisplayMetricsWidth = screenWidth;
        s_LastDisplayMetricsHeight = screenHeight;

        int n = Math.Clamp(metrics.CutoutCount, 0, 8);
        Span<Rect> cutouts = stackalloc Rect[n];
        AndroidCutoutRect* src = &metrics.Cutout0;
        for (int i = 0; i < n; i++)
            cutouts[i] = new Rect(src[i].X, src[i].Y, src[i].Width, src[i].Height);

        var safe = metrics.SafeWidth > 0f && metrics.SafeHeight > 0f
            ? new Rect(metrics.SafeX, metrics.SafeY, metrics.SafeWidth, metrics.SafeHeight)
            : new Rect(0f, 0f, screenWidth, screenHeight);
        Screen.SetMobileDisplayMetrics(
            screenWidth,
            screenHeight,
            metrics.Dpi,
            safe,
            cutouts,
            (ScreenOrientation)metrics.Orientation);
    }

    static void PollAndApplyTouches(
        int screenWidth,
        int screenHeight,
        float dt,
        out float mouseX,
        out float mouseY,
        out uint mouseButtons,
        out int pointerKnown)
    {
        bool multiTouch = Input.multiTouchEnabled;
        s_TouchTracker.BeginFrame(dt);

        int polled;
        do
        {
            fixed (AndroidTouchEvent* rawPtr = s_RawTouchScratch)
                polled = NativePollTouches(rawPtr, s_RawTouchScratch.Length);

            for (int i = 0; i < polled; i++)
            {
                var ev = s_RawTouchScratch[i];
                var pos = new Vector2(
                    Math.Clamp(ev.X, 0f, screenWidth),
                    Math.Clamp(screenHeight - ev.Y, 0f, screenHeight));
                var phase = ev.Phase switch
                {
                    0 => TouchPhase.Began,
                    1 => TouchPhase.Moved,
                    3 => TouchPhase.Ended,
                    4 => TouchPhase.Canceled,
                    _ => TouchPhase.Stationary,
                };
                s_TouchTracker.PushEvent(ev.FingerId, phase, pos, multiTouch);
            }
        }
        while (polled == s_RawTouchScratch.Length);

        int outCount = s_TouchTracker.CopyTo(s_TouchOutScratch, multiTouch);
        Input.SetAndroidTouches(new ReadOnlySpan<Touch>(s_TouchOutScratch, 0, outCount));

        // Pick the first living touch (Began/Moved/Stationary) as primary pointer for simulated mouse
        // so lifting finger 0 while finger 1 stays down keeps Mouse0 pressed seamlessly.
        bool anyPrimaryDown = false;
        int primaryIdx = -1;
        for (int i = 0; i < outCount; i++)
        {
            var ph = s_TouchOutScratch[i].phase;
            if (ph is TouchPhase.Began or TouchPhase.Moved or TouchPhase.Stationary)
            {
                if (primaryIdx < 0) primaryIdx = i;
                anyPrimaryDown = true;
            }
        }
        if (primaryIdx < 0 && outCount > 0) primaryIdx = 0;
        if (primaryIdx >= 0)
        {
            var primary = s_TouchOutScratch[primaryIdx];
            s_LastPointerX = primary.position.x;
            s_LastPointerY = screenHeight - primary.position.y;
            s_HasPointerPos = true;
        }

        if (Input.simulateMouseWithTouches && s_HasPointerPos)
        {
            mouseX = s_LastPointerX;
            mouseY = s_LastPointerY;
            mouseButtons = anyPrimaryDown ? 1u : 0u;
            pointerKnown = 1;
        }
        else
        {
            mouseX = 0f;
            mouseY = 0f;
            mouseButtons = 0u;
            pointerKnown = 0;
        }
    }

    static int PollKeyEvents()
    {
        int polled;
        fixed (AndroidKeyEvent* rawPtr = s_RawKeyScratch)
            polled = NativePollKeyEvents(rawPtr, s_RawKeyScratch.Length);
        int outCount = 0;
        for (int i = 0; i < polled; i++)
        {
            int key = s_RawKeyScratch[i].KeyCode;
            bool pressed = s_RawKeyScratch[i].Pressed != 0;
            if (key <= 0 || key >= 512) continue;
            if (pressed) s_KeyBitmap[key >> 3] |= (byte)(1 << (key & 7));
            else s_KeyBitmap[key >> 3] &= (byte)~(1 << (key & 7));
            if (outCount < s_FrameKeyEventScratch.Length)
            {
                s_FrameKeyEventScratch[outCount++] = new KeyEvent
                {
                    Key = key,
                    Pressed = pressed ? 1 : 0,
                };
            }
        }
        return outCount;
    }

    [UnmanagedCallersOnly]
    public static void OnLifecycle(int kind, int value, IntPtr payloadPtr)
    {
        if (!s_Initialized) return;
        try
        {
            switch (kind)
            {
                case 1: // onPause / onResume
                    bool paused = value != 0;
                    if (paused != s_IsPaused)
                    {
                        s_IsPaused = paused;
                        Lifecycle.BroadcastByObject(m => m.OnApplicationPause, paused);
                    }
                    break;
                case 2: // onWindowFocusChanged
                    bool focused = value != 0;
                    s_HasFocus = focused;
                    if (focused != Application.isFocused)
                    {
                        Application.Internal_FocusChanged(focused);
                        Lifecycle.BroadcastByObject(m => m.OnApplicationFocus, focused);
                    }
                    break;
                case 3: // onLowMemory
                    Application.Internal_LowMemory();
                    break;
                case 4: // onNewIntent deep link
                    string uri = payloadPtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(payloadPtr) ?? "";
                    if (!string.IsNullOrEmpty(uri))
                        Application.Internal_DeepLink(uri);
                    break;
            }
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: OnLifecycle({kind}) failed: {e}");
        }
    }

    [UnmanagedCallersOnly]
    public static void DeliverMessage(IntPtr gameObjectPtr, IntPtr methodPtr, IntPtr messagePtr)
    {
        if (!s_Initialized) return;
        try
        {
            string goName = gameObjectPtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(gameObjectPtr) ?? "";
            string method = methodPtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(methodPtr) ?? "";
            string msg = messagePtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(messagePtr) ?? "";
            if (string.IsNullOrEmpty(goName) || string.IsNullOrEmpty(method)) return;
            var go = GameObject.Find(goName);
            go?.SendMessage(method, msg, SendMessageOptions.DontRequireReceiver);
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: DeliverMessage failed: {e}");
        }
    }

    [UnmanagedCallersOnly]
    public static void Shutdown()
    {
        if (!s_Initialized) return;
        try
        {
            PlayerLoopDriver.Quit();
            Transform.SyncJobs();
            TransformWorldNative.DrainLeakedHeaders();
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Shutdown failed: {e}");
        }
        finally
        {
            s_Initialized = false;
        }
    }

    static void InstallNativePluginResolvers()
    {
        var assemblies = GameDomain.Assemblies();
        for (int i = 0; i < assemblies.Count; i++)
        {
            var asm = assemblies[i];
            if (asm == null) continue;
            try
            {
                NativeLibrary.SetDllImportResolver(asm, ResolveGameNativeLibrary);
            }
            catch (InvalidOperationException)
            {
                // Assembly already has a resolver installed.
            }
        }
    }

    static IntPtr ResolveGameNativeLibrary(string libraryName, System.Reflection.Assembly assembly, DllImportSearchPath? searchPath)
    {
        if (string.IsNullOrEmpty(libraryName)) return IntPtr.Zero;
        byte[] bytes = Encoding.UTF8.GetBytes(libraryName);
        fixed (byte* p = bytes)
        {
            return NativeResolveNativeLibrary(p, bytes.Length);
        }
    }

    static AndroidBootConfig ParseBootConfig(string json)
    {
        var cfg = new AndroidBootConfig();
        using var doc = JsonDocument.Parse(json);
        var root = doc.RootElement;
        static string Str(JsonElement e, string prop, string fallback = "") =>
            e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.String ? (v.GetString() ?? fallback) : fallback;
        static string? OptStr(JsonElement e, string prop) =>
            e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;
        static int Int(JsonElement e, string prop, int fallback) =>
            e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetInt32(out int n) ? n : fallback;
        static float Flt(JsonElement e, string prop, float fallback) =>
            e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetSingle(out float f) ? f : fallback;
        static bool Bool(JsonElement e, string prop, bool fallback = false) =>
            e.TryGetProperty(prop, out var v) && (v.ValueKind == JsonValueKind.True || v.ValueKind == JsonValueKind.False) ? v.GetBoolean() : fallback;

        cfg.DataDir = Str(root, "dataDir");
        cfg.ManagedDir = Str(root, "managedDir");
        cfg.FacadeDir = Str(root, "facadeDir");
        cfg.ProductName = Str(root, "productName", cfg.ProductName);
        cfg.CompanyName = Str(root, "companyName", cfg.CompanyName);
        cfg.PackageName = Str(root, "packageName", cfg.PackageName);
        cfg.VersionName = Str(root, "versionName", cfg.VersionName);
        cfg.UnityVersion = Str(root, "unityVersion", cfg.UnityVersion);
        cfg.GraphicsDevice = Str(root, "graphicsDevice", cfg.GraphicsDevice);
        cfg.GraphicsDeviceName = Str(root, "graphicsDeviceName");
        cfg.GraphicsDeviceVendor = Str(root, "graphicsDeviceVendor");
        cfg.GraphicsDeviceVersion = Str(root, "graphicsDeviceVersion");
        cfg.GraphicsDeviceVendorId = Int(root, "graphicsDeviceVendorId", 0);
        cfg.GraphicsDeviceId = Int(root, "graphicsDeviceId", 0);
        cfg.OperatingSystem = Str(root, "operatingSystem");
        cfg.DeviceModel = Str(root, "deviceModel");
        cfg.FirstScene = Str(root, "firstScene");
        cfg.ScreenWidth = Int(root, "screenWidth", cfg.ScreenWidth);
        cfg.ScreenHeight = Int(root, "screenHeight", cfg.ScreenHeight);
        cfg.FixedDeltaTime = Flt(root, "fixedDeltaTime", cfg.FixedDeltaTime);
        cfg.MaximumDeltaTime = Flt(root, "maximumDeltaTime", cfg.MaximumDeltaTime);
        cfg.TimeScale = Flt(root, "timeScale", cfg.TimeScale);
        cfg.ColorSpace = Int(root, "colorSpace", 0);
        cfg.TransparencySortMode = Int(root, "transparencySortMode", 0);

        if (root.TryGetProperty("transparencySortAxis", out var axis) && axis.ValueKind == JsonValueKind.Array)
        {
            var vals = new List<float>(3);
            foreach (var v in axis.EnumerateArray())
                if (v.ValueKind == JsonValueKind.Number && v.TryGetSingle(out float f)) vals.Add(f);
            if (vals.Count == 3) cfg.TransparencySortAxis = vals.ToArray();
        }
        if (root.TryGetProperty("tags", out var tags) && tags.ValueKind == JsonValueKind.Array)
        {
            foreach (var v in tags.EnumerateArray())
                if (v.ValueKind == JsonValueKind.String) cfg.Tags.Add(v.GetString() ?? "");
        }
        if (root.TryGetProperty("layers", out var layers) && layers.ValueKind == JsonValueKind.Array)
        {
            foreach (var v in layers.EnumerateArray())
                if (v.ValueKind == JsonValueKind.String) cfg.Layers.Add(v.GetString() ?? "");
        }
        if (root.TryGetProperty("sortingLayers", out var slayers) && slayers.ValueKind == JsonValueKind.Array)
        {
            foreach (var s in slayers.EnumerateArray())
            {
                cfg.SortingLayers.Add(new AndroidSortingLayerEntry
                {
                    Name = Str(s, "name"),
                    Id = Int(s, "id", 0),
                    Locked = Bool(s, "locked"),
                });
            }
        }
        if (root.TryGetProperty("buildScenes", out var scenes) && scenes.ValueKind == JsonValueKind.Array)
        {
            foreach (var s in scenes.EnumerateArray())
            {
                cfg.BuildScenes.Add(new AndroidSceneEntry
                {
                    Path = Str(s, "path"),
                    PackPath = Str(s, "packPath"),
                });
            }
        }
        if (root.TryGetProperty("assemblies", out var asms) && asms.ValueKind == JsonValueKind.Array)
        {
            foreach (var a in asms.EnumerateArray())
            {
                var entry = new AndroidAssemblyEntry
                {
                    Name = Str(a, "name"),
                    Dll = Str(a, "dll"),
                    PluginGuid = OptStr(a, "pluginGuid"),
                };
                if (a.TryGetProperty("scripts", out var scripts) && scripts.ValueKind == JsonValueKind.Array)
                {
                    foreach (var sc in scripts.EnumerateArray())
                    {
                        entry.Scripts.Add(new AndroidScriptEntry
                        {
                            FileName = Str(sc, "fileName"),
                            ClassName = OptStr(sc, "className"),
                            Guid = Str(sc, "guid"),
                            Namespace = OptStr(sc, "namespace"),
                        });
                    }
                }
                cfg.Assemblies.Add(entry);
            }
        }
        if (root.TryGetProperty("preloadedAssets", out var preloaded) && preloaded.ValueKind == JsonValueKind.Array)
        {
            foreach (var p in preloaded.EnumerateArray())
            {
                string guid = Str(p, "guid");
                long fileId = p.TryGetProperty("fileId", out var fid) && fid.ValueKind == JsonValueKind.Number && fid.TryGetInt64(out long idVal) ? idVal : 0;
                if (!string.IsNullOrEmpty(guid) && fileId != 0)
                {
                    cfg.PreloadedAssets.Add(new AndroidPreloadedAssetEntry
                    {
                        Guid = guid,
                        FileId = fileId,
                    });
                }
            }
        }
        if (root.TryGetProperty("builtins", out var builtins) && builtins.ValueKind == JsonValueKind.Object)
        {
            foreach (var tableProp in builtins.EnumerateObject())
            {
                if (tableProp.Value.ValueKind != JsonValueKind.Object) continue;
                var table = new Dictionary<string, AndroidBuiltinEntry>(StringComparer.Ordinal);
                foreach (var itemProp in tableProp.Value.EnumerateObject())
                {
                    if (itemProp.Value.ValueKind != JsonValueKind.Object) continue;
                    table[itemProp.Name] = new AndroidBuiltinEntry
                    {
                        Class = Int(itemProp.Value, "class", 0),
                        Name = Str(itemProp.Value, "name"),
                        Path = Str(itemProp.Value, "path"),
                    };
                }
                cfg.Builtins[tableProp.Name] = table;
            }
        }
        return cfg;
    }

    static void SeedDefaultInputAxes()
    {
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
            new Input.InputAxis { Name = "Submit", Positive = "return", AltPositive = "space", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Cancel", Positive = "escape", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
        });
    }

    static void SeedBuiltinResources(Dictionary<string, Dictionary<string, AndroidBuiltinEntry>> builtins)
    {
        const int meshClassId = 43;
        const int shaderClassId = 48;
        const int materialClassId = 21;
        const int spriteClassId = 213;

        // Load the full release-profile built-in resource tables (`unity_builtin_extra` and
        // `unity default resources`) matching desktop `Unbound.Host` so every built-in shader,
        // material (`10754` = `Sprites-Default`, `10720` = `Mobile/Particles/Additive`, etc.),
        // mesh, and uGUI sprite resolves with its exact name and class ID.
        if (builtins != null && builtins.Count > 0)
        {
            foreach (var (kind, table) in builtins)
            {
                var names = kind == "extra" ? BuiltinShaders.ExtraNames : BuiltinShaders.DefaultNames;
                var classes = kind == "extra" ? BuiltinObjects.ExtraClasses : BuiltinObjects.DefaultClasses;
                var paths = kind == "extra" ? BuiltinResources.ExtraPaths : BuiltinResources.DefaultPaths;
                foreach (var (idStr, entry) in table)
                {
                    if (!long.TryParse(idStr, out var fileId)) continue;
                    names[fileId] = entry.Name;
                    classes[fileId] = entry.Class;
                    if (entry.Path.Length > 0) paths[(entry.Path, entry.Class)] = fileId;
                }
            }
        }
        else
        {
            BuiltinObjects.DefaultClasses[10202] = meshClassId;
            BuiltinObjects.DefaultClasses[10206] = meshClassId;
            BuiltinObjects.DefaultClasses[10207] = meshClassId;
            BuiltinObjects.DefaultClasses[10208] = meshClassId;
            BuiltinObjects.DefaultClasses[10209] = meshClassId;
            BuiltinObjects.DefaultClasses[10210] = meshClassId;
            BuiltinResources.DefaultPaths[("Cube.fbx", meshClassId)] = 10202;
            BuiltinResources.DefaultPaths[("Cylinder.fbx", meshClassId)] = 10206;
            BuiltinResources.DefaultPaths[("Sphere.fbx", meshClassId)] = 10207;
            BuiltinResources.DefaultPaths[("Capsule.fbx", meshClassId)] = 10208;
            BuiltinResources.DefaultPaths[("Plane.fbx", meshClassId)] = 10209;
            BuiltinResources.DefaultPaths[("Quad.fbx", meshClassId)] = 10210;
            foreach (long spriteId in new long[] { 10901, 10905, 10907, 10911, 10913, 10915, 10917 })
                BuiltinObjects.ExtraClasses[spriteId] = spriteClassId;
            BuiltinShaders.ExtraNames[10754] = "Sprites-Default";
            BuiltinObjects.ExtraClasses[10754] = materialClassId;
            BuiltinShaders.ExtraNames[10758] = "Sprites-Mask";
            BuiltinObjects.ExtraClasses[10758] = materialClassId;
            BuiltinShaders.ExtraNames[10303] = "Default-Material";
            BuiltinObjects.ExtraClasses[10303] = materialClassId;
            BuiltinShaders.ExtraNames[46] = "Standard";
            BuiltinObjects.ExtraClasses[46] = shaderClassId;
            BuiltinShaders.ExtraNames[10753] = "Sprites/Default";
            BuiltinObjects.ExtraClasses[10753] = shaderClassId;
            BuiltinShaders.ExtraNames[10770] = "UI/Default";
            BuiltinObjects.ExtraClasses[10770] = shaderClassId;
        }

        // Pre-register built-in shaders so `Shader.Find` succeeds immediately without host RPC.
        foreach (var pair in BuiltinShaders.ExtraNames)
        {
            if (BuiltinObjects.ExtraClasses.TryGetValue(pair.Key, out int cls) && cls == shaderClassId && !string.IsNullOrEmpty(pair.Value))
                Shader.Register(BuiltinShaders.ByName(pair.Value));
        }
        foreach (var pair in BuiltinShaders.DefaultNames)
        {
            if (BuiltinObjects.DefaultClasses.TryGetValue(pair.Key, out int cls) && cls == shaderClassId && !string.IsNullOrEmpty(pair.Value))
                Shader.Register(BuiltinShaders.ByName(pair.Value));
        }
    }

    // -------------------------------------------------------------------------
    // Unified 3D + 2D Sprite + Spine + Particles + Trails + Lines + uGUI Bridge
    // -------------------------------------------------------------------------

    static int CompareCameras(Camera a, Camera b) => a.depth.CompareTo(b.depth);

    static void SubmitSceneForRender(int width, int height)
    {
        NativeBeginFrame();
        float aspect = (float)width / Math.Max(height, 1);

        // Collect enabled active cameras into offscreen RenderTexture cameras (rendered first so
        // screen cameras & UI RawImages sample fresh pixels) and screen cameras, each sorted by depth.
        s_OffscreenCameraScratch.Clear();
        s_CameraScratch.Clear();
        int camCount = Camera.allCamerasCount;
        if (camCount > s_CameraArrayScratch.Length)
            s_CameraArrayScratch = new Camera[Math.Max(camCount, s_CameraArrayScratch.Length * 2)];
        int filled = Camera.GetAllCameras(s_CameraArrayScratch);
        for (int i = 0; i < filled; i++)
        {
            var c = s_CameraArrayScratch[i];
            if (c == null || !c.enabled || !c.gameObject.activeInHierarchy) continue;
            var rt = c.targetTexture;
            if (rt != null)
            {
                if (!rt.m_Destroyed)
                    s_OffscreenCameraScratch.Add(c);
            }
            else
            {
                s_CameraScratch.Add(c);
            }
        }
        if (s_OffscreenCameraScratch.Count > 1)
            s_OffscreenCameraScratch.Sort(s_CompareCameras);
        if (s_CameraScratch.Count > 1)
            s_CameraScratch.Sort(s_CompareCameras);

        // Gather active renderers once per frame.
        s_ActiveRenderers.Clear();
        foreach (var r in RenderRegistry.Renderers)
        {
            if (r == null || !r.enabled || !r.gameObject.activeInHierarchy) continue;
            if (r is MeshRenderer or SkinnedMeshRenderer or SpriteRenderer or ParticleSystemRenderer or LineRenderer or TrailRenderer)
                s_ActiveRenderers.Add(r);
        }

        float* vpBuf = stackalloc float[16];

        // 1. Offscreen RenderTexture camera passes (flipped Y projection so sampled UV V=0 is bottom).
        for (int ci = 0; ci < s_OffscreenCameraScratch.Count; ci++)
        {
            var cam = s_OffscreenCameraScratch[ci];
            var rt = cam.targetTexture;
            if (rt == null || rt.m_Destroyed) continue;
            ulong rtHandle = TextureHandles.Of(rt);
            if (rtHandle == 0) continue;
            int rtW = Math.Max(1, rt.width);
            int rtH = Math.Max(1, rt.height);
            float rtAspect = (float)rtW / rtH;
            uint clearFlags = cam.clearFlags switch
            {
                CameraClearFlags.Nothing => ClearNone,
                CameraClearFlags.Depth => ClearDepthOnly,
                _ => ClearColorAndDepth,
            };
            Color bg = ResolveCameraClearColor(cam);
            Matrix4x4 proj = BuildWgpuProjection(cam, rtAspect);
            proj.m11 = -proj.m11;
            proj.m13 = -proj.m13;
            Matrix4x4 vp = proj * cam.worldToCameraMatrix;
            WriteMatrixColumnMajor(in vp, vpBuf);
            NativeBeginPassTarget(rtHandle, (uint)rtW, (uint)rtH, 0, clearFlags, bg.r, bg.g, bg.b, bg.a, vpBuf);

            SubmitCameraPass(cam, in vp, rtW, rtH);
        }

        // 2. Main display camera passes.
        if (s_CameraScratch.Count == 0)
        {
            Matrix4x4 proj = BuildWgpuPerspective(60f * Mathf.Deg2Rad, aspect, 0.1f, 1000f);
            Matrix4x4 view = Matrix4x4.TRS(new Vector3(0f, 0f, -5f), Quaternion.identity, Vector3.one).inverse;
            view.m20 = -view.m20; view.m21 = -view.m21; view.m22 = -view.m22; view.m23 = -view.m23;
            Matrix4x4 vp = proj * view;
            WriteMatrixColumnMajor(in vp, vpBuf);
            NativeBeginPass(0, ClearColorAndDepth, 0.0f, 0.0f, 0.0f, 1.0f, vpBuf);
        }
        else
        {
            for (int ci = 0; ci < s_CameraScratch.Count; ci++)
            {
                var cam = s_CameraScratch[ci];
                uint clearFlags = cam.clearFlags switch
                {
                    CameraClearFlags.Nothing => ClearNone,
                    CameraClearFlags.Depth => ClearDepthOnly,
                    _ => ClearColorAndDepth,
                };
                if (ci == 0 && clearFlags == ClearNone) clearFlags = ClearColorAndDepth;
                Color bg = ResolveCameraClearColor(cam);
                Matrix4x4 proj = BuildWgpuProjection(cam, aspect);
                Matrix4x4 vp = proj * cam.worldToCameraMatrix;
                WriteMatrixColumnMajor(in vp, vpBuf);
                NativeBeginPass(0, clearFlags, bg.r, bg.g, bg.b, bg.a, vpBuf);

                SubmitCameraPass(cam, in vp, width, height);
            }
        }

        // Finally, submit ScreenSpaceOverlay canvases (and ScreenSpaceCamera canvases with null camera).
        SubmitOverlayCanvases(width, height);
    }

    static Color ResolveCameraClearColor(Camera cam)
    {
        if (cam.clearFlags == CameraClearFlags.Skybox)
        {
            var sky = Skybox.Of(cam);
            if (sky != null)
            {
                if (sky.HasProperty("_SkyTint")) return sky.GetColor("_SkyTint");
                if (sky.HasProperty("_Tint")) return sky.GetColor("_Tint");
                if (sky.HasProperty("_Color")) return sky.GetColor("_Color");
            }
        }
        return cam.backgroundColor;
    }

    static float ComputeCameraDistance(Camera cam, Vector3 camPos, Vector3 camForward, TransparencySortMode sortMode, Vector3 sortAxis, Vector3 worldPos)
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
        ref AndroidDrawEntry entry)
    {
        entry.GroupDepth = 0;
        if (!SortingGroup.HasAnyLive) return;
        var enclosing = SortingGroup.Enclosing(renderer);
        if (enclosing == null) return;

        s_GroupWalkScratch.Clear();
        for (var g = enclosing; g != null; g = SortingGroup.NearestFrom(g.transform.m_Parent))
            s_GroupWalkScratch.Add(g);

        // Outermost first (up to 2 nested SortingGroups inline, zero allocations).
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

    static void SubmitCameraPass(Camera cam, in Matrix4x4 camViewProj, int screenWidth, int screenHeight)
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

        // Pre-pass: hydrate deferred model meshes and batch-skin visible SkinnedMeshRenderers once per pass.
        for (int ri = 0; ri < s_ActiveRenderers.Count; ri++)
        {
            var r = s_ActiveRenderers[ri];
            if (r is not SkinnedMeshRenderer smr) continue;
            if ((mask & (1 << smr.gameObject.layer)) == 0) continue;
            var mesh = smr.sharedMesh;
            if (mesh == null) continue;
            if (mesh.m_DeferredModel) mesh.EnsureModelLoaded();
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
            if ((mask & (1 << r.gameObject.layer)) == 0) continue;

            int sortingLayer = SortingLayer.GetLayerValueFromID(r.m_SortingLayerID);
            int sortingOrder = r.m_SortingOrder;

            if (r is SpriteRenderer sr)
            {
                var sprite = sr.sprite;
                if (sprite == null || sr.color.a <= 0.001f) continue;
                var mat = sr.sharedMaterial;
                int queue = mat != null ? mat.renderQueue : 3000;
                var entry = new AndroidDrawEntry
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
                var mf = mr.GetComponent<MeshFilter>();
                var mesh = mf?.sharedMesh;
                if (mesh == null) continue;
                if (mesh.m_DeferredModel) mesh.EnsureModelLoaded();
                if (mesh.m_Vertices == null || mesh.m_Vertices.Length == 0) continue;
                bool castShadows = mr.m_CastShadows != ShadowCastingMode.Off;
                mr.ResolveStaticBatchDraw(mesh, out var drawModel, out int localSubCount, out bool usesCombined);
                if (EnqueueMeshRendererDraws(
                    mr, mesh, drawModel, localSubCount, usesCombined, isDynamic: false,
                    castShadows, mr.m_ReceiveShadows,
                    mr.m_Materials, mr.GetSharedMaterial(),
                    cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref seq))
                {
                    AccumulateShadowCasterBounds(mr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                }
            }
            else if (r is SkinnedMeshRenderer smr)
            {
                var srcMesh = smr.sharedMesh;
                if (srcMesh == null) continue;
                if (srcMesh.m_DeferredModel) srcMesh.EnsureModelLoaded();
                var drawMesh = smr.DrawGeometry(out var drawModel);
                if (drawMesh == null || drawMesh.m_Vertices == null || drawMesh.m_Vertices.Length == 0) continue;
                bool isDeformed = !ReferenceEquals(drawMesh, srcMesh);
                bool castShadows = smr.m_CastShadows != ShadowCastingMode.Off;
                if (EnqueueMeshRendererDraws(
                    smr, drawMesh, drawModel, Math.Max(1, drawMesh.m_SubMeshes.Count), usesCombined: false, isDynamic: isDeformed,
                    castShadows, smr.m_ReceiveShadows,
                    smr.m_Materials, smr.GetSharedMaterial(),
                    cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref seq))
                {
                    AccumulateShadowCasterBounds(smr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                }
            }
            else if (r is ParticleSystemRenderer psr)
            {
                var mat = psr.GetSharedMaterial();
                if (psr.BuildDirectGeometry(cam, out var geom))
                {
                    int queue = mat != null ? mat.renderQueue : 3000;
                    float dist = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, geom.Center);
                    if (psr.sortingFudge != 0f)
                        dist += cam.orthographic ? psr.sortingFudge : psr.sortingFudge * psr.sortingFudge;
                    var entry = new AndroidDrawEntry
                    {
                        Kind = DrawEntryKind.ParticleGeometry,
                        ParticleGeom = geom,
                        Material = mat,
                        OverrideTexture = geom.Texture,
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
                var trailMat = psr.trailMaterial ?? mat;
                if (psr.BuildDirectTrailsGeometry(cam, out var trailGeom))
                {
                    int queue = trailMat != null ? trailMat.renderQueue : 3000;
                    var entry = new AndroidDrawEntry
                    {
                        Kind = DrawEntryKind.ParticleGeometry,
                        ParticleGeom = trailGeom,
                        Material = trailMat,
                        Model = Matrix4x4.identity,
                        Color = Color.white,
                        Queue = queue,
                        SortingLayer = sortingLayer,
                        SortingOrder = sortingOrder,
                        Distance = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, trailGeom.Center),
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
                    var mat = lr.GetSharedMaterial();
                    int queue = mat != null ? mat.renderQueue : 3000;
                    var entry = new AndroidDrawEntry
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
                    var mat = tr.GetSharedMaterial();
                    int queue = mat != null ? mat.renderQueue : 3000;
                    var entry = new AndroidDrawEntry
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
            var root = c.rootCanvas;
            if (root.m_RenderMode == RenderMode.ScreenSpaceOverlay) continue;
            if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != cam) continue;
            if ((mask & (1 << c.gameObject.layer)) == 0) continue;
            if (IsUnderDisabledCanvas(c)) continue;

            var entry = new AndroidDrawEntry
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

        // Submit per-pass 3D scene lighting, ambient, fog, and directional shadow frustum (zero-alloc).
        BuildAndSubmitPassLighting(cam, mask, hasShadowBounds, shadowMin, shadowMax);

        float* modelBuf = stackalloc float[16];
        float* colorBuf = stackalloc float[4];
        float* outlineBuf = stackalloc float[4];
        float* sdfBuf = stackalloc float[4];

        for (int i = 0; i < s_OpaqueDraws.Count; i++)
            ExecuteDrawEntry(s_OpaqueDraws[i], in camViewProj, screenWidth, screenHeight, modelBuf, colorBuf, outlineBuf, sdfBuf);

        if (cam.clearFlags == CameraClearFlags.Skybox)
            SubmitCameraSkybox(cam, modelBuf, colorBuf, outlineBuf, sdfBuf);

        for (int i = 0; i < s_TransparentDraws.Count; i++)
            ExecuteDrawEntry(s_TransparentDraws[i], in camViewProj, screenWidth, screenHeight, modelBuf, colorBuf, outlineBuf, sdfBuf);
    }

    static readonly float[] s_SkyboxCubeVerts = BuildSkyboxCubeVertices();
    static readonly uint[] s_SkyboxCubeIndices = BuildSkyboxCubeIndices();

    // 6 inward-facing unit cube faces: +Z(Front), -Z(Back), +X(Left), -X(Right), +Y(Up), -Y(Down).
    static float[] BuildSkyboxCubeVertices()
    {
        var verts = new float[24 * VertexFloats];
        void SetFace(int face,
            float x0, float y0, float z0,
            float x1, float y1, float z1,
            float x2, float y2, float z2,
            float x3, float y3, float z3)
        {
            void Put(int vi, float x, float y, float z, float u, float v)
            {
                int o = (face * 4 + vi) * VertexFloats;
                verts[o] = x; verts[o + 1] = y; verts[o + 2] = z;
                verts[o + 3] = x; verts[o + 4] = y; verts[o + 5] = z;
                verts[o + 6] = u; verts[o + 7] = v;
                verts[o + 8] = 1f; verts[o + 9] = 1f; verts[o + 10] = 1f; verts[o + 11] = 1f;
            }
            Put(0, x0, y0, z0, 0f, 0f);
            Put(1, x1, y1, z1, 1f, 0f);
            Put(2, x2, y2, z2, 1f, 1f);
            Put(3, x3, y3, z3, 0f, 1f);
        }
        // Front (+Z)
        SetFace(0, -1f, -1f, 1f, 1f, -1f, 1f, 1f, 1f, 1f, -1f, 1f, 1f);
        // Back (-Z)
        SetFace(1, 1f, -1f, -1f, -1f, -1f, -1f, -1f, 1f, -1f, 1f, 1f, -1f);
        // Left (+X in Unity 6-sided skybox convention)
        SetFace(2, 1f, -1f, 1f, 1f, -1f, -1f, 1f, 1f, -1f, 1f, 1f, 1f);
        // Right (-X)
        SetFace(3, -1f, -1f, -1f, -1f, -1f, 1f, -1f, 1f, 1f, -1f, 1f, -1f);
        // Up (+Y)
        SetFace(4, -1f, 1f, 1f, 1f, 1f, 1f, 1f, 1f, -1f, -1f, 1f, -1f);
        // Down (-Y)
        SetFace(5, -1f, -1f, -1f, 1f, -1f, -1f, 1f, -1f, 1f, -1f, -1f, 1f);
        return verts;
    }

    static uint[] BuildSkyboxCubeIndices()
    {
        var idx = new uint[36];
        for (int f = 0; f < 6; f++)
        {
            uint b = (uint)(f * 4);
            int o = f * 6;
            idx[o] = b; idx[o + 1] = b + 2; idx[o + 2] = b + 1;
            idx[o + 3] = b; idx[o + 4] = b + 3; idx[o + 5] = b + 2;
        }
        return idx;
    }

    static void SubmitCameraSkybox(
        Camera cam,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        var sky = Skybox.Of(cam);
        if (sky == null) return;
        var kind = ShaderLab.ClassifySkyboxKind(sky);
        if (kind == MobileSkyboxKind.None) return;

        // Depth test LessEqual (4), depth write OFF, opaque blend, double-sided.
        const ulong skyStateFlags = BlendOpaque | (4UL << StateDepthCompShift);
        float scale = MathF.Max(1f, cam.nearClipPlane * 2f);
        Vector3 camPos = cam.transform.position;

        if (kind == MobileSkyboxKind.Procedural)
        {
            var model = Matrix4x4.TRS(camPos, Quaternion.identity, new Vector3(scale, scale, scale));
            WriteMatrixColumnMajor(in model, modelBuf);

            Color skyTint = TryGetMaterialColor(sky, s_PropSkyTint, out var st) ? st : new Color(0.5f, 0.5f, 0.5f, 1f);
            Color groundCol = TryGetMaterialColor(sky, s_PropGroundColor, out var gc) ? gc : new Color(0.369f, 0.349f, 0.341f, 1f);
            float exposure = TryGetMaterialFloat(sky, s_PropExposure, out var exp) ? exp : 1.3f;
            float atm = TryGetMaterialFloat(sky, s_PropAtmosphereThickness, out var at) ? at : 1f;
            float sunDisk = TryGetMaterialFloat(sky, s_PropSunDisk, out var sd) ? sd : 2f;
            if (sky.IsKeywordEnabled("_SUNDISK_NONE")) sunDisk = 0f;
            float sunSize = TryGetMaterialFloat(sky, s_PropSunSize, out var ss) ? ss : 0.04f;
            float sunConv = TryGetMaterialFloat(sky, s_PropSunSizeConvergence, out var sc) ? sc : 5f;

            var sun = RenderSettings.sun;
            Vector3 toSun = new Vector3(0.32f, 0.76f, -0.56f).normalized;
            float sunIntensity = 0f;
            if (sun != null && sun.isActiveAndEnabled && sun.type == LightType.Directional)
            {
                toSun = (-sun.transform.forward).normalized;
                sunIntensity = Math.Max(sun.intensity, 0f);
            }

            colorBuf[0] = skyTint.r; colorBuf[1] = skyTint.g; colorBuf[2] = skyTint.b; colorBuf[3] = exposure;
            outlineBuf[0] = groundCol.r; outlineBuf[1] = groundCol.g; outlineBuf[2] = groundCol.b; outlineBuf[3] = atm;
            sdfBuf[0] = sunDisk; sdfBuf[1] = sunConv; sdfBuf[2] = sunIntensity; sdfBuf[3] = 0f;
            float* sunBuf = stackalloc float[4];
            sunBuf[0] = toSun.x; sunBuf[1] = toSun.y; sunBuf[2] = toSun.z; sunBuf[3] = sunSize;

            if (!s_SkyboxCubeUploaded)
            {
                s_SkyboxCubeUploaded = true;
                fixed (float* vp = s_SkyboxCubeVerts)
                fixed (uint* ip = s_SkyboxCubeIndices)
                    NativeSubmitDrawPbr(SkyboxCubeMeshId, 0, 0, DrawModeSkyboxProcedural, skyStateFlags, vp, 24, ip, 36, modelBuf, colorBuf, outlineBuf, sdfBuf, sunBuf, null);
            }
            else
            {
                NativeSubmitDrawPbr(SkyboxCubeMeshId, 0, 0, DrawModeSkyboxProcedural, skyStateFlags, null, 0, null, 0, modelBuf, colorBuf, outlineBuf, sdfBuf, sunBuf, null);
            }
            return;
        }

        float rotDeg = TryGetMaterialFloat(sky, s_PropRotation, out var rd) ? rd : 0f;
        var rotModel = Matrix4x4.TRS(camPos, Quaternion.Euler(0f, -rotDeg, 0f), new Vector3(scale, scale, scale));
        WriteMatrixColumnMajor(in rotModel, modelBuf);

        Color tint = TryGetMaterialColor(sky, s_PropTint, out var tc) ? tc : new Color(0.5f, 0.5f, 0.5f, 1f);
        float texExposure = TryGetMaterialFloat(sky, s_PropExposure, out var te) ? te : 1f;
        colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = 1f;
        outlineBuf[0] = 0f; outlineBuf[1] = 0f; outlineBuf[2] = 0f; outlineBuf[3] = 0f;
        sdfBuf[0] = texExposure; sdfBuf[1] = 0f; sdfBuf[2] = 0f; sdfBuf[3] = 0f;

        if (kind == MobileSkyboxKind.SixSided)
        {
            uint* faceIdx = stackalloc uint[6];
            faceIdx[0] = 0; faceIdx[1] = 2; faceIdx[2] = 1;
            faceIdx[3] = 0; faceIdx[4] = 3; faceIdx[5] = 2;
            fixed (float* allVerts = s_SkyboxCubeVerts)
            {
                for (int f = 0; f < 6; f++)
                {
                    var faceTex = TryGetMaterialTexture(sky, s_PropSkyFaceTex[f]);
                    ulong faceTexId = faceTex != null ? TextureHandles.Of(faceTex) : 0UL;
                    float* vPtr = allVerts + f * 4 * VertexFloats;
                    NativeSubmitDraw(0, faceTexId, DrawModeSkyboxSixSided, skyStateFlags, vPtr, 4, faceIdx, 6, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
                }
            }
            return;
        }

        // Panoramic or Cubemap skybox: sample equirectangular/2D texture via direction-to-UV mode 8.
        Texture? panoTex = kind == MobileSkyboxKind.Cubemap
            ? (TryGetMaterialTexture(sky, s_PropTex) ?? TryGetMaterialTexture(sky, s_PropMainTex))
            : (TryGetMaterialTexture(sky, s_PropMainTex) ?? TryGetMaterialTexture(sky, s_PropTex));
        ulong panoTexId = panoTex != null ? TextureHandles.Of(panoTex) : 0UL;
        if (panoTexId == 0) return;

        if (!s_SkyboxCubeUploaded)
        {
            s_SkyboxCubeUploaded = true;
            fixed (float* vp = s_SkyboxCubeVerts)
            fixed (uint* ip = s_SkyboxCubeIndices)
                NativeSubmitDraw(SkyboxCubeMeshId, panoTexId, DrawModeSkyboxPanoramic, skyStateFlags, vp, 24, ip, 36, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
        }
        else
        {
            NativeSubmitDraw(SkyboxCubeMeshId, panoTexId, DrawModeSkyboxPanoramic, skyStateFlags, null, 0, null, 0, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
        }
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
        // Clamp very large scene bounds (e.g. giant floor planes) around the camera so shadow texels stay crisp.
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

    static void BuildAndSubmitPassLighting(
        Camera cam,
        int camMask,
        bool hasShadowBounds,
        Vector3 shadowMin,
        Vector3 shadowMax)
    {
        AndroidSceneLighting lighting = default;
        Vector3 camPos = cam.transform.position;
        lighting.CamX = camPos.x;
        lighting.CamY = camPos.y;
        lighting.CamZ = camPos.z;

        // 1. Ambient lighting from RenderSettings (converted to linear space for PBR shading).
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
            // Skybox / Hemisphere ambient scaled by ambientIntensity.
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
        Light? primaryDir = null;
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
                // Insert into sorted 4-slot buffer.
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
            // Direction FROM surface TO light is -transform.forward.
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
                lighting.ShadowsEnabled = 1f;
                shadowVp = BuildDirectionalShadowMatrix(toLight, shadowMin, shadowMax);
            }
        }
        WriteMatrixColumnMajor(in shadowVp, lighting.ShadowVp);

        // Pack up to 4 point/spot lights.
        lighting.LocalLightCount = localCount;
        for (int i = 0; i < localCount; i++)
        {
            var l = s_LocalLightScratch[i]!;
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

            var ll = new AndroidLocalLight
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

        NativeSetPassLighting(&lighting);
    }

    /// <summary>Builds a tightly-fitted column-major orthographic WGPU shadow view-projection matrix
    /// (clip Z in [0, 1]) enclosing the shadow-casting world AABB along <paramref name="dirToLight"/>.</summary>
    static Matrix4x4 BuildDirectionalShadowMatrix(Vector3 dirToLight, Vector3 boundsMin, Vector3 boundsMax)
    {
        Vector3 center = (boundsMin + boundsMax) * 0.5f;
        Vector3 extents = (boundsMax - boundsMin) * 0.5f;
        float radius = MathF.Max(extents.magnitude, 2f);

        Vector3 up = MathF.Abs(dirToLight.y) > 0.95f ? Vector3.forward : Vector3.up;
        Vector3 right = Vector3.Cross(up, dirToLight).normalized;
        Vector3 orthoUp = Vector3.Cross(dirToLight, right).normalized;

        // Light view matrix (right-handed camera looking along -dirToLight from `eye` toward `center`).
        Vector3 eye = center + dirToLight * (radius + 10f);
        Matrix4x4 view = new Matrix4x4();
        view.m00 = right.x; view.m01 = right.y; view.m02 = right.z; view.m03 = -Vector3.Dot(right, eye);
        view.m10 = orthoUp.x; view.m11 = orthoUp.y; view.m12 = orthoUp.z; view.m13 = -Vector3.Dot(orthoUp, eye);
        view.m20 = dirToLight.x; view.m21 = dirToLight.y; view.m22 = dirToLight.z; view.m23 = -Vector3.Dot(dirToLight, eye);
        view.m33 = 1f;

        // Project the 8 world AABB corners into light view space for a tight orthographic frustum.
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
        // View space looks down -Z, so near/far distances along -Z are (-maxZ) .. (-minZ).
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

    static bool CanMaterialCastShadows(Material? mat, int queue)
    {
        if (queue > 2500) return false;
        var shader = mat?.shader;
        if (shader == null) return false;
        return ShaderLab.IsLit3DShader(shader.name ?? "", shader.m_PassState, isCanvas: false);
    }

    static bool EnqueueMeshRendererDraws(
        Renderer renderer,
        Mesh mesh,
        Matrix4x4 model,
        int localSubCount,
        bool usesCombined,
        bool isDynamic,
        bool castShadows,
        bool receiveShadows,
        Material[]? mats,
        Material? fallbackMat,
        Camera cam,
        Vector3 camPos,
        Vector3 camForward,
        TransparencySortMode sortMode,
        Vector3 sortAxis,
        int sortingLayer,
        int sortingOrder,
        ref int seq)
    {
        float dist = ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, renderer.transform.position);
        int subCount = Math.Max(1, localSubCount);
        bool anyShadowCaster = false;
        for (int localSub = 0; localSub < subCount; localSub++)
        {
            int sub = renderer.ResolveSubmeshIndex(mesh, localSub, usesCombined);
            if (sub >= mesh.m_SubMeshes.Count) continue;
            var indices = mesh.m_SubMeshes[sub].Indices;
            if (indices == null || indices.Length < 3) continue;
            var mat = (mats != null && localSub < mats.Length && mats[localSub] != null) ? mats[localSub] : fallbackMat;
            int queue = mat != null ? mat.renderQueue : 2000;
            bool subCastShadows = castShadows && CanMaterialCastShadows(mat, queue);
            if (subCastShadows) anyShadowCaster = true;
            var entry = new AndroidDrawEntry
            {
                Kind = DrawEntryKind.MeshSubmesh,
                Mesh = mesh,
                Submesh = sub,
                IsDynamic = isDynamic,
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

    static void AddSortedEntry(in AndroidDrawEntry entry)
    {
        if (entry.Queue <= 2500)
            s_OpaqueDraws.Add(entry);
        else
            s_TransparentDraws.Add(entry);
    }

    static int CompareOpaqueDraws(AndroidDrawEntry a, AndroidDrawEntry b)
    {
        int c = a.Queue.CompareTo(b.Queue);
        if (c != 0) return c;
        c = a.Distance.CompareTo(b.Distance);
        if (c != 0) return c;
        return a.Sequence.CompareTo(b.Sequence);
    }

    static int CompareTransparentDraws(AndroidDrawEntry a, AndroidDrawEntry b)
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
            c = distB.CompareTo(distA);
            if (c != 0) return c;

            // Total, group-consistent tie-breakers so SortingGroups never split and
            // strict weak ordering holds across mixed group/non-group pairs.
            c = groupA.CompareTo(groupB);
            if (c != 0) return c;
            if (groupA && groupB) return gA.Id.CompareTo(gB.Id);

            c = a.Queue.CompareTo(b.Queue);
            if (c != 0) return c;
            return a.Sequence.CompareTo(b.Sequence);
        }
    }

    static void ExecuteDrawEntry(
        in AndroidDrawEntry entry,
        in Matrix4x4 camViewProj,
        int screenWidth,
        int screenHeight,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        switch (entry.Kind)
        {
            case DrawEntryKind.Canvas:
                if (entry.Canvas != null)
                {
                    WalkCanvasHierarchy(
                        entry.Canvas.transform,
                        entry.Canvas,
                        entry.Canvas.rootCanvas,
                        isCanvasRoot: true,
                        isOverlay: false,
                        in camViewProj,
                        screenWidth,
                        screenHeight,
                        parentAlpha: InheritedCanvasGroupAlpha(entry.Canvas.transform.m_Parent));
                }
                break;

            case DrawEntryKind.Sprite:
                if (entry.Sprite != null)
                    SubmitSingleSprite(entry.Sprite, modelBuf, colorBuf, outlineBuf, sdfBuf);
                break;

            case DrawEntryKind.MeshSubmesh:
                if (entry.Mesh != null)
                    SubmitSingleMeshSubmesh(entry, modelBuf, colorBuf, outlineBuf, sdfBuf);
                break;

            case DrawEntryKind.ParticleGeometry:
                if (entry.ParticleGeom != null)
                    SubmitParticleGeometry(entry, modelBuf, colorBuf, outlineBuf, sdfBuf);
                break;

            case DrawEntryKind.LineStrip:
                if (entry.Strip != null)
                    SubmitLineStrip(entry, modelBuf, colorBuf, outlineBuf, sdfBuf);
                break;
        }
    }

    static void SubmitParticleGeometry(
        in AndroidDrawEntry entry,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        var geom = entry.ParticleGeom!;
        if (geom.VertexCount == 0 || geom.IndexCount < 3) return;
        ResolveMaterialAndState(
            entry.Material,
            entry.OverrideTexture,
            entry.Color,
            isOverlay: false,
            isCanvas: false,
            defaultQueue: 3000,
            out ulong texId,
            out uint mode,
            out ulong stateFlags,
            out Color tint,
            out Color outlineCol,
            out Vector4 sdfParams,
            isParticleOrTrail: true);
        if (mode == DrawModeLit3D) mode = DrawModeUnlit2D;

        WriteMatrixColumnMajor(in entry.Model, modelBuf);
        colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
        outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
        sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

        PackParticleGeometry(geom, out uint vCount, out uint iCount);
        fixed (float* vPtr = s_VertexScratch)
        fixed (uint* iPtr = s_IndexScratch)
            NativeSubmitDraw(0, texId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
    }

    static void SubmitLineStrip(
        in AndroidDrawEntry entry,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        var strip = entry.Strip!;
        if (strip.VertexCount == 0 || strip.IndexCount < 3) return;
        ResolveMaterialAndState(
            entry.Material,
            entry.OverrideTexture,
            entry.Color,
            isOverlay: false,
            isCanvas: false,
            defaultQueue: 3000,
            out ulong texId,
            out uint mode,
            out ulong stateFlags,
            out Color tint,
            out Color outlineCol,
            out Vector4 sdfParams,
            isParticleOrTrail: true);
        if (mode == DrawModeLit3D) mode = DrawModeUnlit2D;

        WriteMatrixColumnMajor(in entry.Model, modelBuf);
        colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
        outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
        sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

        PackLineStrip(strip, out uint vCount, out uint iCount);
        fixed (float* vPtr = s_VertexScratch)
        fixed (uint* iPtr = s_IndexScratch)
            NativeSubmitDraw(0, texId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
    }

    static void SubmitSingleMeshSubmesh(
        in AndroidDrawEntry entry,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        var mesh = entry.Mesh!;
        if (entry.Submesh >= mesh.m_SubMeshes.Count) return;
        var indices = mesh.m_SubMeshes[entry.Submesh].Indices;
        if (indices == null || indices.Length < 3) return;

        ResolveMaterialAndState(
            entry.Material,
            entry.OverrideTexture,
            entry.Color,
            isOverlay: false,
            isCanvas: false,
            defaultQueue: 2000,
            out ulong texId,
            out uint mode,
            out ulong stateFlags,
            out Color tint,
            out Color outlineCol,
            out Vector4 sdfParams);

        WriteMatrixColumnMajor(in entry.Model, modelBuf);
        colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
        outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
        sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

        bool isLit3D = mode == DrawModeLit3D;
        ulong bumpTexId = 0;
        float* pbrExtraBuf = stackalloc float[4];
        if (isLit3D)
        {
            var mat = entry.Material;
            string shaderName = mat?.shader?.name ?? "";
            bool isLegacyBlinn = ShaderLab.IsLegacyBlinnPhongShader(shaderName);
            float metallic = 0f;
            float smoothness = isLegacyBlinn ? 0.15f : 0.5f;
            float normalScale = 0f;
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
                    smoothness = Math.Clamp(shVal, 0f, 1f);

                var bumpTex = TryGetMaterialTexture(mat, s_PropBumpMap);
                if (bumpTex != null)
                {
                    bumpTexId = TextureHandles.Of(bumpTex);
                    normalScale = TryGetMaterialFloat(mat, s_PropBumpScale, out float bsVal) ? bsVal : 1f;
                }

                bool hasEmission = mat.IsKeywordEnabled("_EMISSION");
                if (hasEmission && TryGetMaterialColor(mat, s_PropEmissionColor, out Color em))
                {
                    if (em.r > 0.001f || em.g > 0.001f || em.b > 0.001f)
                    {
                        // EmissionColor in Unity Standard/URP is already HDR linear or gamma; pass linear RGB.
                        Color emLin = em.maxColorComponent > 1f ? em : em.linear;
                        outlineBuf[0] = emLin.r;
                        outlineBuf[1] = emLin.g;
                        outlineBuf[2] = emLin.b;
                        outlineBuf[3] = 1f;
                    }
                }

                if ((entry.Queue >= 2400 && entry.Queue < 2600) || mat.IsKeywordEnabled("_ALPHATEST_ON"))
                {
                    alphaCutoff = TryGetMaterialFloat(mat, s_PropCutoff, out float cVal) ? Math.Clamp(cVal, 0.001f, 0.999f) : 0.5f;
                }
            }

            // Pack PBR params into sdfBuf (maps to params.yzw in shader: metallic, smoothness, normalScale).
            sdfBuf[0] = metallic;
            sdfBuf[1] = smoothness;
            sdfBuf[2] = normalScale;
            sdfBuf[3] = 0f;

            pbrExtraBuf[0] = entry.ReceiveShadows ? 1f : 0f;
            pbrExtraBuf[1] = bumpTexId != 0 ? 1f : 0f;
            pbrExtraBuf[2] = alphaCutoff;
            pbrExtraBuf[3] = isLegacyBlinn ? 1f : 0f;

            stateFlags |= StateLit3DPipeline;
            if (entry.CastShadows && entry.Queue <= 2500)
                stateFlags |= StateCastShadows;
            if (entry.ReceiveShadows)
                stateFlags |= StateReceiveShadows;
        }

        bool canCacheStatic = entry.Kind == DrawEntryKind.MeshSubmesh
            && !entry.IsDynamic
            && isLit3D;
        if (canCacheStatic)
        {
            ulong meshId = ((ulong)(uint)mesh.GetInstanceID() << 20) | ((uint)entry.Submesh & 0xFFFFFu);
            if (meshId == 0) meshId = 1;
            bool needUpload = !s_UploadedMeshes.TryGetValue(meshId, out var ver)
                || ver.PosVer != mesh.m_PositionsVersion
                || ver.IdxVer != mesh.m_IndicesVersion
                || ver.SyncVer != mesh.m_SyncVersion;
            if (needUpload)
            {
                PackMeshVertices(mesh, entry.Submesh, indices, out uint vCount, out uint iCount);
                s_UploadedMeshes[meshId] = (mesh.m_PositionsVersion, mesh.m_IndicesVersion, mesh.m_SyncVersion);
                fixed (float* vPtr = s_VertexScratch)
                fixed (uint* iPtr = s_IndexScratch)
                    NativeSubmitDrawPbr(meshId, texId, bumpTexId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, pbrExtraBuf, null);
            }
            else
            {
                NativeSubmitDrawPbr(meshId, texId, bumpTexId, mode, stateFlags, null, 0, null, 0, modelBuf, colorBuf, outlineBuf, sdfBuf, pbrExtraBuf, null);
            }
        }
        else if (isLit3D)
        {
            PackMeshVertices(mesh, entry.Submesh, indices, out uint vCount, out uint iCount);
            fixed (float* vPtr = s_VertexScratch)
            fixed (uint* iPtr = s_IndexScratch)
                NativeSubmitDrawPbr(0, texId, bumpTexId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, pbrExtraBuf, null);
        }
        else
        {
            PackMeshVertices(mesh, entry.Submesh, indices, out uint vCount, out uint iCount);
            fixed (float* vPtr = s_VertexScratch)
            fixed (uint* iPtr = s_IndexScratch)
                NativeSubmitDraw(0, texId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
        }
    }

    static void SubmitSingleSprite(
        SpriteRenderer sr,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        var sprite = sr.sprite;
        if (sprite == null) return;
        var tex = sprite.texture;

        Color col = sr.color;
        if (col.a <= 0.001f) return;

        float texW = tex != null && tex.width > 0 ? tex.width : 1f;
        float texH = tex != null && tex.height > 0 ? tex.height : 1f;
        Rect r = sprite.rect;
        float ppu = sprite.pixelsPerUnit > 0f ? sprite.pixelsPerUnit : 100f;
        float w = sr.drawMode == SpriteDrawMode.Simple ? r.width / ppu : sr.size.x;
        float h = sr.drawMode == SpriteDrawMode.Simple ? r.height / ppu : sr.size.y;
        if (w <= 0f || h <= 0f) return;

        Vector2 pivotNorm = r.width > 0f && r.height > 0f
            ? new Vector2(sprite.pivot.x / r.width, sprite.pivot.y / r.height)
            : new Vector2(0.5f, 0.5f);
        float x0 = -pivotNorm.x * w;
        float x1 = x0 + w;
        float y0 = -pivotNorm.y * h;
        float y1 = y0 + h;

        float u0 = r.x / texW;
        float v0 = r.y / texH;
        float u1 = (r.x + r.width) / texW;
        float v1 = (r.y + r.height) / texH;
        if (sr.flipX) (u0, u1) = (u1, u0);
        if (sr.flipY) (v0, v1) = (v1, v0);

        EnsureVertexScratch(4);
        EnsureIndexScratch(6);
        WriteQuadVertex(0, x0, y0, 0f, u0, v0);
        WriteQuadVertex(1, x1, y0, 0f, u1, v0);
        WriteQuadVertex(2, x1, y1, 0f, u1, v1);
        WriteQuadVertex(3, x0, y1, 0f, u0, v1);
        s_IndexScratch[0] = 0; s_IndexScratch[1] = 1; s_IndexScratch[2] = 2;
        s_IndexScratch[3] = 0; s_IndexScratch[4] = 2; s_IndexScratch[5] = 3;

        ResolveMaterialAndState(
            sr.GetSharedMaterial(),
            tex,
            col,
            isOverlay: false,
            isCanvas: false,
            defaultQueue: 3000,
            out ulong texId,
            out uint mode,
            out ulong stateFlags,
            out Color tint,
            out Color outlineCol,
            out Vector4 sdfParams);
        if (mode == DrawModeLit3D) mode = DrawModeUnlit2D;

        var localToWorld = sr.transform.localToWorldMatrix;
        WriteMatrixColumnMajor(in localToWorld, modelBuf);
        colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
        outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
        sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

        fixed (float* vPtr = s_VertexScratch)
        fixed (uint* iPtr = s_IndexScratch)
            NativeSubmitDraw(0, texId, mode, stateFlags, vPtr, 4, iPtr, 6, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
    }

    static void SubmitOverlayCanvases(int width, int height)
    {
        s_CanvasScratch.Clear();
        var all = CanvasSystem.AllCanvases;
        for (int i = 0; i < all.Count; i++)
        {
            var c = all[i];
            if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
            if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
            var root = c.rootCanvas;
            bool isOverlay = root.m_RenderMode == RenderMode.ScreenSpaceOverlay
                || (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == null);
            if (!isOverlay) continue;
            if (IsUnderDisabledCanvas(c)) continue;
            s_CanvasScratch.Add(c);
        }
        if (s_CanvasScratch.Count == 0) return;
        s_CanvasScratch.Sort(s_CompareCanvases);

        Matrix4x4 ortho = new Matrix4x4();
        ortho.m00 = 2f / Math.Max(width, 1);
        ortho.m03 = -1f;
        ortho.m11 = 2f / Math.Max(height, 1);
        ortho.m13 = -1f;
        ortho.m22 = 0f;
        ortho.m23 = 0.5f;
        ortho.m33 = 1f;

        float* vpBuf = stackalloc float[16];
        WriteMatrixColumnMajor(in ortho, vpBuf);
        NativeBeginPass(1, ClearNone, 0f, 0f, 0f, 0f, vpBuf);

        for (int i = 0; i < s_CanvasScratch.Count; i++)
        {
            var c = s_CanvasScratch[i];
            WalkCanvasHierarchy(
                c.transform,
                c,
                c.rootCanvas,
                isCanvasRoot: true,
                isOverlay: true,
                in ortho,
                width,
                height,
                parentAlpha: InheritedCanvasGroupAlpha(c.transform.m_Parent));
        }
    }

    static int CompareCanvases(Canvas a, Canvas b)
    {
        int cmp = a.cachedSortingLayerValue.CompareTo(b.cachedSortingLayerValue);
        if (cmp != 0) return cmp;
        cmp = a.sortingOrder.CompareTo(b.sortingOrder);
        if (cmp != 0) return cmp;
        return a.GetInstanceID().CompareTo(b.GetInstanceID());
    }

    static bool IsUnderDisabledCanvas(Canvas canvas)
    {
        for (var t = canvas.transform.m_Parent; t != null; t = t.m_Parent)
        {
            var comps = t.m_GameObject.m_Components;
            for (int i = 0; i < comps.Count; i++)
                if (comps[i] is Canvas parent && !parent.m_Destroyed && !parent.m_Enabled)
                    return true;
        }
        return false;
    }

    static float InheritedCanvasGroupAlpha(Transform? parent)
    {
        float alpha = 1f;
        for (var t = parent; t != null; t = t.m_Parent)
        {
            var comps = t.m_GameObject.m_Components;
            for (int i = 0; i < comps.Count; i++)
            {
                if (comps[i] is CanvasGroup g && g.m_Enabled && !g.m_Destroyed)
                {
                    alpha *= g.m_Alpha;
                    if (g.m_IgnoreParentGroups) return alpha;
                }
            }
        }
        return alpha;
    }

    static void WalkCanvasHierarchy(
        Transform t,
        Canvas canvas,
        Canvas rootCanvas,
        bool isCanvasRoot,
        bool isOverlay,
        in Matrix4x4 viewProj,
        int screenWidth,
        int screenHeight,
        float parentAlpha)
    {
        var go = t.m_GameObject;
        if (!go.m_IsActive) return;

        var comps = go.m_Components;
        float localAlpha = 1f;
        bool ignoreParent = false;
        CanvasRenderer? cr = null;
        for (int i = 0; i < comps.Count; i++)
        {
            var c = comps[i];
            if (!isCanvasRoot && c is Canvas nested && !nested.m_Destroyed)
            {
                if (!nested.m_Enabled || nested.m_OverrideSorting) return;
                canvas = nested;
            }
            else if (c is CanvasGroup g && g.m_Enabled && !g.m_Destroyed)
            {
                localAlpha *= g.m_Alpha;
                if (g.m_IgnoreParentGroups) ignoreParent = true;
            }
            else if (c is CanvasRenderer foundCr && !foundCr.m_Destroyed)
            {
                cr = foundCr;
            }
        }

        float groupAlpha = ignoreParent ? localAlpha : parentAlpha * localAlpha;
        bool drawCr = cr != null && !cr.m_Cull && cr.m_Mesh != null && (cr.m_Color.a * groupAlpha) > 0.001f;
        if (drawCr && cr!.m_MaterialCount > 0)
            SubmitCanvasRenderer(cr, t, rootCanvas, isOverlay, in viewProj, screenWidth, screenHeight, groupAlpha, usePopMaterials: false);

        var children = t.m_Children;
        for (int i = 0; i < children.Count; i++)
            WalkCanvasHierarchy(children[i], canvas, rootCanvas, isCanvasRoot: false, isOverlay, in viewProj, screenWidth, screenHeight, groupAlpha);

        // Emit uGUI Mask pop materials after children so stencil state is restored cleanly for siblings.
        if (cr != null && !cr.m_Cull && cr.m_Mesh != null && cr.m_PopMaterialCount > 0)
            SubmitCanvasRenderer(cr, t, rootCanvas, isOverlay, in viewProj, screenWidth, screenHeight, groupAlpha, usePopMaterials: true);
    }

    static void SubmitCanvasRenderer(
        CanvasRenderer cr,
        Transform t,
        Canvas rootCanvas,
        bool isOverlay,
        in Matrix4x4 viewProj,
        int screenWidth,
        int screenHeight,
        float groupAlpha,
        bool usePopMaterials)
    {
        var mesh = cr.m_Mesh;
        if (mesh == null || mesh.m_Vertices == null || mesh.m_Vertices.Length == 0) return;

        var localToWorld = t.localToWorldMatrix;
        float* modelBuf = stackalloc float[16];
        WriteMatrixColumnMajor(in localToWorld, modelBuf);

        float* colorBuf = stackalloc float[4];
        float* outlineBuf = stackalloc float[4];
        float* sdfBuf = stackalloc float[4];
        float* clipBuf = stackalloc float[4];
        float* clipPtr = null;

        if (cr.m_HasRectClipping)
        {
            var rootMat = rootCanvas.transform.localToWorldMatrix;
            if (isOverlay)
            {
                var p0 = rootMat.MultiplyPoint3x4(new Vector3(cr.m_ClipRect.xMin, cr.m_ClipRect.yMin, 0f));
                var p1 = rootMat.MultiplyPoint3x4(new Vector3(cr.m_ClipRect.xMax, cr.m_ClipRect.yMax, 0f));
                clipBuf[0] = Math.Min(p0.x, p1.x);
                clipBuf[1] = Math.Min(p0.y, p1.y);
                clipBuf[2] = Math.Max(p0.x, p1.x);
                clipBuf[3] = Math.Max(p0.y, p1.y);
                clipPtr = clipBuf;
            }
            else
            {
                // Project the 4 corners of the ScreenSpaceCamera/WorldSpace RectMask2D clip rect
                // into Unity bottom-left screen pixel coordinates.
                var mvp = viewProj * rootMat;
                ProjectClipCorner(in mvp, cr.m_ClipRect.xMin, cr.m_ClipRect.yMin, screenWidth, screenHeight, out float sx0, out float sy0);
                ProjectClipCorner(in mvp, cr.m_ClipRect.xMax, cr.m_ClipRect.yMin, screenWidth, screenHeight, out float sx1, out float sy1);
                ProjectClipCorner(in mvp, cr.m_ClipRect.xMax, cr.m_ClipRect.yMax, screenWidth, screenHeight, out float sx2, out float sy2);
                ProjectClipCorner(in mvp, cr.m_ClipRect.xMin, cr.m_ClipRect.yMax, screenWidth, screenHeight, out float sx3, out float sy3);
                clipBuf[0] = Math.Min(Math.Min(sx0, sx1), Math.Min(sx2, sx3));
                clipBuf[1] = Math.Min(Math.Min(sy0, sy1), Math.Min(sy2, sy3));
                clipBuf[2] = Math.Max(Math.Max(sx0, sx1), Math.Max(sx2, sx3));
                clipBuf[3] = Math.Max(Math.Max(sy0, sy1), Math.Max(sy2, sy3));
                clipPtr = clipBuf;
            }
        }

        Color baseCol = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, cr.m_Color.a * groupAlpha);
        var matArray = usePopMaterials ? cr.m_PopMaterials : cr.m_Materials;
        int matCount = usePopMaterials ? cr.m_PopMaterialCount : cr.m_MaterialCount;
        int subCount = Math.Min(mesh.m_SubMeshes.Count, Math.Max(1, matCount));
        for (int sub = 0; sub < subCount; sub++)
        {
            var indices = mesh.m_SubMeshes[sub].Indices;
            if (indices == null || indices.Length < 3) continue;
            var mat = (sub < matArray.Length ? matArray[sub] : null) ?? (matArray.Length > 0 ? matArray[0] : null);
            if (usePopMaterials && mat == null) continue;

            ResolveMaterialAndState(
                mat,
                cr.m_Texture,
                baseCol,
                isOverlay,
                isCanvas: true,
                defaultQueue: 3000,
                out ulong texId,
                out uint mode,
                out ulong stateFlags,
                out Color tint,
                out Color outlineCol,
                out Vector4 sdfParams);

            colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
            outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
            sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

            PackMeshVertices(mesh, 0, indices, out uint vCount, out uint iCount);
            fixed (float* vPtr = s_VertexScratch)
            fixed (uint* iPtr = s_IndexScratch)
                NativeSubmitDraw(0, texId, mode, stateFlags, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, clipPtr);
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
        Material? mat,
        Texture? overrideTex,
        Color baseTint,
        bool isOverlay,
        bool isCanvas,
        int defaultQueue,
        out ulong texId,
        out uint mode,
        out ulong stateFlags,
        out Color tint,
        out Color outlineCol,
        out Vector4 sdfParams,
        bool isParticleOrTrail = false)
    {
        texId = 0;
        tint = baseTint;
        outlineCol = Color.clear;
        sdfParams = Vector4.zero;

        var shader = mat?.shader;
        string shaderName = shader?.name ?? "";
        var ps = shader != null ? shader.m_PassState : default;
        int queue = mat != null ? mat.renderQueue : defaultQueue;

        // 1. Resolve albedo texture without triggering missing `_MainTex` errors on URP/ShaderGraph materials.
        Texture? tex = overrideTex;
        if (mat != null && tex == null)
            tex = mat.ResolveMobileAlbedoTexture();

        // 2. Resolve blend mode via shared mobile ShaderLab classifier (supports URP & Legacy Particles).
        byte blendByte = ShaderLab.ResolveMobileBlendMode(shaderName, ps, mat, queue, isCanvas, isParticleOrTrail);
        ulong blendMode = blendByte;

        // 3. Resolve shader draw mode and material tint.
        // Exclude TextMeshPro/Sprite (inline full-color sprite icons) and Bitmap shaders from SDF mode.
        bool isTmp = mat != null
            && !shaderName.Contains("Sprite", StringComparison.OrdinalIgnoreCase)
            && !shaderName.Contains("Bitmap", StringComparison.OrdinalIgnoreCase)
            && (shaderName.Contains("TextMeshPro", StringComparison.OrdinalIgnoreCase)
                || shaderName.Contains("Distance Field", StringComparison.OrdinalIgnoreCase)
                || mat.HasProperty("_FaceDilate"));
        bool isPackedUi = isCanvas && (
            ps.UsesPackedUv
            || shaderName.Contains("UIShiny", StringComparison.OrdinalIgnoreCase)
            || shaderName.Contains("UIEffect", StringComparison.OrdinalIgnoreCase)
            || (mat != null && mat.HasProperty("_ParamTex")));

        if (isTmp)
        {
            mode = DrawModeTmpSdf;
            if (mat!.HasProperty("_FaceColor"))
            {
                Color fc = mat.GetColor("_FaceColor");
                tint = new Color(tint.r * fc.r, tint.g * fc.g, tint.b * fc.b, tint.a * fc.a);
            }
            if (mat.HasProperty("_OutlineColor"))
                outlineCol = mat.GetColor("_OutlineColor");
            float dilate = mat.HasProperty("_FaceDilate") ? mat.GetFloat("_FaceDilate") : 0f;
            float outlineW = mat.HasProperty("_OutlineWidth") ? mat.GetFloat("_OutlineWidth") : 0f;
            float softness = mat.HasProperty("_OutlineSoftness") ? mat.GetFloat("_OutlineSoftness") : 0f;
            sdfParams = new Vector4(dilate, outlineW, softness, 0f);
        }
        else if (isPackedUi)
        {
            mode = DrawModePackedUi;
            if (mat != null && mat.HasProperty("_Color"))
            {
                Color mc = mat.GetColor("_Color");
                tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
            }
            // Enable animated diagonal sheen only for UIShiny shaders; other packed-UV UIEffect
            // shaders (grayscale, blur, shadow, dissolve) unpack UVs without an artificial glare.
            if (shaderName.Contains("UIShiny", StringComparison.OrdinalIgnoreCase))
            {
                float cycle = (Time.unscaledTime * 0.35f) % 1.8f;
                sdfParams = new Vector4(cycle - 0.4f, 0.25f, 0.65f, 0f);
            }
            else
            {
                sdfParams = Vector4.zero;
            }
        }
        else if (blendMode == BlendPremul || blendMode == BlendPremulAdditive)
        {
            mode = DrawModePremul2D;
            if (mat != null && mat.HasProperty("_Color"))
            {
                Color mc = mat.GetColor("_Color");
                tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
            }
            // Spine PMA shaders (without _StraightAlphaInput) and explicit Premultiply shaders
            // sample pre-multiplied textures. All other shaders with Blend One One / One OneMinusSrcAlpha
            // (such as UI/Additive and Sprites/Default) sample straight-alpha textures and multiply
            // rgb *= a in the fragment stage.
            bool explicitStraight = mat != null
                && ((mat.HasProperty("_StraightAlphaInput") && mat.GetFloat("_StraightAlphaInput") > 0.5f)
                    || mat.IsKeywordEnabled("_STRAIGHT_ALPHA_INPUT")
                    || mat.IsKeywordEnabled("_STRAIGHT_ALPHA_TEXTURE"));
            bool textureAlreadyPremul = !explicitStraight
                && (shaderName.StartsWith("Spine/", StringComparison.OrdinalIgnoreCase)
                    || shaderName.Contains("Premultiply", StringComparison.OrdinalIgnoreCase));
            sdfParams = new Vector4(textureAlreadyPremul ? 0f : 1f, 0f, 0f, 0f);
        }
        else
        {
            bool isLit = ShaderLab.IsLit3DShader(shaderName, ps, isCanvas);
            mode = isLit ? DrawModeLit3D : DrawModeUnlit2D;

            if (mat != null)
            {
                Color mc = Color.white;
                bool isUrp = shaderName.StartsWith("Universal Render Pipeline/", StringComparison.OrdinalIgnoreCase);
                if (isUrp && mat.HasProperty("_BaseColor"))
                {
                    mc = mat.GetColor("_BaseColor");
                }
                else if (mat.HasProperty("_TintColor"))
                {
                    mc = mat.GetColor("_TintColor");
                    // Unity's Legacy/Mobile Particle shaders multiply _TintColor * 2.0.
                    mc = new Color(MathF.Min(mc.r * 2f, 2f), MathF.Min(mc.g * 2f, 2f), MathF.Min(mc.b * 2f, 2f), MathF.Min(mc.a * 2f, 1f));
                }
                else if (mat.HasProperty("_BaseColor"))
                {
                    mc = mat.GetColor("_BaseColor");
                }
                else if (mat.HasProperty("_Color"))
                {
                    mc = mat.GetColor("_Color");
                }
                tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
            }
            if (mode == DrawModeUnlit2D && blendMode == BlendOpaque)
            {
                // Disable alpha discard on Blend Off shaders (e.g. opaque unlit map quads).
                sdfParams = new Vector4(0f, 0f, 1f, 0f);
            }
        }

        // Legacy GUI/Text font textures are Alpha8 (non-SDF).
        if (mode == DrawModeUnlit2D && tex is Texture2D t2d && t2d.format == TextureFormat.Alpha8)
            mode = DrawModeAlphaFont;

        if (tex != null) texId = TextureHandles.Of(tex);

        // 4. Resolve depth write, depth compare, color mask, and stencil state -> packed `stateFlags`.
        var (depthWrite, depthCompByte) = ShaderLab.ResolveMobileDepthState(
            ps, mat, queue, blendByte, isOverlay, isCanvas, isParticleOrTrail);
        ulong depthComp = depthCompByte;

        bool colorWriteOff = ps.Parsed && ps.ColorMaskZero;
        if (!colorWriteOff && mat != null && mat.HasProperty("_ColorMask") && mat.GetFloat("_ColorMask") == 0f)
            colorWriteOff = true;

        // Stencil state: honor both ShaderLab Stencil blocks and uGUI/Spine material properties.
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

        stateFlags = (blendMode & 0x7UL)
            | (depthWrite ? StateDepthWrite : 0UL)
            | ((depthComp & 0xFUL) << StateDepthCompShift)
            | (colorWriteOff ? StateColorWriteOff : 0UL)
            | ((stencilComp & 0xFUL) << StateStencilCompShift)
            | ((stencilOp & 0xFUL) << StateStencilOpShift)
            | ((stencilRef & 0xFFUL) << StateStencilRefShift);
        if (hasCustomMasks && stencilActive && (stencilRead != 255UL || stencilWrite != 255UL))
        {
            stateFlags |= StateHasStencilMasks
                | ((stencilRead & 0xFFUL) << StateStencilReadShift)
                | ((stencilWrite & 0xFFUL) << StateStencilWriteShift);
        }
    }

    static void PackMeshVertices(Mesh mesh, int subMeshIndex, int[] indices, out uint vertCount, out uint idxCount)
    {
        var verts = mesh.m_Vertices;
        var normals = mesh.m_Normals;
        var uvs = mesh.m_UVs[0];
        var colors = mesh.m_Colors;

        int iLen = indices.Length;
        Renderer.ComputeSubmeshVertexSlice(mesh, subMeshIndex, verts.Length, iLen, out int firstV, out int sliceV, out int idxOffset);
        EnsureVertexScratch(sliceV);
        for (int i = 0; i < sliceV; i++)
        {
            int vi = firstV + i;
            int o = i * VertexFloats;
            var v = verts[vi];
            s_VertexScratch[o] = v.x;
            s_VertexScratch[o + 1] = v.y;
            s_VertexScratch[o + 2] = v.z;
            if (normals != null && vi < normals.Length)
            {
                var n = normals[vi];
                s_VertexScratch[o + 3] = n.x;
                s_VertexScratch[o + 4] = n.y;
                s_VertexScratch[o + 5] = n.z;
            }
            else
            {
                s_VertexScratch[o + 3] = 0f;
                s_VertexScratch[o + 4] = 0f;
                s_VertexScratch[o + 5] = 1f;
            }
            if (uvs != null && vi < uvs.Length)
            {
                var uv = uvs[vi];
                s_VertexScratch[o + 6] = uv.x;
                s_VertexScratch[o + 7] = uv.y;
            }
            else
            {
                s_VertexScratch[o + 6] = 0f;
                s_VertexScratch[o + 7] = 0f;
            }
            if (colors != null && vi < colors.Length)
            {
                var c = colors[vi];
                s_VertexScratch[o + 8] = c.r * (1f / 255f);
                s_VertexScratch[o + 9] = c.g * (1f / 255f);
                s_VertexScratch[o + 10] = c.b * (1f / 255f);
                s_VertexScratch[o + 11] = c.a * (1f / 255f);
            }
            else
            {
                s_VertexScratch[o + 8] = 1f;
                s_VertexScratch[o + 9] = 1f;
                s_VertexScratch[o + 10] = 1f;
                s_VertexScratch[o + 11] = 1f;
            }
        }

        EnsureIndexScratch(iLen);
        for (int i = 0; i < iLen; i++)
            s_IndexScratch[i] = (uint)(indices[i] + idxOffset);

        vertCount = (uint)sliceV;
        idxCount = (uint)iLen;
    }

    static void PackParticleGeometry(ParticleSystemRenderer.Geometry geom, out uint vertCount, out uint idxCount)
    {
        int vLen = geom.VertexCount;
        int iLen = geom.IndexCount;
        var verts = geom.Positions;
        var normals = geom.Normals;
        var uvs = geom.Uvs;
        var colors = geom.Colors;
        var indices = geom.Indices;

        EnsureVertexScratch(vLen);
        for (int i = 0; i < vLen; i++)
        {
            int o = i * VertexFloats;
            var v = verts[i];
            s_VertexScratch[o] = v.x;
            s_VertexScratch[o + 1] = v.y;
            s_VertexScratch[o + 2] = v.z;
            if (normals != null && i < normals.Length)
            {
                var n = normals[i];
                s_VertexScratch[o + 3] = n.x;
                s_VertexScratch[o + 4] = n.y;
                s_VertexScratch[o + 5] = n.z;
            }
            else
            {
                s_VertexScratch[o + 3] = 0f;
                s_VertexScratch[o + 4] = 0f;
                s_VertexScratch[o + 5] = 1f;
            }
            var uv = uvs[i];
            s_VertexScratch[o + 6] = uv.x;
            s_VertexScratch[o + 7] = uv.y;
            var c = colors[i];
            s_VertexScratch[o + 8] = c.r * (1f / 255f);
            s_VertexScratch[o + 9] = c.g * (1f / 255f);
            s_VertexScratch[o + 10] = c.b * (1f / 255f);
            s_VertexScratch[o + 11] = c.a * (1f / 255f);
        }

        EnsureIndexScratch(iLen);
        for (int i = 0; i < iLen; i++)
            s_IndexScratch[i] = (uint)indices[i];

        vertCount = (uint)vLen;
        idxCount = (uint)iLen;
    }

    static void PackLineStrip(LineStrip strip, out uint vertCount, out uint idxCount)
    {
        int vLen = strip.VertexCount;
        int iLen = strip.IndexCount;
        var verts = strip.Positions;
        var normals = strip.Normals;
        var uvs = strip.Uvs;
        var colors = strip.Colors;
        var indices = strip.Indices;

        EnsureVertexScratch(vLen);
        for (int i = 0; i < vLen; i++)
        {
            int o = i * VertexFloats;
            var v = verts[i];
            s_VertexScratch[o] = v.x;
            s_VertexScratch[o + 1] = v.y;
            s_VertexScratch[o + 2] = v.z;
            if (strip.Lighting && normals != null && i < normals.Length)
            {
                var n = normals[i];
                s_VertexScratch[o + 3] = n.x;
                s_VertexScratch[o + 4] = n.y;
                s_VertexScratch[o + 5] = n.z;
            }
            else
            {
                s_VertexScratch[o + 3] = 0f;
                s_VertexScratch[o + 4] = 0f;
                s_VertexScratch[o + 5] = 1f;
            }
            var uv = uvs[i];
            s_VertexScratch[o + 6] = uv.x;
            s_VertexScratch[o + 7] = uv.y;
            var c = colors[i];
            s_VertexScratch[o + 8] = c.r * (1f / 255f);
            s_VertexScratch[o + 9] = c.g * (1f / 255f);
            s_VertexScratch[o + 10] = c.b * (1f / 255f);
            s_VertexScratch[o + 11] = c.a * (1f / 255f);
        }

        EnsureIndexScratch(iLen);
        for (int i = 0; i < iLen; i++)
            s_IndexScratch[i] = (uint)indices[i];

        vertCount = (uint)vLen;
        idxCount = (uint)iLen;
    }

    static void WriteQuadVertex(int index, float x, float y, float z, float u, float v)
    {
        int o = index * VertexFloats;
        s_VertexScratch[o] = x;
        s_VertexScratch[o + 1] = y;
        s_VertexScratch[o + 2] = z;
        s_VertexScratch[o + 3] = 0f;
        s_VertexScratch[o + 4] = 0f;
        s_VertexScratch[o + 5] = 1f;
        s_VertexScratch[o + 6] = u;
        s_VertexScratch[o + 7] = v;
        s_VertexScratch[o + 8] = 1f;
        s_VertexScratch[o + 9] = 1f;
        s_VertexScratch[o + 10] = 1f;
        s_VertexScratch[o + 11] = 1f;
    }

    static void EnsureVertexScratch(int vertCount)
    {
        int need = vertCount * VertexFloats;
        if (s_VertexScratch.Length < need)
            s_VertexScratch = new float[Math.Max(need, s_VertexScratch.Length * 2)];
    }

    static void EnsureIndexScratch(int indexCount)
    {
        if (s_IndexScratch.Length < indexCount)
            s_IndexScratch = new uint[Math.Max(indexCount, s_IndexScratch.Length * 2)];
    }

    static Matrix4x4 BuildWgpuProjection(Camera cam, float aspect)
    {
        float near = Math.Max(cam.nearClipPlane, 0.001f);
        float far = Math.Max(cam.farClipPlane, near + 0.01f);
        if (cam.orthographic)
        {
            float halfH = Math.Max(cam.orthographicSize, 0.001f);
            float halfW = halfH * aspect;
            var m = new Matrix4x4();
            m.m00 = 1f / halfW;
            m.m11 = 1f / halfH;
            m.m22 = 1f / (near - far);
            m.m23 = near / (near - far);
            m.m33 = 1f;
            return m;
        }
        return BuildWgpuPerspective(cam.fieldOfView * Mathf.Deg2Rad, aspect, near, far);
    }

    static Matrix4x4 BuildWgpuPerspective(float fovYRad, float aspect, float near, float far)
    {
        float f = 1f / MathF.Tan(Math.Clamp(fovYRad, 0.05f, MathF.PI - 0.05f) * 0.5f);
        var m = new Matrix4x4();
        m.m00 = f / Math.Max(aspect, 0.001f);
        m.m11 = f;
        m.m22 = far / (near - far);
        m.m23 = (far * near) / (near - far);
        m.m32 = -1f;
        return m;
    }

    static void WriteMatrixColumnMajor(in Matrix4x4 m, float* dst)
    {
        dst[0] = m.m00; dst[1] = m.m10; dst[2] = m.m20; dst[3] = m.m30;
        dst[4] = m.m01; dst[5] = m.m11; dst[6] = m.m21; dst[7] = m.m31;
        dst[8] = m.m02; dst[9] = m.m12; dst[10] = m.m22; dst[11] = m.m32;
        dst[12] = m.m03; dst[13] = m.m13; dst[14] = m.m23; dst[15] = m.m33;
    }
}
