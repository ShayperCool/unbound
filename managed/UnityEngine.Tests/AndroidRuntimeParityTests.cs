using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Xml.Linq;
using Unbound.AndroidHost;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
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
                unsafe
                {
                    var empty = new FrameInput();
                    Input.BeginFrame(&empty);
                }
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
        public void AndroidProcessorFrequency_OverridesSystemInfoWithoutStubWarning()
        {
            static int StubHits(string member)
            {
                foreach (var hit in Unbound.Runtime.Stubs.HitReport())
                    if (hit.Key == member) return hit.Value;
                return 0;
            }

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            int prevFreq = MachineIdentity.AndroidProcessorFrequencyMHz;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                Unbound.Runtime.Stubs.Forget("SystemInfo.processorFrequency");
                int ignoredBefore = StubHits("SystemInfo.processorFrequency");

                MachineIdentity.SetAndroidProcessorFrequency(3187);
                Assert.Equal(3187, SystemInfo.processorFrequency);
                Assert.Equal(3187, UnityEngine.Device.SystemInfo.processorFrequency);
                Assert.Equal(ignoredBefore, StubHits("SystemInfo.processorFrequency"));

                // Control: when not running as Android player, Android processor frequency override does not apply.
                ProjectInfo.IsAndroidPlayer = false;
                MachineIdentity.SetAndroidProcessorFrequency(0);
                int hostBaseline = SystemInfo.processorFrequency;
                int sentinel = hostBaseline == 9876 ? 9877 : 9876;
                MachineIdentity.SetAndroidProcessorFrequency(sentinel);
                Assert.Equal(hostBaseline, SystemInfo.processorFrequency);
                Assert.NotEqual(sentinel, SystemInfo.processorFrequency);

                // Non-positive frequency clears the Android override.
                MachineIdentity.SetAndroidProcessorFrequency(-100);
                Assert.Equal(0, MachineIdentity.AndroidProcessorFrequencyMHz);
                MachineIdentity.SetAndroidProcessorFrequency(0);
                Assert.Equal(0, MachineIdentity.AndroidProcessorFrequencyMHz);
            }
            finally
            {
                MachineIdentity.SetAndroidProcessorFrequency(prevFreq);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void CpuFreqAndProcCpuInfoParsers_HandleBigLittleEmulatorsAndMalformedInput()
        {
            Assert.Equal(1804, MachineIdentity.ParseCpuFreqKhzToMhz("1804800\n"));
            Assert.Equal(3187, MachineIdentity.ParseCpuFreqKhzToMhz("  3187200  "));
            Assert.Equal(1, MachineIdentity.ParseCpuFreqKhzToMhz("1000"));
            Assert.Equal(0, MachineIdentity.ParseCpuFreqKhzToMhz("999"));
            Assert.Equal(0, MachineIdentity.ParseCpuFreqKhzToMhz("0"));
            Assert.Equal(0, MachineIdentity.ParseCpuFreqKhzToMhz("-2400000"));
            Assert.Equal(0, MachineIdentity.ParseCpuFreqKhzToMhz("garbage"));
            Assert.Equal(0, MachineIdentity.ParseCpuFreqKhzToMhz(""));
            Assert.Equal(int.MaxValue, MachineIdentity.ParseCpuFreqKhzToMhz("9999999999999999"));

            const string x86CpuInfo =
                "processor\t: 0\n" +
                "cpu MHz\t\t: 2100.500\n" +
                "bogomips\t: 4200.00\n\n" +
                "processor\t: 1\n" +
                "cpu MHz\t\t: 2850.750\n" +
                "bogomips\t: 4200.00\n";
            Assert.Equal(2850, MachineIdentity.ParseProcCpuInfoFrequencyMHz(x86CpuInfo));

            const string arm64CpuInfo =
                "processor\t: 0\n" +
                "BogoMIPS\t: 48.00\n" +
                "processor\t: 1\n" +
                "BogoMIPS\t: 125.90\n";
            Assert.Equal(125, MachineIdentity.ParseProcCpuInfoFrequencyMHz(arm64CpuInfo));

            const string malformedCpuInfo =
                "cpu MHz : NaN\n" +
                "cpu MHz : Infinity\n" +
                "cpu MHz : -100\n" +
                "cpu MHz : 0.4\n" +
                "BogoMIPS : invalid\n";
            Assert.Equal(0, MachineIdentity.ParseProcCpuInfoFrequencyMHz(malformedCpuInfo));
            Assert.Equal(0, MachineIdentity.ParseProcCpuInfoFrequencyMHz(""));

            string root = Path.Combine(Path.GetTempPath(), $"unbound_managed_cpufreq_{Guid.NewGuid():N}");
            try
            {
                // 1. big.LITTLE sysfs layout: takes peak frequency across clusters and ignores non-numeric dirs.
                string bigLittle = Path.Combine(root, "big_little");
                foreach (var (idx, khz) in new[] { (0, "1804800\n"), (4, "2419200\n"), (7, "3187200\n") })
                {
                    string cpufreq = Path.Combine(bigLittle, $"cpu{idx}", "cpufreq");
                    Directory.CreateDirectory(cpufreq);
                    File.WriteAllText(Path.Combine(cpufreq, "cpuinfo_max_freq"), khz);
                }
                string ignoredDir = Path.Combine(bigLittle, "cpuidle", "cpufreq");
                Directory.CreateDirectory(ignoredDir);
                File.WriteAllText(Path.Combine(ignoredDir, "cpuinfo_max_freq"), "9999000\n");

                string cpuinfoX86 = Path.Combine(root, "cpuinfo_x86");
                File.WriteAllText(cpuinfoX86, "cpu MHz\t: 1600.0\n");
                Assert.Equal(3187, MachineIdentity.ReadCpuMaxFrequencyMHz(bigLittle, cpuinfoX86));

                // 2. cpu0 lacks cpufreq, cpu2 only has scaling_max_freq -> reads cpu2.
                string partial = Path.Combine(root, "partial");
                Directory.CreateDirectory(Path.Combine(partial, "cpu0"));
                Directory.CreateDirectory(Path.Combine(partial, "cpu2", "cpufreq"));
                File.WriteAllText(Path.Combine(partial, "cpu2", "cpufreq", "scaling_max_freq"), "2208000\n");
                Assert.Equal(2208, MachineIdentity.ReadCpuMaxFrequencyMHz(partial, cpuinfoX86));

                // 3. Policy-only layout (`cpufreq/policy0`, `cpufreq/policy4`).
                string policyOnly = Path.Combine(root, "policy_only");
                Directory.CreateDirectory(Path.Combine(policyOnly, "cpufreq", "policy0"));
                Directory.CreateDirectory(Path.Combine(policyOnly, "cpufreq", "policy4"));
                File.WriteAllText(Path.Combine(policyOnly, "cpufreq", "policy0", "cpuinfo_max_freq"), "1800000\n");
                File.WriteAllText(Path.Combine(policyOnly, "cpufreq", "policy4", "scaling_max_freq"), "2600000\n");
                Assert.Equal(2600, MachineIdentity.ReadCpuMaxFrequencyMHz(policyOnly, cpuinfoX86));

                // 3b. Partially-offline big.LITTLE cluster: online cpu0 is 1800 MHz, offline big cluster
                // still exposes cpufreq/policy4 at 3100 MHz -> max across both wins.
                string hybrid = Path.Combine(root, "hybrid_policy");
                Directory.CreateDirectory(Path.Combine(hybrid, "cpu0", "cpufreq"));
                Directory.CreateDirectory(Path.Combine(hybrid, "cpufreq", "policy4"));
                File.WriteAllText(Path.Combine(hybrid, "cpu0", "cpufreq", "cpuinfo_max_freq"), "1800000\n");
                File.WriteAllText(Path.Combine(hybrid, "cpufreq", "policy4", "cpuinfo_max_freq"), "3100000\n");
                Assert.Equal(3100, MachineIdentity.ReadCpuMaxFrequencyMHz(hybrid, cpuinfoX86));

                // 4. Emulator without cpufreq -> falls back to `/proc/cpuinfo` `cpu MHz`.
                string emptySys = Path.Combine(root, "empty_sys");
                Directory.CreateDirectory(emptySys);
                Assert.Equal(1600, MachineIdentity.ReadCpuMaxFrequencyMHz(emptySys, cpuinfoX86));

                // 5. ARM64 emulator without cpufreq or `cpu MHz` -> falls back to `BogoMIPS`.
                string cpuinfoArm = Path.Combine(root, "cpuinfo_arm");
                File.WriteAllText(cpuinfoArm, "processor\t: 0\nBogoMIPS\t: 48.00\n");
                Assert.Equal(48, MachineIdentity.ReadCpuMaxFrequencyMHz(emptySys, cpuinfoArm));

                // 6. Missing paths -> returns 0 cleanly.
                Assert.Equal(0, MachineIdentity.ReadCpuMaxFrequencyMHz(
                    Path.Combine(root, "missing_sys"),
                    Path.Combine(root, "missing_cpuinfo")));
            }
            finally
            {
                if (Directory.Exists(root))
                    Directory.Delete(root, recursive: true);
            }
        }

        [Fact]
        public void AndroidBootConfigV7_PopulatesSystemMemoryLocaleAndProcessorFrequency()
        {
            static byte[] BuildBootConfig(uint version, int systemMemoryMb = 0, string locale = null, int processorFreqMhz = 0)
            {
                using var ms = new MemoryStream();
                using var w = new BinaryWriter(ms, System.Text.Encoding.UTF8, leaveOpen: true);

                void WriteStr(string s)
                {
                    var b = System.Text.Encoding.UTF8.GetBytes(s);
                    w.Write((uint)b.Length);
                    w.Write(b);
                }

                w.Write((byte)'U'); w.Write((byte)'B'); w.Write((byte)'C'); w.Write((byte)'1');
                w.Write(version);
                WriteStr(""); WriteStr(""); WriteStr(""); // DataDir, ManagedDir, FacadeDir
                WriteStr("Demo"); WriteStr("Co"); WriteStr("com.co.demo"); WriteStr("1.0");
                WriteStr(TestRelease.Measured);
                WriteStr("Android OS 15 / API-35");
                WriteStr("Generic Handheld");
                WriteStr("Assets/Main.unity");
                w.Write(0.02f); w.Write(0.33333334f); w.Write(1.0f);
                w.Write(0); w.Write(0);
                w.Write(0f); w.Write(0f); w.Write(1f);
                w.Write((byte)0); w.Write((byte)0); w.Write((byte)0);
                for (int i = 0; i < 7; i++) w.Write(0u); // Tags..Builtins
                w.Write((byte)1); w.Write(0u); // HasFeatures + Features
                w.Write(0u); w.Write(0u); w.Write(0u); // InputAxes, ShaderGuids, ShaderHeaders
                w.Write((byte)0); w.Write(0u); // HasRuntimeInitializerManifest + RuntimeInitializers
                if (version >= 2) w.Write(0u); // FacadeNames
                if (version >= 3) w.Write(0u); // ShaderDefines
                if (version >= 4) w.Write(0); // ActiveInputHandler
                if (version >= 5) WriteStr(""); // CloudProjectId
                if (version >= 6) w.Write(systemMemoryMb);
                if (version >= 7)
                {
                    WriteStr(locale ?? "");
                    w.Write(processorFreqMhz);
                }
                w.Flush();
                return ms.ToArray();
            }

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            int prevMem = MachineIdentity.AndroidSystemMemoryMb;
            string prevLocale = SystemLocale.AndroidLocale;
            int prevFreq = MachineIdentity.AndroidProcessorFrequencyMHz;
            var osField = typeof(MachineIdentity).GetField("s_AndroidOperatingSystem",
                BindingFlags.Static | BindingFlags.NonPublic);
            var modelField = typeof(MachineIdentity).GetField("s_AndroidDeviceModel",
                BindingFlags.Static | BindingFlags.NonPublic);
            var prevOs = osField?.GetValue(null);
            var prevModel = modelField?.GetValue(null);
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                var v7 = AndroidEntry.ParseBootConfigBinary(BuildBootConfig(7, 3922, "en-US", 2995));
                Assert.Equal(3922, v7.SystemMemoryMb);
                Assert.Equal("en-US", v7.SystemLocale);
                Assert.Equal(2995, v7.ProcessorFrequencyMHz);

                AndroidEntry.ApplyAndroidDeviceIdentity(v7);
                Assert.Equal(3922, SystemInfo.systemMemorySize);
                Assert.Equal(SystemLanguage.English, Application.systemLanguage);
                Assert.Equal(2995, SystemInfo.processorFrequency);

                // Backwards compatibility: v6 decodes SystemMemoryMb with empty locale and 0 frequency.
                var v6 = AndroidEntry.ParseBootConfigBinary(BuildBootConfig(6, 4096));
                Assert.Equal(4096, v6.SystemMemoryMb);
                Assert.Equal("", v6.SystemLocale);
                Assert.Equal(0, v6.ProcessorFrequencyMHz);

                // Backwards compatibility: v5 decodes cleanly with 0 memory, empty locale, and 0 frequency.
                var v5 = AndroidEntry.ParseBootConfigBinary(BuildBootConfig(5));
                Assert.Equal(0, v5.SystemMemoryMb);
                Assert.Equal("", v5.SystemLocale);
                Assert.Equal(0, v5.ProcessorFrequencyMHz);

                // Unsupported future version throws InvalidDataException.
                Assert.Throws<InvalidDataException>(() => AndroidEntry.ParseBootConfigBinary(BuildBootConfig(9)));
            }
            finally
            {
                osField?.SetValue(null, prevOs);
                modelField?.SetValue(null, prevModel);
                MachineIdentity.SetAndroidSystemMemoryMb(prevMem);
                MachineIdentity.SetAndroidProcessorFrequency(prevFreq);
                SystemLocale.SetAndroidLocale(prevLocale);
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
        public void AndroidPlayerShims_DeterministicMonoStringHashMatchesAddressablesCatalogMagic()
        {
            const string source = @"
public class CustomHashObj
{
    public override int GetHashCode() => 777;
    public int BaseHash() => base.GetHashCode();
}
public static class HashShimProbe
{
    public static int CatalogMagic() => ""ContentCatalogData"".GetHashCode();
    public static int BoxedString(object o) => o.GetHashCode();
    public static int GenericHash<T>(T value) => value.GetHashCode();
    public static int CustomObj() => new CustomHashObj().GetHashCode();
    public static int BaseObj() => new CustomHashObj().BaseHash();
}";
            var image = WideFloatsTests.Emit(WideFloatsTests.Compilation(source, Microsoft.CodeAnalysis.OptimizationLevel.Release, "HashShimProbe")).Image;
            var rewritten = Unbound.Host.FrameworkShims.RedirectForPlayer(Unbound.Host.NativeCallbacks.KeepAlive(image));
            var asm = new System.Runtime.Loader.AssemblyLoadContext("hash-shim-" + Guid.NewGuid())
                .LoadFromStream(new MemoryStream(rewritten));
            var probe = asm.GetType("HashShimProbe")!;

            Assert.Equal(0x0de38942, (int)probe.GetMethod("CatalogMagic")!.Invoke(null, null)!);
            Assert.Equal(0x0de38942, (int)probe.GetMethod("BoxedString")!.Invoke(null, new object[] { "ContentCatalogData" })!);
            Assert.Equal(0x0de38942, (int)probe.GetMethod("GenericHash")!.MakeGenericMethod(typeof(string)).Invoke(null, new object[] { "ContentCatalogData" })!);
            Assert.Equal(42.GetHashCode(), (int)probe.GetMethod("GenericHash")!.MakeGenericMethod(typeof(int)).Invoke(null, new object[] { 42 })!);
            Assert.Equal(777, (int)probe.GetMethod("CustomObj")!.Invoke(null, null)!);
            Assert.NotEqual(777, (int)probe.GetMethod("BaseObj")!.Invoke(null, null)!);
        }

        [Fact]
        public void AssetBundleRequests_ReadingAssetOrAssetBundleCompletesSynchronously()
        {
            var marker = ScriptableObject.CreateInstance<PreloadedSingletonFixture>();
            try
            {
                var req = AsyncOperation.BindState(new AssetBundleRequest(),
                    new AssetBundleRequestState { Asset = marker, AllAssets = new UnityEngine.Object[] { marker } });
                AsyncOperations.CompleteNextFrame(req);
                int completedCount = 0;
                req.completed += _ => completedCount++;

                Assert.False(req.isDone);
                Assert.Same(marker, req.asset);
                Assert.True(req.isDone);
                Assert.Equal(1, completedCount);
                // Subsequent reads and Complete() calls must remain idempotent.
                Assert.Single(req.allAssets);
                req.Complete();
                Assert.Equal(1, completedCount);

                var createReq = AsyncOperation.BindState(new AssetBundleCreateRequest(),
                    new AssetBundleCreateRequestState { AssetBundle = null },
                    completionProgress: 0f);
                AsyncOperations.CompleteNextFrame(createReq);
                int createCompleted = 0;
                createReq.completed += _ => createCompleted++;

                Assert.False(createReq.isDone);
                Assert.Null(createReq.assetBundle);
                Assert.True(createReq.isDone);
                Assert.Equal(1, createCompleted);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(marker);
            }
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

        sealed class PreloadedSingletonFixture : ScriptableObject { }

        [Fact]
        public void PreloadPlayerAssets_LoadsConfiguredScriptableObjectForFindFirstObjectByType()
        {
            var prevRefs = new List<(string Guid, long FileId)>(UnityEditor.PlayerSettings.s_PreloadedRefs);
            var prevPreloaded = UnityEditor.PlayerSettings.s_Preloaded;
            const string guid = "aabbccddeeff00112233445566778899";
            const long fileId = 11400000;
            var fixture = ScriptableObject.CreateInstance<PreloadedSingletonFixture>();
            fixture.name = "PreloadedFixture";
            fixture.IsPersistentAsset = true;
            var loadedFile = new LoadedFile
            {
                Guid = guid,
                Path = "Assets/Settings/PreloadedFixture.asset",
                MainObject = fixture,
            };
            loadedFile.Objects[fileId] = fixture;
            try
            {
                AssetDatabaseRuntime.AddLoaded(loadedFile);
                UnityEditor.PlayerSettings.ClearPreloadedCache();
                UnityEditor.PlayerSettings.s_PreloadedRefs.Clear();
                UnityEditor.PlayerSettings.s_PreloadedRefs.Add((guid, fileId));
                // Include an invalid/missing entry to verify preloading stays resilient.
                UnityEditor.PlayerSettings.s_PreloadedRefs.Add(("00000000000000000000000000000000", 11400000));

                PlayerLoopDriver.PreloadPlayerAssets();

                Assert.NotNull(UnityEditor.PlayerSettings.s_Preloaded);
                Assert.Contains(fixture, UnityEditor.PlayerSettings.s_Preloaded);
                Assert.Same(fixture, UnityEngine.Object.FindFirstObjectByType<PreloadedSingletonFixture>());
            }
            finally
            {
                AssetDatabaseRuntime.EvictForDomainReload(guid);
                UnityEditor.PlayerSettings.s_PreloadedRefs.Clear();
                UnityEditor.PlayerSettings.s_PreloadedRefs.AddRange(prevRefs);
                UnityEditor.PlayerSettings.s_Preloaded = prevPreloaded;
                UnityEngine.Object.DestroyImmediate(fixture);
            }
        }

        [Fact]
        public void PreloadPlayerAssets_LoadsEditorBuildSettingsConfigObjectsInNonStandaloneWithoutPollutingPlayerSettings()
        {
            var prevRefs = new List<(string Guid, long FileId)>(PreloadedAssets.Refs);
            var prevConfigRefs = new List<(string Guid, long FileId)>(PreloadedAssets.ConfigRefs);
            var prevLoaded = PreloadedAssets.Loaded;
            var prevConfigLoaded = PreloadedAssets.ConfigLoaded;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevPlayerRun = ProjectInfo.IsPlayerRunMode;

            const string configGuid = "11223344556677889900aabbccddeeff";
            const long fileId = 11400000;
            var configAsset = ScriptableObject.CreateInstance<PreloadedSingletonFixture>();
            configAsset.name = "ConfigObjectFixture";
            configAsset.IsPersistentAsset = true;
            var loadedFile = new LoadedFile
            {
                Guid = configGuid,
                Path = "Assets/Settings/ConfigObjectFixture.asset",
                MainObject = configAsset,
            };
            loadedFile.Objects[fileId] = configAsset;
            try
            {
                AssetDatabaseRuntime.AddLoaded(loadedFile);
                PreloadedAssets.ClearCache();
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.ConfigRefs.Clear();
                PreloadedAssets.ConfigRefs.Add((configGuid, fileId));

                // Control 1: standalone player ignores EditorBuildSettings ConfigRefs and relies on PlayerSettings.Refs.
                ProjectInfo.IsDesktopPlayer = true;
                ProjectInfo.IsPlayerRunMode = false;
                PlayerLoopDriver.PreloadPlayerAssets();
                Assert.Null(PreloadedAssets.ConfigLoaded);
                Assert.Null(PreloadedAssets.Loaded);

                // Non-standalone source run preloads EditorBuildSettings config objects into ConfigLoaded
                // without polluting PlayerSettings.s_PreloadedRefs / GetPreloadedAssets().
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsPlayerRunMode = true;
                PlayerLoopDriver.PreloadPlayerAssets();
                Assert.NotNull(PreloadedAssets.ConfigLoaded);
                Assert.Contains(configAsset, PreloadedAssets.ConfigLoaded);
                Assert.Empty(UnityEditor.PlayerSettings.s_PreloadedRefs);
                Assert.Null(PreloadedAssets.Loaded);
                Assert.Same(configAsset, UnityEngine.Object.FindFirstObjectByType<PreloadedSingletonFixture>());

                // Control 2: EditorBuildSettings.Reset() clears both ConfigRefs and ConfigLoaded.
                UnityEditor.EditorBuildSettings.Reset();
                Assert.Empty(PreloadedAssets.ConfigRefs);
                Assert.Null(PreloadedAssets.ConfigLoaded);
            }
            finally
            {
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsPlayerRunMode = prevPlayerRun;
                AssetDatabaseRuntime.EvictForDomainReload(configGuid);
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.AddRange(prevRefs);
                PreloadedAssets.ConfigRefs.Clear();
                PreloadedAssets.ConfigRefs.AddRange(prevConfigRefs);
                PreloadedAssets.Loaded = prevLoaded;
                PreloadedAssets.ConfigLoaded = prevConfigLoaded;
                UnityEngine.Object.DestroyImmediate(configAsset);
            }
        }

        [Serializable]
        sealed class PreloadedDatabasePayload
        {
            public string TableName;
            public TextAsset TransitiveTable;
        }

        sealed class PreloadedReachabilitySettings : ScriptableObject
        {
            public string DefaultTable;
            [SerializeReference] public PreloadedDatabasePayload Database;
        }

        sealed class UnreferencedControlSettings : ScriptableObject
        {
            public string Label;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RegisterPreloadedReachabilityFixture(
            string settingsGuid,
            string textGuid,
            string configGuid,
            string tempTextPath)
        {
            const long scriptableFileId = 11400000;
            const long textFileId = 4900000;

            var textAsset = new TextAsset(tempTextPath, "PreloadedTransitiveTable", new FileInfo(tempTextPath).Length)
            {
                IsPersistentAsset = true,
            };
            var textFile = new LoadedFile
            {
                Guid = textGuid,
                Path = "Assets/Settings/PreloadedTransitiveTable.txt",
                MainObject = textAsset,
            };
            textFile.Objects[textFileId] = textAsset;
            AssetDatabaseRuntime.AddLoaded(textFile);

            var settings = ScriptableObject.CreateInstance<PreloadedReachabilitySettings>();
            settings.name = "PreloadedReachabilitySettings";
            settings.IsPersistentAsset = true;
            settings.DefaultTable = "UI";
            settings.Database = new PreloadedDatabasePayload
            {
                TableName = "UI",
                TransitiveTable = textAsset,
            };
            var settingsFile = new LoadedFile
            {
                Guid = settingsGuid,
                Path = "Assets/Settings/PreloadedReachabilitySettings.asset",
                MainObject = settings,
            };
            settingsFile.Objects[scriptableFileId] = settings;
            AssetDatabaseRuntime.AddLoaded(settingsFile);

            var configAsset = ScriptableObject.CreateInstance<PreloadedSingletonFixture>();
            configAsset.name = "PreloadedConfigRootFixture";
            configAsset.IsPersistentAsset = true;
            var configFile = new LoadedFile
            {
                Guid = configGuid,
                Path = "Assets/Settings/PreloadedConfigRootFixture.asset",
                MainObject = configAsset,
            };
            configFile.Objects[scriptableFileId] = configAsset;
            AssetDatabaseRuntime.AddLoaded(configFile);

            PreloadedAssets.Refs.Clear();
            PreloadedAssets.Refs.Add((settingsGuid, scriptableFileId));
            PreloadedAssets.ConfigRefs.Clear();
            PreloadedAssets.ConfigRefs.Add((configGuid, scriptableFileId));
            PreloadedAssets.Loaded = new UnityEngine.Object[] { settings };
            PreloadedAssets.ConfigLoaded = new UnityEngine.Object[] { configAsset };
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference<UnityEngine.Object> SettingsWeak, TextAsset TextAsset) RegisterUnreferencedControlAssets(
            string controlSettingsGuid,
            string controlTextGuid,
            string tempTextPath)
        {
            var settings = ScriptableObject.CreateInstance<UnreferencedControlSettings>();
            settings.name = "UnreferencedControlSettings";
            settings.IsPersistentAsset = true;
            settings.Label = "transient";
            var settingsFile = new LoadedFile
            {
                Guid = controlSettingsGuid,
                Path = "Assets/Settings/UnreferencedControlSettings.asset",
                MainObject = settings,
            };
            settingsFile.Objects[11400000] = settings;
            AssetDatabaseRuntime.AddLoaded(settingsFile);

            var text = new TextAsset(tempTextPath, "UnreferencedControlText", new FileInfo(tempTextPath).Length)
            {
                IsPersistentAsset = true,
            };
            var textFile = new LoadedFile
            {
                Guid = controlTextGuid,
                Path = "Assets/Settings/UnreferencedControlText.txt",
                MainObject = text,
            };
            textFile.Objects[4900000] = text;
            AssetDatabaseRuntime.AddLoaded(textFile);

            return (new WeakReference<UnityEngine.Object>(settings), text);
        }

        [Fact]
        public void PreloadedAssets_AreRootedInReachabilityAndSurviveUnloadUnusedAndSingleSceneLoad()
        {
            var prevRefs = new List<(string Guid, long FileId)>(PreloadedAssets.Refs);
            var prevConfigRefs = new List<(string Guid, long FileId)>(PreloadedAssets.ConfigRefs);
            var prevLoaded = PreloadedAssets.Loaded;
            var prevConfigLoaded = PreloadedAssets.ConfigLoaded;
            var prevScenes = new List<(string Path, string Guid)>(ProjectInfo.BuildScenes);
            var prevDocReader = SceneLoader.DocumentReader;
            bool prevPlaying = EditorSession.IsPlaying;

            const string settingsGuid = "f1000000000000000000000000000001";
            const string textGuid = "f1000000000000000000000000000002";
            const string configGuid = "f1000000000000000000000000000003";
            const string sceneGuid = "f1000000000000000000000000000004";
            string tempTextPath = Path.Combine(Path.GetTempPath(), $"unbound-preloaded-{Guid.NewGuid():N}.txt");
            File.WriteAllText(tempTextPath, "UI=Hello");

            try
            {
                RegisterPreloadedReachabilityFixture(settingsGuid, textGuid, configGuid, tempTextPath);

                // 1) Reachability.Walk() and WalkTargets() must treat PreloadedAssets.Loaded and
                //    PreloadedAssets.ConfigLoaded as live roots (and walk transitively through them).
                var preloadedObj = Assert.Single(PreloadedAssets.Loaded);
                var preloadedSettings = Assert.IsType<PreloadedReachabilitySettings>(preloadedObj);
                var transitiveText = preloadedSettings.Database.TransitiveTable;
                var configObj = Assert.Single(PreloadedAssets.ConfigLoaded);

                var reached = AssetDatabaseRuntime.Reachability.Walk();
                Assert.Contains(preloadedSettings, reached);
                Assert.Contains(transitiveText, reached);
                Assert.Contains(configObj, reached);

                var textTargets = new HashSet<UnityEngine.Object>(ReferenceEqualityComparer.Instance) { transitiveText };
                var textReached = AssetDatabaseRuntime.Reachability.WalkTargets(textTargets);
                Assert.Contains(transitiveText, textReached);

                // 2) DetachCandidates must not detach preloaded assets or lazily unload their transitive TextAssets.
                Assert.True(AssetDatabaseRuntime.CollectUnloadCandidates(out var candidates, out var candidateSet));
                var detached = AssetDatabaseRuntime.DetachCandidates(candidates, candidateSet, reached, out _);
                Assert.True(detached == null || !detached.Exists(d => string.Equals(d.Guid, settingsGuid, StringComparison.OrdinalIgnoreCase)));
                Assert.True(detached == null || !detached.Exists(d => string.Equals(d.Guid, configGuid, StringComparison.OrdinalIgnoreCase)));
                Assert.False(transitiveText.Unloaded);

                // Drop local strong refs before running Resources.UnloadUnusedAssets and a Single scene load.
                preloadedObj = null;
                preloadedSettings = null;
                transitiveText = null;
                configObj = null;
                reached = null;
                textTargets = null;
                textReached = null;
                candidates = null;
                candidateSet = null;
                detached = null;

                // 3) Single scene transition + Resources.UnloadUnusedAssets must keep preloaded assets
                //    and their transitive references loaded with serialized/SerializeReference fields intact.
                EditorSession.IsPlaying = true;
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/PreloadedSurvival.unity", sceneGuid));
                SceneLoader.DocumentReader = key => string.Equals(key, "Assets/Scenes/PreloadedSurvival.unity", StringComparison.OrdinalIgnoreCase)
                    ? new List<YDocument>()
                    : prevDocReader?.Invoke(key);
                SceneManager.LoadScene("Assets/Scenes/PreloadedSurvival.unity", LoadSceneMode.Single);
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
                Assert.Equal("Assets/Scenes/PreloadedSurvival.unity", SceneManager.GetActiveScene().path);

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var op = Resources.UnloadUnusedAssets();
                    Assert.True(op.isDone);
                }

                var foundSettings = Resources.FindObjectsOfTypeAll<PreloadedReachabilitySettings>();
                var surviving = Assert.Single(foundSettings);
                Assert.Equal("UI", surviving.DefaultTable);
                Assert.NotNull(surviving.Database);
                Assert.Equal("UI", surviving.Database.TableName);
                Assert.NotNull(surviving.Database.TransitiveTable);
                Assert.False(surviving.Database.TransitiveTable.Unloaded);
                Assert.Contains(surviving.Database.TransitiveTable, Resources.FindObjectsOfTypeAll<TextAsset>());
                Assert.Contains(
                    Resources.FindObjectsOfTypeAll<PreloadedSingletonFixture>(),
                    o => o.name == "PreloadedConfigRootFixture");
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                if (PreloadedAssets.Loaded != null && !ReferenceEquals(PreloadedAssets.Loaded, prevLoaded))
                {
                    foreach (var o in PreloadedAssets.Loaded)
                    {
                        if (o is PreloadedReachabilitySettings s && s.Database?.TransitiveTable != null)
                            UnityEngine.Object.DestroyImmediate(s.Database.TransitiveTable);
                        if (o != null) UnityEngine.Object.DestroyImmediate(o);
                    }
                }
                if (PreloadedAssets.ConfigLoaded != null && !ReferenceEquals(PreloadedAssets.ConfigLoaded, prevConfigLoaded))
                {
                    foreach (var o in PreloadedAssets.ConfigLoaded)
                        if (o != null) UnityEngine.Object.DestroyImmediate(o);
                }
                AssetDatabaseRuntime.EvictForDomainReload(settingsGuid);
                AssetDatabaseRuntime.EvictForDomainReload(textGuid);
                AssetDatabaseRuntime.EvictForDomainReload(configGuid);
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.AddRange(prevRefs);
                PreloadedAssets.ConfigRefs.Clear();
                PreloadedAssets.ConfigRefs.AddRange(prevConfigRefs);
                PreloadedAssets.Loaded = prevLoaded;
                PreloadedAssets.ConfigLoaded = prevConfigLoaded;
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(prevScenes);
                SceneLoader.DocumentReader = prevDocReader;
                EditorSession.IsPlaying = prevPlaying;
                if (File.Exists(tempTextPath)) File.Delete(tempTextPath);
            }
        }

        [Fact]
        public void UnloadUnusedAssets_Control_UnloadsUnreferencedNonPreloadedAssets()
        {
            var prevRefs = new List<(string Guid, long FileId)>(PreloadedAssets.Refs);
            var prevConfigRefs = new List<(string Guid, long FileId)>(PreloadedAssets.ConfigRefs);
            var prevLoaded = PreloadedAssets.Loaded;
            var prevConfigLoaded = PreloadedAssets.ConfigLoaded;

            const string controlSettingsGuid = "f1000000000000000000000000000011";
            const string controlTextGuid = "f1000000000000000000000000000012";
            string tempTextPath = Path.Combine(Path.GetTempPath(), $"unbound-control-unload-{Guid.NewGuid():N}.txt");
            File.WriteAllText(tempTextPath, "control");

            try
            {
                PreloadedAssets.ClearCache();
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.ConfigRefs.Clear();

                var (weakSettings, controlText) = RegisterUnreferencedControlAssets(
                    controlSettingsGuid,
                    controlTextGuid,
                    tempTextPath);

                // Control: neither non-preloaded asset is reached by Reachability.Walk().
                var reached = AssetDatabaseRuntime.Reachability.Walk();
                Assert.DoesNotContain(controlText, reached);
                if (weakSettings.TryGetTarget(out var liveSettings))
                    Assert.DoesNotContain(liveSettings, reached);
                liveSettings = null;
                reached = null;

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var op = Resources.UnloadUnusedAssets();
                    Assert.True(op.isDone);
                }

                // Both non-preloaded unreferenced assets are unloaded by Resources.UnloadUnusedAssets().
                Assert.True(controlText.Unloaded);
                Assert.DoesNotContain(controlText, Resources.FindObjectsOfTypeAll<TextAsset>());
                Assert.Empty(Resources.FindObjectsOfTypeAll<UnreferencedControlSettings>());
                Assert.False(weakSettings.TryGetTarget(out _));
            }
            finally
            {
                AssetDatabaseRuntime.EvictForDomainReload(controlSettingsGuid);
                AssetDatabaseRuntime.EvictForDomainReload(controlTextGuid);
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.AddRange(prevRefs);
                PreloadedAssets.ConfigRefs.Clear();
                PreloadedAssets.ConfigRefs.AddRange(prevConfigRefs);
                PreloadedAssets.Loaded = prevLoaded;
                PreloadedAssets.ConfigLoaded = prevConfigLoaded;
                if (File.Exists(tempTextPath)) File.Delete(tempTextPath);
            }
        }

        static string FindRepoRoot()
        {
            string dir = AppContext.BaseDirectory;
            while (!string.IsNullOrEmpty(dir))
            {
                if (File.Exists(Path.Combine(dir, "Cargo.toml"))
                    && Directory.Exists(Path.Combine(dir, "managed")))
                {
                    return dir;
                }
                dir = Path.GetDirectoryName(dir);
            }
            throw new InvalidOperationException("Could not locate Unbound repository root from " + AppContext.BaseDirectory);
        }

        [Fact]
        public void SharedMobileTrimRootsCoversBuiltInClassIdsAndIsReferencedByBothMobileHosts()
        {
            string root = FindRepoRoot();
            string sharedTrimRoots = Path.Combine(root, "managed", "TrimRoots.xml");
            Assert.True(File.Exists(sharedTrimRoots), "Expected shared managed/TrimRoots.xml to exist");
            Assert.False(
                File.Exists(Path.Combine(root, "managed", "Unbound.IosHost", "TrimRoots.xml")),
                "TrimRoots.xml must not be duplicated inside Unbound.IosHost");
            Assert.False(
                File.Exists(Path.Combine(root, "managed", "Unbound.AndroidHost", "TrimRoots.xml")),
                "TrimRoots.xml must not be duplicated inside Unbound.AndroidHost");

            var iosCsproj = XDocument.Load(Path.Combine(root, "managed", "Unbound.IosHost", "Unbound.IosHost.csproj"));
            var androidCsproj = XDocument.Load(Path.Combine(root, "managed", "Unbound.AndroidHost", "Unbound.AndroidHost.csproj"));
            Assert.Contains(
                iosCsproj.Descendants("TrimmerRootDescriptor").Select(e => e.Attribute("Include")?.Value),
                v => string.Equals(v, "../TrimRoots.xml", StringComparison.Ordinal));
            Assert.Contains(
                androidCsproj.Descendants("TrimmerRootDescriptor").Select(e => e.Attribute("Include")?.Value),
                v => string.Equals(v, "../TrimRoots.xml", StringComparison.Ordinal));

            var rootsDoc = XDocument.Load(sharedTrimRoots);
            var preservedCoreTypes = new HashSet<string>(
                rootsDoc
                    .Descendants("assembly")
                    .Where(a => string.Equals(a.Attribute("fullname")?.Value, "UnityEngine.CoreModule", StringComparison.Ordinal))
                    .Descendants("type")
                    .Select(t => t.Attribute("fullname")?.Value ?? ""),
                StringComparer.Ordinal);

            Assert.Contains("UnityEngine.AI.NavMeshAgent", preservedCoreTypes);
            Assert.Contains("UnityEngine.AI.NavMeshObstacle", preservedCoreTypes);
            Assert.Contains("UnityEngine.AI.OffMeshLink", preservedCoreTypes);
            Assert.Contains("UnityEngine.Playables.PlayableDirector", preservedCoreTypes);
            Assert.Contains("UnityEngine.LODGroup", preservedCoreTypes);
            Assert.Contains("Unbound.FrameworkCompat", preservedCoreTypes);
            Assert.Contains("Unbound.MonoAppDomain", preservedCoreTypes);
            Assert.Contains("Unbound.MonoType", preservedCoreTypes);

            var preserveModeByType = rootsDoc
                .Descendants("assembly")
                .Where(a => string.Equals(a.Attribute("fullname")?.Value, "UnityEngine.CoreModule", StringComparison.Ordinal))
                .Descendants("type")
                .ToDictionary(
                    t => t.Attribute("fullname")?.Value ?? "",
                    t => t.Attribute("preserve")?.Value ?? "",
                    StringComparer.Ordinal);
            Assert.Equal("all", preserveModeByType["UnityEngine.Transform"]);
            Assert.Equal("all", preserveModeByType["UnityEngine.RectTransform"]);
            Assert.Equal("all", preserveModeByType["UnityEngine.CanvasGroup"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.NativeArray`1"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.NativeArray`1/ReadOnly"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.NativeSlice`1"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.NativeArrayDispose"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.NativeArrayDisposeJob"]);
            Assert.Equal("fields", preserveModeByType["Unity.Collections.LowLevel.Unsafe.AtomicSafetyHandle"]);
            Assert.Equal("fields", preserveModeByType["UnityEngine.Mesh/MeshDataArray"]);
            Assert.Equal("fields", preserveModeByType["UnityEngine.Jobs.TransformAccessArray"]);
            Assert.Equal("fields", preserveModeByType["Unity.Jobs.LowLevel.Unsafe.BatchQueryJob`2"]);
            Assert.Equal("fields", preserveModeByType["Unbound.Runtime.AsyncFileIO/RequestJob"]);
            Assert.Equal("fields", preserveModeByType["Unbound.Runtime.PhysicsBatchQueries/BatchJob`3"]);

            // Every non-wildcard preserve="fields" entry in UnityEngine.CoreModule must resolve to
            // a real CLR type in UnityEngine.CoreModule so typos never silently skip ILLink roots.
            var coreAsm = typeof(GameObject).Assembly;
            foreach (var kv in preserveModeByType)
            {
                if (kv.Key.Contains('*') || !string.Equals(kv.Value, "fields", StringComparison.Ordinal))
                    continue;
                string clrName = kv.Key.Replace('/', '+');
                Assert.True(
                    coreAsm.GetType(clrName) != null,
                    $"TrimRoots.xml UnityEngine.CoreModule preserve=\"fields\" type '{kv.Key}' (CLR '{clrName}') did not resolve");
            }
        }

        [Fact]
        public void AndroidDisplayInfoRpcPopulatesScreenWithoutWarningsAndRespectsVersionCache()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevCall = Screen.s_DisplayCallForTests;
            var prevFrame = Screen.s_DisplayFrameForTests;
            var warnings = new List<string>();
            Application.LogCallback onLog = (msg, _, type) =>
            {
                if (type == LogType.Warning || type == LogType.Error || type == LogType.Exception)
                    warnings.Add(msg);
            };
            int rpcCalls = 0;
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Assert.True(Debug.isDebugBuild);

                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                Application.logMessageReceived += onLog;
                Screen.ResetDisplayForTests();
                Screen.ResetMobileDisplayMetricsForTests();
                Screen.s_DisplayFrameForTests = null;

                ulong currentVersion = 1;
                int width = 1080;
                int height = 2400;
                float dpi = 420f;

                Screen.s_DisplayCallForTests = (method, req) =>
                {
                    Assert.Equal("display-info", method);
                    rpcCalls++;
                    if (req.Contains("\"since\":" + currentVersion, StringComparison.Ordinal))
                        return "{\"version\":" + currentVersion + ",\"unchanged\":true}";
                    return "{"
                        + "\"version\":" + currentVersion + ","
                        + "\"available\":true,"
                        + "\"id\":0,"
                        + "\"dpi\":" + dpi + ","
                        + "\"infoRefreshRate\":{\"numerator\":60,\"denominator\":1},"
                        + "\"workArea\":[0,48," + width + "," + (height - 176) + "],"
                        + "\"name\":\"Android Display\","
                        + "\"width\":" + width + ","
                        + "\"height\":" + height + ","
                        + "\"refreshRate\":{\"numerator\":60,\"denominator\":1},"
                        + "\"scaleFactor\":2.625,"
                        + "\"modes\":[{\"width\":" + width + ",\"height\":" + height + ",\"refreshRate\":{\"numerator\":60,\"denominator\":1}}]"
                        + "}";
                };

                Screen.UpdateDisplayVersion(currentVersion);
                var res1 = Screen.currentResolution;
                Assert.Equal(1080, res1.width);
                Assert.Equal(2400, res1.height);
                Assert.Equal(420f, Screen.dpi);
                Assert.Equal("Android Display", Screen.mainWindowDisplayInfo.name);
                Assert.Single(Screen.resolutions);
                Assert.Equal(1, rpcCalls);

                // Subsequent reads at the same host display version hit the zero-RPC cache.
                _ = Screen.currentResolution;
                _ = Screen.dpi;
                _ = Screen.mainWindowDisplayInfo;
                Assert.Equal(1, rpcCalls);

                // Rotation bumps the host display version and refreshes cached Screen values.
                currentVersion = 2;
                width = 2400;
                height = 1080;
                Screen.UpdateDisplayVersion(currentVersion);
                var res2 = Screen.currentResolution;
                Assert.Equal(2400, res2.width);
                Assert.Equal(1080, res2.height);
                Assert.Equal(2, rpcCalls);
                Assert.Empty(warnings);
            }
            finally
            {
                Application.logMessageReceived -= onLog;
                Screen.s_DisplayCallForTests = prevCall;
                Screen.s_DisplayFrameForTests = prevFrame;
                Screen.ResetDisplayForTests();
                Screen.ResetMobileDisplayMetricsForTests();
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Fact]
        public void AndroidGpuIdentityPopulatesSystemInfoWithCustomMemorySize()
        {
            var gpuField = typeof(MachineIdentity).GetField("s_AndroidGpu", BindingFlags.Static | BindingFlags.NonPublic);
            object prevGpu = gpuField?.GetValue(null);
            try
            {
                MachineIdentity.SetAndroidGpu("Adreno (TM) 750", "Qualcomm", "Vulkan 1.3.268", 0x5143, 0x4305, 4096);
                Assert.Equal("Adreno (TM) 750", SystemInfo.graphicsDeviceName);
                Assert.Equal("Qualcomm", SystemInfo.graphicsDeviceVendor);
                Assert.Equal("Vulkan 1.3.268", SystemInfo.graphicsDeviceVersion);
                Assert.Equal(0x5143, SystemInfo.graphicsDeviceVendorID);
                Assert.Equal(0x4305, SystemInfo.graphicsDeviceID);
                Assert.Equal(4096, SystemInfo.graphicsMemorySize);

                // Fallback memory when 0 is supplied.
                MachineIdentity.SetAndroidGpu("Mali-G715", "ARM", "", 0x13B5, 0x9999, 0);
                Assert.Equal(1024, SystemInfo.graphicsMemorySize);
                Assert.Equal("OpenGL ES 3.0", SystemInfo.graphicsDeviceVersion);
            }
            finally
            {
                gpuField?.SetValue(null, prevGpu);
            }
        }

        [Fact]
        public void AndroidStandalonePlayerExposesUnityEngineFacadeAndGuardsReflection()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevGetAttrs = ConsoleLogPath.s_GetAttributes;
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Assert.True(Debug.isDebugBuild);

                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;

                Assert.True(ProjectInfo.IsStandalonePlayer);
                Assert.Equal(RuntimePlatform.Android, Application.platform);
                Assert.False(Application.isEditor);
                Assert.True(Application.isMobilePlatform);
                Assert.False(Debug.isDebugBuild);

                var prevDebugOverride = Debug.s_IsDebugBuildOverride;
                try
                {
                    Debug.s_IsDebugBuildOverride = true;
                    Assert.True(Debug.isDebugBuild);
                }
                finally
                {
                    Debug.s_IsDebugBuildOverride = prevDebugOverride;
                }

                var assemblies = Unbound.MonoAppDomain.GetAssemblies(AppDomain.CurrentDomain);
                var facade = assemblies.FirstOrDefault(a => string.Equals(a.GetName().Name, "UnityEngine", StringComparison.Ordinal));
                Assert.NotNull(facade);
                var appType = facade.GetType("UnityEngine.Application");
                Assert.Equal(typeof(Application), appType);

                // MonoType.Resolve works when Assembly.GetCallingAssembly is unavailable (null caller).
                Assert.Equal(typeof(GameObject), Unbound.MonoType.Resolve(null, "UnityEngine.GameObject, UnityEngine.dll", false, false));

                // ConsoleLogPath survives POSIX getgroups() OverflowException under sandboxed mobile runtimes.
                string tempFile = Path.Combine(Path.GetTempPath(), $"unbound-android-log-{Guid.NewGuid():N}.log");
                File.WriteAllText(tempFile, "ok");
                try
                {
                    string expected = ConsoleLogPath.Resolve(tempFile);
                    int getAttrCalls = 0;
                    ConsoleLogPath.s_GetAttributes = _ =>
                    {
                        getAttrCalls++;
                        throw new OverflowException("simulated getgroups overflow");
                    };
                    var resolved = ConsoleLogPath.Resolve(tempFile);
                    Assert.True(getAttrCalls > 0);
                    Assert.Equal(expected, resolved);
                }
                finally
                {
                    try { File.Delete(tempFile); } catch { }
                }
            }
            finally
            {
                ConsoleLogPath.s_GetAttributes = prevGetAttrs;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Fact]
        public void Texture2D_StandaloneDropsNonReadableCpuCopiesWhileEditorKeepsThem()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            try
            {
                // Standalone Android player: Apply(makeNoLongerReadable: true) drops CPU pixel copies.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                var standaloneTex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
                standaloneTex.Apply(false, makeNoLongerReadable: true);
                Assert.False(standaloneTex.isReadable);
                Assert.Equal(0L, standaloneTex.RawBytes);
                UnityEngine.Object.DestroyImmediate(standaloneTex);

                // Control: Editor mode retains raw bytes for byte-array GetRawTextureData parity.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                var editorTex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
                editorTex.Apply(false, makeNoLongerReadable: true);
                Assert.False(editorTex.isReadable);
                Assert.Equal(16L * 16L * 4L, editorTex.RawBytes);
                UnityEngine.Object.DestroyImmediate(editorTex);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Fact]
        public void MeshSerialized_DirectDecodeMatchesPositionsNormalsUnorm8ColorsUvsAndSubmeshes()
        {
            // Stream 0 stride = 36 bytes: pos(12, f32x3) + normal(12, f32x3) + color(4, unorm8x4) + uv0(8, f32x2).
            const int vCount = 3;
            const int stride = 36;
            var vBytes = new byte[vCount * stride];
            void WriteF32(int off, float v) => BitConverter.GetBytes(v).CopyTo(vBytes, off);
            // Vertex 0
            WriteF32(0, 1f); WriteF32(4, 2f); WriteF32(8, 3f);
            WriteF32(12, 0f); WriteF32(16, 1f); WriteF32(20, 0f);
            vBytes[24] = 10; vBytes[25] = 20; vBytes[26] = 30; vBytes[27] = 255;
            WriteF32(28, 0.25f); WriteF32(32, 0.75f);
            // Vertex 1
            WriteF32(36, 4f); WriteF32(40, 5f); WriteF32(44, 6f);
            WriteF32(48, 0f); WriteF32(52, 0f); WriteF32(56, 1f);
            vBytes[60] = 200; vBytes[61] = 100; vBytes[62] = 50; vBytes[63] = 128;
            WriteF32(64, 0.5f); WriteF32(68, 0.5f);
            // Vertex 2
            WriteF32(72, -1f); WriteF32(76, 0f); WriteF32(80, 2f);
            WriteF32(84, 1f); WriteF32(88, 0f); WriteF32(92, 0f);
            vBytes[96] = 255; vBytes[97] = 0; vBytes[98] = 127; vBytes[99] = 64;
            WriteF32(100, 1f); WriteF32(104, 0f);

            var idxBytes = new byte[6];
            BitConverter.GetBytes((ushort)0).CopyTo(idxBytes, 0);
            BitConverter.GetBytes((ushort)2).CopyTo(idxBytes, 2);
            BitConverter.GetBytes((ushort)1).CopyTo(idxBytes, 4);

            static YNode Chan(int stream, int offset, int format, int dim) => Map(
                ("stream", Scalar(stream.ToString())),
                ("offset", Scalar(offset.ToString())),
                ("format", Scalar(format.ToString())),
                ("dimension", Scalar(dim.ToString())));

            var body = Map(
                ("m_Name", Scalar("DirectDecodeMesh")),
                ("m_IsReadable", Scalar("1")),
                ("m_IndexFormat", Scalar("0")),
                ("m_IndexBuffer", new YNode { Kind = YKind.Scalar, RawBytes = idxBytes }),
                ("m_SubMeshes", Seq(Map(
                    ("firstByte", Scalar("0")),
                    ("indexCount", Scalar("3")),
                    ("topology", Scalar("0")),
                    ("baseVertex", Scalar("0"))))),
                ("m_VertexData", Map(
                    ("m_VertexCount", Scalar(vCount.ToString())),
                    ("_typelessdata", new YNode { Kind = YKind.Scalar, RawBytes = vBytes }),
                    ("m_Channels", Seq(
                        Chan(0, 0, 0, 3),   // Position
                        Chan(0, 12, 0, 3),  // Normal
                        Chan(0, 0, 0, 0),   // Tangent (absent)
                        Chan(0, 24, 2, 4),  // Color UNorm8
                        Chan(0, 28, 0, 2)   // UV0
                    )))));

            var mesh = new Mesh();
            Assert.True(mesh.ReadUnitySerialized(body));
            Assert.Equal(new[] { new Vector3(1, 2, 3), new Vector3(4, 5, 6), new Vector3(-1, 0, 2) }, mesh.vertices);
            Assert.Equal(new[] { Vector3.up, Vector3.forward, Vector3.right }, mesh.normals);
            Assert.Equal(new[]
            {
                new Color32(10, 20, 30, 255),
                new Color32(200, 100, 50, 128),
                new Color32(255, 0, 127, 64),
            }, mesh.colors32);
            Assert.Equal(new[] { new Vector2(0.25f, 0.75f), new Vector2(0.5f, 0.5f), new Vector2(1f, 0f) }, mesh.uv);
            Assert.Equal(new[] { 0, 2, 1 }, mesh.GetIndices(0));
            UnityEngine.Object.DestroyImmediate(mesh);
        }

        [Fact]
        public void Texture2D_StandaloneNonReadable_GetRawThrowsUnityException_CopyBlocksFallsBackToGpu_AndReadableClonesRawBytes()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            try
            {
                // 1. Standalone non-readable uncompressed texture: GetRawTextureData throws UnityException (not NRE).
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                var standaloneUncomp = new Texture2D(4, 4, TextureFormat.RGBA32, false);
                standaloneUncomp.Apply(false, makeNoLongerReadable: true);
                Assert.Throws<UnityException>(() => standaloneUncomp.GetRawTextureData());
                UnityEngine.Object.DestroyImmediate(standaloneUncomp);

                // 2. Standalone non-readable block-compressed texture whose GPU handle exists:
                //    CPU blocks dropped -> GetRawTextureData throws UnityException, CopyBlocks falls back to gpuCopy.
                var src = new Texture2D(4, 4, TextureFormat.DXT1, false);
                var dst = new Texture2D(4, 4, TextureFormat.DXT1, false);
                src.LoadRawTextureData(new byte[8]);
                dst.LoadRawTextureData(new byte[8]);
                src.m_NativeHandle = 1001;
                dst.m_NativeHandle = 1002;
                src.Apply(false, makeNoLongerReadable: true);
                dst.Apply(false, makeNoLongerReadable: true);
                Assert.Throws<UnityException>(() => src.GetRawTextureData());
                bool gpuCopied = false;
                Texture2D.CopyBlocks(src, 0, 0, 0, -1, -1, dst, 0, 0, 0, () => gpuCopied = true, allLevels: true);
                Assert.True(gpuCopied);
                src.m_NativeHandle = 0;
                dst.m_NativeHandle = 0;
                UnityEngine.Object.DestroyImmediate(src);
                UnityEngine.Object.DestroyImmediate(dst);

                // 3. Readable Texture2D loaded from YNode.RawBytes does not alias the cached node buffer.
                var cachedBytes = new byte[4 * 4 * 4];
                cachedBytes[0] = 0x11;
                cachedBytes[1] = 0x22;
                cachedBytes[2] = 0x33;
                cachedBytes[3] = 0xFF;
                var texBody = Map(
                    ("m_Name", Scalar("ReadableTex")),
                    ("m_Width", Scalar("4")),
                    ("m_Height", Scalar("4")),
                    ("m_TextureFormat", Scalar(((int)TextureFormat.RGBA32).ToString())),
                    ("m_MipCount", Scalar("1")),
                    ("m_IsReadable", Scalar("1")),
                    ("_typelessdata", new YNode { Kind = YKind.Scalar, RawBytes = cachedBytes }));
                var readable = new Texture2D(1, 1);
                readable.ReadSerialized(texBody, null);
                readable.LoadRawTextureData(new byte[4 * 4 * 4]);
                Assert.Equal(0x11, cachedBytes[0]);
                Assert.Equal(0x22, cachedBytes[1]);
                Assert.Equal(0x33, cachedBytes[2]);
                UnityEngine.Object.DestroyImmediate(readable);

                // 4. BuiltinReaders.HexArray decodes pre-decoded YNode.RawBytes directly.
                var rawU16 = new byte[] { 0x01, 0x00, 0x02, 0x01 };
                var decoded = (ushort[])BuiltinReaders.HexArray(rawU16, typeof(ushort));
                Assert.Equal(new ushort[] { 1, 258 }, decoded);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }
        [Fact]
        public void Application_InternetReachability_UsesProviderOverride()
        {
            var prev = Application.InternetReachabilityProvider;
            try
            {
                // Unset provider falls back to ReachableViaLocalAreaNetwork (desktop/default).
                Application.InternetReachabilityProvider = null;
                Assert.Equal(NetworkReachability.ReachableViaLocalAreaNetwork, Application.internetReachability);

                // All three Unity NetworkReachability states propagate from the Android provider.
                Application.InternetReachabilityProvider = () => NetworkReachability.NotReachable;
                Assert.Equal(NetworkReachability.NotReachable, Application.internetReachability);

                Application.InternetReachabilityProvider = () => NetworkReachability.ReachableViaCarrierDataNetwork;
                Assert.Equal(NetworkReachability.ReachableViaCarrierDataNetwork, Application.internetReachability);

                Application.InternetReachabilityProvider = () => NetworkReachability.ReachableViaLocalAreaNetwork;
                Assert.Equal(NetworkReachability.ReachableViaLocalAreaNetwork, Application.internetReachability);
            }
            finally
            {
                Application.InternetReachabilityProvider = prev;
            }
        }

        [Fact]
        public void SceneManager_InitialSceneLoaded_ReportsMode2InStandaloneAndMode4InEditor()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            var modes = new System.Collections.Generic.List<int>();
            void OnLoaded(Scene scene, LoadSceneMode mode) => modes.Add((int)mode);
            SceneManager.sceneLoaded += OnLoaded;
            try
            {
                var emptyDocs = new System.Collections.Generic.List<YDocument>();

                // Control: Editor Play Mode reports PlayModeEntry (4).
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                SceneRegistry.ResetToUntitled();
                modes.Clear();
                SceneManagerInternal.LoadPath(
                    "Assets/Scenes/Boot.unity",
                    playModeEntry: true,
                    documents: emptyDocs,
                    hasDocuments: true,
                    playModeInitializers: false);
                Assert.Equal(new[] { 4 }, modes);

                // Standalone Android Player reports StandaloneEntry (2).
                ProjectInfo.IsAndroidPlayer = true;
                SceneRegistry.ResetToUntitled();
                modes.Clear();
                SceneManagerInternal.LoadPath(
                    "Assets/Scenes/Boot.unity",
                    playModeEntry: true,
                    documents: emptyDocs,
                    hasDocuments: true,
                    playModeInitializers: false);
                Assert.Equal(new[] { 2 }, modes);

                // Standalone iOS Player reports StandaloneEntry (2).
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = true;
                SceneRegistry.ResetToUntitled();
                modes.Clear();
                SceneManagerInternal.LoadPath(
                    "Assets/Scenes/Boot.unity",
                    playModeEntry: true,
                    documents: emptyDocs,
                    hasDocuments: true,
                    playModeInitializers: false);
                Assert.Equal(new[] { 2 }, modes);

                // Standalone Desktop Player reports StandaloneEntry (2).
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = true;
                SceneRegistry.ResetToUntitled();
                modes.Clear();
                SceneManagerInternal.LoadPath(
                    "Assets/Scenes/Boot.unity",
                    playModeEntry: true,
                    documents: emptyDocs,
                    hasDocuments: true,
                    playModeInitializers: false);
                Assert.Equal(new[] { 2 }, modes);
            }
            finally
            {
                SceneManager.sceneLoaded -= OnLoaded;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                SceneRegistry.ResetToUntitled();
            }
        }

        [Fact]
        public void ScriptMessages_Validate_SkippedInStandalonePlayerAndRunsInEditor()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var so = ScriptableObject.CreateInstance<OnValidateProbeSo>();
            try
            {
                // Control: Editor mode invokes OnValidate.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Assert.True(Application.isEditor);
                ScriptMessages.Validate(so);
                Assert.Equal(1, so.ValidateCount);

                // Standalone Android player: Editor-only OnValidate must not run.
                ProjectInfo.IsAndroidPlayer = true;
                Assert.False(Application.isEditor);
                ScriptMessages.Validate(so);
                Assert.Equal(1, so.ValidateCount);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                UnityEngine.Object.DestroyImmediate(so);
            }
        }

        [Fact]
        public void AndroidFrameDeltaTime_PreservesWallDeltaForUnscaledClockWhileClampingScaledClock()
        {
            Assert.Equal(1.5, AndroidEntry.NormalizeFrameDeltaTime(1.5f), 6);
            Assert.Equal(4.8, AndroidEntry.NormalizeFrameDeltaTime(4.8f), 4);
            Assert.Equal(1.0 / 60.0, AndroidEntry.NormalizeFrameDeltaTime(0f), 6);
            Assert.Equal(1.0 / 60.0, AndroidEntry.NormalizeFrameDeltaTime(-0.5f), 6);
            Assert.Equal(1.0 / 60.0, AndroidEntry.NormalizeFrameDeltaTime(float.NaN), 6);
            Assert.Equal(1.0 / 60.0, AndroidEntry.NormalizeFrameDeltaTime(float.PositiveInfinity), 6);

            float prevMaxDelta = Time.maximumDeltaTime;
            float prevScale = Time.timeScale;
            try
            {
                Time.ResetForPlayMode();
                Time.maximumDeltaTime = 0.1f;
                Time.timeScale = 1f;

                // Frame 0 uses the play-start delta.
                Time.BeginFrame(AndroidEntry.NormalizeFrameDeltaTime(1f / 60f));
                // Frame 1 receives a long first-frame wall delta (e.g. shader compilation).
                double realDt = AndroidEntry.NormalizeFrameDeltaTime(1.5f);
                Time.BeginFrame(realDt);

                Assert.Equal(1.5f, Time.unscaledDeltaTime, 5);
                Assert.Equal(0.1f, Time.deltaTime, 5);
            }
            finally
            {
                Time.maximumDeltaTime = prevMaxDelta;
                Time.timeScale = prevScale;
                Time.ResetForPlayMode();
            }
        }

        [Fact]
        public void AndroidBootConfig_PersistentDataPathUsesExternalDirFromV8AndFallsBackToDataDir()
        {
            static byte[] BuildMinimalConfig(uint version, string dataDir, string? persistentDir)
            {
                using var ms = new MemoryStream();
                using var bw = new BinaryWriter(ms, System.Text.Encoding.UTF8, leaveOpen: true);
                void WriteStr(string s)
                {
                    var bytes = System.Text.Encoding.UTF8.GetBytes(s);
                    bw.Write((uint)bytes.Length);
                    bw.Write(bytes);
                }

                bw.Write((byte)'U'); bw.Write((byte)'B'); bw.Write((byte)'C'); bw.Write((byte)'1');
                bw.Write(version);
                WriteStr(dataDir);
                WriteStr(dataDir + "/managed");
                WriteStr(dataDir + "/facades");
                WriteStr("SampleApp");
                WriteStr("SampleCo");
                WriteStr("com.sample.App");
                WriteStr("1.0");
                WriteStr(Unbound.Runtime.Compat.Measured6000_0);
                WriteStr("Android OS 14");
                WriteStr("Device");
                WriteStr("Assets/Main.unity");
                bw.Write(0.02f); bw.Write(0.33333334f); bw.Write(1f);
                bw.Write(0); bw.Write(0);
                bw.Write(0f); bw.Write(0f); bw.Write(1f);
                bw.Write((byte)0); bw.Write((byte)0); bw.Write((byte)0);
                bw.Write((uint)0); // tags
                bw.Write((uint)0); // layers
                bw.Write((uint)0); // sorting layers
                bw.Write((uint)0); // scenes
                bw.Write((uint)0); // assemblies
                bw.Write((uint)0); // preloaded
                bw.Write((uint)0); // builtins
                bw.Write((byte)0); // has features
                bw.Write((uint)0); // features
                bw.Write((uint)0); // input axes
                bw.Write((uint)0); // shader guids
                bw.Write((uint)0); // shader headers
                bw.Write((byte)0); // has runtime initializer manifest
                bw.Write((uint)0); // runtime initializers
                if (version >= 2) bw.Write((uint)0); // facade names
                if (version >= 3) bw.Write((uint)0); // shader defines
                if (version >= 4) bw.Write(0); // active input handler
                if (version >= 5) WriteStr(""); // cloud project id
                if (version >= 6) bw.Write(4096); // system memory mb
                if (version >= 7) { WriteStr("en-US"); bw.Write(2400); } // locale + cpu freq
                if (version >= 8) bw.Write((uint)0); // asset index
                if (version >= 9) WriteStr(persistentDir ?? "");
                bw.Flush();
                return ms.ToArray();
            }

            string dataDir = "/data/user/0/com.sample.App/files/unbound";
            string externalDir = "/storage/emulated/0/Android/data/com.sample.App/files";

            var v9 = AndroidEntry.ParseBootConfigBinary(BuildMinimalConfig(9, dataDir, externalDir));
            Assert.Equal(externalDir, v9.PersistentDataDir);
            Assert.Equal(externalDir, AndroidEntry.ResolvePersistentDataPath(v9));

            // Control: legacy v8 config (without PersistentDataDir) falls back to <dataDir>/persistent.
            var v8 = AndroidEntry.ParseBootConfigBinary(BuildMinimalConfig(8, dataDir, null));
            Assert.Equal("", v8.PersistentDataDir);
            Assert.Equal(Path.Combine(dataDir, "persistent"), AndroidEntry.ResolvePersistentDataPath(v8));
        }

        sealed class OnValidateProbeSo : ScriptableObject
        {
            public int ValidateCount;
            void OnValidate() => ValidateCount++;
        }
    }
}
