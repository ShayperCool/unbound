using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.iOS;

namespace Unbound.IosHost
{
    /// <summary>Native device and screen metrics collected from UIKit/UIDevice at boot.</summary>
    [StructLayout(LayoutKind.Sequential)]
    public unsafe struct IosDeviceMetrics
    {
        public byte* SystemVersionUtf8;
        public byte* MachineModelUtf8;
        public byte* VendorIdentifierUtf8;
        public int LowPowerMode;
        public int IosAppOnMac;
        public int RunsOnSimulator;
        public int ScreenWidth;
        public int ScreenHeight;
        public float ScreenDpi;
        public float SafeAreaX;
        public float SafeAreaY;
        public float SafeAreaWidth;
        public float SafeAreaHeight;
        public int ScreenOrientation;
        public IosCutoutRect* Cutouts;
        public int CutoutCount;
    }

    /// <summary>A single active UITouch forwarded from UnityMetalView.</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct IosTouchPoint
    {
        public int FingerId;
        public float PosX;
        public float PosY;
        public float RawPosX;
        public float RawPosY;
        public float DeltaX;
        public float DeltaY;
        public float DeltaTime;
        public int TapCount;
        public int Phase;
        public float Pressure;
        public float MaxPressure;
        public float Radius;
        public float RadiusVariance;
        public int TouchType;
    }

    /// <summary>A display cutout rectangle in Unity bottom-left pixel coordinates.</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct IosCutoutRect
    {
        public float X;
        public float Y;
        public float Width;
        public float Height;
    }

    /// <summary>Per-frame screen, power, and touch state passed on each CADisplayLink tick.</summary>
    [StructLayout(LayoutKind.Sequential)]
    public unsafe struct IosFrameState
    {
        public int ScreenWidth;
        public int ScreenHeight;
        public float ScreenDpi;
        public float SafeAreaX;
        public float SafeAreaY;
        public float SafeAreaWidth;
        public float SafeAreaHeight;
        public int ScreenOrientation;
        public int LowPowerMode;
        public IosTouchPoint* Touches;
        public int TouchCount;
        public IosCutoutRect* Cutouts;
        public int CutoutCount;
    }

    /// <summary>Compile-time AOT script registry populated by the generated partial file.</summary>
    internal static partial class IosScriptRegistry
    {
        internal static readonly Dictionary<string, Type> ByGuid = new Dictionary<string, Type>(StringComparer.OrdinalIgnoreCase);
        internal static readonly Dictionary<string, Type> ByFullName = new Dictionary<string, Type>(StringComparer.Ordinal);
        internal static readonly List<(RuntimeInitializeLoadType LoadType, Action Callback)> Initializers =
            new List<(RuntimeInitializeLoadType, Action)>();

        static partial void RegisterGenerated();

        internal static void Initialize()
        {
            ByGuid.Clear();
            ByFullName.Clear();
            Initializers.Clear();
            RegisterGenerated();
        }

        internal static void Register(string guid, string fullName, Type type, int executionOrder = 0)
        {
            if (type == null) return;
            GameDomain.RegisterStandaloneAssembly(type.Assembly);
            if (!string.IsNullOrEmpty(guid)) ByGuid[guid] = type;
            if (!string.IsNullOrEmpty(fullName)) ByFullName[fullName] = type;
            if (!string.IsNullOrEmpty(type.FullName)) ByFullName[type.FullName] = type;
            if (executionOrder != 0) ScriptMessages.SetExecutionOrder(type, executionOrder);
        }

        internal static void RegisterInitializer(RuntimeInitializeLoadType loadType, Action callback)
        {
            if (callback != null) Initializers.Add((loadType, callback));
        }

        internal static void RunInitializers(RuntimeInitializeLoadType loadType)
        {
            for (int i = 0; i < Initializers.Count; i++)
            {
                if (Initializers[i].LoadType != loadType) continue;
                try
                {
                    Initializers[i].Callback();
                }
                catch (Exception e)
                {
                    Debug.LogException(e);
                }
            }
        }

        internal static Type Resolve(string guid, string fullName, string assemblyName)
        {
            if (!string.IsNullOrEmpty(guid) && ByGuid.TryGetValue(guid, out var byGuid))
                return byGuid;
            if (!string.IsNullOrEmpty(fullName) && ByFullName.TryGetValue(fullName, out var byName))
                return byName;
            if (!string.IsNullOrEmpty(fullName) && !string.IsNullOrEmpty(assemblyName))
            {
                var t = Type.GetType($"{fullName}, {assemblyName}", throwOnError: false);
                if (t != null) return t;
            }
            if (!string.IsNullOrEmpty(fullName))
                return Type.GetType(fullName, throwOnError: false);
            return null;
        }
    }

    /// <summary>NativeAOT C ABI entry points called from libunbound_ios.a and UnityAppController.</summary>
    public static unsafe class IosHost
    {
        const int LifecycleDidFinishLaunching = 0;
        const int LifecycleDidBecomeActive = 1;
        const int LifecycleWillResignActive = 2;
        const int LifecycleDidEnterBackground = 3;
        const int LifecycleWillEnterForeground = 4;
        const int LifecycleWillTerminate = 5;
        const int LifecycleOpenUrl = 6;
        const int LifecycleContinueUserActivity = 7;
        const int LifecycleMemoryWarning = 8;

