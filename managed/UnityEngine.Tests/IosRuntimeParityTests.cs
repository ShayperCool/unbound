using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEngine.LowLevel;
using Xunit;
using PL = UnityEngine.PlayerLoop;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class IosRuntimeParityTests
    {
        struct CustomEarlySystem { }
        struct CustomUpdateSystem { }
        struct CustomPostLateSystem { }

        [Fact]
        public void StandalonePlayerLoopInitializesMeasuredProfileAndRunsCustomDelegates()
        {
            var prevLoop = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
            var prevPlaying = EditorSession.IsPlaying;
            var savedTime = new Dictionary<System.Reflection.FieldInfo, object>();
            foreach (var field in typeof(Time).GetFields(System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic))
                if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive) savedTime[field] = field.GetValue(null);
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var enteredField = typeof(PlayerLoopDriver).GetField("s_EnteredPlayMode", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var animEntryField = typeof(AnimationSystem).GetField("s_PlayModeEntry", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var prevBooted = bootedField?.GetValue(null);
            var prevEntered = enteredField?.GetValue(null);
            var prevAnimEntry = animEntryField?.GetValue(null);
            try
            {
                EditorSession.IsPlaying = true;
                Time.ResetForPlayMode();
                PlayerLoopDriver.EnsureInitializedForStandalone();

                var defaultLoop = LowLevel.PlayerLoop.GetDefaultPlayerLoop();
                Assert.NotNull(defaultLoop.subSystemList);
                Assert.True(defaultLoop.subSystemList.Length >= 8);

                var current = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
                var log = new List<string>();
                for (int i = 0; i < current.subSystemList.Length; i++)
                {
                    var phase = current.subSystemList[i];
                    if (phase.type == typeof(PL.EarlyUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomEarlySystem), updateDelegate = () => log.Add("early") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.Update))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomUpdateSystem), updateDelegate = () => log.Add("update") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.PostLateUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomPostLateSystem), updateDelegate = () => log.Add("postlate") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                }
                LowLevel.PlayerLoop.SetPlayerLoop(current);

                PlayerLoopDriver.StepStandaloneFrame(1.0 / 60.0);

                Assert.Equal(new[] { "early", "update", "postlate" }, log);
            }
            finally
            {
                foreach (var kv in savedTime) kv.Key.SetValue(null, kv.Value);
                if (bootedField != null && prevBooted != null) bootedField.SetValue(null, prevBooted);
                if (enteredField != null && prevEntered != null) enteredField.SetValue(null, prevEntered);
                if (animEntryField != null && prevAnimEntry != null) animEntryField.SetValue(null, prevAnimEntry);
                LowLevel.PlayerLoop.SetPlayerLoop(prevLoop);
                EditorSession.IsPlaying = prevPlaying;
            }
        }

        [Fact]
        public void PackedResourcesLoadLoadAllAndLoadAsyncWorkWithoutNativeConnection()
        {
            var prevFinder = Resources.PackedFinder;
            var prevInfo = AssetDatabaseRuntime.InfoOverride;
            AssetDatabaseRuntime.Importers.TryGetValue("text", out var prevTextImporter);
            string tmpDir = Path.Combine(Path.GetTempPath(), $"unbound-ios-res-test-{Guid.NewGuid():N}");
            Directory.CreateDirectory(tmpDir);
            string configFile = Path.Combine(tmpDir, "config.txt");
            string itemFile = Path.Combine(tmpDir, "item.txt");
            File.WriteAllText(configFile, "hello-packed-resources");
            File.WriteAllText(itemFile, "nested-item");

            string guidConfig = Guid.NewGuid().ToString("N");
            string guidItem = Guid.NewGuid().ToString("N");
            try
            {
                var table = new List<(string ResPath, string Guid, string AssetPath, string File)>
                {
                    ("Config/Main", guidConfig, "Assets/Resources/Config/Main.txt", configFile),
                    ("Config/Sub/Item", guidItem, "Assets/Resources/Config/Sub/Item.txt", itemFile),
                };

                Resources.PackedFinder = (query, folder) =>
                {
                    var found = new List<(string, string)>();
                    string prefix = string.IsNullOrEmpty(query) ? "" : query + "/";
                    foreach (var row in table)
                    {
                        if (!folder)
                        {
                            if (string.Equals(row.ResPath, query, StringComparison.OrdinalIgnoreCase))
                                found.Add((row.Guid, row.AssetPath));
                        }
                        else if (string.IsNullOrEmpty(query)
                            || string.Equals(row.ResPath, query, StringComparison.OrdinalIgnoreCase)
                            || row.ResPath.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                        {
                            found.Add((row.Guid, row.AssetPath));
                        }
                    }
                    return found;
                };

                AssetDatabaseRuntime.InfoOverride = guid =>
                {
                    foreach (var row in table)
                    {
                        if (string.Equals(row.Guid, guid, StringComparison.OrdinalIgnoreCase))
                        {
                            return new AssetDatabaseRuntime.AssetInfo
                            {
                                Guid = row.Guid,
                                Path = row.AssetPath,
                                File = row.File,
                                Kind = "text",
                            };
                        }
                    }
                    throw new InvalidOperationException("not found: " + guid);
                };

                AssetDatabaseRuntime.Importers["text"] = info =>
                {
                    var textAsset = new TextAsset(info.File, Path.GetFileNameWithoutExtension(info.Path), new FileInfo(info.File).Length);
                    var lf = new LoadedFile { MainObject = textAsset };
                    lf.Objects[4900000] = textAsset;
                    return lf;
                };

                var loaded = Resources.Load<TextAsset>("Config/Main");
                Assert.NotNull(loaded);
                Assert.Equal("hello-packed-resources", loaded.text);

                // Missing resource returns null cleanly instead of throwing native-not-connected.
                Assert.Null(Resources.Load<TextAsset>("Does/Not/Exist"));

                var all = Resources.LoadAll<TextAsset>("Config");
                Assert.Equal(2, all.Length);

                var req = Resources.LoadAsync<TextAsset>("Config/Sub/Item");
                Assert.NotNull(req);
                var asyncAsset = Assert.IsType<TextAsset>(req.asset);
                Assert.Equal("nested-item", asyncAsset.text);
            }
            finally
            {
                AssetDatabaseRuntime.Invalidate(guidConfig);
                AssetDatabaseRuntime.Invalidate(guidItem);
                Resources.PackedFinder = prevFinder;
                AssetDatabaseRuntime.InfoOverride = prevInfo;
                if (prevTextImporter != null) AssetDatabaseRuntime.Importers["text"] = prevTextImporter;
                else AssetDatabaseRuntime.Importers.Remove("text");
                try { Directory.Delete(tmpDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void IosTouchesDriveInputTouchesAndSimulatedMouseButtons()
        {
            bool prevSim = Input.simulateMouseWithTouches;
            try
            {
                Input.simulateMouseWithTouches = true;
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);

                var began = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(120f, 340f), phase = TouchPhase.Began },
                };
                Input.SetIosTouches(began);
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(new Vector2(120f, 340f), Input.GetTouch(0).position);
                Assert.Equal(new Vector3(120f, 340f, 0f), Input.mousePosition);
                Assert.True(Input.GetMouseButton(0));
                Assert.True(Input.GetMouseButtonDown(0));
                Assert.False(Input.GetMouseButtonUp(0));

                var moved = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(150f, 360f), deltaPosition = new Vector2(30f, 20f), phase = TouchPhase.Moved },
                };
                Input.SetIosTouches(moved);
                Assert.True(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonDown(0));
                Assert.Equal(new Vector3(150f, 360f, 0f), Input.mousePosition);

                var ended = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(150f, 360f), phase = TouchPhase.Ended },
                };
                Input.SetIosTouches(ended);
                Assert.False(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonDown(0));
                Assert.True(Input.GetMouseButtonUp(0));

                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Assert.Equal(0, Input.touchCount);
                Assert.False(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonUp(0));
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.simulateMouseWithTouches = prevSim;
            }
        }

        [Fact]
        public void HeadlessAssetDatabaseImportAndRefreshWorkWithoutNativeConnection()
        {
            string prevProject = ProjectInfo.ProjectPath;
            string tmpProj = Path.Combine(Path.GetTempPath(), $"unbound-headless-adb-{Guid.NewGuid():N}");
            Directory.CreateDirectory(Path.Combine(tmpProj, "Assets"));
            try
            {
                ProjectInfo.ProjectPath = tmpProj;
                UnityEditor.AssetDatabase.Invalidate();

                var mat = new Material(Shader.Find("Standard") ?? Shader.Create("Standard", 2000));
                UnityEditor.AssetDatabase.CreateAsset(mat, "Assets/HeadlessMat.mat");

                Assert.True(File.Exists(Path.Combine(tmpProj, "Assets", "HeadlessMat.mat")));
                Assert.True(File.Exists(Path.Combine(tmpProj, "Assets", "HeadlessMat.mat.meta")));

                string guid = UnityEditor.AssetDatabase.AssetPathToGUID("Assets/HeadlessMat.mat");
                Assert.Equal(32, guid.Length);

                // Refresh must succeed cleanly without Native.IsReady.
                UnityEditor.AssetDatabase.Refresh();
                Assert.Equal("Assets/HeadlessMat.mat", UnityEditor.AssetDatabase.GUIDToAssetPath(guid));
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProject;
                UnityEditor.AssetDatabase.Invalidate();
                try { Directory.Delete(tmpProj, recursive: true); } catch { }
            }
        }

        [Fact]
        public void NativeAotSafeHexArrayAndStandaloneJobSystemWorkWithoutNativeApi()
        {
            var ints = (int[])Unbound.Runtime.BuiltinReaders.HexArray("010000002a000000", typeof(int));
            Assert.Equal(new[] { 1, 42 }, ints);

            Unbound.Runtime.Jobs.JobSystem.Flush();
            Assert.True(Unbound.Runtime.Jobs.JobSystem.ProcessorCount >= 1);
            Assert.True(Unbound.Runtime.Jobs.JobSystem.MaximumWorkers >= 1);
        }

        [Fact]
        public void OfflineBuiltinMaterialAndProjectShaderOverridesWorkWithoutNativeConnection()
        {
            var prevMatOverride = Unbound.Runtime.BuiltinSpriteData.MaterialOverride;
            var prevShaderOverride = Unbound.Runtime.ProjectShaders.FindOverride;
            try
            {
                Shader customShader = null;
                Unbound.Runtime.ProjectShaders.FindOverride = name =>
                {
                    if (name == "Custom/TestIosOfflineShader")
                    {
                        customShader ??= Shader.Create(name, 3000);
                        return customShader;
                    }
                    return null;
                };
                var found = Shader.Find("Custom/TestIosOfflineShader");
                Assert.NotNull(found);
                Assert.Same(customShader, found);

                Material fallbackMat = null;
                Unbound.Runtime.BuiltinSpriteData.MaterialOverride = (guid, fileId, name) =>
                {
                    fallbackMat = new Material(found) { name = name };
                    return fallbackMat;
                };
                var loaded = Unbound.Runtime.BuiltinSpriteData.LoadMaterial("0000000000000000f000000000000000", 10754, "Sprites-Default");
                Assert.NotNull(loaded);
                Assert.Same(fallbackMat, loaded);
                Assert.Equal("Sprites-Default", loaded.name);
            }
            finally
            {
                Unbound.Runtime.BuiltinSpriteData.MaterialOverride = prevMatOverride;
                Unbound.Runtime.ProjectShaders.FindOverride = prevShaderOverride;
            }
        }

        [Fact]
        public void PInvokeCallbackPinnerEmitsPinHelperOnlyWhenEnabled()
        {
            string tmpDir = Path.Combine(Path.GetTempPath(), $"unbound-pinvoke-pin-{Guid.NewGuid():N}");
            Directory.CreateDirectory(tmpDir);
            try
            {
                string srcPath = Path.Combine(tmpDir, "NativePluginBridge.cs");
                File.WriteAllText(srcPath, """
                    using System.Runtime.InteropServices;

                    public static class NativePluginBridge
                    {
                        private delegate void Callback(string payload);

                        [DllImport("__Internal")]
                        private static extern void _RegisterCallback(Callback cb);

                        static NativePluginBridge()
                        {
                            _RegisterCallback(OnNativeEvent);
                            System.Delegate boxed = (Callback)OnNativeEvent;
                            _ = Marshal.GetFunctionPointerForDelegate(boxed);
                        }

                        private static void OnNativeEvent(string payload) { }
                    }
                    """);

                var bclSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
                {
                    typeof(object).Assembly.Location,
                    typeof(System.Runtime.InteropServices.DllImportAttribute).Assembly.Location,
                    typeof(System.Collections.Generic.List<>).Assembly.Location,
                };
                string runtimeDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
                string sysRuntime = Path.Combine(runtimeDir, "System.Runtime.dll");
                if (File.Exists(sysRuntime)) bclSet.Add(sysRuntime);
                var bclRefs = new List<string>(bclSet);

                var compiler = new Unbound.Compiler.CompilerService();
                var baseReq = new Unbound.Compiler.CompileRequest
                {
                    CacheDir = Path.Combine(tmpDir, "cache"),
                    LanguageVersion = "11.0",
                    BclReferences = bclRefs,
                    ProjectPath = tmpDir,
                    Assemblies = new List<Unbound.Compiler.AssemblySpec>
                    {
                        new Unbound.Compiler.AssemblySpec
                        {
                            Name = "TestNativeBridge",
                            Sources = new List<string> { srcPath },
                            NoEngineReferences = true,
                        },
                    },
                };

                baseReq.PinPinvokeCallbacks = false;
                var unpinned = compiler.Compile(baseReq);
                Assert.Equal(0, unpinned.Failed);
                string unpinnedDll = unpinned.Assemblies[0].Dll!;
                Assert.True(File.Exists(unpinnedDll));
                byte[] unpinnedBytes = File.ReadAllBytes(unpinnedDll);
                Assert.DoesNotContain("__UnboundIos", System.Text.Encoding.ASCII.GetString(unpinnedBytes));

                baseReq.PinPinvokeCallbacks = true;
                var pinned = compiler.Compile(baseReq);
                Assert.Equal(0, pinned.Failed);
                string pinnedDll = pinned.Assemblies[0].Dll!;
                Assert.True(File.Exists(pinnedDll));
                Assert.NotEqual(unpinnedDll, pinnedDll);
                byte[] pinnedBytes = File.ReadAllBytes(pinnedDll);
                Assert.Contains("__UnboundIos", System.Text.Encoding.ASCII.GetString(pinnedBytes));
            }
            finally
            {
                try { Directory.Delete(tmpDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void PInvokeCallbackPinnerRewritesGenericDelegatesStructTypeOfAndMonoHash()
        {
            string tmpDir = Path.Combine(Path.GetTempPath(), $"unbound-pinvoke-gen-{Guid.NewGuid():N}");
            Directory.CreateDirectory(tmpDir);
            try
            {
                string srcPath = Path.Combine(tmpDir, "NativeInteropSample.cs");
                File.WriteAllText(srcPath, """
                    using System;
                    using System.Runtime.InteropServices;

                    public struct NativePayload
                    {
                        public int Flags;
                        public IntPtr Handle;
                    }

                    public ref struct LocalSpanWrapper
                    {
                        public int Length;
                    }

                    public static class NativeInteropSample
                    {
                        [DllImport("__Internal")]
                        private static extern void _InitLoader(Action<IntPtr, IntPtr> onSuccess, Action<IntPtr> onError);

                        public static void Register(Action<IntPtr, IntPtr> ok, Action<IntPtr> err)
                        {
                            _InitLoader(ok, err);
                        }

                        public static IntPtr GetCallbackPtr(Action<IntPtr> cb)
                        {
                            return Marshal.GetFunctionPointerForDelegate(cb);
                        }

                        public static int PayloadSize()
                        {
                            return Marshal.SizeOf(typeof(NativePayload));
                        }

                        public static int HashKey(string value)
                        {
                            return value.GetHashCode();
                        }

                        public static Type LoadFacadeType(string asmName, string typeName)
                        {
                            var asm = System.Reflection.Assembly.Load(asmName);
                            return asm?.GetType(typeName);
                        }
                    }
                    """);

                var bclSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
                {
                    typeof(object).Assembly.Location,
                    typeof(System.Runtime.InteropServices.DllImportAttribute).Assembly.Location,
                    typeof(List<>).Assembly.Location,
                };
                string runtimeDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
                string sysRuntime = Path.Combine(runtimeDir, "System.Runtime.dll");
                if (File.Exists(sysRuntime)) bclSet.Add(sysRuntime);

                var compiler = new Unbound.Compiler.CompilerService();
                var req = new Unbound.Compiler.CompileRequest
                {
                    CacheDir = Path.Combine(tmpDir, "cache"),
                    LanguageVersion = "11.0",
                    BclReferences = new List<string>(bclSet),
                    ProjectPath = tmpDir,
                    PinPinvokeCallbacks = true,
                    Assemblies = new List<Unbound.Compiler.AssemblySpec>
                    {
                        new Unbound.Compiler.AssemblySpec
                        {
                            Name = "TestNativeInteropGen",
                            Sources = new List<string> { srcPath },
                            NoEngineReferences = true,
                        },
                    },
                };

                var res = compiler.Compile(req);
                Assert.Equal(0, res.Failed);
                string dllPath = res.Assemblies[0].Dll!;
                Assert.True(File.Exists(dllPath));

                var asm = System.Reflection.Assembly.LoadFrom(dllPath);
                var sampleType = asm.GetType("NativeInteropSample")!;

                // 1. Synthesized non-generic delegate and wrapper must exist in __UnboundIos.
                Assert.NotNull(asm.GetType("__UnboundIos.__Del_0"));
                Assert.NotNull(asm.GetType("__UnboundIos.__Pin")!.GetMethod("__Wrap_0", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static));

                // 2. Original generic-delegate [DllImport] became a managed wrapper forwarding to a non-generic extern.
                var wrapper = sampleType.GetMethod("_InitLoader", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!;
                Assert.Equal(0, (int)(wrapper.Attributes & System.Reflection.MethodAttributes.PinvokeImpl));
                var externMethod = sampleType.GetMethod("__UnboundExtern__InitLoader_0", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
                Assert.NotNull(externMethod);
                Assert.NotEqual(0, (int)(externMethod!.Attributes & System.Reflection.MethodAttributes.PinvokeImpl));

                // 3. Marshal.GetFunctionPointerForDelegate(Action<IntPtr>) succeeds without ArgumentException.
                var getPtr = sampleType.GetMethod("GetCallbackPtr")!;
                IntPtr fp = (IntPtr)getPtr.Invoke(null, new object[] { new Action<IntPtr>(_ => { }) })!;
                Assert.NotEqual(IntPtr.Zero, fp);

                // 4. Marshal.SizeOf(typeof(NativePayload)) succeeds via StructType<NativePayload>().
                var sizeMethod = sampleType.GetMethod("PayloadSize")!;
                int sz = (int)sizeMethod.Invoke(null, null)!;
                Assert.True(sz >= 8);

                // 5. string.GetHashCode() redirected to deterministic inline __UnboundIos.__Pin.StringHash
                //    even without referencing UnityEngine/Unbound.MonoString (matching Addressables catalog.bin).
                var hashMethod = sampleType.GetMethod("HashKey")!;
                int h = (int)hashMethod.Invoke(null, new object[] { "ContentCatalogData" })!;
                Assert.Equal(233015618, h);
                Assert.Equal(Unbound.MonoString.GetHashCode("ContentCatalogData"), h);

                // 6. Assembly.Load(string) resolves Mono/facade assembly names cleanly.
                var loadFacade = sampleType.GetMethod("LoadFacadeType")!;
                var strType = (Type)loadFacade.Invoke(null, new object[] { "mscorlib, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089", "System.String" })!;
                Assert.Equal(typeof(string), strType);
            }
            finally
            {
                try { Directory.Delete(tmpDir, recursive: true); } catch { }
            }
        }
    }
}
