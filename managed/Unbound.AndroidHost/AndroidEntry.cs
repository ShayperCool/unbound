using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.AndroidHost;

internal sealed class AndroidBootConfig
{
    public string DataDir { get; set; } = "";
    public string PersistentDataDir { get; set; } = "";
    public string ManagedDir { get; set; } = "";
    public string FacadeDir { get; set; } = "";
    public string ProductName { get; set; } = "UnboundPlayer";
    public string CompanyName { get; set; } = "DefaultCompany";
    public string CloudProjectId { get; set; } = "";
    public string PackageName { get; set; } = "com.unbound.player";
    public string VersionName { get; set; } = "1.0";
    public string UnityVersion { get; set; } = Unbound.Runtime.Compat.Measured6000_0;
    public string GraphicsDevice { get; set; } = "Vulkan";
    public string GraphicsDeviceName { get; set; } = "";
    public string GraphicsDeviceVendor { get; set; } = "";
    public string GraphicsDeviceVersion { get; set; } = "";
    public int GraphicsDeviceVendorId { get; set; }
    public int GraphicsDeviceId { get; set; }
    public int GraphicsDeviceMemoryMb { get; set; }
    public string OperatingSystem { get; set; } = "";
    public string DeviceModel { get; set; } = "";
    public int SystemMemoryMb { get; set; }
    public string SystemLocale { get; set; } = "";
    public int ProcessorFrequencyMHz { get; set; }
    public string FirstScene { get; set; } = "";
    public int ScreenWidth { get; set; } = 1080;
    public int ScreenHeight { get; set; } = 1920;
    public List<AndroidSceneEntry> BuildScenes { get; set; } = new();
    public List<StandaloneAssemblyEntry> Assemblies { get; set; } = new();
    public List<(string Guid, long FileId)> PreloadedAssets { get; set; } = new();
    public List<string> Tags { get; set; } = new();
    public List<string> Layers { get; set; } = new();
    public List<(string Name, int Id, bool Locked)> SortingLayers { get; set; } = new();
    public float FixedDeltaTime { get; set; } = 0.02f;
    public float MaximumDeltaTime { get; set; } = 0.33333334f;
    public float TimeScale { get; set; } = 1f;
    public int ColorSpace { get; set; }
    public int TransparencySortMode { get; set; }
    public float[] TransparencySortAxis { get; set; } = new[] { 0f, 0f, 1f };
    public bool[] TierUseHdr { get; set; } = new[] { false, false, false };
    public List<string> ShaderDefines { get; set; } = new();
    public Dictionary<string, Dictionary<long, (int Class, string Name, string Path)>> Builtins { get; set; } = new();
    public List<string> Features { get; set; } = new();
    public bool HasFeatures { get; set; }
    public List<Input.InputAxis> InputAxes { get; set; } = new();
    public Dictionary<string, string> ShaderGuids { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    public Dictionary<string, string> ShaderHeaders { get; set; } = new(StringComparer.Ordinal);
    public bool HasRuntimeInitializerManifest { get; set; }
    public List<(string AssemblyName, string TypeFullName, string MethodName)> RuntimeInitializers { get; set; } = new();
    public List<string> FacadeNames { get; set; } = new();
    public int ActiveInputHandler { get; set; }
    public List<StandaloneAssetEntry> AssetIndex { get; set; } = new();
}

internal sealed class AndroidStartPlayerConfig
{
    public string GraphicsDevice { get; set; } = "Vulkan";
    public string GraphicsDeviceName { get; set; } = "";
    public string GraphicsDeviceVendor { get; set; } = "";
    public string GraphicsDeviceVersion { get; set; } = "";
    public int GraphicsDeviceVendorId { get; set; }
    public int GraphicsDeviceId { get; set; }
    public int GraphicsDeviceMemoryMb { get; set; }
    public int ScreenWidth { get; set; } = 1080;
    public int ScreenHeight { get; set; } = 1920;
}

internal sealed class AndroidSceneEntry
{
    public string Path { get; set; } = "";
    public string PackPath { get; set; } = "";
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

/// <summary>
/// Native entry points invoked by <c>libunbound.so</c> via <c>coreclr_create_delegate</c>.
/// Boots Unbound's managed <c>UnityEngine</c> runtime on Android, enables the live JNI bridge,
/// real-time AAudio backend, texture/image/font importers, touch forwarding, and wires the
/// unified <c>CommandStream</c> rendering bridge into shared <c>unbound-render</c>.
/// </summary>
public static unsafe class AndroidEntry
{
    const string Lib = "unbound";

    static readonly byte[] s_KeyBitmap = new byte[64];
    static readonly AndroidKeyEvent[] s_RawKeyScratch = new AndroidKeyEvent[32];
    static readonly KeyEvent[] s_FrameKeyEventScratch = new KeyEvent[32];
    static bool s_HasFocus = true;
    static bool s_IsPaused;
    static readonly MobileTouchTracker s_TouchTracker = new();
    static readonly Touch[] s_TouchOutScratch = new Touch[MobileTouchTracker.MaxTouches];
    static readonly AndroidTouchEvent[] s_RawTouchScratch = new AndroidTouchEvent[32];
    // Cached in Unity bottom-left screen pixels so orientation/size changes never apply a stale height.
    static Vector2 s_LastPointerPos;
    static bool s_HasPointerPos;
    static ulong s_LastDisplayMetricsVersion = ulong.MaxValue;
    static int s_LastDisplayMetricsWidth;
    static int s_LastDisplayMetricsHeight;
    static int s_LastTargetFrameRate = int.MinValue;
    static int s_LastBackButtonLeavesApp = -1;
    static bool s_Prepared;
    static bool s_Initialized;
    static bool s_LazyBclHooked;
    static bool s_SceneLoadedHooked;
    internal static bool s_PendingPostFirstFrameCleanup;
    internal static bool s_PendingPostSceneLoadCleanup;
    internal static bool s_PendingAdditiveSceneLoadCleanup;

    // Periodic low-overhead mobile maintenance state (zero per-frame allocations).
    internal const int PeriodicMaintenanceFrameInterval = 600;
    internal const double PeriodicMaintenanceMinSeconds = 10.0;
    internal const double PeriodicFullPurgeCooldownSeconds = 20.0;
    internal const double AdditivePurgeCooldownSeconds = 5.0;
    internal const long PeriodicRssGrowthTriggerBytes = 32L * 1024 * 1024;
    internal const long PeriodicManagedGrowthTriggerBytes = 32L * 1024 * 1024;

    internal static int s_FramesSinceMaintenance;
    internal static long s_LastMaintenanceTicks = long.MinValue;
    internal static long s_LastPurgeTicks = long.MinValue;
    internal static long s_LastPurgeRssBytes;
    internal static long s_LastPurgeManagedBytes;
    internal static Action<string>? OnMaintenanceLogForTest;

    internal enum PeriodicMaintenanceOutcome
    {
        Skipped = 0,
        HousekeepingOnly = 1,
        NativePurgeOnly = 2,
        FullGcAndNativePurge = 3,
    }
    static readonly object s_LazyBclLock = new();
    static AndroidBootConfig? s_PreparedConfig;
    static int s_PreparedAssemblyCount;
    static string s_PrepareTimingSummary = "";

    // ---- Native callbacks exported by libunbound.so ----