        [DllImport("__Internal")]
        static extern void unbound_ios_managed_log(int level, byte* utf8, int length);

        [DllImport("__Internal")]
        static extern int unbound_ios_decode_image(
            byte* data,
            int dataLen,
            int* outWidth,
            int* outHeight,
            int* outIsJpeg,
            byte** outPixels,
            int* outPixelsLen);

        [DllImport("__Internal")]
        static extern void unbound_ios_free_bytes(byte* ptr);

        [DllImport("__Internal")]
        static extern void unbound_ios_vibrate();

        static bool DecodeIosImage(ReadOnlySpan<byte> bytes, out int width, out int height, out bool jpeg, out Color32[] pixels)
        {
            width = height = 0;
            jpeg = false;
            pixels = null;
            if (bytes.Length == 0) return false;
            byte* raw = null;
            int w = 0, h = 0, j = 0, len = 0;
            int ok;
            fixed (byte* src = bytes)
                ok = unbound_ios_decode_image(src, bytes.Length, &w, &h, &j, &raw, &len);
            try
            {
                if (ok == 0 || raw == null || w <= 0 || h <= 0 || len != w * h * 4)
                    return false;
                pixels = new Color32[w * h];
                new ReadOnlySpan<byte>(raw, len).CopyTo(MemoryMarshal.AsBytes(pixels.AsSpan()));
                width = w;
                height = h;
                jpeg = j != 0;
                return true;
            }
            finally
            {
                if (raw != null) unbound_ios_free_bytes(raw);
            }
        }

        static bool s_Booted;
        static string s_DataDir = "";
        static readonly Rect[] s_CutoutScratch = new Rect[4];
        static readonly Touch[] s_TouchScratch = new Touch[16];

        [UnmanagedCallersOnly]
        static void ForwardLog(int level, byte* utf8, int length)
        {
            unbound_ios_managed_log(level, utf8, length);
        }

        static string ReadUtf8(byte* ptr)
        {
            if (ptr == null) return "";
            return Marshal.PtrToStringUTF8((IntPtr)ptr) ?? "";
        }

        static void LogDirect(LogType type, string message)
        {
            if (string.IsNullOrEmpty(message)) return;
            var bytes = Encoding.UTF8.GetBytes(message);
            fixed (byte* p = bytes)
                unbound_ios_managed_log((int)type, p, bytes.Length);
        }

        [UnmanagedCallersOnly(EntryPoint = "unbound_ios_managed_boot")]
        public static int Boot(
            byte* dataDirUtf8,
            byte* docsDirUtf8,
            byte* cacheDirUtf8,
            IosDeviceMetrics* metrics)
        {
            try
            {
                PlayerLoopDriver.s_MainThreadId = Thread.CurrentThread.ManagedThreadId;
                SynchronizationContext.SetSynchronizationContext(MainThreadContext.Instance);
                Native.SetLogCallback(&ForwardLog);
                Native.DecodeImageOverride = DecodeIosImage;
                Handheld.VibrateOverride = () => unbound_ios_vibrate();
                EditorSession.IsPlaying = true;
                Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.None);
                Application.SetStackTraceLogType(LogType.Warning, StackTraceLogType.None);

                s_DataDir = ReadUtf8(dataDirUtf8);
                string docsDir = ReadUtf8(docsDirUtf8);
                string cacheDir = ReadUtf8(cacheDirUtf8);

                string unboundDir = Path.Combine(s_DataDir, "unbound");
                ProjectInfo.UnboundDirectoryPath = cacheDir;
                ProjectInfo.ProjectPath = Directory.Exists(Path.Combine(unboundDir, "ProjectSettings")) ? unboundDir : "";
                ProjectInfo.UnityVersion = "6000.0.71f1";
                ProjectInfo.AssetsPath = s_DataDir;
                ProjectInfo.StreamingAssetsPathOverride = Path.Combine(s_DataDir, "Raw");
                ProjectInfo.PersistentDataPath = docsDir;
                ProjectInfo.TemporaryCachePathOverride = cacheDir;

                if (metrics != null)
                {
                    string sysVer = ReadUtf8(metrics->SystemVersionUtf8);
                    string model = ReadUtf8(metrics->MachineModelUtf8);
                    string vendorId = ReadUtf8(metrics->VendorIdentifierUtf8);
                    Device.ConfigureIos(
                        sysVer,
                        MapDeviceGeneration(model),
                        vendorId,
                        metrics->LowPowerMode != 0,
                        metrics->IosAppOnMac != 0,
                        metrics->RunsOnSimulator != 0);

                    int w = metrics->ScreenWidth > 0 ? metrics->ScreenWidth : 1179;
                    int h = metrics->ScreenHeight > 0 ? metrics->ScreenHeight : 2556;
                    Screen.SetInitialSize(w, h);
                    Rect safeArea = metrics->SafeAreaWidth > 0f && metrics->SafeAreaHeight > 0f
                        ? new Rect(metrics->SafeAreaX, metrics->SafeAreaY, metrics->SafeAreaWidth, metrics->SafeAreaHeight)
                        : new Rect(0f, 0f, w, h);
                    int bootCutoutCount = metrics->Cutouts != null && metrics->CutoutCount > 0
                        ? Math.Min(metrics->CutoutCount, s_CutoutScratch.Length)
                        : 0;
                    for (int i = 0; i < bootCutoutCount; i++)
                    {
                        ref readonly var c = ref metrics->Cutouts[i];
                        s_CutoutScratch[i] = new Rect(c.X, c.Y, c.Width, c.Height);
                    }
                    Screen.SetMobileDisplayMetrics(
                        w,
                        h,
                        metrics->ScreenDpi > 0f ? metrics->ScreenDpi : 326f,
                        safeArea,
                        new ReadOnlySpan<Rect>(s_CutoutScratch, 0, bootCutoutCount),
                        (ScreenOrientation)metrics->ScreenOrientation);
                }

                // Ensure the `UnityEngine` type-forwarding facade is present in AppDomain.GetAssemblies()
                // for plugins that detect Unity iOS via `Assembly("UnityEngine").GetType("UnityEngine.Application")`.
                try { Assembly.Load("UnityEngine"); } catch { }

                IosScriptRegistry.Initialize();
                var scriptMap = new Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)>(StringComparer.OrdinalIgnoreCase);
                var pluginDllMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                string firstSceneJson = LoadManifest(s_DataDir, scriptMap, pluginDllMap);

