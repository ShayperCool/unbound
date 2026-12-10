using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class AndroidRuntimeParityTests
    {
        static YNode Scalar(string value) => new YNode { Kind = YKind.Scalar, Scalar = value };

        static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };

        static YNode Map(params (string Key, YNode Value)[] entries)
        {
            var keys = new string[entries.Length];
            var vals = new YNode[entries.Length];
            for (int i = 0; i < entries.Length; i++)
            {
                keys[i] = entries[i].Key;
                vals[i] = entries[i].Value;
            }
            return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
        }

        static YNode Ref(long fileId) => Map(("fileID", Scalar(fileId.ToString())));

        [Fact]
        public void PrefabAsset_RootComponentResolvesWhenChildAppearsBeforeRootInYaml()
        {
            // Reproduces a prefab where a child GameObject document appears before the root
            // GameObject (m_Father: 0) that owns the requested Component.
            var childGo = new YDocument
            {
                ClassId = 1,
                FileId = 100,
                TypeName = "GameObject",
                Body = Map(
                    ("m_Name", Scalar("ChildButton")),
                    ("m_Component", Seq(Map(("component", Ref(200))))),
                    ("m_IsActive", Scalar("1"))),
            };
            var childTr = new YDocument
            {
                ClassId = 4,
                FileId = 200,
                TypeName = "Transform",
                Body = Map(
                    ("m_GameObject", Ref(100)),
                    ("m_Father", Ref(400)),
                    ("m_Children", Seq())),
            };
            var rootGo = new YDocument
            {
                ClassId = 1,
                FileId = 300,
                TypeName = "GameObject",
                Body = Map(
                    ("m_Name", Scalar("RootView")),
                    ("m_Component", Seq(Map(("component", Ref(400))), Map(("component", Ref(500))))),
                    ("m_IsActive", Scalar("1"))),
            };
            var rootTr = new YDocument
            {
                ClassId = 4,
                FileId = 400,
                TypeName = "Transform",
                Body = Map(
                    ("m_GameObject", Ref(300)),
                    ("m_Father", Ref(0)),
                    ("m_Children", Seq(Ref(200)))),
            };
            var rootCanvas = new YDocument
            {
                ClassId = 223,
                FileId = 500,
                TypeName = "Canvas",
                Body = Map(
                    ("m_GameObject", Ref(300)),
                    ("m_Enabled", Scalar("1"))),
            };

            var file = ObjectGraphBuilder.Build(
                new List<YDocument> { childGo, childTr, rootGo, rootTr, rootCanvas },
                "Assets/Resources/SampleView.prefab",
                "0123456789abcdef0123456789abcdef",
                ObjectGraphBuilder.Kind.PrefabAsset,
                null);

            var mainGo = Assert.IsType<GameObject>(file.MainObject);
            Assert.Equal("RootView", mainGo.name);
            Assert.NotNull(mainGo.GetComponent<Canvas>());
        }

        [Fact]
        public void AndroidTouches_PopulateInputTouchesAndTouchSupported()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                Assert.True(Input.touchSupported);

                var inputTouches = new[]
                {
                    new Touch
                    {
                        fingerId = 3,
                        position = new Vector2(420f, 310f),
                        rawPosition = new Vector2(400f, 300f),
                        deltaPosition = new Vector2(20f, 10f),
                        phase = TouchPhase.Moved,
                        tapCount = 1,
                        type = TouchType.Direct,
                    },
                };
                Input.SetAndroidTouches(inputTouches);
                unsafe
                {
                    var keys = stackalloc byte[64];
                    var frame = new FrameInput
                    {
                        RealDeltaTime = 1.0 / 60.0,
                        ScreenWidth = 1920,
                        ScreenHeight = 1080,
                        MouseX = 420f,
                        MouseY = 770f,
                        MouseButtons = 1,
                        PointerKnown = 1,
                        Focused = 1,
                        Keys = keys,
                    };
                    Input.BeginFrame(&frame);
                }

                Assert.Equal(1, Input.touchCount);
                var t = Input.GetTouch(0);
                Assert.Equal(3, t.fingerId);
                Assert.Equal(TouchPhase.Moved, t.phase);
                Assert.Equal(420f, t.position.x);
                Assert.Equal(310f, t.position.y);
                Assert.True(Input.GetMouseButton(0));
            }
            finally
            {
                Input.SetAndroidTouches(ReadOnlySpan<Touch>.Empty);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void AndroidGpuIdentity_OverridesSystemInfoGraphicsStrings()
        {
            var prev = typeof(MachineIdentity).GetField("s_AndroidGpu",
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)?.GetValue(null);
            try
            {
                MachineIdentity.SetAndroidGpu("Adreno (TM) 740", "Qualcomm", "OpenGL ES 3.2", 0x5143, 0x0740);
                var gpu = MachineIdentity.Graphics;
                Assert.NotNull(gpu);
                Assert.Equal("Adreno (TM) 740", gpu.Name);
                Assert.Equal("Qualcomm", gpu.Vendor);
                Assert.Equal("OpenGL ES 3.2", gpu.Version);
                Assert.Equal(0x5143, gpu.VendorId);
                Assert.Equal(0x0740, gpu.DeviceId);
            }
            finally
            {
                typeof(MachineIdentity).GetField("s_AndroidGpu",
                    System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)?.SetValue(null, prev);
            }
        }

        [Fact]
        public void AndroidOs_OverridesSystemInfoOperatingSystemAndDeviceType()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var osField = typeof(MachineIdentity).GetField("s_AndroidOperatingSystem",
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var modelField = typeof(MachineIdentity).GetField("s_AndroidDeviceModel",
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var prevOs = osField?.GetValue(null);
            var prevModel = modelField?.GetValue(null);
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                MachineIdentity.SetAndroidOs("Android OS 14 / API-34 (TEST/123)", "Generic Phone");
                Assert.Equal("Android OS 14 / API-34 (TEST/123)", SystemInfo.operatingSystem);
                Assert.Equal("Generic Phone", SystemInfo.deviceModel);
                Assert.Equal(DeviceType.Handheld, SystemInfo.deviceType);
            }
            finally
            {
                osField?.SetValue(null, prevOs);
                modelField?.SetValue(null, prevModel);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void ExternalTexture_ReplaceImageClearsExternalFlagForCpuUpload()
        {
            var tex = Texture2D.CreateExternalTexture(4, 4, TextureFormat.RGBA32, false, false, new IntPtr(0x1234));
            Assert.True(tex.IsExternalTexture);
            Assert.True(tex.ReplaceImage(2, 2, TextureFormat.RGBA32, false));
            Assert.False(tex.IsExternalTexture);
            tex.SetPixels32(new[] { new Color32(255, 0, 0, 255), new Color32(0, 255, 0, 255), new Color32(0, 0, 255, 255), new Color32(255, 255, 255, 255) });
            tex.Apply(false, false);
            Assert.Equal(2, tex.width);
            Assert.Equal(2, tex.height);
        }

        [Fact]
        public void UnityWebRequest_MainThreadIsDonePollCompletesLocalFile()
        {
            string tempFile = Path.Combine(Path.GetTempPath(), $"unbound_uwr_{Guid.NewGuid():N}.txt");
            File.WriteAllText(tempFile, "hello-android");
            try
            {
                using var req = UnityEngine.Networking.UnityWebRequest.Get(tempFile);
                req.SendWebRequest();
                int guard = 0;
                while (!req.isDone && guard++ < 200)
                    System.Threading.Thread.Sleep(5);
                Assert.True(req.isDone);
                Assert.Equal(UnityEngine.Networking.UnityWebRequest.Result.Success, req.result);
                Assert.Equal("hello-android", req.downloadHandler.text);
            }
            finally
            {
                if (File.Exists(tempFile)) File.Delete(tempFile);
            }
        }

        [Fact]
        public unsafe void AndroidPlayerShims_RedirectGenericDelegateAndKeepNativeCommandLine()
        {
            const string source = @"
using System;
using System.Runtime.InteropServices;
public static class AndroidShimProbe
{
    public static string Seen = """";
    static void Record(string a, int b, string c) => Seen = a + ""$"" + b + ""$"" + c;
    public static IntPtr MakeCallback() => Marshal.GetFunctionPointerForDelegate(new Action<string, int, string>(Record));
    public static string[] Args() => Environment.GetCommandLineArgs();
}";
            var image = WideFloatsTests.Emit(WideFloatsTests.Compilation(source, Microsoft.CodeAnalysis.OptimizationLevel.Release, "AndroidShimProbe")).Image;
            var rewritten = Unbound.Host.FrameworkShims.RedirectForPlayer(Unbound.Host.NativeCallbacks.KeepAlive(image));
            var asm = new System.Runtime.Loader.AssemblyLoadContext("android-shim-" + Guid.NewGuid())
                .LoadFromStream(new MemoryStream(rewritten));
            var probe = asm.GetType("AndroidShimProbe")!;

            IntPtr fn = (IntPtr)probe.GetMethod("MakeCallback")!.Invoke(null, null)!;
            Assert.NotEqual(IntPtr.Zero, fn);
            var cb = (delegate* unmanaged[Cdecl]<IntPtr, int, IntPtr, void>)fn;
            IntPtr p1 = System.Runtime.InteropServices.Marshal.StringToCoTaskMemUTF8("Ad");
            IntPtr p2 = System.Runtime.InteropServices.Marshal.StringToCoTaskMemUTF8("ok");
            try
            {
                cb(p1, 42, p2);
            }
            finally
            {
                System.Runtime.InteropServices.Marshal.FreeCoTaskMem(p1);
                System.Runtime.InteropServices.Marshal.FreeCoTaskMem(p2);
            }
            Assert.Equal("Ad$42$ok", (string)probe.GetField("Seen")!.GetValue(null)!);

            // EditorProcess.GetCommandLineArgs must NOT be substituted in standalone Android player builds.
            var args = (string[])probe.GetMethod("Args")!.Invoke(null, null)!;
            Assert.Equal(Environment.GetCommandLineArgs(), args);
        }

        [Fact]
        public void PrepareStartupScene_PreservesPackedBuildScenesOnAndroidPlayer()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevScenes = new List<(string Path, string Guid)>(ProjectInfo.BuildScenes);
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                EditorSession.IsPlaying = true;
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/Loading.unity", ""));
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/Main.unity", ""));

                PlayerLoopDriver.PrepareStartupScene("Assets/Scenes/Loading.unity");

                Assert.Equal(2, ProjectInfo.BuildScenes.Count);
                Assert.Equal(0, UnityEngine.SceneManagement.SceneUtility.GetBuildIndexByScenePath("Assets/Scenes/Loading.unity"));
                Assert.Equal(1, UnityEngine.SceneManagement.SceneUtility.GetBuildIndexByScenePath("Main"));
            }
            finally
            {
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(prevScenes);
                EditorSession.IsPlaying = prevPlaying;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }
    }
}
