using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using Unbound.Runtime;
using UnityEngine;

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

/// <summary>
/// Native entry points invoked by <c>libunbound.so</c> via <c>coreclr_create_delegate</c>.
/// Boots Unbound's managed <c>UnityEngine</c> runtime on Android, enables the live JNI bridge,
/// texture/image importers, touch forwarding, and submits cameras, 3D meshes, Spine meshes,
/// 2D sprites, and uGUI/TextMeshPro canvases to <c>unbound-android</c>'s <c>wgpu</c> renderer.
/// </summary>
public static unsafe class AndroidEntry
{
    const string Lib = "unbound";
    const int VertexFloats = 12;
    const uint DrawModeLit3D = 0;
    const uint DrawModeUnlit2D = 1;
    const uint DrawModeTmpSdf = 2;
    const uint DrawModeAlphaFont = 3;
    const uint ClearNone = 0;
    const uint ClearColorAndDepth = 1;
    const uint ClearDepthOnly = 2;

    static readonly JsonSerializerOptions s_Json = new()
    {
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    static readonly Dictionary<int, (int PosVer, int IdxVer)> s_UploadedMeshes = new();
    static float[] s_VertexScratch = new float[VertexFloats * 256];
    static uint[] s_IndexScratch = new uint[512];
    static readonly byte[] s_EmptyKeys = new byte[64];
    static readonly List<Camera> s_CameraScratch = new(8);
    static readonly List<Canvas> s_CanvasScratch = new(16);
    static readonly List<SpriteRenderer> s_SpriteScratch = new(64);
    static readonly List<MeshRenderer> s_MeshScratch = new(64);
    static readonly List<SkinnedMeshRenderer> s_SkinnedMeshScratch = new(32);
    static readonly Dictionary<int, ActiveTouch> s_ActiveTouches = new(10);
    static readonly List<int> s_TouchRemoveScratch = new(10);
    static readonly Touch[] s_TouchOutScratch = new Touch[16];
    static readonly AndroidTouchEvent[] s_RawTouchScratch = new AndroidTouchEvent[32];
    static float s_LastPointerX;
    static float s_LastPointerY;
    static bool s_HasPointerPos;
    static bool s_Initialized;

    struct ActiveTouch
    {
        public int FingerId;
        public Vector2 Position;
        public Vector2 RawPosition;
        public Vector2 Delta;
        public TouchPhase Phase;
        public bool UpdatedThisFrame;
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

    [DllImport(Lib, EntryPoint = "unbound_android_set_target_frame_rate", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSetTargetFrameRate(int fps);

    [DllImport(Lib, EntryPoint = "unbound_android_begin_frame", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginFrame();

    [DllImport(Lib, EntryPoint = "unbound_android_begin_pass", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginPass(int isOverlay, uint clearFlags, float r, float g, float b, float a, float* viewProj16);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_draw", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitDraw(
        ulong meshId,
        ulong textureId,
        uint mode,
        float* vertices,
        uint vertexCount,
        uint* indices,
        uint indexCount,
        float* model16,
        float* color4,
        float* outlineColor4,
        float* sdfParams4,
        float* clipRect4);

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

            Time.SetFixedDeltaTime(0.02f);
            Screen.SetInitialSize(Math.Max(cfg.ScreenWidth, 1), Math.Max(cfg.ScreenHeight, 1));
            SeedDefaultInputAxes();
            SeedBuiltinResources();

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
            LogInfo($"Unbound.AndroidHost: initialized ({cfg.ProductName}, assemblies={gameAssemblies.Count}, scene='{cfg.FirstScene}', gpu='{SystemInfo.graphicsDeviceName}', jni={AndroidBridge.IsActive})");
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
            double dt = deltaTime > 0f && float.IsFinite(deltaTime) ? Math.Min(deltaTime, 0.25) : 1.0 / 60.0;

            PollAndApplyTouches(w, h, (float)dt, out float mouseX, out float mouseY, out uint mouseButtons, out int pointerKnown);

            fixed (byte* keysPtr = s_EmptyKeys)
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
                    Focused = 1,
                    Keys = keysPtr,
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

    static void PollAndApplyTouches(
        int screenWidth,
        int screenHeight,
        float dt,
        out float mouseX,
        out float mouseY,
        out uint mouseButtons,
        out int pointerKnown)
    {
        // Clear ended/canceled touches from the previous frame and mark remaining ones Stationary.
        s_TouchRemoveScratch.Clear();
        foreach (var kv in s_ActiveTouches)
        {
            if (kv.Value.Phase is TouchPhase.Ended or TouchPhase.Canceled)
                s_TouchRemoveScratch.Add(kv.Key);
        }
        for (int i = 0; i < s_TouchRemoveScratch.Count; i++)
            s_ActiveTouches.Remove(s_TouchRemoveScratch[i]);

        // Reset deltas for surviving touches before applying new events.
        if (s_ActiveTouches.Count > 0)
        {
            s_TouchRemoveScratch.Clear();
            foreach (var k in s_ActiveTouches.Keys) s_TouchRemoveScratch.Add(k);
            for (int i = 0; i < s_TouchRemoveScratch.Count; i++)
            {
                int id = s_TouchRemoveScratch[i];
                var t = s_ActiveTouches[id];
                t.Delta = Vector2.zero;
                t.Phase = TouchPhase.Stationary;
                t.UpdatedThisFrame = false;
                s_ActiveTouches[id] = t;
            }
        }

        int polled;
        fixed (AndroidTouchEvent* rawPtr = s_RawTouchScratch)
            polled = NativePollTouches(rawPtr, s_RawTouchScratch.Length);

        for (int i = 0; i < polled; i++)
        {
            var ev = s_RawTouchScratch[i];
            // Convert Android top-left coordinates to Unity bottom-left screen coordinates.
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
            if (s_ActiveTouches.TryGetValue(ev.FingerId, out var cur))
            {
                cur.Delta += pos - cur.Position;
                cur.Position = pos;
                if (phase == TouchPhase.Began)
                {
                    cur.RawPosition = pos;
                    cur.Delta = Vector2.zero;
                    cur.Phase = TouchPhase.Began;
                }
                else if (phase is TouchPhase.Ended or TouchPhase.Canceled)
                {
                    cur.Phase = phase;
                }
                else if (cur.Phase != TouchPhase.Began)
                {
                    cur.Phase = TouchPhase.Moved;
                }
                cur.UpdatedThisFrame = true;
                s_ActiveTouches[ev.FingerId] = cur;
            }
            else
            {
                s_ActiveTouches[ev.FingerId] = new ActiveTouch
                {
                    FingerId = ev.FingerId,
                    Position = pos,
                    RawPosition = pos,
                    Delta = Vector2.zero,
                    Phase = phase,
                    UpdatedThisFrame = true,
                };
            }
        }

        int outCount = 0;
        bool anyPrimaryDown = false;
        foreach (var kv in s_ActiveTouches)
        {
            var t = kv.Value;
            if (outCount < s_TouchOutScratch.Length)
            {
                s_TouchOutScratch[outCount++] = new Touch
                {
                    fingerId = t.FingerId,
                    position = t.Position,
                    rawPosition = t.RawPosition,
                    deltaPosition = t.Delta,
                    deltaTime = dt,
                    tapCount = 1,
                    phase = t.Phase,
                    type = TouchType.Direct,
                    pressure = 1f,
                    maximumPossiblePressure = 1f,
                };
            }
            if (!anyPrimaryDown)
            {
                // FrameInput.MouseY expects window top-left pixels (Input.Update flips it to bottom-left).
                s_LastPointerX = t.Position.x;
                s_LastPointerY = screenHeight - t.Position.y;
                s_HasPointerPos = true;
                if (t.Phase is TouchPhase.Began or TouchPhase.Moved or TouchPhase.Stationary)
                    anyPrimaryDown = true;
            }
        }

        Input.SetAndroidTouches(new ReadOnlySpan<Touch>(s_TouchOutScratch, 0, outCount));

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

    static void SeedBuiltinResources()
    {
        const int meshClassId = 43;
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

        // Standard Unity built-in uGUI sprites & materials in unity_builtin_extra.
        const int spriteClassId = 213;
        const int materialClassId = 21;
        foreach (long spriteId in new long[] { 10901, 10905, 10907, 10911, 10913, 10915, 10917 })
            BuiltinObjects.ExtraClasses[spriteId] = spriteClassId;
        BuiltinObjects.ExtraClasses[10754] = materialClassId; // Sprites-Default
        BuiltinObjects.ExtraClasses[10758] = materialClassId; // Sprites-Mask
        BuiltinObjects.ExtraClasses[10303] = materialClassId; // Default-Material

        long shaderFileId = 46;
        foreach (string shaderName in new[]
        {
            "Standard",
            "Unlit/Color",
            "Unlit/Texture",
            "Unlit/Transparent",
            "Unlit/Transparent Cutout",
            "Sprites/Default",
            "Sprites/Mask",
            "UI/Default",
            "UI/DefaultETC1",
            "TextMeshPro/Mobile/Distance Field",
            "TextMeshPro/Distance Field",
            "TextMeshPro/Sprite",
            "Spine/Skeleton",
            "Spine/SkeletonGraphic",
            "Legacy Shaders/Transparent/Diffuse",
            "Hidden/InternalErrorShader",
        })
        {
            BuiltinShaders.ExtraNames[shaderFileId++] = shaderName;
            Shader.Register(BuiltinShaders.Internal(shaderName));
        }
    }

    // -------------------------------------------------------------------------
    // Unified 3D + 2D Sprite + Spine + uGUI Canvas + TextMeshPro Render Bridge
    // -------------------------------------------------------------------------

    static void SubmitSceneForRender(int width, int height)
    {
        NativeBeginFrame();
        float aspect = (float)width / Math.Max(height, 1);

        // Collect enabled active cameras targeting the screen, sorted by depth ascending.
        s_CameraScratch.Clear();
        var allCameras = Camera.allCameras;
        for (int i = 0; i < allCameras.Length; i++)
        {
            var c = allCameras[i];
            if (c != null && c.enabled && c.gameObject.activeInHierarchy && c.targetTexture == null)
                s_CameraScratch.Add(c);
        }
        s_CameraScratch.Sort((a, b) => a.depth.CompareTo(b.depth));

        // Gather active renderers once per frame.
        s_MeshScratch.Clear();
        s_SkinnedMeshScratch.Clear();
        s_SpriteScratch.Clear();
        foreach (var r in RenderRegistry.Renderers)
        {
            if (r == null || !r.enabled || !r.gameObject.activeInHierarchy) continue;
            if (r is MeshRenderer mr) s_MeshScratch.Add(mr);
            else if (r is SkinnedMeshRenderer smr) s_SkinnedMeshScratch.Add(smr);
            else if (r is SpriteRenderer sr) s_SpriteScratch.Add(sr);
        }
        if (s_SpriteScratch.Count > 1)
        {
            s_SpriteScratch.Sort((a, b) =>
            {
                int cmp = SortingLayer.GetLayerValueFromID(a.sortingLayerID).CompareTo(SortingLayer.GetLayerValueFromID(b.sortingLayerID));
                return cmp != 0 ? cmp : a.sortingOrder.CompareTo(b.sortingOrder);
            });
        }

        float* vpBuf = stackalloc float[16];
        if (s_CameraScratch.Count == 0)
        {
            // No active camera yet: still clear the screen and allow ScreenSpaceOverlay canvases to draw!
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
                Color bg = cam.backgroundColor;
                Matrix4x4 proj = BuildWgpuProjection(cam, aspect);
                Matrix4x4 vp = proj * cam.worldToCameraMatrix;
                WriteMatrixColumnMajor(in vp, vpBuf);
                NativeBeginPass(0, clearFlags, bg.r, bg.g, bg.b, bg.a, vpBuf);

                int mask = cam.cullingMask;
                SubmitMeshRenderers(mask);
                SubmitSpriteRenderers(mask);
                SubmitCameraCanvases(cam, mask);
            }
        }

        // Finally, submit ScreenSpaceOverlay canvases (and ScreenSpaceCamera canvases with null camera).
        SubmitOverlayCanvases(width, height);
    }

    static void SubmitMeshRenderers(int cullingMask)
    {
        float* modelBuf = stackalloc float[16];
        float* colorBuf = stackalloc float[4];
        float* outlineBuf = stackalloc float[4];
        float* sdfBuf = stackalloc float[4];

        for (int mi = 0; mi < s_MeshScratch.Count; mi++)
        {
            var mr = s_MeshScratch[mi];
            if ((cullingMask & (1 << mr.gameObject.layer)) == 0) continue;
            var mf = mr.GetComponent<MeshFilter>();
            if (mf == null) continue;
            SubmitRendererMesh(mf.sharedMesh, mr.transform, mr.sharedMaterials, mr.sharedMaterial, modelBuf, colorBuf, outlineBuf, sdfBuf);
        }

        for (int si = 0; si < s_SkinnedMeshScratch.Count; si++)
        {
            var smr = s_SkinnedMeshScratch[si];
            if ((cullingMask & (1 << smr.gameObject.layer)) == 0) continue;
            SubmitRendererMesh(smr.sharedMesh, smr.transform, smr.sharedMaterials, smr.sharedMaterial, modelBuf, colorBuf, outlineBuf, sdfBuf);
        }
    }

    static void SubmitRendererMesh(
        Mesh? mesh,
        Transform transform,
        Material[]? mats,
        Material? fallbackMat,
        float* modelBuf,
        float* colorBuf,
        float* outlineBuf,
        float* sdfBuf)
    {
        if (mesh == null) return;
        if (mesh.m_DeferredModel) mesh.EnsureModelLoaded();
        var verts = mesh.m_Vertices;
        if (verts == null || verts.Length == 0) return;

        var localToWorld = transform.localToWorldMatrix;
        WriteMatrixColumnMajor(in localToWorld, modelBuf);

        int subCount = mesh.m_SubMeshes.Count;
        for (int sub = 0; sub < subCount; sub++)
        {
            var indices = mesh.m_SubMeshes[sub].Indices;
            if (indices == null || indices.Length < 3) continue;

            var mat = (mats != null && sub < mats.Length && mats[sub] != null) ? mats[sub] : fallbackMat;
            ResolveMaterial(mat, null, Color.white, out ulong texId, out uint mode, out Color tint, out Color outlineCol, out Vector4 sdfParams);

            colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
            outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
            sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

            // Use dynamic streaming for 2D/Spine/TMP/multi-submesh meshes, cached GPU buffer for static 3D.
            if (subCount == 1 && mode == DrawModeLit3D)
            {
                int meshKey = mesh.GetInstanceID();
                ulong meshId = unchecked((ulong)(uint)meshKey);
                bool needUpload = !s_UploadedMeshes.TryGetValue(meshKey, out var ver)
                    || ver.PosVer != mesh.m_PositionsVersion
                    || ver.IdxVer != mesh.m_IndicesVersion;
                if (needUpload)
                {
                    PackMeshVertices(mesh, indices, out uint vCount, out uint iCount);
                    s_UploadedMeshes[meshKey] = (mesh.m_PositionsVersion, mesh.m_IndicesVersion);
                    fixed (float* vPtr = s_VertexScratch)
                    fixed (uint* iPtr = s_IndexScratch)
                        NativeSubmitDraw(meshId, texId, mode, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
                }
                else
                {
                    NativeSubmitDraw(meshId, texId, mode, null, 0, null, 0, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
                }
            }
            else
            {
                PackMeshVertices(mesh, indices, out uint vCount, out uint iCount);
                fixed (float* vPtr = s_VertexScratch)
                fixed (uint* iPtr = s_IndexScratch)
                    NativeSubmitDraw(0, texId, mode, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, null);
            }
        }
    }

    static void SubmitSpriteRenderers(int cullingMask)
    {
        float* modelBuf = stackalloc float[16];
        float* colorBuf = stackalloc float[4];

        for (int si = 0; si < s_SpriteScratch.Count; si++)
        {
            var sr = s_SpriteScratch[si];
            if ((cullingMask & (1 << sr.gameObject.layer)) == 0) continue;
            var sprite = sr.sprite;
            if (sprite == null) continue;
            var tex = sprite.texture;
            ulong texId = TextureHandles.Of(tex);

            Color col = sr.color;
            if (col.a <= 0.001f) continue;

            float texW = tex != null && tex.width > 0 ? tex.width : 1f;
            float texH = tex != null && tex.height > 0 ? tex.height : 1f;
            Rect r = sprite.rect;
            float ppu = sprite.pixelsPerUnit > 0f ? sprite.pixelsPerUnit : 100f;
            float w = sr.drawMode == SpriteDrawMode.Simple ? r.width / ppu : sr.size.x;
            float h = sr.drawMode == SpriteDrawMode.Simple ? r.height / ppu : sr.size.y;
            if (w <= 0f || h <= 0f) continue;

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

            var localToWorld = sr.transform.localToWorldMatrix;
            WriteMatrixColumnMajor(in localToWorld, modelBuf);
            colorBuf[0] = col.r; colorBuf[1] = col.g; colorBuf[2] = col.b; colorBuf[3] = col.a;

            fixed (float* vPtr = s_VertexScratch)
            fixed (uint* iPtr = s_IndexScratch)
                NativeSubmitDraw(0, texId, DrawModeUnlit2D, vPtr, 4, iPtr, 6, modelBuf, colorBuf, null, null, null);
        }
    }

    static void SubmitCameraCanvases(Camera cam, int cullingMask)
    {
        s_CanvasScratch.Clear();
        var all = CanvasSystem.AllCanvases;
        for (int i = 0; i < all.Count; i++)
        {
            var c = all[i];
            if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
            if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
            var root = c.rootCanvas;
            if (root.m_RenderMode == RenderMode.ScreenSpaceOverlay) continue;
            if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != cam) continue;
            if ((cullingMask & (1 << c.gameObject.layer)) == 0) continue;
            if (IsUnderDisabledCanvas(c)) continue;
            s_CanvasScratch.Add(c);
        }
        if (s_CanvasScratch.Count == 0) return;
        s_CanvasScratch.Sort(CompareCanvases);
        for (int i = 0; i < s_CanvasScratch.Count; i++)
        {
            var c = s_CanvasScratch[i];
            WalkCanvasHierarchy(c.transform, c, c.rootCanvas, isCanvasRoot: true, isOverlay: false, parentAlpha: InheritedCanvasGroupAlpha(c.transform.m_Parent));
        }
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
        s_CanvasScratch.Sort(CompareCanvases);

        // Orthographic screen-space projection: [0..width, 0..height] -> clip [-1..1, -1..1, 0.5].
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
            WalkCanvasHierarchy(c.transform, c, c.rootCanvas, isCanvasRoot: true, isOverlay: true, parentAlpha: InheritedCanvasGroupAlpha(c.transform.m_Parent));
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

    static void WalkCanvasHierarchy(Transform t, Canvas canvas, Canvas rootCanvas, bool isCanvasRoot, bool isOverlay, float parentAlpha)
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
        if (cr != null && !cr.m_Cull && cr.m_Mesh != null && cr.m_MaterialCount > 0)
        {
            float effAlpha = cr.m_Color.a * groupAlpha;
            if (effAlpha > 0.001f)
                SubmitCanvasRenderer(cr, t, rootCanvas, isOverlay, groupAlpha);
        }

        var children = t.m_Children;
        for (int i = 0; i < children.Count; i++)
            WalkCanvasHierarchy(children[i], canvas, rootCanvas, isCanvasRoot: false, isOverlay, groupAlpha);
    }

    static void SubmitCanvasRenderer(CanvasRenderer cr, Transform t, Canvas rootCanvas, bool isOverlay, float groupAlpha)
    {
        var mesh = cr.m_Mesh;
        if (mesh == null || mesh.m_Vertices == null || mesh.m_Vertices.Length == 0) return;

        // Skip uGUI Mask stencil-only passes that write no color (ColorMask == 0).
        var localToWorld = t.localToWorldMatrix;
        float* modelBuf = stackalloc float[16];
        WriteMatrixColumnMajor(in localToWorld, modelBuf);

        float* colorBuf = stackalloc float[4];
        float* outlineBuf = stackalloc float[4];
        float* sdfBuf = stackalloc float[4];
        float* clipBuf = stackalloc float[4];
        float* clipPtr = null;

        if (isOverlay && cr.m_HasRectClipping)
        {
            var rootMat = rootCanvas.transform.localToWorldMatrix;
            var p0 = rootMat.MultiplyPoint3x4(new Vector3(cr.m_ClipRect.xMin, cr.m_ClipRect.yMin, 0f));
            var p1 = rootMat.MultiplyPoint3x4(new Vector3(cr.m_ClipRect.xMax, cr.m_ClipRect.yMax, 0f));
            clipBuf[0] = Math.Min(p0.x, p1.x);
            clipBuf[1] = Math.Min(p0.y, p1.y);
            clipBuf[2] = Math.Max(p0.x, p1.x);
            clipBuf[3] = Math.Max(p0.y, p1.y);
            clipPtr = clipBuf;
        }

        Color baseCol = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, cr.m_Color.a * groupAlpha);
        int subCount = Math.Min(mesh.m_SubMeshes.Count, Math.Max(1, cr.m_MaterialCount));
        for (int sub = 0; sub < subCount; sub++)
        {
            var indices = mesh.m_SubMeshes[sub].Indices;
            if (indices == null || indices.Length < 3) continue;
            var mat = (sub < cr.m_Materials.Length ? cr.m_Materials[sub] : null) ?? (cr.m_Materials.Length > 0 ? cr.m_Materials[0] : null);
            if (mat != null && mat.HasProperty("_ColorMask") && mat.GetFloat("_ColorMask") == 0f)
                continue;

            ResolveMaterial(mat, cr.m_Texture, baseCol, out ulong texId, out uint mode, out Color tint, out Color outlineCol, out Vector4 sdfParams);
            if (mode == DrawModeLit3D) mode = DrawModeUnlit2D;

            colorBuf[0] = tint.r; colorBuf[1] = tint.g; colorBuf[2] = tint.b; colorBuf[3] = tint.a;
            outlineBuf[0] = outlineCol.r; outlineBuf[1] = outlineCol.g; outlineBuf[2] = outlineCol.b; outlineBuf[3] = outlineCol.a;
            sdfBuf[0] = sdfParams.x; sdfBuf[1] = sdfParams.y; sdfBuf[2] = sdfParams.z; sdfBuf[3] = sdfParams.w;

            PackMeshVertices(mesh, indices, out uint vCount, out uint iCount);
            fixed (float* vPtr = s_VertexScratch)
            fixed (uint* iPtr = s_IndexScratch)
                NativeSubmitDraw(0, texId, mode, vPtr, vCount, iPtr, iCount, modelBuf, colorBuf, outlineBuf, sdfBuf, clipPtr);
        }
    }

    static void ResolveMaterial(
        Material? mat,
        Texture? overrideTex,
        Color baseTint,
        out ulong texId,
        out uint mode,
        out Color tint,
        out Color outlineCol,
        out Vector4 sdfParams)
    {
        texId = 0;
        mode = DrawModeLit3D;
        tint = baseTint;
        outlineCol = Color.clear;
        sdfParams = Vector4.zero;

        Texture? tex = overrideTex;
        string shaderName = mat?.shader?.name ?? "";

        if (mat != null)
        {
            if (tex == null)
            {
                if (mat.HasProperty("_MainTex")) tex = mat.GetTexture("_MainTex");
                if (tex == null && mat.HasProperty("_BaseMap")) tex = mat.GetTexture("_BaseMap");
                if (tex == null) tex = mat.mainTexture;
            }
            if (shaderName.Contains("TextMeshPro", StringComparison.OrdinalIgnoreCase)
                || shaderName.Contains("Distance Field", StringComparison.OrdinalIgnoreCase)
                || mat.HasProperty("_FaceDilate"))
            {
                mode = DrawModeTmpSdf;
                if (mat.HasProperty("_FaceColor"))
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
            else if (shaderName.StartsWith("UI/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Sprites/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Unlit/", StringComparison.OrdinalIgnoreCase)
                || shaderName.Contains("Spine", StringComparison.OrdinalIgnoreCase)
                || shaderName.Contains("tk2d", StringComparison.OrdinalIgnoreCase))
            {
                mode = DrawModeUnlit2D;
                if (mat.HasProperty("_Color"))
                {
                    Color mc = mat.GetColor("_Color");
                    tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
                }
            }
            else
            {
                Color mc = Color.white;
                if (mat.HasProperty("_BaseColor")) mc = mat.GetColor("_BaseColor");
                else if (mat.HasProperty("_Color")) mc = mat.GetColor("_Color");
                tint = new Color(tint.r * mc.r, tint.g * mc.g, tint.b * mc.b, tint.a * mc.a);
            }
        }
        else
        {
            mode = DrawModeUnlit2D;
        }

        // Legacy GUI/Text font textures are Alpha8 (non-SDF).
        if (mode == DrawModeUnlit2D && tex is Texture2D t2d && t2d.format == TextureFormat.Alpha8)
            mode = DrawModeAlphaFont;

        if (tex != null) texId = TextureHandles.Of(tex);
    }

    static void PackMeshVertices(Mesh mesh, int[] indices, out uint vertCount, out uint idxCount)
    {
        var verts = mesh.m_Vertices;
        var normals = mesh.m_Normals;
        var uvs = mesh.m_UVs[0];
        var colors = mesh.m_Colors;

        int vLen = verts.Length;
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
            if (uvs != null && i < uvs.Length)
            {
                var uv = uvs[i];
                s_VertexScratch[o + 6] = uv.x;
                s_VertexScratch[o + 7] = uv.y;
            }
            else
            {
                s_VertexScratch[o + 6] = 0f;
                s_VertexScratch[o + 7] = 0f;
            }
            if (colors != null && i < colors.Length)
            {
                var c = colors[i];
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

        int iLen = indices.Length;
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