                IosRenderBridge.LoadAssetIndex(s_DataDir);
                IosResourceLoader.Initialize(s_DataDir, scriptMap, pluginDllMap);
                IosAudioBridge.Install();
                if (IosResourceLoader.Scenes.Count > 0)
                {
                    ProjectInfo.BuildScenes.Clear();
                    for (int i = 0; i < IosResourceLoader.Scenes.Count; i++)
                    {
                        var sc = IosResourceLoader.Scenes[i];
                        ProjectInfo.BuildScenes.Add((sc.Path, sc.Guid));
                    }
                }

                Time.ResetForPlayMode();
                PlayerLoopDriver.EnsureInitializedForStandalone();
                IosResourceLoader.PreloadPlayerAssets();

                IosScriptRegistry.RunInitializers(RuntimeInitializeLoadType.SubsystemRegistration);
                IosScriptRegistry.RunInitializers(RuntimeInitializeLoadType.AfterAssembliesLoaded);
                IosScriptRegistry.RunInitializers(RuntimeInitializeLoadType.BeforeSplashScreen);
                IosScriptRegistry.RunInitializers(RuntimeInitializeLoadType.BeforeSceneLoad);

                LoadInitialScene(s_DataDir, firstSceneJson, scriptMap);

                Application.Internal_SetFocusState(true);
                Lifecycle.BroadcastByObject(m => m.OnApplicationPause, false);
                Lifecycle.BroadcastByObject(m => m.OnApplicationFocus, true);

