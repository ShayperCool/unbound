using System;
using System.Collections.Generic;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngineInternal.Input;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class NativeInputTouchscreenTests
    {
        static List<(int Id, string Description)> DiscoverDevices(bool iosPlayer, bool androidPlayer)
        {
            var discovered = new List<(int, string)>();
            var prevIos = ProjectInfo.IsIosPlayer;
            var prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevEnabled = NativeInput.Enabled;
            var prevCallback = NativeInputSystem.onDeviceDiscovered;
            try
            {
                ProjectInfo.IsIosPlayer = iosPlayer;
                ProjectInfo.IsAndroidPlayer = androidPlayer;
                NativeInput.Enabled = true;
                NativeInputSystem.onDeviceDiscovered = (id, desc) => discovered.Add((id, desc));
                NativeInput.ResetForDomainReload();
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                return discovered;
            }
            finally
            {
                NativeInputSystem.onDeviceDiscovered = prevCallback;
                NativeInput.Enabled = prevEnabled;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                NativeInput.ResetForDomainReload();
            }
        }

        [Fact]
        public void ReportsTouchscreenOnIosAndAndroidButNotDesktop()
        {
            // Desktop control: no Touchscreen reported.
            var desktop = DiscoverDevices(iosPlayer: false, androidPlayer: false);
            Assert.DoesNotContain(desktop, d => d.Id == NativeInput.TouchscreenId);

            // iOS player: Touchscreen reported with type="Touchscreen", interface="iOS".
            var ios = DiscoverDevices(iosPlayer: true, androidPlayer: false);
            var iosTouch = Assert.Single(ios, d => d.Id == NativeInput.TouchscreenId);
            using (var doc = JsonDocument.Parse(iosTouch.Description))
            {
                Assert.Equal("Touchscreen", doc.RootElement.GetProperty("type").GetString());
                Assert.Equal("iOS", doc.RootElement.GetProperty("interface").GetString());
            }

            // Android player: Touchscreen reported with type="Touchscreen", interface="Android".
            var android = DiscoverDevices(iosPlayer: false, androidPlayer: true);
            var androidTouch = Assert.Single(android, d => d.Id == NativeInput.TouchscreenId);
            using (var doc = JsonDocument.Parse(androidTouch.Description))
            {
                Assert.Equal("Touchscreen", doc.RootElement.GetProperty("type").GetString());
                Assert.Equal("Android", doc.RootElement.GetProperty("interface").GetString());
            }
        }

        [Fact]
        public void DynamicDeviceIdsDoNotCollideWithTouchscreenIdOnMobile()
        {
            var prevIos = ProjectInfo.IsIosPlayer;
            var prevEnabled = NativeInput.Enabled;
            try
            {
                ProjectInfo.IsIosPlayer = true;
                NativeInput.Enabled = true;
                NativeInput.ResetForDomainReload();
                int dynamicId = NativeInput.AllocateDeviceId();
                Assert.True(dynamicId > NativeInput.TouchscreenId, $"Expected dynamic id > {NativeInput.TouchscreenId}, got {dynamicId}");
            }
            finally
            {
                NativeInput.Enabled = prevEnabled;
                ProjectInfo.IsIosPlayer = prevIos;
                NativeInput.ResetForDomainReload();
            }
        }
    }
}
