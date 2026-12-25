using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.AndroidHost;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using UnityEngine.Tests;
using UnityEngineInternal.Input;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class AndroidInputHandlingTests
    {
        static byte[] BuildMinimalAndroidBootConfig(uint version, int? activeInputHandler = null)
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);

            void WriteStr(string s)
            {
                var bytes = Encoding.UTF8.GetBytes(s);
                w.Write((uint)bytes.Length);
                w.Write(bytes);
            }

            w.Write((byte)'U');
            w.Write((byte)'B');
            w.Write((byte)'C');
            w.Write((byte)'1');
            w.Write(version);

            // 11 header strings: DataDir..FirstScene
            for (int i = 0; i < 11; i++)
                WriteStr(i == 7 ? TestRelease.Measured : "");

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
                w.Write(activeInputHandler ?? 0);

            w.Flush();
            return ms.ToArray();
        }

        [Theory]
        [InlineData(0, false, false)]
        [InlineData(1, true, true)]
        [InlineData(2, false, true)]
        public void AndroidBootConfigV4_ParsesAndAppliesActiveInputHandler(
            int activeInputHandler, bool expectedLegacyDisabled, bool expectedNativeEnabled)
        {
            var bytes = BuildMinimalAndroidBootConfig(version: 4, activeInputHandler: activeInputHandler);
            var cfg = AndroidEntry.ParseBootConfigBinary(bytes);
            Assert.Equal(activeInputHandler, cfg.ActiveInputHandler);

            bool prevLegacyDisabled = Input.s_InputManagerDisabled;
            bool prevNativeEnabled = NativeInput.Enabled;
            try
            {
                StandaloneHostRuntime.ApplyInputHandling(cfg.ActiveInputHandler);
                Assert.Equal(expectedLegacyDisabled, Input.s_InputManagerDisabled);
                Assert.Equal(expectedNativeEnabled, NativeInput.Enabled);
            }
            finally
            {
                Input.s_InputManagerDisabled = prevLegacyDisabled;
                NativeInput.Enabled = prevNativeEnabled;
            }
        }

        [Fact]
        public void AndroidBootConfigV3_DefaultsActiveInputHandlerToLegacy()
        {
            var bytes = BuildMinimalAndroidBootConfig(version: 3);
            var cfg = AndroidEntry.ParseBootConfigBinary(bytes);
            Assert.Equal(0, cfg.ActiveInputHandler);
        }

        [Fact]
        public unsafe void AndroidStandalone_InitialNativeInputUpdate_ReportsKeyboardAndAnswersKeyboardIoctls()
        {
            using var _pin = TestRelease.Pin(TestRelease.Measured);
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevLegacyDisabled = Input.s_InputManagerDisabled;
            bool prevNativeEnabled = NativeInput.Enabled;
            var prevDiscovered = NativeInputSystem.onDeviceDiscovered;
            var prevBefore = NativeInputSystem.onBeforeUpdate;
            var prevUpdate = NativeInputSystem.onUpdate;

            var discovered = new List<(int Id, string Descriptor)>();
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;

                // Standalone Android must not rely on the Linux Editor keyboard-configuration RPC.
                Assert.False(Compat.KeyboardConfigurationMeasured);

                NativeInput.ResetForDomainReload();
                StandaloneHostRuntime.ApplyInputHandling(activeInputHandler: 2);
                NativeInputSystem.onDeviceDiscovered = (id, desc) => discovered.Add((id, desc));
                NativeInputSystem.onBeforeUpdate = _ => { };
                NativeInputSystem.onUpdate = (_, bufferPtr) => *(NativeInputEventBuffer*)bufferPtr = default;

                NativeInputSystem.Update(NativeInputUpdateType.Dynamic);

                Assert.Contains(discovered, d => d.Id == NativeInput.MouseId && d.Descriptor.Contains("\"type\":\"Mouse\""));
                Assert.Contains(discovered, d => d.Id == NativeInput.KeyboardId && d.Descriptor.Contains("\"type\":\"Keyboard\""));

                // KBLT ('KeyboardLayoutCommand') and KYCF ('KeyNameCommand') succeed cleanly on Android.
                byte* payload = stackalloc byte[260];
                Assert.Equal(1L, NativeInputSystem.IOCTL(NativeInput.KeyboardId, 0x4B424C54, (IntPtr)payload, 256));
                *(int*)payload = 94; // Key.F1
                Assert.Equal(1L, NativeInputSystem.IOCTL(NativeInput.KeyboardId, 0x4B594346, (IntPtr)payload, 260));

                // Control: activeInputHandler == 0 leaves native input disabled and reports no devices.
                discovered.Clear();
                NativeInput.ResetForDomainReload();
                StandaloneHostRuntime.ApplyInputHandling(activeInputHandler: 0);
                NativeInputSystem.Update(NativeInputUpdateType.Dynamic);
                Assert.Empty(discovered);
            }
            finally
            {
                NativeInputSystem.onDeviceDiscovered = prevDiscovered;
                NativeInputSystem.onBeforeUpdate = prevBefore;
                NativeInputSystem.onUpdate = prevUpdate;
                NativeInput.ResetForDomainReload();
                Input.s_InputManagerDisabled = prevLegacyDisabled;
                NativeInput.Enabled = prevNativeEnabled;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }
    }
}