                IosScriptRegistry.RunInitializers(RuntimeInitializeLoadType.AfterSceneLoad);
                s_Booted = true;
                return 0;
            }
            catch (Exception e)
            {
                LogDirect(LogType.Exception, $"Unbound iOS managed boot failed: {e}");
                return -1;
            }
        }

        [UnmanagedCallersOnly(EntryPoint = "unbound_ios_managed_tick")]
        public static int Tick(double deltaTime, IosFrameState* frame)
        {
            if (!s_Booted) return 0;
            try
            {
                if (frame != null)
                {
                    int w = frame->ScreenWidth > 0 ? frame->ScreenWidth : Screen.width;
                    int h = frame->ScreenHeight > 0 ? frame->ScreenHeight : Screen.height;
                    Rect safeArea = frame->SafeAreaWidth > 0f && frame->SafeAreaHeight > 0f
                        ? new Rect(frame->SafeAreaX, frame->SafeAreaY, frame->SafeAreaWidth, frame->SafeAreaHeight)
                        : new Rect(0f, 0f, w, h);
                    int cutoutCount = frame->Cutouts != null && frame->CutoutCount > 0
                        ? Math.Min(frame->CutoutCount, s_CutoutScratch.Length)
                        : 0;
                    for (int i = 0; i < cutoutCount; i++)
                    {
                        ref readonly var c = ref frame->Cutouts[i];
                        s_CutoutScratch[i] = new Rect(c.X, c.Y, c.Width, c.Height);
                    }
                    Screen.SetMobileDisplayMetrics(
                        w,
                        h,
                        frame->ScreenDpi > 0f ? frame->ScreenDpi : Screen.dpi,
                        safeArea,
                        new ReadOnlySpan<Rect>(s_CutoutScratch, 0, cutoutCount),
                        (ScreenOrientation)frame->ScreenOrientation);
                    Device.UpdateIosLowPowerMode(frame->LowPowerMode != 0);
                    ApplyTouches(frame->Touches, frame->TouchCount);
                }

                double dt = deltaTime > 0.0 && deltaTime < 1.0 ? deltaTime : (1.0 / 60.0);
                PlayerLoopDriver.StepStandaloneFrame(dt);

                IosRenderBridge.SubmitFrame();

                return PlayerLoopDriver.QuitRequested ? 1 : 0;
            }
            catch (Exception e)
            {
                LogDirect(LogType.Exception, $"Unbound iOS managed tick failed: {e}");
                return 0;
            }
        }

        [UnmanagedCallersOnly(EntryPoint = "unbound_ios_managed_send_message")]
        public static int SendMessage(byte* objUtf8, byte* methodUtf8, byte* msgUtf8)
        {
            if (!s_Booted) return 0;
            try
            {
                string objName = ReadUtf8(objUtf8);
                string methodName = ReadUtf8(methodUtf8);
                string message = ReadUtf8(msgUtf8);
                if (string.IsNullOrEmpty(objName) || string.IsNullOrEmpty(methodName))
                    return 0;

                var go = GameObject.Find(objName);
                if (go == null)
                    return 0;

                go.SendMessage(methodName, message, SendMessageOptions.DontRequireReceiver);
                return 1;
            }
            catch (Exception e)
            {
                LogDirect(LogType.Exception, $"Unbound iOS UnitySendMessage dispatch failed: {e}");
                return 0;
            }
        }

        [UnmanagedCallersOnly(EntryPoint = "unbound_ios_managed_lifecycle")]
        public static void OnLifecycle(int kind, byte* payloadUtf8)
        {
            if (!s_Booted) return;
            try
            {
                switch (kind)
                {
                    case LifecycleDidBecomeActive:
                        Application.Internal_FocusChanged(true);
                        Lifecycle.BroadcastByObject(m => m.OnApplicationPause, false);
                        Lifecycle.BroadcastByObject(m => m.OnApplicationFocus, true);
                        break;
                    case LifecycleWillResignActive:
                        Application.Internal_FocusChanged(false);
                        Lifecycle.BroadcastByObject(m => m.OnApplicationFocus, false);
                        break;
                    case LifecycleDidEnterBackground:
                        Lifecycle.BroadcastByObject(m => m.OnApplicationPause, true);
                        break;
                    case LifecycleWillEnterForeground:
                        Lifecycle.BroadcastByObject(m => m.OnApplicationPause, false);
                        break;
                    case LifecycleOpenUrl:
                    case LifecycleContinueUserActivity:
                        Application.Internal_DeepLink(ReadUtf8(payloadUtf8));
                        break;
                    case LifecycleMemoryWarning:
                        Application.Internal_LowMemory();
                        break;
                    case LifecycleWillTerminate:
                        ShutdownCore();
                        break;
                }
            }
            catch (Exception e)
            {
                LogDirect(LogType.Exception, $"Unbound iOS lifecycle event {kind} failed: {e}");
            }
        }

        [UnmanagedCallersOnly(EntryPoint = "unbound_ios_managed_shutdown")]
        public static void Shutdown() => ShutdownCore();

        static void ShutdownCore()
        {
            if (!s_Booted) return;
            s_Booted = false;
            try
            {
                Lifecycle.BroadcastByObject(m => m.OnApplicationQuit, null);
                Application.Internal_Quitting();
            }
            catch (Exception e)
            {
                LogDirect(LogType.Exception, $"Unbound iOS managed shutdown failed: {e}");
            }
        }

        static void ApplyTouches(IosTouchPoint* nativeTouches, int count)
        {
            if (nativeTouches == null || count <= 0)
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                return;
            }
            int clamped = count > s_TouchScratch.Length ? s_TouchScratch.Length : count;
            for (int i = 0; i < clamped; i++)
            {
                ref readonly var src = ref nativeTouches[i];
                var t = new Touch
                {
                    fingerId = src.FingerId,
                    position = new Vector2(src.PosX, src.PosY),
                    rawPosition = new Vector2(src.RawPosX, src.RawPosY),
                    deltaPosition = new Vector2(src.DeltaX, src.DeltaY),
                    deltaTime = src.DeltaTime,
                    tapCount = src.TapCount,
                    phase = (TouchPhase)src.Phase,
                    pressure = src.Pressure,
                    maximumPossiblePressure = src.MaxPressure,
                    radius = src.Radius,
                    radiusVariance = src.RadiusVariance,
                    type = (TouchType)src.TouchType,
                };
                s_TouchScratch[i] = t;
            }
            Input.SetIosTouches(new ReadOnlySpan<Touch>(s_TouchScratch, 0, clamped));
        }

        static string LoadManifest(
            string dataDir,
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap,
            Dictionary<string, string> pluginDllMap)
        {
            string manifestPath = Path.Combine(dataDir, "unbound", "manifest.json");
            if (!File.Exists(manifestPath))
                manifestPath = Path.Combine(dataDir, "manifest.json");
            if (!File.Exists(manifestPath))
                return null;

            string json = File.ReadAllText(manifestPath);
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;

            if (root.TryGetProperty("product_name", out var prod) && prod.ValueKind == JsonValueKind.String)
                ProjectInfo.ProductName = prod.GetString() ?? "";
            if (root.TryGetProperty("bundle_identifier", out var bid) && bid.ValueKind == JsonValueKind.String)
                ProjectInfo.Identifier = bid.GetString() ?? "";
            if (root.TryGetProperty("version_name", out var ver) && ver.ValueKind == JsonValueKind.String)
                ProjectInfo.BundleVersion = ver.GetString() ?? "1.0";

            if (root.TryGetProperty("script_map", out var sm) && sm.ValueKind == JsonValueKind.Object)
            {
                foreach (var prop in sm.EnumerateObject())
                {
                    string guid = prop.Name;
                    var val = prop.Value;
                    string asm = val.TryGetProperty("assembly", out var a) ? a.GetString() ?? "" : "";
                    string ns = val.TryGetProperty("namespace", out var n) ? n.GetString() ?? "" : "";
                    string cls = val.TryGetProperty("class_name", out var c) ? c.GetString() ?? "" : "";
                    int order = val.TryGetProperty("execution_order", out var o) && o.TryGetInt32(out var ov) ? ov : 0;
                    string fullName = string.IsNullOrEmpty(ns) ? cls : $"{ns}.{cls}";
                    scriptMap[guid] = (asm, fullName, order);
                }
            }

            if (root.TryGetProperty("plugin_dll_guids", out var pdg) && pdg.ValueKind == JsonValueKind.Object)
            {
                foreach (var prop in pdg.EnumerateObject())
                {
                    if (prop.Value.ValueKind == JsonValueKind.String)
                    {
                        string asmName = prop.Value.GetString() ?? "";
                        if (!string.IsNullOrEmpty(asmName))
                            pluginDllMap[prop.Name] = asmName;
                    }
                }
            }

            ProjectInfo.BuildScenes.Clear();
            string firstSceneJson = null;
            if (root.TryGetProperty("packed_scene_descriptors", out var descs) && descs.ValueKind == JsonValueKind.Array)
            {
                foreach (var item in descs.EnumerateArray())
                {
                    if (item.ValueKind == JsonValueKind.String)
                    {
                        string rel = item.GetString();
                        if (!string.IsNullOrEmpty(rel))
                        {
                            if (firstSceneJson == null) firstSceneJson = rel;
                            ProjectInfo.BuildScenes.Add((rel, ""));
                        }
                    }
                }
            }
            if (root.TryGetProperty("root_assemblies", out var rootAsms) && rootAsms.ValueKind == JsonValueKind.Array)
            {
                foreach (var item in rootAsms.EnumerateArray())
                {
                    if (item.ValueKind != JsonValueKind.String) continue;
                    string asmName = item.GetString();
                    if (string.IsNullOrEmpty(asmName)) continue;
                    DiscoverRuntimeInitializers(asmName);
                }
            }
            return firstSceneJson;
        }

        static void DiscoverRuntimeInitializers(string assemblyName)
        {
            try
            {
                var asm = Assembly.Load(assemblyName);
                GameDomain.RegisterStandaloneAssembly(asm);
                const BindingFlags flags = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
                foreach (var type in asm.GetTypes())
                {
                    foreach (var method in type.GetMethods(flags))
                    {
                        if (method.IsGenericMethodDefinition || method.GetParameters().Length != 0)
                            continue;
                        var attrs = method.GetCustomAttributes<RuntimeInitializeOnLoadMethodAttribute>(inherit: true);
                        foreach (var attr in attrs)
                        {
                            var captured = method;
                            IosScriptRegistry.RegisterInitializer(attr.loadType, () => captured.Invoke(null, null));
                        }
                    }
                }
            }
            catch
            {
                // Ignore assemblies that are not present or have no runtime initializers.
            }
        }

        static void LoadInitialScene(
            string dataDir,
            string sceneRelPath,
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap)
        {
            // Prefer loading the full host-packed `.udoc` scene via SceneManagerInternal so
            // Canvas/RectTransform/uGUI/TMP/prefabs/MonoBehaviour references load with full fidelity.
            if (IosResourceLoader.Scenes.Count > 0)
            {
                var first = IosResourceLoader.Scenes[0];
                try
                {
                    UnityEngine.SceneManagement.SceneManagerInternal.LoadPath(
                        first.Path,
                        playModeEntry: true,
                        playModeInitializers: false);
                    return;
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound iOS: packed .udoc scene load failed ({e.InnerException ?? e}); falling back to JSON scene descriptor.");
                }
            }

            string sceneName = "Main";
            string sceneFullPath = null;
            if (!string.IsNullOrEmpty(sceneRelPath))
            {
                string candidate = Path.Combine(dataDir, "unbound", sceneRelPath);
                if (File.Exists(candidate))
                    sceneFullPath = candidate;
            }
            if (sceneFullPath == null)
            {
                string fallback = Path.Combine(dataDir, "unbound", "scenes", "0.scene.json");
                if (File.Exists(fallback))
                    sceneFullPath = fallback;
            }

            if (sceneFullPath == null)
            {
                SceneRegistry.Create(sceneName, "", 0);
                return;
            }

            string json = File.ReadAllText(sceneFullPath);
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;
            if (root.TryGetProperty("name", out var nameEl) && nameEl.ValueKind == JsonValueKind.String)
                sceneName = nameEl.GetString() ?? sceneName;

            var scene = SceneRegistry.Create(sceneName, sceneRelPath ?? sceneName, 0);
            var gameObjects = new Dictionary<long, GameObject>();
            var transforms = new Dictionary<long, Transform>();
            var parentLinks = new List<(Transform Child, long FatherTransformId)>();
            var activeComponents = new List<Component>();

            // Pass 1: Create GameObjects (deserialized state, no lifecycle yet).
            if (root.TryGetProperty("game_objects", out var gosEl) && gosEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var goEl in gosEl.EnumerateArray())
                {
                    long fileId = goEl.TryGetProperty("file_id", out var fid) ? fid.GetInt64() : 0;
                    string goName = goEl.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
                    bool isActive = !goEl.TryGetProperty("is_active", out var act) || act.GetBoolean();
                    int layer = goEl.TryGetProperty("layer", out var lay) && lay.TryGetInt32(out var lv) ? lv : 0;
                    string tag = goEl.TryGetProperty("tag", out var tg) ? tg.GetString() ?? "Untagged" : "Untagged";

                    var go = new GameObject(goName);
                    go.m_Layer = layer;
                    go.AssignSerializedTag(tag);
                    go.m_IsActive = isActive;
                    if (fileId != 0) gameObjects[fileId] = go;
                }
            }

            // Pass 2: Configure Transforms and record parent links.
            if (root.TryGetProperty("transforms", out var trsEl) && trsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var trEl in trsEl.EnumerateArray())
                {
                    long fileId = trEl.TryGetProperty("file_id", out var fid) ? fid.GetInt64() : 0;
                    long goId = trEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    long fatherId = trEl.TryGetProperty("father_id", out var fth) ? fth.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;

                    var tr = go.transform;
                    if (trEl.TryGetProperty("local_position", out var pos))
                        tr.localPosition = ReadVec3(pos, Vector3.zero);
                    if (trEl.TryGetProperty("local_rotation", out var rot))
                        tr.localRotation = ReadQuat(rot, Quaternion.identity);
                    if (trEl.TryGetProperty("local_scale", out var scl))
                        tr.localScale = ReadVec3(scl, Vector3.one);

                    if (fileId != 0) transforms[fileId] = tr;
                    if (fatherId != 0) parentLinks.Add((tr, fatherId));
                }
            }

            foreach (var (child, fatherId) in parentLinks)
            {
                if (transforms.TryGetValue(fatherId, out var parent))
                    child.SetParent(parent, worldPositionStays: false);
            }

            // Pass 3: Attach Cameras.
            if (root.TryGetProperty("cameras", out var camsEl) && camsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var camEl in camsEl.EnumerateArray())
                {
                    long goId = camEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;
                    var cam = (Camera)ComponentFactory.Create(typeof(Camera), go, deserializing: true);
                    cam.m_Enabled = !camEl.TryGetProperty("enabled", out var en) || en.GetBoolean();
                    if (camEl.TryGetProperty("background_color", out var bg))
                        cam.backgroundColor = ReadColor(bg, cam.backgroundColor);
                    if (camEl.TryGetProperty("field_of_view", out var fov) && fov.TryGetSingle(out var fv))
                        cam.fieldOfView = fv;
                    if (camEl.TryGetProperty("orthographic", out var ortho) && ortho.ValueKind is JsonValueKind.True or JsonValueKind.False)
                        cam.orthographic = ortho.GetBoolean();
                    if (camEl.TryGetProperty("orthographic_size", out var osize) && osize.TryGetSingle(out var osv))
                        cam.orthographicSize = osv;
                    if (camEl.TryGetProperty("near_clip", out var near) && near.TryGetSingle(out var nv))
                        cam.nearClipPlane = nv;
                    if (camEl.TryGetProperty("far_clip", out var far) && far.TryGetSingle(out var farv))
                        cam.farClipPlane = farv;
                    if (camEl.TryGetProperty("clear_flags", out var cf) && cf.TryGetInt32(out var cfv))
                        cam.clearFlags = (CameraClearFlags)cfv;
                    if (camEl.TryGetProperty("depth", out var dp) && dp.TryGetSingle(out var dpv))
                        cam.depth = dpv;
                    go.m_Components.Add(cam);
                    if (go.activeInHierarchy) activeComponents.Add(cam);
                }
            }

            // Pass 3b: Attach Lights.
            if (root.TryGetProperty("lights", out var lightsEl) && lightsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var lEl in lightsEl.EnumerateArray())
                {
                    long goId = lEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;
                    var light = (Light)ComponentFactory.Create(typeof(Light), go, deserializing: true);
                    light.m_Enabled = !lEl.TryGetProperty("enabled", out var en) || en.GetBoolean();
                    if (lEl.TryGetProperty("light_type", out var lt) && lt.TryGetInt32(out var ltv))
                        light.type = (LightType)ltv;
                    if (lEl.TryGetProperty("color", out var lc))
                        light.color = ReadColor(lc, Color.white);
                    if (lEl.TryGetProperty("intensity", out var li) && li.TryGetSingle(out var liv))
                        light.intensity = liv;
                    if (lEl.TryGetProperty("range", out var lr) && lr.TryGetSingle(out var lrv))
                        light.range = lrv;
                    if (lEl.TryGetProperty("spot_angle", out var sa) && sa.TryGetSingle(out var sav))
                        light.spotAngle = sav;
                    go.m_Components.Add(light);
                    if (go.activeInHierarchy) activeComponents.Add(light);
                }
            }

            // Pass 3c: Attach MeshFilters.
            if (root.TryGetProperty("mesh_filters", out var mfsEl) && mfsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var mfEl in mfsEl.EnumerateArray())
                {
                    long goId = mfEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;
                    var mf = (MeshFilter)ComponentFactory.Create(typeof(MeshFilter), go, deserializing: true);
                    string mguid = mfEl.TryGetProperty("mesh_guid", out var mg) ? mg.GetString() ?? "" : "";
                    long mfid = mfEl.TryGetProperty("mesh_file_id", out var mfIdEl) ? mfIdEl.GetInt64() : 0;
                    mf.sharedMesh = IosRenderBridge.ResolveMesh(mguid, mfid);
                    go.m_Components.Add(mf);
                    if (go.activeInHierarchy) activeComponents.Add(mf);
                }
            }

            // Pass 3d: Attach MeshRenderers.
            if (root.TryGetProperty("mesh_renderers", out var mrsEl) && mrsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var mrEl in mrsEl.EnumerateArray())
                {
                    long goId = mrEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;
                    var mr = (MeshRenderer)ComponentFactory.Create(typeof(MeshRenderer), go, deserializing: true);
                    mr.m_Enabled = !mrEl.TryGetProperty("enabled", out var en) || en.GetBoolean();
                    if (mrEl.TryGetProperty("material_guids", out var matsEl) && matsEl.ValueKind == JsonValueKind.Array)
                    {
                        var matList = new List<Material>();
                        foreach (var mg in matsEl.EnumerateArray())
                        {
                            string guid = mg.ValueKind == JsonValueKind.String ? mg.GetString() ?? "" : "";
                            matList.Add(IosRenderBridge.ResolveMaterial(guid));
                        }
                        if (matList.Count > 0)
                            mr.m_Materials = matList.ToArray();
                    }
                    go.m_Components.Add(mr);
                    if (go.activeInHierarchy) activeComponents.Add(mr);
                }
            }

            // Pass 3e: Attach SpriteRenderers.
            if (root.TryGetProperty("sprite_renderers", out var srsEl) && srsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var srEl in srsEl.EnumerateArray())
                {
                    long goId = srEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;
                    var sr = (SpriteRenderer)ComponentFactory.Create(typeof(SpriteRenderer), go, deserializing: true);
                    sr.m_Enabled = !srEl.TryGetProperty("enabled", out var en) || en.GetBoolean();
                    string sguid = srEl.TryGetProperty("sprite_guid", out var sg) ? sg.GetString() ?? "" : "";
                    long sfid = srEl.TryGetProperty("sprite_file_id", out var sf) ? sf.GetInt64() : 21300000;
                    sr.sprite = IosRenderBridge.ResolveSprite(sguid, sfid);
                    if (srEl.TryGetProperty("color", out var sc))
                        sr.color = ReadColor(sc, Color.white);
                    if (srEl.TryGetProperty("flip_x", out var fx) && fx.ValueKind is JsonValueKind.True or JsonValueKind.False)
                        sr.flipX = fx.GetBoolean();
                    if (srEl.TryGetProperty("flip_y", out var fy) && fy.ValueKind is JsonValueKind.True or JsonValueKind.False)
                        sr.flipY = fy.GetBoolean();
                    if (srEl.TryGetProperty("sorting_order", out var so) && so.TryGetInt32(out var sov))
                        sr.sortingOrder = sov;
                    go.m_Components.Add(sr);
                    if (go.activeInHierarchy) activeComponents.Add(sr);
                }
            }

            // Pass 4: Attach MonoBehaviours without firing Awake yet, applying serialized fields.
            if (root.TryGetProperty("mono_behaviours", out var mbsEl) && mbsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var mbEl in mbsEl.EnumerateArray())
                {
                    long goId = mbEl.TryGetProperty("game_object_id", out var gid) ? gid.GetInt64() : 0;
                    string guid = mbEl.TryGetProperty("script_guid", out var sg) ? sg.GetString() ?? "" : "";
                    bool enabled = !mbEl.TryGetProperty("enabled", out var en) || en.GetBoolean();
                    if (!gameObjects.TryGetValue(goId, out var go)) continue;

                    string asmName = "";
                    string fullName = "";
                    int execOrder = 0;
                    if (scriptMap.TryGetValue(guid, out var meta))
                    {
                        asmName = meta.Assembly;
                        fullName = meta.FullName;
                        execOrder = meta.ExecutionOrder;
                    }

                    var scriptType = IosScriptRegistry.Resolve(guid, fullName, asmName);
                    if (scriptType == null || !typeof(MonoBehaviour).IsAssignableFrom(scriptType))
                    {
                        Debug.LogWarning($"Unbound iOS: could not resolve MonoBehaviour script guid='{guid}' ({fullName}) on '{go.name}'");
                        continue;
                    }
                    if (execOrder != 0) ScriptMessages.SetExecutionOrder(scriptType, execOrder);

                    var mb = (MonoBehaviour)ComponentFactory.Create(scriptType, go, deserializing: true);
                    mb.m_Enabled = enabled;
                    if (mbEl.TryGetProperty("fields", out var fieldsEl) && fieldsEl.ValueKind == JsonValueKind.Object)
                        ApplySerializedFields(mb, scriptType, fieldsEl);
                    go.m_Components.Add(mb);
                    if (go.activeInHierarchy) activeComponents.Add(mb);
                }
            }

            // Pass 5: Activate all active scene components in Unity ascending instance order (Awake -> OnEnable).
            if (activeComponents.Count > 0)
                Lifecycle.Activate(activeComponents, Lifecycle.ScriptOrder.InstanceIdAscending);
        }

        static void ApplySerializedFields(MonoBehaviour target, Type type, JsonElement fieldsObj)
        {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            foreach (var prop in fieldsObj.EnumerateObject())
            {
                FieldInfo fi = null;
                for (var t = type; t != null && t != typeof(MonoBehaviour); t = t.BaseType)
                {
                    fi = t.GetField(prop.Name, flags | BindingFlags.DeclaredOnly);
                    if (fi != null) break;
                }
                if (fi == null) continue;
                try
                {
                    var ft = fi.FieldType;
                    var val = prop.Value;
                    if (ft == typeof(string) && val.ValueKind == JsonValueKind.String)
                        fi.SetValue(target, val.GetString());
                    else if (ft == typeof(int) && TryReadInt(val, out var iv))
                        fi.SetValue(target, iv);
                    else if (ft == typeof(float) && TryReadFloat(val, out var fv))
                        fi.SetValue(target, fv);
                    else if (ft == typeof(double) && TryReadDouble(val, out var dv))
                        fi.SetValue(target, dv);
                    else if (ft == typeof(bool) && TryReadBool(val, out var bv))
                        fi.SetValue(target, bv);
                }
                catch
                {
                    // Ignore non-matching field conversions during lightweight scene load.
                }
            }
        }

        static bool TryReadInt(JsonElement el, out int value)
        {
            if (el.ValueKind == JsonValueKind.Number && el.TryGetInt32(out value)) return true;
            if (el.ValueKind == JsonValueKind.String && int.TryParse(el.GetString(), NumberStyles.Integer, CultureInfo.InvariantCulture, out value)) return true;
            value = 0;
            return false;
        }

        static bool TryReadFloat(JsonElement el, out float value)
        {
            if (el.ValueKind == JsonValueKind.Number && el.TryGetSingle(out value)) return true;
            if (el.ValueKind == JsonValueKind.String && float.TryParse(el.GetString(), NumberStyles.Float, CultureInfo.InvariantCulture, out value)) return true;
            value = 0f;
            return false;
        }

        static bool TryReadDouble(JsonElement el, out double value)
        {
            if (el.ValueKind == JsonValueKind.Number && el.TryGetDouble(out value)) return true;
            if (el.ValueKind == JsonValueKind.String && double.TryParse(el.GetString(), NumberStyles.Float, CultureInfo.InvariantCulture, out value)) return true;
            value = 0.0;
            return false;
        }

        static bool TryReadBool(JsonElement el, out bool value)
        {
            if (el.ValueKind == JsonValueKind.True) { value = true; return true; }
            if (el.ValueKind == JsonValueKind.False) { value = false; return true; }
            if (el.ValueKind == JsonValueKind.Number && el.TryGetInt32(out var iv)) { value = iv != 0; return true; }
            if (el.ValueKind == JsonValueKind.String)
            {
                string s = el.GetString();
                if (s == "1" || string.Equals(s, "true", StringComparison.OrdinalIgnoreCase)) { value = true; return true; }
                if (s == "0" || string.Equals(s, "false", StringComparison.OrdinalIgnoreCase)) { value = false; return true; }
            }
            value = false;
            return false;
        }

        static Vector3 ReadVec3(JsonElement el, Vector3 fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 3) return fallback;
            return new Vector3(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle());
        }

        static Quaternion ReadQuat(JsonElement el, Quaternion fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 4) return fallback;
            return new Quaternion(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle(), el[3].GetSingle());
        }

        static Color ReadColor(JsonElement el, Color fallback)
        {
            if (el.ValueKind != JsonValueKind.Array || el.GetArrayLength() < 4) return fallback;
            return new Color(el[0].GetSingle(), el[1].GetSingle(), el[2].GetSingle(), el[3].GetSingle());
        }

        static DeviceGeneration MapDeviceGeneration(string model)
        {
            if (string.IsNullOrEmpty(model)) return DeviceGeneration.Unknown;
            return model switch
            {
                "iPhone14,7" => DeviceGeneration.iPhone14,
                "iPhone14,8" => DeviceGeneration.iPhone14Plus,
                "iPhone15,2" => DeviceGeneration.iPhone14Pro,
                "iPhone15,3" => DeviceGeneration.iPhone14ProMax,
                "iPhone15,4" => DeviceGeneration.iPhone15,
                "iPhone15,5" => DeviceGeneration.iPhone15Plus,
                "iPhone16,1" => DeviceGeneration.iPhone15Pro,
                "iPhone16,2" => DeviceGeneration.iPhone15ProMax,
                "iPhone17,3" => DeviceGeneration.iPhone16,
                "iPhone17,4" => DeviceGeneration.iPhone16Plus,
                "iPhone17,1" => DeviceGeneration.iPhone16Pro,
                "iPhone17,2" => DeviceGeneration.iPhone16ProMax,
                "iPhone17,5" => DeviceGeneration.iPhone16e,
                _ when model.StartsWith("iPhone", StringComparison.Ordinal) => DeviceGeneration.iPhoneUnknown,
                _ when model.StartsWith("iPad", StringComparison.Ordinal) => DeviceGeneration.iPadUnknown,
                _ when model.StartsWith("iPod", StringComparison.Ordinal) => DeviceGeneration.iPodTouchUnknown,
                _ => DeviceGeneration.Unknown,
            };
        }
    }
}
