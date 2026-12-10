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
    public string FirstScene { get; set; } = "";
    public int ScreenWidth { get; set; } = 1080;
    public int ScreenHeight { get; set; } = 1920;
    public List<AndroidSceneEntry> BuildScenes { get; set; } = new();
    public List<AndroidAssemblyEntry> Assemblies { get; set; } = new();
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

/// <summary>
/// Native entry points invoked by <c>libunbound.so</c> via <c>coreclr_create_delegate</c>.
/// Boots Unbound's managed <c>UnityEngine</c> runtime on Android, enables the live JNI bridge,
/// loads game assemblies and the initial scene, runs the Unity player loop each frame, and submits
/// active camera and mesh draw state to <c>unbound-android</c>'s <c>wgpu</c> renderer.
/// </summary>
public static unsafe class AndroidEntry
{
    const string Lib = "unbound";

    static readonly JsonSerializerOptions s_Json = new()
    {
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    static readonly Dictionary<int, (int PosVer, int IdxVer)> s_UploadedMeshes = new();
    static float[] s_VertexScratch = Array.Empty<float>();
    static uint[] s_IndexScratch = Array.Empty<uint>();
    static readonly byte[] s_EmptyKeys = new byte[64];
    static bool s_Initialized;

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

    [DllImport(Lib, EntryPoint = "unbound_android_plugin_load", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativePluginLoad(void* loadFn);

    [DllImport(Lib, EntryPoint = "unbound_android_jobs_api", CallingConvention = CallingConvention.Cdecl)]
    static extern void* NativeJobsApi();

    [DllImport(Lib, EntryPoint = "unbound_android_world_api", CallingConvention = CallingConvention.Cdecl)]
    static extern void* NativeWorldApi();

    [DllImport(Lib, EntryPoint = "unbound_android_begin_frame_scene", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeBeginFrameScene(float r, float g, float b, float a, float* viewProj16);

    [DllImport(Lib, EntryPoint = "unbound_android_submit_mesh_draw", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeSubmitMeshDraw(
        ulong meshId,
        float* vertices,
        uint vertexCount,
        uint* indices,
        uint indexCount,
        float* model16,
        float* color4);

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

    /// <summary>Entry point executed once via <c>coreclr_execute_assembly</c> to register the
    /// <c>[UnmanagedCallersOnly]</c> lifecycle callbacks with <c>libunbound.so</c>.</summary>
    public static int Main(string[] args)
    {
        NativeRegisterHostCallbacks(&Initialize, &Tick, &DeliverMessage, &Shutdown);
        return 0;
    }

    /// <summary>Called once from <c>libunbound.so</c> after <c>coreclr_execute_assembly</c>.</summary>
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

            GraphicsDeviceProfile.Select(
                string.IsNullOrEmpty(cfg.GraphicsDevice) ? "Vulkan" : cfg.GraphicsDevice,
                "Direct");

            // Enable real JNI P/Invoke bridge + proxy & UnitySendMessage callbacks into libunbound.so.
            AndroidBridge.EnsureInitialized();

            Time.SetFixedDeltaTime(0.02f);
            Screen.SetInitialSize(Math.Max(cfg.ScreenWidth, 1), Math.Max(cfg.ScreenHeight, 1));
            SeedBuiltinPrimitiveMeshes();

            ProjectInfo.BuildScenes.Clear();
            foreach (var s in cfg.BuildScenes)
                ProjectInfo.BuildScenes.Add((s.Path, ""));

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

            EditorSession.IsPlaying = true;
            PlayerLoopDriver.Boot(cfg.FirstScene);

            s_Initialized = true;
            LogInfo($"Unbound.AndroidHost: initialized ({cfg.ProductName}, assemblies={gameAssemblies.Count}, scene='{cfg.FirstScene}', jni={AndroidBridge.IsActive})");
            return 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Initialize failed: {e}");
            return 1;
        }
    }

    /// <summary>Advances the Unity player loop by one frame and submits camera + meshes to wgpu.</summary>
    [UnmanagedCallersOnly]
    public static int Tick(float deltaTime, int screenWidth, int screenHeight)
    {
        if (!s_Initialized) return 0;
        try
        {
            AndroidBridge.DrainMainThreadActions();

            double dt = deltaTime > 0f && float.IsFinite(deltaTime) ? Math.Min(deltaTime, 0.25) : 1.0 / 60.0;
            fixed (byte* keysPtr = s_EmptyKeys)
            {
                var input = new FrameInput
                {
                    RealDeltaTime = dt,
                    ScreenWidth = Math.Max(screenWidth, 1),
                    ScreenHeight = Math.Max(screenHeight, 1),
                    Focused = 1,
                    Keys = keysPtr,
                    Paced = 1,
                };
                PlayerLoopDriver.Tick(&input);
            }

            SubmitSceneForRender(Math.Max(screenWidth, 1), Math.Max(screenHeight, 1));
            return PlayerLoopDriver.QuitRequested ? 1 : 0;
        }
        catch (Exception e)
        {
            LogError($"Unbound.AndroidHost: Tick failed: {e}");
            return 0;
        }
    }

    /// <summary>Delivers a <c>UnityPlayer.UnitySendMessage(gameObject, method, message)</c> call.</summary>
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

    /// <summary>Runs Unity quit/destroy callbacks on Activity teardown.</summary>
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
        return cfg;
    }

    static void SeedBuiltinPrimitiveMeshes()
    {
        // Standard Unity built-in primitive mesh file IDs (ClassID 43 = Mesh).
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

        // Seed common Unity built-in shaders so Shader.Find("Standard") and default materials resolve.
        long shaderFileId = 46;
        foreach (string shaderName in new[]
        {
            "Standard",
            "Unlit/Color",
            "Unlit/Texture",
            "Sprites/Default",
            "UI/Default",
            "Hidden/InternalErrorShader",
        })
        {
            BuiltinShaders.ExtraNames[shaderFileId++] = shaderName;
            Shader.Register(BuiltinShaders.Internal(shaderName));
        }
    }

    static void SubmitSceneForRender(int width, int height)
    {
        float aspect = (float)width / Math.Max(height, 1);
        Color clear = new Color(0.19215687f, 0.3019608f, 0.4745098f, 1f);
        Matrix4x4 viewProj;

        Camera? cam = Camera.main;
        if (cam == null)
        {
            var all = Camera.allCameras;
            if (all.Length > 0) cam = all[0];
        }

        if (cam != null)
        {
            clear = cam.backgroundColor;
            Matrix4x4 proj = BuildWgpuProjection(cam, aspect);
            viewProj = proj * cam.worldToCameraMatrix;
        }
        else
        {
            Matrix4x4 proj = BuildWgpuPerspective(60f * Mathf.Deg2Rad, aspect, 0.1f, 1000f);
            Matrix4x4 view = Matrix4x4.TRS(new Vector3(0f, 0f, -5f), Quaternion.identity, Vector3.one).inverse;
            // Convert Unity left-handed view (+Z forward) to camera space (-Z forward).
            view.m20 = -view.m20; view.m21 = -view.m21; view.m22 = -view.m22; view.m23 = -view.m23;
            viewProj = proj * view;
        }

        float* vp = stackalloc float[16];
        WriteMatrixColumnMajor(in viewProj, vp);
        NativeBeginFrameScene(clear.r, clear.g, clear.b, clear.a, vp);

        float* modelBuf = stackalloc float[16];
        float* colorBuf = stackalloc float[4];

        foreach (var renderer in RenderRegistry.Renderers)
        {
            if (renderer is not MeshRenderer mr) continue;
            if (!mr.enabled || !mr.gameObject.activeInHierarchy) continue;
            var mf = mr.GetComponent<MeshFilter>();
            if (mf == null) continue;
            var mesh = mf.sharedMesh;
            if (mesh == null) continue;

            int meshKey = mesh.GetInstanceID();
            ulong meshId = unchecked((ulong)(uint)meshKey);
            bool needUpload = !s_UploadedMeshes.TryGetValue(meshKey, out var ver)
                || ver.PosVer != mesh.m_PositionsVersion
                || ver.IdxVer != mesh.m_IndicesVersion;

            uint vertCount = 0;
            uint idxCount = 0;
            if (needUpload)
            {
                var verts = mesh.m_Vertices;
                if (verts == null || verts.Length == 0) continue;
                var normals = mesh.m_Normals;
                var tris = mesh.triangles;
                if (tris == null || tris.Length < 3) continue;

                vertCount = (uint)verts.Length;
                int vFloats = verts.Length * 6;
                if (s_VertexScratch.Length < vFloats) s_VertexScratch = new float[vFloats];
                for (int i = 0; i < verts.Length; i++)
                {
                    int o = i * 6;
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
                        s_VertexScratch[o + 4] = 1f;
                        s_VertexScratch[o + 5] = 0f;
                    }
                }

                idxCount = (uint)tris.Length;
                if (s_IndexScratch.Length < tris.Length) s_IndexScratch = new uint[tris.Length];
                for (int i = 0; i < tris.Length; i++) s_IndexScratch[i] = (uint)tris[i];

                s_UploadedMeshes[meshKey] = (mesh.m_PositionsVersion, mesh.m_IndicesVersion);
            }

            var localToWorld = mr.transform.localToWorldMatrix;
            WriteMatrixColumnMajor(in localToWorld, modelBuf);

            Color col = Color.white;
            var mat = mr.sharedMaterial;
            if (mat != null)
            {
                if (mat.HasProperty("_BaseColor")) col = mat.GetColor("_BaseColor");
                else if (mat.HasProperty("_Color")) col = mat.GetColor("_Color");
                else col = mat.color;
            }
            colorBuf[0] = col.r;
            colorBuf[1] = col.g;
            colorBuf[2] = col.b;
            colorBuf[3] = col.a;

            if (needUpload)
            {
                fixed (float* vPtr = s_VertexScratch)
                fixed (uint* iPtr = s_IndexScratch)
                    NativeSubmitMeshDraw(meshId, vPtr, vertCount, iPtr, idxCount, modelBuf, colorBuf);
            }
            else
            {
                NativeSubmitMeshDraw(meshId, null, 0, null, 0, modelBuf, colorBuf);
            }
        }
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
