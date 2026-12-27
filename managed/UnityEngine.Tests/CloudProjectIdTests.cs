using System;
using System.IO;
using System.Text;
using Unbound.AndroidHost;
using Unbound.Host;
using Unbound.PlayerHost;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class CloudProjectIdTests
    {
        static void WriteStr(BinaryWriter w, string s)
        {
            var bytes = Encoding.UTF8.GetBytes(s);
            w.Write((uint)bytes.Length);
            w.Write(bytes);
        }

        static byte[] BuildDesktopBootConfig(
            uint version,
            string productName,
            string companyName,
            string bundleId,
            string appVersion,
            string cloudProjectId = null)
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);

            w.Write((byte)'U');
            w.Write((byte)'B');
            w.Write((byte)'C');
            w.Write((byte)'1');
            w.Write(version);

            // Runtime-injected paths (10 strings)
            for (int i = 0; i < 10; i++)
                WriteStr(w, "");
            w.Write(1280); // ScreenWidth
            w.Write(720);  // ScreenHeight
            w.Write((byte)0); // BatchMode
            w.Write(0u); // CommandLine

            WriteStr(w, "linux"); // TargetOs
            WriteStr(w, productName);
            WriteStr(w, companyName);
            WriteStr(w, ""); // ProductGuid
            WriteStr(w, bundleId);
            WriteStr(w, appVersion);
            WriteStr(w, TestRelease.Measured); // UnityVersion
            WriteStr(w, ""); // UnityRevision
            w.Write((byte)0); // IsDevelopmentBuild
            w.Write(1024); // DefaultScreenWidth
            w.Write(768);  // DefaultScreenHeight
            w.Write((byte)1); // FullscreenMode
            w.Write((byte)0); // ResizableWindow
            w.Write((byte)1); // DefaultIsNativeResolution
            w.Write((byte)1); // RunInBackground
            WriteStr(w, "Assets/Main.unity"); // FirstScene

            w.Write(0u); // BuildScenes
            w.Write(0u); // Tags
            w.Write(0u); // Layers
            w.Write(0u); // RenderingLayers
            w.Write(0u); // SortingLayers

            w.Write(0.02d); // FixedDeltaTime
            w.Write((byte)0); // FixedDeltaTimeTicks
            w.Write(0.33333334f); // MaximumDeltaTime
            w.Write(0.03f); // MaximumParticleDeltaTime
            w.Write(1.0f); // TimeScale
            w.Write(0); // ActiveInputHandler
            w.Write(0u); // InputAxes

            w.Write(0); // ColorSpace
            w.Write(1); // VSyncCount
            w.Write(0); // TransparencySortMode
            w.Write(0f); w.Write(0f); w.Write(1f); // TransparencySortAxis
            w.Write((byte)0); w.Write((byte)0); w.Write((byte)0); // TierUseHdr
            w.Write(0u); // ShaderDefines
            w.Write(0u); // ScriptingDefines
            w.Write(0u); // Features
            w.Write(0u); // DisabledModules
            w.Write(0u); // PreloadedAssets
            w.Write(0u); // Builtins
            w.Write(0u); // BuiltinRemovedPaths
            w.Write(0u); // ShaderGuids
            w.Write(0u); // ShaderHeaders
            w.Write(0u); // Assemblies
            w.Write((byte)0); // HasRuntimeInitializerManifest
            w.Write(0u); // RuntimeInitializers
            w.Write(0u); // NativePlugins
            w.Write(0u); // PreloadedNativePlugins
            WriteStr(w, ""); // RenderPipelineJson
            if (version >= 101)
                WriteStr(w, cloudProjectId ?? "");

            w.Flush();
            return ms.ToArray();
        }

        static byte[] BuildAndroidBootConfig(
            uint version,
            string productName,
            string companyName,
            string packageName,
            string versionName,
            string cloudProjectId = null)
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);

            w.Write((byte)'U');
            w.Write((byte)'B');
            w.Write((byte)'C');
            w.Write((byte)'1');
            w.Write(version);

            WriteStr(w, ""); // DataDir
            WriteStr(w, ""); // ManagedDir
            WriteStr(w, ""); // FacadeDir
            WriteStr(w, productName);
            WriteStr(w, companyName);
            WriteStr(w, packageName);
            WriteStr(w, versionName);
            WriteStr(w, TestRelease.Measured); // UnityVersion
            WriteStr(w, "Android OS 15"); // OperatingSystem
            WriteStr(w, "TestDevice"); // DeviceModel
            WriteStr(w, "Assets/Main.unity"); // FirstScene

            w.Write(0.02f); // FixedDeltaTime
            w.Write(0.33333334f); // MaximumDeltaTime
            w.Write(1.0f); // TimeScale
            w.Write(0); // ColorSpace
            w.Write(0); // TransparencySortMode
            w.Write(0f); w.Write(0f); w.Write(1f); // TransparencySortAxis
            w.Write((byte)0); w.Write((byte)0); w.Write((byte)0); // TierUseHdr

            w.Write(0u); // Tags
            w.Write(0u); // Layers
            w.Write(0u); // SortingLayers
            w.Write(0u); // BuildScenes
            w.Write(0u); // Assemblies
            w.Write(0u); // PreloadedAssets
            w.Write(0u); // Builtins
            w.Write((byte)1); // HasFeatures
            w.Write(0u); // Features
            w.Write(0u); // InputAxes
            w.Write(0u); // ShaderGuids
            w.Write(0u); // ShaderHeaders
            w.Write((byte)0); // HasRuntimeInitializerManifest
            w.Write(0u); // RuntimeInitializers
            if (version >= 2)
                w.Write(0u); // FacadeNames
            if (version >= 3)
                w.Write(0u); // ShaderDefines
            if (version >= 4)
                w.Write(0); // ActiveInputHandler
            if (version >= 5)
                WriteStr(w, cloudProjectId ?? "");

            w.Flush();
            return ms.ToArray();
        }

        [Fact]
        public void DesktopBootConfigV101_PopulatesCloudProjectIdAndIdentity()
        {
            const string expectedCloudId = "264da68f-1111-2222-3333-444455556666";
            string prevProduct = ProjectInfo.ProductName;
            string prevCompany = ProjectInfo.CompanyName;
            string prevIdentifier = ProjectInfo.Identifier;
            string prevVersion = ProjectInfo.BundleVersion;
            string prevCloudId = ProjectInfo.CloudProjectId;
            try
            {
                var bytes = BuildDesktopBootConfig(
                    version: 101,
                    productName: "StandaloneDemo",
                    companyName: "AcmeGames",
                    bundleId: "com.acmegames.standalonedemo",
                    appVersion: "2.3.4",
                    cloudProjectId: expectedCloudId);

                var cfg = PlayerEntry.ParseBootConfigBinary(bytes);
                Assert.Equal(expectedCloudId, cfg.CloudProjectId);

                PlayerEntry.ApplyProjectIdentity(cfg);
                Assert.Equal(expectedCloudId, ProjectInfo.CloudProjectId);
                Assert.Equal(expectedCloudId, Application.cloudProjectId);
                Assert.Equal(expectedCloudId, UnityEngine.Device.Application.cloudProjectId);
                Assert.Equal("StandaloneDemo", Application.productName);
                Assert.Equal("AcmeGames", Application.companyName);
                Assert.Equal("com.acmegames.standalonedemo", Application.identifier);
                Assert.Equal("2.3.4", Application.version);

                // Control: omitted/empty cloudProjectId resets ProjectInfo.CloudProjectId to "".
                var emptyBytes = BuildDesktopBootConfig(
                    version: 101,
                    productName: "StandaloneDemo",
                    companyName: "AcmeGames",
                    bundleId: "com.acmegames.standalonedemo",
                    appVersion: "2.3.4",
                    cloudProjectId: "");
                var emptyCfg = PlayerEntry.ParseBootConfigBinary(emptyBytes);
                PlayerEntry.ApplyProjectIdentity(emptyCfg);
                Assert.Equal("", ProjectInfo.CloudProjectId);
                Assert.Equal("", Application.cloudProjectId);
                Assert.Equal("", UnityEngine.Device.Application.cloudProjectId);

                // Backwards compatibility: v100 payloads decode cleanly with empty CloudProjectId.
                var v100Bytes = BuildDesktopBootConfig(
                    version: 100,
                    productName: "LegacyDesktop",
                    companyName: "AcmeGames",
                    bundleId: "com.acmegames.legacy",
                    appVersion: "1.0.0");
                var v100Cfg = PlayerEntry.ParseBootConfigBinary(v100Bytes);
                Assert.Equal("", v100Cfg.CloudProjectId);
            }
            finally
            {
                ProjectInfo.ProductName = prevProduct;
                ProjectInfo.CompanyName = prevCompany;
                ProjectInfo.Identifier = prevIdentifier;
                ProjectInfo.BundleVersion = prevVersion;
                ProjectInfo.CloudProjectId = prevCloudId;
            }
        }

        [Fact]
        public void AndroidBootConfigV5_PopulatesCloudProjectIdAndIdentity()
        {
            const string expectedCloudId = "0a1b2c3d-aaaa-bbbb-cccc-ddddeeeeffff";
            string prevProduct = ProjectInfo.ProductName;
            string prevCompany = ProjectInfo.CompanyName;
            string prevIdentifier = ProjectInfo.Identifier;
            string prevVersion = ProjectInfo.BundleVersion;
            string prevCloudId = ProjectInfo.CloudProjectId;
            try
            {
                var bytes = BuildAndroidBootConfig(
                    version: 5,
                    productName: "AndroidDemo",
                    companyName: "MobileCo",
                    packageName: "com.mobileco.androiddemo",
                    versionName: "3.1.0",
                    cloudProjectId: expectedCloudId);

                var cfg = AndroidEntry.ParseBootConfigBinary(bytes);
                Assert.Equal(expectedCloudId, cfg.CloudProjectId);

                AndroidEntry.ApplyProjectIdentity(cfg);
                Assert.Equal(expectedCloudId, ProjectInfo.CloudProjectId);
                Assert.Equal(expectedCloudId, Application.cloudProjectId);
                Assert.Equal(expectedCloudId, UnityEngine.Device.Application.cloudProjectId);
                Assert.Equal("AndroidDemo", Application.productName);
                Assert.Equal("MobileCo", Application.companyName);
                Assert.Equal("com.mobileco.androiddemo", Application.identifier);
                Assert.Equal("3.1.0", Application.version);

                // Control: empty cloudProjectId resets ProjectInfo.CloudProjectId to "".
                var emptyBytes = BuildAndroidBootConfig(
                    version: 5,
                    productName: "AndroidDemo",
                    companyName: "MobileCo",
                    packageName: "com.mobileco.androiddemo",
                    versionName: "3.1.0",
                    cloudProjectId: "");
                var emptyCfg = AndroidEntry.ParseBootConfigBinary(emptyBytes);
                AndroidEntry.ApplyProjectIdentity(emptyCfg);
                Assert.Equal("", ProjectInfo.CloudProjectId);
                Assert.Equal("", Application.cloudProjectId);
                Assert.Equal("", UnityEngine.Device.Application.cloudProjectId);

                // Backwards compatibility: v4 payloads decode cleanly with empty CloudProjectId.
                var v4Bytes = BuildAndroidBootConfig(
                    version: 4,
                    productName: "LegacyAndroid",
                    companyName: "MobileCo",
                    packageName: "com.mobileco.legacy",
                    versionName: "1.0.0");
                var v4Cfg = AndroidEntry.ParseBootConfigBinary(v4Bytes);
                Assert.Equal("", v4Cfg.CloudProjectId);
            }
            finally
            {
                ProjectInfo.ProductName = prevProduct;
                ProjectInfo.CompanyName = prevCompany;
                ProjectInfo.Identifier = prevIdentifier;
                ProjectInfo.BundleVersion = prevVersion;
                ProjectInfo.CloudProjectId = prevCloudId;
            }
        }

        [Fact]
        public void GameConfig_DeserializesCloudProjectIdWithEmptyDefault()
        {
            var opts = new System.Text.Json.JsonSerializerOptions { PropertyNameCaseInsensitive = true };
            var withId = System.Text.Json.JsonSerializer.Deserialize<GameConfig>(
                """{"productName":"RunDemo","cloudProjectId":"99887766-5544-3322-1100-aabbccddeeff"}""",
                opts);
            Assert.NotNull(withId);
            Assert.Equal("99887766-5544-3322-1100-aabbccddeeff", withId.CloudProjectId);

            var withoutId = System.Text.Json.JsonSerializer.Deserialize<GameConfig>(
                """{"productName":"RunDemo"}""",
                opts);
            Assert.NotNull(withoutId);
            Assert.Equal("", withoutId.CloudProjectId);
        }
    }
}