    [DllImport(Lib, EntryPoint = "unbound_android_register_host_callbacks", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeRegisterHostCallbacks(
        delegate* unmanaged<IntPtr, int, int> prepareFn,
        delegate* unmanaged<IntPtr, int, int> startFn,
        delegate* unmanaged<float, int, int, int> tickFn,
        delegate* unmanaged<IntPtr, IntPtr, IntPtr, void> deliverFn,
        delegate* unmanaged<void> shutdownFn);

    [DllImport(Lib, EntryPoint = "unbound_android_log", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeLog(int level, byte* text, int length);

    [DllImport(Lib, EntryPoint = "unbound_android_free_buffer", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeFreeBuffer(NativeBuffer buffer);

    [DllImport(Lib, EntryPoint = "unbound_android_call", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeCall(byte* method, int methodLen, byte* req, int reqLen, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_call_binary", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeCallBinary(
        byte* method, int methodLen,
        byte* req, int reqLen,
        byte* blob, long blobLen,
        NativeBuffer* outJson, NativeBuffer* outBlob);

    [DllImport(Lib, EntryPoint = "unbound_android_texture_decode_blocks", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeTextureDecodeBlocks(
        int format, uint width, uint height, uint flags,
        byte* blocks, long blocksLen, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_decode_block_texel", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeDecodeBlockTexel(int format, byte* block, uint index, float* output);

    [DllImport(Lib, EntryPoint = "unbound_android_image_encode", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeImageEncode(int encoding, int quality, byte* pixels, int width, int height, int isFloat, NativeBuffer* outBuf);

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

    [DllImport(Lib, EntryPoint = "unbound_android_ensure_managed_dll", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeEnsureManagedDll(byte* name, int length, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_read_facade_dll", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeReadFacadeDll(byte* name, int length, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_read_game_dll", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeReadGameDll(byte* name, int length, NativeBuffer* outBuf);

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

    [DllImport(Lib, EntryPoint = "unbound_android_internet_reachability", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeGetInternetReachability();

    [DllImport(Lib, EntryPoint = "unbound_android_register_lifecycle_callback", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeRegisterLifecycleCallback(delegate* unmanaged<int, int, IntPtr, void> cb);

    [DllImport(Lib, EntryPoint = "unbound_android_display_metrics_version", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeDisplayMetricsVersion();

    [DllImport(Lib, EntryPoint = "unbound_android_get_display_metrics", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeGetDisplayMetrics(int screenWidth, int screenHeight, AndroidDisplayMetrics* outMetrics);

    [DllImport(Lib, EntryPoint = "unbound_android_set_target_frame_rate", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetTargetFrameRate(int fps);

    [DllImport(Lib, EntryPoint = "unbound_android_set_presentation_pacing", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetPresentationPacing(int vsyncCount, int targetFrameRate);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_commands", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitCommands(byte* bytes, long length);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_commands_ex", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitCommandsEx(byte* bytes, long length, int endFrames, uint flags);

    [DllImport(Lib, EntryPoint = "unbound_android_upload_mesh", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeUploadMesh(ulong handle, MeshPacket* mesh);

    [DllImport(Lib, EntryPoint = "unbound_android_release_mesh", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeReleaseMesh(ulong handle);

    [DllImport(Lib, EntryPoint = "unbound_android_gpu_shader_caps", CallingConvention = CallingConvention.Cdecl)]
    static extern uint NativeGpuShaderCaps();

    [DllImport(Lib, EntryPoint = "unbound_android_native_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeTexture(ulong texture, int depth);

    [DllImport(Lib, EntryPoint = "unbound_android_external_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeExternalTexture(ulong texture, ulong native, ExternalTextureInfo* info, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_update_material", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeUpdateMaterial(ulong handle, MaterialPacket* material);

    [DllImport(Lib, EntryPoint = "unbound_android_release_material", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeReleaseMaterial(ulong handle);

    [DllImport(Lib, EntryPoint = "unbound_android_read_pixels", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeReadPixels(ulong texture, int x, int y, int width, int height, int isFloat, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_read_texture", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeReadTexture(ulong texture, int mip, int layer, int x, int y, int width, int height, int flags, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_read_buffer", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeReadBuffer(ulong buffer, long offset, long size, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_read_buffer_async", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeReadBufferAsync(ulong buffer, long offset, long size);

    [DllImport(Lib, EntryPoint = "unbound_android_read_texture_async", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeReadTextureAsync(ulong texture, int mip, int layer, int x, int y, int width, int height, int flags);

    [DllImport(Lib, EntryPoint = "unbound_android_poll_async_readbacks", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativePollAsyncReadbacks();

    [DllImport(Lib, EntryPoint = "unbound_android_try_take_async_readback", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeTryTakeAsyncReadback(ulong id, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_wait_async_readback", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeWaitAsyncReadback(ulong id, NativeBuffer* outBuf);

    [DllImport(Lib, EntryPoint = "unbound_android_cancel_async_readback", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeCancelAsyncReadback(ulong id);

    [DllImport(Lib, EntryPoint = "unbound_android_gpu_submitted_frame_id", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeGpuSubmittedFrameId();

    [DllImport(Lib, EntryPoint = "unbound_android_gpu_frame_time_ns", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeGpuFrameTimeNs(ulong gpuFrameId);

    [DllImport(Lib, EntryPoint = "unbound_android_graphics_fence_completed", CallingConvention = CallingConvention.Cdecl)]
    static extern ulong NativeGraphicsFenceCompleted();

    [DllImport(Lib, EntryPoint = "unbound_android_build_and_upload_particle_meshes_batch", CallingConvention = CallingConvention.Cdecl)]
    static extern uint NativeBuildAndUploadParticleMeshesBatch(void* request);

    [DllImport(Lib, EntryPoint = "unbound_android_build_and_upload_sprite_batch", CallingConvention = CallingConvention.Cdecl)]
    static extern uint NativeBuildAndUploadSpriteBatch(void* items, uint itemCount, void* outChunks, uint maxChunks);

    [DllImport(Lib, EntryPoint = "unbound_android_sprite_batch_end_frame", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSpriteBatchEndFrame(int releaseAll);

    // ---- UnmanagedCallersOnly trampolines for NativeApi ----

    [UnmanagedCallersOnly]
    static void LogTrampoline(int level, byte* text, int length) => NativeLog(level, text, length);

    [UnmanagedCallersOnly]
    static void FreeBufferTrampoline(NativeBuffer buf) => NativeFreeBuffer(buf);

    [UnmanagedCallersOnly]
    static int CallTrampoline(byte* method, int methodLen, byte* req, int reqLen, NativeBuffer* outBuf) =>
        NativeCall(method, methodLen, req, reqLen, outBuf);

    [UnmanagedCallersOnly]
    static int CallBinaryTrampoline(
        byte* method, int methodLen,
        byte* req, int reqLen,
        byte* blob, long blobLen,
        NativeBuffer* outJson, NativeBuffer* outBlob) =>
        NativeCallBinary(method, methodLen, req, reqLen, blob, blobLen, outJson, outBlob);

    [UnmanagedCallersOnly]
    static int TextureDecodeBlocksTrampoline(
        int format, uint width, uint height, uint flags,
        byte* blocks, long blocksLen, NativeBuffer* outBuf) =>
        NativeTextureDecodeBlocks(format, width, height, flags, blocks, blocksLen, outBuf);

    [UnmanagedCallersOnly]
    static int DecodeBlockTexelTrampoline(int format, byte* block, uint index, float* output) =>
        NativeDecodeBlockTexel(format, block, index, output);

    [UnmanagedCallersOnly]
    static int ImageEncodeTrampoline(int encoding, int quality, byte* pixels, int width, int height, int isFloat, NativeBuffer* outBuf) =>
        NativeImageEncode(encoding, quality, pixels, width, height, isFloat, outBuf);

    [UnmanagedCallersOnly]
    static int LoadDocumentsTrampoline(byte* path, int length, NativeBuffer* outBuf) =>
        NativeLoadDocuments(path, length, outBuf);

    [UnmanagedCallersOnly]
    static void SubmitCommandsTrampoline(byte* data, long length) =>
        NativeSubmitCommands(data, length);

    [UnmanagedCallersOnly]
    static void SubmitCommandsExTrampoline(byte* data, long length, int endFrames, uint flags) =>
        NativeSubmitCommandsEx(data, length, endFrames, flags);

    [UnmanagedCallersOnly]
    static void UploadMeshTrampoline(ulong handle, MeshPacket* mesh) =>
        NativeUploadMesh(handle, mesh);

    [UnmanagedCallersOnly]
    static void ReleaseMeshTrampoline(ulong handle) =>
        NativeReleaseMesh(handle);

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
    static void UpdateMaterialTrampoline(ulong handle, MaterialPacket* material) =>
        NativeUpdateMaterial(handle, material);

    [UnmanagedCallersOnly]
    static void ReleaseMaterialTrampoline(ulong handle) =>
        NativeReleaseMaterial(handle);

    [UnmanagedCallersOnly]
    static int ReadPixelsTrampoline(ulong texture, int x, int y, int width, int height, int isFloat, NativeBuffer* outBuf) =>
        NativeReadPixels(texture, x, y, width, height, isFloat, outBuf);

    [UnmanagedCallersOnly]
    static int ReadTextureTrampoline(ulong texture, int mip, int layer, int x, int y, int width, int height, int flags, NativeBuffer* outBuf) =>
        NativeReadTexture(texture, mip, layer, x, y, width, height, flags, outBuf);

    [UnmanagedCallersOnly]
    static int ReadBufferTrampoline(ulong buffer, long offset, long size, NativeBuffer* outBuf) =>
        NativeReadBuffer(buffer, offset, size, outBuf);

    [UnmanagedCallersOnly]
    static ulong ReadBufferAsyncTrampoline(ulong buffer, long offset, long size) =>
        NativeReadBufferAsync(buffer, offset, size);

    [UnmanagedCallersOnly]
    static ulong ReadTextureAsyncTrampoline(ulong texture, int mip, int layer, int x, int y, int width, int height, int flags) =>
        NativeReadTextureAsync(texture, mip, layer, x, y, width, height, flags);

    [UnmanagedCallersOnly]
    static void PollAsyncReadbacksTrampoline() => NativePollAsyncReadbacks();

    [UnmanagedCallersOnly]
    static int TryTakeAsyncReadbackTrampoline(ulong id, NativeBuffer* outBuf) =>
        NativeTryTakeAsyncReadback(id, outBuf);

    [UnmanagedCallersOnly]
    static int WaitAsyncReadbackTrampoline(ulong id, NativeBuffer* outBuf) =>
        NativeWaitAsyncReadback(id, outBuf);

    [UnmanagedCallersOnly]
    static void CancelAsyncReadbackTrampoline(ulong id) =>
        NativeCancelAsyncReadback(id);

    [UnmanagedCallersOnly]
    static ulong GpuSubmittedFrameIdTrampoline() => NativeGpuSubmittedFrameId();

    [UnmanagedCallersOnly]
    static ulong GpuFrameTimeNsTrampoline(ulong gpuFrameId) => NativeGpuFrameTimeNs(gpuFrameId);

    [UnmanagedCallersOnly]
    static ulong GraphicsFenceCompletedTrampoline() => NativeGraphicsFenceCompleted();

    [UnmanagedCallersOnly]
    static uint BuildAndUploadParticleMeshesBatchTrampoline(void* request) =>
        NativeBuildAndUploadParticleMeshesBatch(request);

    [UnmanagedCallersOnly]
    static uint BuildAndUploadSpriteBatchTrampoline(void* items, uint itemCount, void* outChunks, uint maxChunks) =>
        NativeBuildAndUploadSpriteBatch(items, itemCount, outChunks, maxChunks);

    [UnmanagedCallersOnly]
    static void SpriteBatchEndFrameTrampoline(int releaseAll) =>
        NativeSpriteBatchEndFrame(releaseAll);

    [UnmanagedCallersOnly]
    static void PresentationSetPacingTrampoline(int vsyncCount, int targetFrameRate) =>
        NativeSetPresentationPacing(vsyncCount, targetFrameRate);

    [UnmanagedCallersOnly]
    static uint GpuShaderCapsTrampoline() => NativeGpuShaderCaps();

    [UnmanagedCallersOnly]
    static ulong NativeTextureTrampoline(ulong texture, int depth) => NativeTexture(texture, depth);

    [UnmanagedCallersOnly]
    static int ExternalTextureTrampoline(ulong texture, ulong native, ExternalTextureInfo* info, NativeBuffer* outBuf) =>
        NativeExternalTexture(texture, native, info, outBuf);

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
        EnsureLazyBclResolverInstalled();
        NativeRegisterHostCallbacks(&PrepareDomain, &StartPlayer, &Tick, &DeliverMessage, &Shutdown);
        return 0;
    }

    [System.Diagnostics.CodeAnalysis.DynamicDependency(nameof(RegisterCallbacks), typeof(AndroidEntry))]
    public static int Main(string[] args)
    {
        EnsureLazyBclResolverInstalled();
        NativeRegisterHostCallbacks(&PrepareDomain, &StartPlayer, &Tick, &DeliverMessage, &Shutdown);
        return 0;
    }

    /// <summary>
    /// Phase 1 of Android boot (may run on a background pre-boot thread overlapping with GPU
    /// initialization): binds native trampolines, decodes binary `UBC1` boot config, seeds
    /// ProjectSettings/builtins/shaders, loads game assemblies into `GameDomain`, and seeds
    /// pre-baked `[RuntimeInitializeOnLoadMethod]` candidates without executing user code or JNI.
    /// </summary>
    [UnmanagedCallersOnly]
    public static int PrepareDomain(IntPtr configPtr, int configLen)
    {
        try
        {
            if (s_Prepared) return 0;
            EnsureLazyBclResolverInstalled();

            StandaloneHostRuntime.InstallUnhandledExceptionLogging("Unbound.AndroidHost", LogError);

            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion,
                Log = &LogTrampoline,
                Call = &CallTrampoline,
                CallBinary = &CallBinaryTrampoline,
                TextureDecodeBlocks = &TextureDecodeBlocksTrampoline,
                DecodeBlockTexel = &DecodeBlockTexelTrampoline,
                FreeBuffer = &FreeBufferTrampoline,
                LoadDocuments = &LoadDocumentsTrampoline,
                SubmitCommands = &SubmitCommandsTrampoline,
                SubmitCommandsEx = &SubmitCommandsExTrampoline,
                UploadMesh = &UploadMeshTrampoline,
                ReleaseMesh = &ReleaseMeshTrampoline,
                UploadTexture = &UploadTextureTrampoline,
                ImportTexture = &ImportTextureTrampoline,
                ReleaseTexture = &ReleaseTextureTrampoline,
                UpdateMaterial = &UpdateMaterialTrampoline,
                ReleaseMaterial = &ReleaseMaterialTrampoline,
                ReadPixels = &ReadPixelsTrampoline,
                ReadTexture = &ReadTextureTrampoline,
                ReadBuffer = &ReadBufferTrampoline,
                ReadBufferAsync = &ReadBufferAsyncTrampoline,
                ReadTextureAsync = &ReadTextureAsyncTrampoline,
                PollAsyncReadbacks = &PollAsyncReadbacksTrampoline,
                TryTakeAsyncReadback = &TryTakeAsyncReadbackTrampoline,
                WaitAsyncReadback = &WaitAsyncReadbackTrampoline,
                CancelAsyncReadback = &CancelAsyncReadbackTrampoline,
                GpuSubmittedFrameId = &GpuSubmittedFrameIdTrampoline,
                GpuFrameTimeNs = &GpuFrameTimeNsTrampoline,
                GraphicsFenceCompleted = &GraphicsFenceCompletedTrampoline,
                BuildAndUploadParticleMeshesBatch = &BuildAndUploadParticleMeshesBatchTrampoline,
                BuildAndUploadSpriteBatch = &BuildAndUploadSpriteBatchTrampoline,
                SpriteBatchEndFrame = &SpriteBatchEndFrameTrampoline,
                GpuShaderCaps = &GpuShaderCapsTrampoline,
                NativeTexture = &NativeTextureTrampoline,
                ExternalTexture = &ExternalTextureTrampoline,
                ImageDecode = &ImageDecodeTrampoline,
                ImageEncode = &ImageEncodeTrampoline,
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
                PresentationSetPacing = &PresentationSetPacingTrampoline,
            };
            Native.Initialize(&api);

            var swTotal = System.Diagnostics.Stopwatch.StartNew();
            if (configPtr == IntPtr.Zero || configLen < 4)
            {
                LogError("Unbound.AndroidHost: missing UBC1 binary boot config buffer");
                return 1;
            }
            var span = new ReadOnlySpan<byte>((byte*)configPtr, configLen);
            if (span[0] != (byte)'U' || span[1] != (byte)'B' || span[2] != (byte)'C' || span[3] != (byte)'1')
            {
                LogError("Unbound.AndroidHost: expected UBC1 binary boot config magic");
                return 1;
            }
            AndroidBootConfig cfg = ParseBootConfigBinary(span);
            long msParse = swTotal.ElapsedMilliseconds;

            ProjectInfo.IsAndroidPlayer = true;
            ProjectInfo.UnityVersion = string.IsNullOrEmpty(cfg.UnityVersion) ? Compat.Measured6000_0 : cfg.UnityVersion;
            ApplyProjectIdentity(cfg);
            ProjectInfo.ProjectPath = cfg.DataDir;
            ProjectInfo.ProjectRootPath = cfg.DataDir;
            ProjectInfo.UnboundDirectoryPath = cfg.DataDir;
            ProjectInfo.AssetsPath = Path.Combine(cfg.DataDir, "assets", "Assets");
            string persistentPath = ResolvePersistentDataPath(cfg);
            try
            {
                Directory.CreateDirectory(persistentPath);
            }
            catch (Exception ex)
            {
                string fallback = Path.Combine(cfg.DataDir, "persistent");
                LogError($"Unbound.AndroidHost: failed to create persistentDataPath '{persistentPath}' ({ex.Message}); falling back to '{fallback}'");
                persistentPath = fallback;
                Directory.CreateDirectory(persistentPath);
            }
            ProjectInfo.PersistentDataPath = persistentPath;
            ProjectInfo.TemporaryCachePathOverride = Path.Combine(cfg.DataDir, "cache");
            ProjectInfo.ReadOnly = true;
            ProjectInfo.Features.Clear();
            if (cfg.HasFeatures)
            {
                foreach (var feature in cfg.Features)
                {
                    if (!string.IsNullOrEmpty(feature))
                        ProjectInfo.Features.Add(feature);
                }
            }
            else
            {
                ProjectInfo.Features.Add("ImplicitUguiReferences");
            }
            Directory.CreateDirectory(ProjectInfo.TemporaryCachePathOverride);
            if (Directory.Exists(cfg.DataDir)) Directory.SetCurrentDirectory(cfg.DataDir);

            ApplyAndroidDeviceIdentity(cfg);
            // Match the Vulkan conventions baked into Android's precompiled `shaders.ushader`
            // bundle (reversed-Z and top-down wgpu NDC) on both Vulkan and GLES3 backends.
            GraphicsDeviceProfile.Select("Vulkan", "Direct");

            // Apply packed ProjectSettings (tags, layers, sorting layers, time, color space, sort mode).
            StandaloneHostRuntime.ApplyTagsAndLayers(cfg.Tags, cfg.Layers, null, cfg.SortingLayers);
            StandaloneHostRuntime.ApplyTimeSettings(
                cfg.FixedDeltaTime,
                fixedDeltaTimeTicks: false,
                cfg.MaximumDeltaTime,
                maximumParticleDeltaTime: null,
                cfg.TimeScale);
            StandaloneHostRuntime.ApplyColorSpaceAndGraphicsSettings(
                cfg.ColorSpace,
                cfg.TransparencySortMode,
                cfg.TransparencySortAxis,
                cfg.TierUseHdr,
                defaultTierHdrWhenMissing: true,
                cfg.ShaderDefines);

            StandaloneHostRuntime.ApplyInputHandling(cfg.ActiveInputHandler);
            ConfigureInputAxes(cfg);
            SeedBuiltinResources(cfg.Builtins);
            PackedShaderRegistry.RegisterImporters(
                cfg.ShaderGuids,
                cfg.ShaderHeaders,
                allowComputeFileFallback: true);
            StandaloneHostRuntime.SeedAssetIndexAndResources(
                cfg.DataDir,
                cfg.AssetIndex,
                lazyDiskExtraction: true);
            long msBuiltins = swTotal.ElapsedMilliseconds;

            ProjectInfo.BuildScenes.Clear();
            foreach (var s in cfg.BuildScenes)
                ProjectInfo.BuildScenes.Add((s.Path, ""));

            StandaloneHostRuntime.SeedPreloadedAssetRefs(cfg.PreloadedAssets);

            var (gameAssemblies, executionOrders) = StandaloneHostRuntime.BuildGameAssemblies(
                cfg.Assemblies,
                assembliesDir: null,
                includePdbs: false,
                requireOnDisk: false);

            GameDomain.SetExecutionOrders(executionOrders);

            string? facadeDir = !string.IsNullOrEmpty(cfg.FacadeDir) && Directory.Exists(cfg.FacadeDir)
                ? cfg.FacadeDir
                : null;
            Unbound.MonoTypeNames.FacadeDir = facadeDir;
            if (cfg.FacadeNames.Count > 0)
            {
                GameDomain.ConfigureAndroidFacadeLoader(cfg.FacadeNames, ReadFacadeDllBytes);
                Unbound.MonoTypeNames.ConfigureAndroidFacadeLoader(cfg.FacadeNames, ReadFacadeDllBytes);
            }
            GameDomain.ConfigureAndroidGameAssemblyLoader(ReadGameDllBytes);
            GameDomain.Load(gameAssemblies, facadeDir, collectible: false);
            InstallNativePluginResolvers();
            long msDomain = swTotal.ElapsedMilliseconds;

            if (cfg.HasRuntimeInitializerManifest)
                RuntimeInitializers.SeedFromPrebakedManifest(cfg.RuntimeInitializers);
            long msInitsSeed = swTotal.ElapsedMilliseconds;

            s_PreparedConfig = cfg;
            s_PreparedAssemblyCount = gameAssemblies.Count;
            s_PrepareTimingSummary = $"parse={msParse}ms builtins={msBuiltins - msParse}ms domain={msDomain - msBuiltins}ms initsSeed={msInitsSeed - msDomain}ms prepTotal={msInitsSeed}ms";
            s_Prepared = true;
            LogInfo($"Unbound.AndroidHost: domain prepared ({s_PrepareTimingSummary}, prebakedInits={(cfg.HasRuntimeInitializerManifest ? cfg.RuntimeInitializers.Count : -1)})");
            return 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: PrepareDomain failed: {e}");
            return 1;
        }
    }

    /// <summary>
    /// Phase 2 of Android boot (always invoked on the `android_main` thread after GPU surface,
    /// shader bundle, native plugins, and audio device are ready): binds GPU/display metrics and
    /// JNI callbacks, loads SRP pipeline assets, and executes `PlayerLoopDriver.Boot`.
    /// </summary>
    [UnmanagedCallersOnly]
    public static int StartPlayer(IntPtr startPtr, int startLen)
    {
        try
        {
            if (s_Initialized) return 0;
            var cfg = s_PreparedConfig;
            if (!s_Prepared || cfg == null)
            {
                LogError("Unbound.AndroidHost: StartPlayer invoked before PrepareDomain succeeded");
                return 1;
            }

            var swStart = System.Diagnostics.Stopwatch.StartNew();
            if (startPtr != IntPtr.Zero && startLen >= 8)
            {
                var startCfg = ParseStartPlayerConfigBinary(new ReadOnlySpan<byte>((byte*)startPtr, startLen));
                // Keep `GraphicsDeviceProfile.Current` pinned to Vulkan (selected in PrepareDomain)
                // so managed projection, `_ZBufferParams`, and `unity_WorldToShadow` stay aligned
                // with native reversed-Z conventions and precompiled `shaders.ushader` on both
                // Vulkan and GLES3 backends; `cfg.GraphicsDevice` records the native backend label.
                cfg.GraphicsDevice = startCfg.GraphicsDevice;
                cfg.GraphicsDeviceName = startCfg.GraphicsDeviceName;
                cfg.GraphicsDeviceVendor = startCfg.GraphicsDeviceVendor;
                cfg.GraphicsDeviceVersion = startCfg.GraphicsDeviceVersion;
                cfg.GraphicsDeviceVendorId = startCfg.GraphicsDeviceVendorId;
                cfg.GraphicsDeviceId = startCfg.GraphicsDeviceId;
                cfg.GraphicsDeviceMemoryMb = startCfg.GraphicsDeviceMemoryMb;
                cfg.ScreenWidth = startCfg.ScreenWidth;
                cfg.ScreenHeight = startCfg.ScreenHeight;
            }

            ConfigureAndroidGpuIdentity(cfg);
            AndroidBridge.EnsureInitialized();
            Handheld.VibrateOverride = () => NativeVibrate();
            s_CachedReachabilityTicks = long.MinValue;
            Application.InternetReachabilityProvider = QueryAndroidInternetReachability;
            s_LastTargetFrameRate = int.MinValue;
            Application.TargetFrameRateChanged = SyncTargetFrameRate;
            SyncTargetFrameRate(Application.targetFrameRate);
            NativeRegisterLifecycleCallback(&OnLifecycle);

            int initW = Math.Max(cfg.ScreenWidth, 1);
            int initH = Math.Max(cfg.ScreenHeight, 1);
            Screen.SetInitialSize(initW, initH);
            SyncDisplayMetrics(initW, initH, force: true);
            long msGpuJni = swStart.ElapsedMilliseconds;

            string productName = cfg.ProductName;
            string firstScene = cfg.FirstScene;
            // Release parsed boot configuration before loading the initial scene so boot tables
            // (assemblies, builtins, shaders, preloaded asset lists) are eligible for collection
            // during and immediately after boot.
            s_PreparedConfig = null;
            cfg = null;

            GraphicsSettings.LoadProjectRenderPipelinesFromSettings();
            long msPipelines = swStart.ElapsedMilliseconds;
            EditorSession.IsPlaying = false;
            if (!s_SceneLoadedHooked)
            {
                UnityEngine.SceneManagement.SceneManager.sceneLoaded += OnSceneLoaded;
                s_SceneLoadedHooked = true;
            }
            PlayerLoopDriver.ResetPacingSyncCache();
            PlayerLoopDriver.Boot(firstScene);
            long msBoot = swStart.ElapsedMilliseconds;
            SyncTargetFrameRate(Application.targetFrameRate);

            if (!PlayerLoopDriver.QuitRequested)
            {
                // Defer post-boot cleanup until after Frame 1 renders so cold boot avoids a
                // duplicate synchronous blocking Gen2 GC + native cache wipe on the critical path
                // to the first frame.
                s_PendingPostFirstFrameCleanup = true;
            }
            ResetPeriodicMaintenanceState(System.Diagnostics.Stopwatch.GetTimestamp());

            s_Initialized = true;
            LogInfo($"Unbound.AndroidHost: boot stages {s_PrepareTimingSummary} gpuJni={msGpuJni}ms pipelines={msPipelines - msGpuJni}ms playerLoopBoot={msBoot - msPipelines}ms startTotal={msBoot}ms");
            int activeQuality = QualitySettings.GetQualityLevel();
            string activeQualityName = activeQuality >= 0 && activeQuality < QualitySettings.names.Length
                ? QualitySettings.names[activeQuality]
                : "";
            LogInfo($"Unbound.AndroidHost: initialized ({productName}, assemblies={s_PreparedAssemblyCount}, sortingLayers={SortingLayer.s_Layers.Count}, quality={activeQuality}({activeQualityName}), shadows={QualitySettings.shadows}, ram={SystemInfo.systemMemorySize}MB, audio={Native.HasAudio}, physx={PhysicsWorld.IsNativeAvailable()}, scene='{firstScene}', gpu='{SystemInfo.graphicsDeviceName}', jni={AndroidBridge.IsActive})");
            return 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: StartPlayer failed: {e}");
            return 1;
        }
    }

    internal static double NormalizeFrameDeltaTime(float deltaTime) =>
        deltaTime > 0f && float.IsFinite(deltaTime) ? deltaTime : 1.0 / 60.0;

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
            // Pass real wall-clock delta through unclamped; Time.BeginFrame clamps only the
            // scaled game clock (Time.deltaTime) to Time.maximumDeltaTime while keeping
            // Time.unscaledDeltaTime equal to real elapsed frame time, matching Unity 6000.0.71f1.
            double dt = NormalizeFrameDeltaTime(deltaTime);

            PollAndApplyTouches(w, h, (float)dt, out float mouseX, out float mouseY, out uint mouseButtons, out int pointerKnown);
            int keyEventCount = PollKeyEvents();
            int backLeaves = Input.backButtonLeavesApp ? 1 : 0;
            if (backLeaves != s_LastBackButtonLeavesApp)
            {
                s_LastBackButtonLeavesApp = backLeaves;
                NativeSetBackButtonLeavesApp(backLeaves);
            }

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
                    // Android's native loop owns swapchain vsync and targetFrameRate sleep after
                    // presentation; enabling desktop PlayerLoopDriver.Pace() here slept BEFORE
                    // present_frame() and halved Android Emulator throughput (~30 FPS instead of 60).
                    Paced = 0,
                    DisplayVersion = s_LastDisplayMetricsVersion,
                };
                PlayerLoopDriver.Tick(&input);
            }

            RunPendingPostLoadCleanup();
            MaybeRunPeriodicMaintenance();

            SyncTargetFrameRate(Application.targetFrameRate);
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
        if (!force
            && screenWidth == s_LastDisplayMetricsWidth
            && screenHeight == s_LastDisplayMetricsHeight
            && NativeDisplayMetricsVersion() == s_LastDisplayMetricsVersion)
        {
            return;
        }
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
        Screen.UpdateDisplayVersion(metrics.Version);
    }

    static void ConfigureAndroidGpuIdentity(AndroidBootConfig cfg)
    {
        if (!string.IsNullOrEmpty(cfg.GraphicsDeviceName))
        {
            MachineIdentity.SetAndroidGpu(
                cfg.GraphicsDeviceName,
                cfg.GraphicsDeviceVendor,
                cfg.GraphicsDeviceVersion,
                cfg.GraphicsDeviceVendorId,
                cfg.GraphicsDeviceId,
                cfg.GraphicsDeviceMemoryMb);
            return;
        }
        if (StandaloneHostRuntime.TryQueryGpuIdentity("Unknown", "Vulkan", 1024, out var gpu))
        {
            MachineIdentity.SetAndroidGpu(
                gpu.Name,
                gpu.Vendor,
                gpu.Version,
                gpu.VendorId,
                gpu.DeviceId,
                gpu.MemoryMb);
        }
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
            s_LastPointerPos = primary.position;
            s_HasPointerPos = true;
        }

        if (Input.simulateMouseWithTouches && s_HasPointerPos)
        {
            mouseX = Math.Clamp(s_LastPointerPos.x, 0f, screenWidth);
            mouseY = screenHeight - Math.Clamp(s_LastPointerPos.y, 0f, screenHeight);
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
                    StandaloneHostRuntime.HandleLowMemoryPressure(invokeLowMemoryCallback: true);
                    break;
                case 4: // onNewIntent deep link
                    string uri = payloadPtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(payloadPtr) ?? "";
                    if (!string.IsNullOrEmpty(uri))
                        Application.Internal_DeepLink(uri);
                    break;
                case 5: // onTrimMemory
                    StandaloneHostRuntime.HandleLowMemoryPressure(invokeLowMemoryCallback: false);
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
            StandaloneHostRuntime.DispatchUnitySendMessage(goName, method, msg);
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: DeliverMessage failed: {e}");
        }
    }

    static void SyncTargetFrameRate(int targetFps)
    {
        if (targetFps != s_LastTargetFrameRate)
        {
            s_LastTargetFrameRate = targetFps;
            NativeSetTargetFrameRate(targetFps);
        }
    }

    static long s_CachedReachabilityTicks = long.MinValue;
    static int s_CachedReachability = (int)NetworkReachability.ReachableViaLocalAreaNetwork;

    static NetworkReachability QueryAndroidInternetReachability()
    {
        long now = Environment.TickCount64;
        long cachedTicks = System.Threading.Volatile.Read(ref s_CachedReachabilityTicks);
        if (cachedTicks != long.MinValue && (now - cachedTicks) < 250)
            return (NetworkReachability)System.Threading.Volatile.Read(ref s_CachedReachability);
        try
        {
            int code = NativeGetInternetReachability();
            var reachability = code switch
            {
                0 => NetworkReachability.NotReachable,
                1 => NetworkReachability.ReachableViaCarrierDataNetwork,
                _ => NetworkReachability.ReachableViaLocalAreaNetwork,
            };
            System.Threading.Volatile.Write(ref s_CachedReachability, (int)reachability);
            System.Threading.Volatile.Write(ref s_CachedReachabilityTicks, now);
            return reachability;
        }
        catch
        {
            const int fallback = (int)NetworkReachability.ReachableViaLocalAreaNetwork;
            System.Threading.Volatile.Write(ref s_CachedReachability, fallback);
            System.Threading.Volatile.Write(ref s_CachedReachabilityTicks, now);
            return NetworkReachability.ReachableViaLocalAreaNetwork;
        }
    }

    static void LogMaintenanceInfo(string msg)
    {
        OnMaintenanceLogForTest?.Invoke(msg);
        if (!s_Initialized)
            return;
        try
        {
            LogInfo(msg);
        }
        catch
        {
            // Ignore when running outside the Android native host binary.
        }
    }

    internal static void ResetPeriodicMaintenanceState(long nowTicks)
    {
        s_FramesSinceMaintenance = 0;
        s_LastMaintenanceTicks = nowTicks;
        s_LastPurgeTicks = long.MinValue;
        s_LastPurgeRssBytes = 0;
        s_LastPurgeManagedBytes = 0;
    }

    static bool HasElapsedSeconds(long lastTicks, long nowTicks, double minSeconds)
    {
        if (lastTicks == long.MinValue)
            return true;
        long delta = nowTicks - lastTicks;
        if (delta <= 0)
            return false;
        return (double)delta / System.Diagnostics.Stopwatch.Frequency >= minSeconds;
    }

    internal static bool RunPendingPostLoadCleanup()
    {
        if (!s_PendingPostFirstFrameCleanup
            && !s_PendingPostSceneLoadCleanup
            && !s_PendingAdditiveSceneLoadCleanup)
        {
            return false;
        }
        bool isPostBoot = s_PendingPostFirstFrameCleanup;
        bool isSingleScene = s_PendingPostSceneLoadCleanup;
        bool isAdditive = s_PendingAdditiveSceneLoadCleanup;
        s_PendingPostFirstFrameCleanup = false;
        s_PendingPostSceneLoadCleanup = false;
        s_PendingAdditiveSceneLoadCleanup = false;
        if (PlayerLoopDriver.QuitRequested)
            return false;

        long nowTicks = System.Diagnostics.Stopwatch.GetTimestamp();
        if (isPostBoot || isSingleScene)
        {
            Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
            long rssBefore = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
            long managedBefore = GC.GetTotalMemory(false);
            bool cleaned = StandaloneHostRuntime.RunPostLoadCleanup(
                trimNativeCaches: true,
                mobileThresholds: true,
                isPostBoot: isPostBoot);
            if (cleaned)
            {
                long rssAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
                long gpuAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleTrackedGpuBytes();
                long managedAfter = GC.GetTotalMemory(false);
                s_LastPurgeTicks = nowTicks;
                s_LastPurgeRssBytes = rssAfter;
                s_LastPurgeManagedBytes = managedAfter;
                string kind = isPostBoot ? "post-boot" : "post-load";
                LogMaintenanceInfo(
                    $"Unbound.AndroidHost: {kind} memory cleanup rss={rssBefore >> 20}->{rssAfter >> 20}MB gpu={gpuAfter >> 20}MB managed={managedBefore >> 20}->{managedAfter >> 20}MB");
            }
            return cleaned;
        }

        if (isAdditive)
        {
            Resources.RunLightweightCacheHousekeeping();
            if (Resources.IsMobileUnloadUnderMemoryPressure())
            {
                Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
                long rssBefore = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
                long managedBefore = GC.GetTotalMemory(false);
                bool cleaned = StandaloneHostRuntime.RunPostLoadCleanup(
                    trimNativeCaches: true,
                    mobileThresholds: true,
                    isPostBoot: false);
                if (cleaned)
                {
                    long rssAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
                    long gpuAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleTrackedGpuBytes();
                    long managedAfter = GC.GetTotalMemory(false);
                    s_LastPurgeTicks = nowTicks;
                    s_LastPurgeRssBytes = rssAfter;
                    s_LastPurgeManagedBytes = managedAfter;
                    LogMaintenanceInfo(
                        $"Unbound.AndroidHost: additive-load memory cleanup rss={rssBefore >> 20}->{rssAfter >> 20}MB gpu={gpuAfter >> 20}MB managed={managedBefore >> 20}->{managedAfter >> 20}MB");
                }
                return cleaned;
            }

            if (HasElapsedSeconds(s_LastPurgeTicks, nowTicks, AdditivePurgeCooldownSeconds))
            {
                Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
                long rssBefore = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
                long managedBefore = GC.GetTotalMemory(false);
                BundleFiles.TrimNativeCaches(force: true);
                Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
                long rssAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
                long gpuAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleTrackedGpuBytes();
                long managedAfter = GC.GetTotalMemory(false);
                s_LastPurgeTicks = nowTicks;
                s_LastPurgeRssBytes = rssAfter;
                s_LastPurgeManagedBytes = managedAfter;
                LogMaintenanceInfo(
                    $"Unbound.AndroidHost: additive-load native trim rss={rssBefore >> 20}->{rssAfter >> 20}MB gpu={gpuAfter >> 20}MB managed={managedBefore >> 20}->{managedAfter >> 20}MB");
                return true;
            }
        }

        return false;
    }

    /// <summary>Zero-allocation per-frame gate for periodic mobile memory maintenance.
    /// Runs at most once every <see cref="PeriodicMaintenanceFrameInterval"/> frames AND at least
    /// <see cref="PeriodicMaintenanceMinSeconds"/> seconds of wall time.</summary>
    static void MaybeRunPeriodicMaintenance()
    {
        if (++s_FramesSinceMaintenance < PeriodicMaintenanceFrameInterval)
            return;
        long nowTicks = System.Diagnostics.Stopwatch.GetTimestamp();
        if (!HasElapsedSeconds(s_LastMaintenanceTicks, nowTicks, PeriodicMaintenanceMinSeconds))
            return;
        s_FramesSinceMaintenance = 0;
        s_LastMaintenanceTicks = nowTicks;
        RunPeriodicMobileMaintenance(nowTicks);
    }

    internal static PeriodicMaintenanceOutcome RunPeriodicMobileMaintenance(long nowTicks)
    {
        if (PlayerLoopDriver.QuitRequested)
            return PeriodicMaintenanceOutcome.Skipped;

        Resources.RunLightweightCacheHousekeeping(objectRegistryMinRegistrations: 2048);

        if (!HasElapsedSeconds(s_LastPurgeTicks, nowTicks, PeriodicFullPurgeCooldownSeconds))
        {
            StandaloneHostRuntime.TryEvictNativeFontCache();
            return PeriodicMaintenanceOutcome.HousekeepingOnly;
        }

        Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
        long rssBefore = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
        long gpuBefore = Unbound.Runtime.Profiling.ProfilerCore.SampleTrackedGpuBytes();
        long managedBefore = GC.GetTotalMemory(false);
        var gcInfo = GC.GetGCMemoryInfo();
        long totalDeviceMemoryBytes = ProjectInfo.IsAndroidPlayer && MachineIdentity.AndroidSystemMemoryMb > 0
            ? (long)MachineIdentity.AndroidSystemMemoryMb * 1024L * 1024L
            : 0L;

        bool underPressure = Resources.MobileUnloadPressureOverride != null
            ? Resources.MobileUnloadPressureOverride()
            : Resources.IsMobileUnloadUnderMemoryPressure(
                managedBefore,
                Math.Max(gcInfo.HeapSizeBytes, gcInfo.TotalCommittedBytes),
                gcInfo.TotalAvailableMemoryBytes,
                rssBefore,
                totalDeviceMemoryBytes,
                gpuBefore);

        long prevRss = s_LastPurgeRssBytes;
        long prevManaged = s_LastPurgeManagedBytes;
        if (prevRss <= 0) s_LastPurgeRssBytes = rssBefore;
        if (prevManaged <= 0) s_LastPurgeManagedBytes = managedBefore;

        bool rssGrew = prevRss > 0 && (rssBefore - prevRss) >= PeriodicRssGrowthTriggerBytes;
        bool managedGrew = prevManaged > 0 && (managedBefore - prevManaged) >= PeriodicManagedGrowthTriggerBytes;

        if (!underPressure && !rssGrew && !managedGrew)
        {
            StandaloneHostRuntime.TryEvictNativeFontCache();
            return PeriodicMaintenanceOutcome.HousekeepingOnly;
        }

        bool ranGc = false;
        if (underPressure || managedGrew)
        {
            StandaloneHostRuntime.CompactManagedHeap();
            System.Threading.Volatile.Write(ref Resources.s_MobileSingleUnloadSinceGc, 0);
            StandaloneHostRuntime.DrainFinalizedGpuLeasesIfReady();
            ranGc = true;
        }
        else if (Native.IsReady)
        {
            GpuHandleLease.DrainPendingReleases(flushStream: true);
        }

        BundleFiles.TrimNativeCaches(force: true);
        Unbound.Runtime.Profiling.ProfilerCore.InvalidateOsMemoryCache();
        long rssAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleWorkingSetBytes();
        long gpuAfter = Unbound.Runtime.Profiling.ProfilerCore.SampleTrackedGpuBytes();
        long managedAfter = GC.GetTotalMemory(false);
        s_LastPurgeTicks = nowTicks;
        s_LastPurgeRssBytes = rssAfter;
        s_LastPurgeManagedBytes = managedAfter;

        long rssDeltaMb = prevRss > 0 ? (rssBefore - prevRss) >> 20 : 0;
        long managedDeltaMb = prevManaged > 0 ? (managedBefore - prevManaged) >> 20 : 0;
        LogMaintenanceInfo(
            $"Unbound.AndroidHost: periodic memory purge (pressure={underPressure}, rssDelta={rssDeltaMb}MB, managedDelta={managedDeltaMb}MB, gc={ranGc}) rss={rssBefore >> 20}->{rssAfter >> 20}MB gpu={gpuAfter >> 20}MB managed={managedBefore >> 20}->{managedAfter >> 20}MB");

        return ranGc
            ? PeriodicMaintenanceOutcome.FullGcAndNativePurge
            : PeriodicMaintenanceOutcome.NativePurgeOnly;
    }

    static void OnSceneLoaded(
        UnityEngine.SceneManagement.Scene scene,
        UnityEngine.SceneManagement.LoadSceneMode mode)
    {
        if (mode == UnityEngine.SceneManagement.LoadSceneMode.Additive)
            s_PendingAdditiveSceneLoadCleanup = true;
        else
            s_PendingPostSceneLoadCleanup = true;
    }

    [UnmanagedCallersOnly]
    public static void Shutdown()
    {
        if (!s_Initialized) return;
        if (s_SceneLoadedHooked)
        {
            UnityEngine.SceneManagement.SceneManager.sceneLoaded -= OnSceneLoaded;
            s_SceneLoadedHooked = false;
        }
        s_PendingPostFirstFrameCleanup = false;
        s_PendingPostSceneLoadCleanup = false;
        s_PendingAdditiveSceneLoadCleanup = false;
        ResetPeriodicMaintenanceState(long.MinValue);
        GameDomain.ConfigureAndroidGameAssemblyLoader(null);
        Application.TargetFrameRateChanged = null;
        Application.InternetReachabilityProvider = null;
        System.Threading.Volatile.Write(ref s_CachedReachabilityTicks, long.MinValue);
        try
        {
            StandaloneHostRuntime.ShutdownEngine();
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Shutdown failed: {e}");
        }
        finally
        {
            s_Initialized = false;
            s_Prepared = false;
            s_PreparedConfig = null;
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

    static void EnsureLazyBclResolverInstalled()
    {
        lock (s_LazyBclLock)
        {
            if (s_LazyBclHooked) return;
            s_LazyBclHooked = true;
            System.Runtime.Loader.AssemblyLoadContext.Default.Resolving += ResolveLazyBclAssembly;
        }
    }

    static System.Reflection.Assembly? ResolveLazyBclAssembly(
        System.Runtime.Loader.AssemblyLoadContext context,
        System.Reflection.AssemblyName name)
    {
        var simple = name?.Name;
        if (string.IsNullOrEmpty(simple)) return null;
        byte[] nameBytes = Encoding.UTF8.GetBytes(simple);
        NativeBuffer outBuf = default;
        int ok;
        lock (s_LazyBclLock)
        {
            fixed (byte* p = nameBytes)
                ok = NativeEnsureManagedDll(p, nameBytes.Length, &outBuf);
        }
        if (ok == 0 || outBuf.Data == null || outBuf.Length <= 0)
        {
            if (outBuf.Data != null) NativeFreeBuffer(outBuf);
            return null;
        }
        string extractedPath;
        try
        {
            extractedPath = Encoding.UTF8.GetString(outBuf.Data, checked((int)outBuf.Length));
        }
        finally
        {
            NativeFreeBuffer(outBuf);
        }
        if (string.IsNullOrEmpty(extractedPath) || !File.Exists(extractedPath))
            return null;
        try
        {
            return context.LoadFromAssemblyPath(extractedPath);
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: lazy BCL load failed for {simple} ({extractedPath}): {e.Message}");
            return null;
        }
    }

    static byte[]? ReadFacadeDllBytes(string simpleName)
    {
        if (string.IsNullOrEmpty(simpleName)) return null;
        byte[] nameBytes = Encoding.UTF8.GetBytes(simpleName);
        NativeBuffer outBuf = default;
        int ok;
        fixed (byte* p = nameBytes)
            ok = NativeReadFacadeDll(p, nameBytes.Length, &outBuf);
        if (ok == 0 || outBuf.Data == null || outBuf.Length <= 0)
        {
            if (outBuf.Data != null) NativeFreeBuffer(outBuf);
            return null;
        }
        try
        {
            var result = new byte[checked((int)outBuf.Length)];
            new ReadOnlySpan<byte>(outBuf.Data, result.Length).CopyTo(result);
            return result;
        }
        finally
        {
            NativeFreeBuffer(outBuf);
        }
    }

    static byte[]? ReadGameDllBytes(string pathOrName)
    {
        if (string.IsNullOrEmpty(pathOrName)) return null;
        byte[] keyBytes = Encoding.UTF8.GetBytes(pathOrName);
        NativeBuffer outBuf = default;
        int ok;
        fixed (byte* p = keyBytes)
            ok = NativeReadGameDll(p, keyBytes.Length, &outBuf);
        if (ok == 0 || outBuf.Data == null || outBuf.Length <= 0)
        {
            if (outBuf.Data != null) NativeFreeBuffer(outBuf);
            return null;
        }
        try
        {
            var result = new byte[checked((int)outBuf.Length)];
            new ReadOnlySpan<byte>(outBuf.Data, result.Length).CopyTo(result);
            return result;
        }
        finally
        {
            NativeFreeBuffer(outBuf);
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

    internal static void ApplyAndroidDeviceIdentity(AndroidBootConfig cfg)
    {
        MachineIdentity.SetAndroidOs(cfg.OperatingSystem, cfg.DeviceModel);
        MachineIdentity.SetAndroidSystemMemoryMb(cfg.SystemMemoryMb);
        MachineIdentity.SetAndroidProcessorFrequency(cfg.ProcessorFrequencyMHz);
        SystemLocale.SetAndroidLocale(cfg.SystemLocale);
    }

    internal static void ApplyProjectIdentity(AndroidBootConfig cfg)
    {
        ProjectInfo.ProductName = cfg.ProductName;
        ProjectInfo.CompanyName = cfg.CompanyName;
        ProjectInfo.Identifier = cfg.PackageName;
        ProjectInfo.BundleVersion = cfg.VersionName;
        ProjectInfo.CloudProjectId = cfg.CloudProjectId ?? "";
    }

    internal static string ResolvePersistentDataPath(AndroidBootConfig cfg)
    {
        if (!string.IsNullOrWhiteSpace(cfg.PersistentDataDir))
            return cfg.PersistentDataDir;
        return Path.Combine(cfg.DataDir, "persistent");
    }

    internal static AndroidBootConfig ParseBootConfigBinary(ReadOnlySpan<byte> data)
    {
        var r = BootBinReader.OpenWithMagic(
            data, (byte)'U', (byte)'B', (byte)'C', (byte)'1', "Android binary boot config", out uint version);
        if (version < 1 || version > 9)
            throw new InvalidDataException($"Unsupported Android binary boot config version {version}");

        var cfg = new AndroidBootConfig
        {
            DataDir = r.ReadStr(),
            ManagedDir = r.ReadStr(),
            FacadeDir = r.ReadStr(),
            ProductName = r.ReadStr(),
            CompanyName = r.ReadStr(),
            PackageName = r.ReadStr(),
            VersionName = r.ReadStr(),
            UnityVersion = r.ReadStr(),
            OperatingSystem = r.ReadStr(),
            DeviceModel = r.ReadStr(),
            FirstScene = r.ReadStr(),
            FixedDeltaTime = r.ReadF32(),
            MaximumDeltaTime = r.ReadF32(),
            TimeScale = r.ReadF32(),
            ColorSpace = r.ReadI32(),
            TransparencySortMode = r.ReadI32(),
            TransparencySortAxis = new[] { r.ReadF32(), r.ReadF32(), r.ReadF32() },
            TierUseHdr = new[] { r.ReadBool(), r.ReadBool(), r.ReadBool() },
        };

        cfg.Tags = r.ReadStrList();
        cfg.Layers = r.ReadStrList();
        int slCount = r.ReadLen();
        if (slCount > 0)
        {
            cfg.SortingLayers.Capacity = slCount;
            for (int i = 0; i < slCount; i++)
                cfg.SortingLayers.Add((r.ReadStr(), r.ReadI32(), r.ReadBool()));
        }
        int sceneCount = r.ReadLen();
        if (sceneCount > 0)
        {
            cfg.BuildScenes.Capacity = sceneCount;
            for (int i = 0; i < sceneCount; i++)
            {
                cfg.BuildScenes.Add(new AndroidSceneEntry
                {
                    Path = r.ReadStr(),
                    PackPath = r.ReadStr(),
                });
            }
        }
        cfg.Assemblies = r.ReadStandaloneAssemblyEntries();
        int preloadCount = r.ReadLen();
        if (preloadCount > 0)
        {
            cfg.PreloadedAssets.Capacity = preloadCount;
            for (int i = 0; i < preloadCount; i++)
                cfg.PreloadedAssets.Add((r.ReadStr(), r.ReadI64()));
        }
        r.ReadBuiltinTablesInto(cfg.Builtins);
        cfg.HasFeatures = r.ReadBool();
        cfg.Features = r.ReadStrList();
        cfg.InputAxes = r.ReadInputAxes();
        r.ReadNonEmptyStringMapInto(cfg.ShaderGuids);
        r.ReadNonEmptyStringMapInto(cfg.ShaderHeaders);
        cfg.HasRuntimeInitializerManifest = r.ReadBool();
        cfg.RuntimeInitializers = r.ReadRuntimeInitializers();
        if (version >= 2)
            cfg.FacadeNames = r.ReadStrList();
        if (version >= 3)
            cfg.ShaderDefines = r.ReadStrList();
        if (version >= 4)
            cfg.ActiveInputHandler = r.ReadI32();
        if (version >= 5)
            cfg.CloudProjectId = r.ReadStr();
        if (version >= 6)
            cfg.SystemMemoryMb = r.ReadI32();
        if (version >= 7)
        {
            cfg.SystemLocale = r.ReadStr();
            cfg.ProcessorFrequencyMHz = r.ReadI32();
        }
        if (version >= 8)
            cfg.AssetIndex = r.ReadStandaloneAssetIndex();
        if (version >= 9)
            cfg.PersistentDataDir = r.ReadStr();
        return cfg;
    }

    internal static AndroidStartPlayerConfig ParseStartPlayerConfigBinary(ReadOnlySpan<byte> data)
    {
        var r = BootBinReader.OpenWithMagic(
            data, (byte)'U', (byte)'B', (byte)'S', (byte)'1', "Android start player config", out uint version);
        if (version != 1)
            throw new InvalidDataException($"Unsupported Android start player config version {version}");
        return new AndroidStartPlayerConfig
        {
            GraphicsDevice = r.ReadStr(),
            GraphicsDeviceName = r.ReadStr(),
            GraphicsDeviceVendor = r.ReadStr(),
            GraphicsDeviceVersion = r.ReadStr(),
            GraphicsDeviceVendorId = r.ReadI32(),
            GraphicsDeviceId = r.ReadI32(),
            GraphicsDeviceMemoryMb = (int)Math.Min(r.ReadU32(), (uint)int.MaxValue),
            ScreenWidth = r.ReadI32(),
            ScreenHeight = r.ReadI32(),
        };
    }

    static void ConfigureInputAxes(AndroidBootConfig cfg)
    {
        if (cfg.InputAxes.Count > 0)
        {
            Input.ConfigureAxes(cfg.InputAxes);
            return;
        }
        StandaloneHostRuntime.SeedDefaultInputAxes(submitAltPositive: "space", cancelAltPositive: "");
    }

    static void SeedBuiltinResources(Dictionary<string, Dictionary<long, (int Class, string Name, string Path)>> builtins)
    {
        const int meshClassId = 43;
        const int shaderClassId = 48;
        const int materialClassId = 21;
        const int spriteClassId = 213;

        // Load the full release-profile built-in resource tables (`unity_builtin_extra` and
        // `unity default resources`) matching desktop `Unbound.Host` so every built-in shader,
        // material (`10754` = `Sprites-Default`, `10720` = `Mobile/Particles/Additive`, etc.),
        // mesh, and uGUI sprite resolves with its exact name and class ID.
        if (!StandaloneHostRuntime.SeedBuiltinResources(builtins))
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
            BuiltinShaders.ExtraNames[10304] = "Default-Skybox";
            BuiltinObjects.ExtraClasses[10304] = materialClassId;
            BuiltinShaders.ExtraNames[46] = "Standard";
            BuiltinObjects.ExtraClasses[46] = shaderClassId;
            BuiltinShaders.ExtraNames[106] = "Skybox/Procedural";
            BuiltinObjects.ExtraClasses[106] = shaderClassId;
            BuiltinShaders.ExtraNames[10753] = "Sprites/Default";
            BuiltinObjects.ExtraClasses[10753] = shaderClassId;
            BuiltinShaders.ExtraNames[10770] = "UI/Default";
            BuiltinObjects.ExtraClasses[10770] = shaderClassId;
        }

        // Built-in shaders resolve lazily on demand via `Shader.FindInternal` -> `BuiltinShaders.ByName`
        // from `ExtraNames` / `DefaultNames`, avoiding eager startup construction of ~200 unused shaders.
    }
}
