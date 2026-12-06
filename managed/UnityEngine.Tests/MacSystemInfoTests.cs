using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>macOS SystemInfo machine identity, hardware, Metal GPU identity/memory, and
    /// battery tests (tests/projects/macsysinfo, Unity 6000.0.71f1 macOS Editor).</summary>
    public class MacSystemInfoTests
    {
        static string RunTool(string path, string args)
        {
            var info = new ProcessStartInfo(path, args) { RedirectStandardOutput = true, UseShellExecute = false };
            using var process = Process.Start(info);
            var text = process.StandardOutput.ReadToEnd().TrimEnd('\r', '\n');
            process.WaitForExit();
            return text;
        }

        static string Sysctl(string name) => RunTool("/usr/sbin/sysctl", "-n " + name).Trim();

        sealed class LogCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> UnboundMessages = new List<string>();
            internal LogCapture(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
            {
                string message = args != null && args.Length > 0
                    ? string.Format(CultureInfo.InvariantCulture, format, args)
                    : format;
                if (message != null && message.Contains("Unbound:", StringComparison.Ordinal))
                    UnboundMessages.Add(message);
                m_Inner.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, UnityEngine.Object context) => m_Inner.LogException(exception, context);
        }

        [Fact]
        public void MachineFactsAreTheOsAnswers()
        {
            if (!OperatingSystem.IsMacOS()) return;
            using var release = TestRelease.Pin(TestRelease.Measured);
            MachineIdentity.ResetMacCacheForTests();
            SystemInfo.ResetBatteryCacheForTests();

            var prevProfile = GraphicsDeviceProfile.Current;
            var prevHandler = UnityEngine.Debug.unityLogger.logHandler;
            var capture = new LogCapture(prevHandler);
            UnityEngine.Debug.unityLogger.logHandler = capture;
            GraphicsDeviceProfile.Select("Metal");
            try
            {
                string swVers = RunTool("/usr/bin/sw_vers", "-productVersion").Trim();
                if (swVers.Split('.').Length == 2) swVers += ".0";
                Assert.Equal("Mac OS X " + swVers, SystemInfo.operatingSystem);
                Assert.Equal(OperatingSystemFamily.MacOSX, SystemInfo.operatingSystemFamily);
                Assert.Equal(DeviceType.Desktop, SystemInfo.deviceType);

                string expectedBrand = MachineIdentity.CollapseBrandWhitespace(Sysctl("machdep.cpu.brand_string"));
                Assert.Equal(expectedBrand, SystemInfo.processorType);
                Assert.Equal(SystemInfo.processorType, SystemInfo.processorModel);
                Assert.Equal(MachineIdentity.ClassifyMacProcessorManufacturer(expectedBrand), SystemInfo.processorManufacturer);
                Assert.Equal(int.Parse(Sysctl("hw.ncpu"), CultureInfo.InvariantCulture), SystemInfo.processorCount);
                Assert.Equal(
                    (int)(double.Parse(Sysctl("hw.tbfrequency"), CultureInfo.InvariantCulture) / 10000.0),
                    SystemInfo.processorFrequency);
                Assert.Equal(
                    (int)((ulong)long.Parse(Sysctl("hw.memsize"), CultureInfo.InvariantCulture) >> 20),
                    SystemInfo.systemMemorySize);
                Assert.Equal(Sysctl("hw.model"), SystemInfo.deviceModel);
                Assert.Equal(RunTool("/usr/sbin/scutil", "--get ComputerName"), SystemInfo.deviceName);

                var ioreg = RunTool("/usr/sbin/ioreg", "-rd1 -c IOPlatformExpertDevice");
                var uuidMatch = Regex.Match(ioreg, "\"IOPlatformUUID\"\\s*=\\s*\"([^\"]+)\"");
                Assert.True(uuidMatch.Success);
                Assert.Equal(uuidMatch.Groups[1].Value, SystemInfo.deviceUniqueIdentifier);

                float level = SystemInfo.batteryLevel;
                var status = SystemInfo.batteryStatus;
                Assert.True(level == -1f || (level >= 0f && level <= 1f));
                Assert.True(Enum.IsDefined(typeof(BatteryStatus), status));

                Assert.Equal("Apple", SystemInfo.graphicsDeviceVendor);
                Assert.Equal("Metal", SystemInfo.graphicsDeviceVersion);
                Assert.Equal(0, SystemInfo.graphicsDeviceID);
                Assert.Equal(0, SystemInfo.graphicsDeviceVendorID);
                Assert.True(SystemInfo.graphicsMemorySize > 0);
                Assert.True(SystemInfo.maxGraphicsBufferSize > 0);

                Assert.Empty(capture.UnboundMessages);
            }
            finally
            {
                GraphicsDeviceProfile.Select(prevProfile.Type.ToString());
                UnityEngine.Debug.unityLogger.logHandler = prevHandler;
                MachineIdentity.ResetMacCacheForTests();
                SystemInfo.ResetBatteryCacheForTests();
            }
        }

        [Fact]
        public void ParseMacSystemInfoAndBatteryJsonHandlesHardwareAndBatteryEdgeCases()
        {
            var appleSilicon = MachineIdentity.ParseMacSystemInfoJson(
                "{\"operatingSystem\":\"Mac OS X 26.6.2\",\"processorType\":\"Apple M2 Pro\"," +
                "\"processorManufacturer\":\"Apple\",\"processorCount\":12,\"processorFrequency\":2400," +
                "\"systemMemoryMb\":16384,\"deviceModel\":\"Mac14,9\",\"deviceName\":\"Studio Mac\"," +
                "\"deviceUniqueIdentifier\":\"11111111-2222-3333-4444-555555555555\"," +
                "\"metal\":{\"name\":\"Apple M2 Pro\",\"vendor\":\"Apple\",\"version\":\"Metal\"," +
                "\"vendorId\":0,\"deviceId\":0,\"memoryMb\":12124,\"maxBufferBytes\":9534832640}}");
            Assert.NotNull(appleSilicon);
            Assert.Equal("Mac OS X 26.6.2", appleSilicon.OperatingSystem);
            Assert.Equal("Apple M2 Pro", appleSilicon.ProcessorType);
            Assert.Equal("Apple", appleSilicon.ProcessorManufacturer);
            Assert.Equal(12, appleSilicon.ProcessorCount);
            Assert.Equal(2400, appleSilicon.ProcessorFrequency);
            Assert.Equal(16384, appleSilicon.SystemMemoryMb);
            Assert.Equal("Mac14,9", appleSilicon.DeviceModel);
            Assert.Equal("Studio Mac", appleSilicon.DeviceName);
            Assert.Equal("11111111-2222-3333-4444-555555555555", appleSilicon.DeviceUniqueIdentifier);
            Assert.NotNull(appleSilicon.Metal);
            Assert.Equal("Apple M2 Pro", appleSilicon.Metal.Name);
            Assert.Equal("Apple", appleSilicon.Metal.Vendor);
            Assert.Equal("Metal", appleSilicon.Metal.Version);
            Assert.Equal(0, appleSilicon.Metal.VendorId);
            Assert.Equal(0, appleSilicon.Metal.DeviceId);
            Assert.Equal(12124, appleSilicon.Metal.MemoryMb);
            Assert.Equal(9534832640L, appleSilicon.Metal.MaxBufferBytes);

            var noMetal = MachineIdentity.ParseMacSystemInfoJson(
                "{\"operatingSystem\":\"Mac OS X 15.3.1\",\"processorType\":\"Intel(R) Core(TM) i9\"," +
                "\"processorManufacturer\":\"Intel\",\"processorCount\":16,\"processorFrequency\":2400," +
                "\"systemMemoryMb\":32768,\"deviceModel\":\"MacBookPro16,1\",\"deviceName\":\"Dev Mac\"," +
                "\"deviceUniqueIdentifier\":\"AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE\",\"metal\":null}");
            Assert.NotNull(noMetal);
            Assert.Null(noMetal.Metal);

            // Desktop Mac without internal battery -> -1 and Unknown.
            Assert.Equal((-1f, BatteryStatus.Unknown), MachineIdentity.ParseMacBatteryJson("{\"level\":-1.0,\"status\":0}"));
            // Laptop battery states.
            Assert.Equal((0.55f, BatteryStatus.Charging), MachineIdentity.ParseMacBatteryJson("{\"level\":0.55,\"status\":1}"));
            Assert.Equal((0.42f, BatteryStatus.Discharging), MachineIdentity.ParseMacBatteryJson("{\"level\":0.42,\"status\":2}"));
            Assert.Equal((0.8f, BatteryStatus.NotCharging), MachineIdentity.ParseMacBatteryJson("{\"level\":0.8,\"status\":3}"));
            Assert.Equal((1f, BatteryStatus.Full), MachineIdentity.ParseMacBatteryJson("{\"level\":1.0,\"status\":4}"));
            // Out-of-range status clamps to Unknown.
            Assert.Equal((-1f, BatteryStatus.Unknown), MachineIdentity.ParseMacBatteryJson("{\"level\":-1.0,\"status\":99}"));
        }

        [Fact]
        public void MacFormattingAndClassificationHelpersMatchUnityRules()
        {
            Assert.Equal(
                "Intel(R) Core(TM) i7-9750H CPU @ 2.60GHz",
                MachineIdentity.CollapseBrandWhitespace("Intel(R) Core(TM)  i7-9750H   CPU @ 2.60GHz"));
            Assert.Equal("Apple M2 Pro", MachineIdentity.CollapseBrandWhitespace("Apple M2 Pro"));

            Assert.Equal("Apple", MachineIdentity.ClassifyMacProcessorManufacturer("Apple M2 Pro"));
            Assert.Equal("Intel", MachineIdentity.ClassifyMacProcessorManufacturer("Intel(R) Xeon(R) W"));
            Assert.Equal("<unknown>", MachineIdentity.ClassifyMacProcessorManufacturer("Custom CPU"));

            Assert.Equal(2400, MachineIdentity.MacProcessorFrequencyFromTimebase(24_000_000L));
            Assert.Equal(0, MachineIdentity.MacProcessorFrequencyFromTimebase(null));
        }

        [Fact]
        public void MacHostSeamWiresAllSystemInfoPropertiesWhenMeasured()
        {
            if (!OperatingSystem.IsMacOS()) return;
            using var release = TestRelease.Pin(TestRelease.Measured);

            string batteryJson = "{\"level\":-1.0,\"status\":0}";
            string infoJson =
                "{\"operatingSystem\":\"Mac OS X 15.4.0\",\"processorType\":\"Apple M3 Max\"," +
                "\"processorManufacturer\":\"Apple\",\"processorCount\":16,\"processorFrequency\":2400," +
                "\"systemMemoryMb\":65536,\"deviceModel\":\"Mac15,9\",\"deviceName\":\"Build Mac\"," +
                "\"deviceUniqueIdentifier\":\"01234567-89AB-CDEF-0123-456789ABCDEF\"," +
                "\"metal\":{\"name\":\"Apple M3 Max\",\"vendor\":\"Apple\",\"version\":\"Metal\"," +
                "\"vendorId\":0,\"deviceId\":0,\"memoryMb\":49152,\"maxBufferBytes\":34359738368}}";

            var prevProfile = GraphicsDeviceProfile.Current;
            MachineIdentity.s_MacHostCallForTests = (method, _) => method switch
            {
                "mac-system-info" => infoJson,
                "mac-battery" => batteryJson,
                _ => throw new InvalidOperationException("unexpected host call: " + method),
            };
            MachineIdentity.ResetMacCacheForTests();
            SystemInfo.ResetBatteryCacheForTests();
            GraphicsDeviceProfile.Select("Metal");
            try
            {
                Assert.Equal("Mac OS X 15.4.0", SystemInfo.operatingSystem);
                Assert.Equal("Apple M3 Max", SystemInfo.processorType);
                Assert.Equal("Apple M3 Max", SystemInfo.processorModel);
                Assert.Equal("Apple", SystemInfo.processorManufacturer);
                Assert.Equal(16, SystemInfo.processorCount);
                Assert.Equal(2400, SystemInfo.processorFrequency);
                Assert.Equal(65536, SystemInfo.systemMemorySize);
                Assert.Equal("Mac15,9", SystemInfo.deviceModel);
                Assert.Equal("Build Mac", SystemInfo.deviceName);
                Assert.Equal("01234567-89AB-CDEF-0123-456789ABCDEF", SystemInfo.deviceUniqueIdentifier);
                Assert.Equal("Apple M3 Max", SystemInfo.graphicsDeviceName);
                Assert.Equal("Apple", SystemInfo.graphicsDeviceVendor);
                Assert.Equal("Metal", SystemInfo.graphicsDeviceVersion);
                Assert.Equal(0, SystemInfo.graphicsDeviceID);
                Assert.Equal(0, SystemInfo.graphicsDeviceVendorID);
                Assert.Equal(49152, SystemInfo.graphicsMemorySize);
                Assert.Equal(34359738368L, SystemInfo.maxGraphicsBufferSize);

                // Desktop Mac without internal battery.
                Assert.Equal(-1f, SystemInfo.batteryLevel);
                Assert.Equal(BatteryStatus.Unknown, SystemInfo.batteryStatus);

                // Laptop discharging.
                batteryJson = "{\"level\":0.37,\"status\":2}";
                SystemInfo.ResetBatteryCacheForTests();
                Assert.Equal(0.37f, SystemInfo.batteryLevel, 4);
                Assert.Equal(BatteryStatus.Discharging, SystemInfo.batteryStatus);

                // Laptop charging.
                batteryJson = "{\"level\":0.62,\"status\":1}";
                SystemInfo.ResetBatteryCacheForTests();
                Assert.Equal(0.62f, SystemInfo.batteryLevel, 4);
                Assert.Equal(BatteryStatus.Charging, SystemInfo.batteryStatus);

                // Laptop on AC power, not charging (holding charge).
                batteryJson = "{\"level\":0.8,\"status\":3}";
                SystemInfo.ResetBatteryCacheForTests();
                Assert.Equal(0.8f, SystemInfo.batteryLevel, 4);
                Assert.Equal(BatteryStatus.NotCharging, SystemInfo.batteryStatus);

                // Laptop full.
                batteryJson = "{\"level\":1.0,\"status\":4}";
                SystemInfo.ResetBatteryCacheForTests();
                Assert.Equal(1f, SystemInfo.batteryLevel);
                Assert.Equal(BatteryStatus.Full, SystemInfo.batteryStatus);
            }
            finally
            {
                GraphicsDeviceProfile.Select(prevProfile.Type.ToString());
                MachineIdentity.s_MacHostCallForTests = null;
                MachineIdentity.ResetMacCacheForTests();
                SystemInfo.ResetBatteryCacheForTests();
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesFallbackOnMacOS()
        {
            if (!OperatingSystem.IsMacOS()) return;
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            SystemInfo.ResetBatteryCacheForTests();

            Assert.False(Compat.MacSystemInfoMeasured);
            Assert.Equal(Environment.MachineName, SystemInfo.deviceName);
            Assert.Equal(-1f, SystemInfo.batteryLevel);
            Assert.Equal(BatteryStatus.Full, SystemInfo.batteryStatus);
            if (RuntimeInformation.ProcessArchitecture == Architecture.Arm64)
            {
                Assert.Equal("Apple", SystemInfo.processorManufacturer);
                var clock = Sysctl("kern.clockrate");
                int hz = int.Parse(clock.Substring(clock.IndexOf("hz = ", StringComparison.Ordinal) + 5).Split(',')[0], CultureInfo.InvariantCulture);
                Assert.Equal((int)(long.Parse(Sysctl("hw.tbfrequency"), CultureInfo.InvariantCulture) * hz / 1_000_000), SystemInfo.processorFrequency);
            }
        }
    }
}
