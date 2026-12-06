using System;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;

/// <summary>
/// Records macOS SystemInfo machine identity, hardware, Metal GPU identity/memory, and battery
/// status (`unity.*`) alongside in-process OS readings (`os.*`). Personal machine identifiers
/// (`deviceName`, `deviceUniqueIdentifier`) are verified in-process and only their match flags
/// and format are written to values.jsonl; raw values are written to raw.json inside the private
/// run directory so run.py can cross-check them against external OS tools without committing them.
/// </summary>
public sealed class MacSysInfoProbe : MonoBehaviour
{
    const string LibC = "/usr/lib/libSystem.B.dylib";
    const string CF = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    const string IOKit = "/System/Library/Frameworks/IOKit.framework/IOKit";
    const string SysConfig = "/System/Library/Frameworks/SystemConfiguration.framework/SystemConfiguration";
    const string Foundation = "/System/Library/Frameworks/Foundation.framework/Foundation";
    const string Metal = "/System/Library/Frameworks/Metal.framework/Metal";
    const string ObjC = "/usr/lib/libobjc.A.dylib";

    const uint kCFStringEncodingUTF8 = 0x08000100;
    const int kCFNumberIntType = 9;

    [StructLayout(LayoutKind.Sequential)]
    struct NSOperatingSystemVersion
    {
        public long Major;
        public long Minor;
        public long Patch;
    }

    [DllImport(LibC)] static extern int sysctlbyname(string name, byte[] oldp, ref UIntPtr oldlenp, IntPtr newp, UIntPtr newlen);
    [DllImport(LibC)] static extern int sysctlbyname(string name, out int oldp, ref UIntPtr oldlenp, IntPtr newp, UIntPtr newlen);
    [DllImport(LibC)] static extern int sysctlbyname(string name, out long oldp, ref UIntPtr oldlenp, IntPtr newp, UIntPtr newlen);

    [DllImport(CF)] static extern void CFRelease(IntPtr cf);
    [DllImport(CF)] static extern IntPtr CFStringCreateWithCString(IntPtr alloc, string cStr, uint encoding);
    [DllImport(CF)] static extern long CFStringGetLength(IntPtr theString);
    [DllImport(CF)] static extern long CFStringGetMaximumSizeForEncoding(long length, uint encoding);
    [DllImport(CF)] [return: MarshalAs(UnmanagedType.I1)] static extern bool CFStringGetCString(IntPtr theString, byte[] buffer, long bufferSize, uint encoding);
    [DllImport(CF)] static extern long CFArrayGetCount(IntPtr theArray);
    [DllImport(CF)] static extern IntPtr CFArrayGetValueAtIndex(IntPtr theArray, long idx);
    [DllImport(CF)] static extern IntPtr CFDictionaryGetValue(IntPtr theDict, IntPtr key);
    [DllImport(CF)] static extern UIntPtr CFGetTypeID(IntPtr cf);
    [DllImport(CF)] static extern UIntPtr CFStringGetTypeID();
    [DllImport(CF)] static extern UIntPtr CFBooleanGetTypeID();
    [DllImport(CF)] static extern UIntPtr CFNumberGetTypeID();
    [DllImport(CF)] [return: MarshalAs(UnmanagedType.I1)] static extern bool CFBooleanGetValue(IntPtr boolean);
    [DllImport(CF)] [return: MarshalAs(UnmanagedType.I1)] static extern bool CFNumberGetValue(IntPtr number, int theType, out int valuePtr);

    [DllImport(IOKit)] static extern uint IORegistryEntryFromPath(uint mainPort, string path);
    [DllImport(IOKit)] static extern IntPtr IORegistryEntryCreateCFProperty(uint entry, IntPtr key, IntPtr allocator, uint options);
    [DllImport(IOKit)] static extern int IOObjectRelease(uint obj);
    [DllImport(IOKit)] static extern IntPtr IOPSCopyPowerSourcesInfo();
    [DllImport(IOKit)] static extern IntPtr IOPSCopyPowerSourcesList(IntPtr blob);
    [DllImport(IOKit)] static extern IntPtr IOPSGetPowerSourceDescription(IntPtr blob, IntPtr ps);

    [DllImport(SysConfig)] static extern IntPtr SCDynamicStoreCopyComputerName(IntPtr store, IntPtr nameEncoding);

    [DllImport(Metal)] static extern IntPtr MTLCreateSystemDefaultDevice();
    [DllImport(ObjC)] static extern IntPtr objc_getClass(string name);
    [DllImport(ObjC)] static extern IntPtr sel_registerName(string name);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")] static extern IntPtr SendPtr(IntPtr receiver, IntPtr selector);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")] static extern ulong SendUInt64(IntPtr receiver, IntPtr selector);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")] static extern void SendVoid(IntPtr receiver, IntPtr selector);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")] static extern NSOperatingSystemVersion SendOsVersion(IntPtr receiver, IntPtr selector);
    [DllImport(LibC)] static extern IntPtr dlopen(string path, int mode);

    sealed class WarningCounter : ILogHandler
    {
        readonly ILogHandler m_Inner;
        public int UnboundWarnings;

        public WarningCounter(ILogHandler inner) => m_Inner = inner;

        public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
        {
            string message = args != null && args.Length > 0 ? string.Format(CultureInfo.InvariantCulture, format, args) : format;
            if (message != null && message.IndexOf("Unbound:", StringComparison.Ordinal) >= 0)
                UnboundWarnings++;
            m_Inner.LogFormat(logType, context, format, args);
        }

        public void LogException(Exception exception, UnityEngine.Object context) => m_Inner.LogException(exception, context);
    }

    static bool s_Recorded;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        string outDir = Environment.GetEnvironmentVariable("MAC_SYSINFO_OUT");
        if (string.IsNullOrEmpty(outDir) || s_Recorded) return;
        new GameObject("MacSysInfoProbe").AddComponent<MacSysInfoProbe>();
    }

    void Start()
    {
        if (s_Recorded) return;
        RecordAndExit(Environment.GetEnvironmentVariable("MAC_SYSINFO_OUT"));
    }

    public static void RecordAndExit(string outDir)
    {
        if (s_Recorded) return;
        s_Recorded = true;
        var sb = new StringBuilder();
        string rawName = "";
        string rawUuid = "";
        try
        {
            Directory.CreateDirectory(outDir);
            var previousHandler = Debug.unityLogger.logHandler;
            var counter = new WarningCounter(previousHandler);
            Debug.unityLogger.logHandler = counter;
            try
            {
                RecordAll(sb, out rawName, out rawUuid);
            }
            finally
            {
                Debug.unityLogger.logHandler = previousHandler;
            }
            RecInt(sb, "unity.unboundWarnings", counter.UnboundWarnings);
            sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        }
        catch (Exception e)
        {
            Rec(sb, "fatal", e.GetType().Name + ": " + e.Message);
        }

        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), sb.ToString());
        File.WriteAllText(
            Path.Combine(outDir, "raw.json"),
            "{\"deviceName\":" + JsonString(rawName) + ",\"deviceUniqueIdentifier\":" + JsonString(rawUuid) + "}\n");
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    static void RecordAll(StringBuilder sb, out string rawName, out string rawUuid)
    {
        // In-process OS readings (no PII written to values.jsonl).
        dlopen(Foundation, 1);
        var processInfo = SendPtr(objc_getClass("NSProcessInfo"), sel_registerName("processInfo"));
        var osVer = SendOsVersion(processInfo, sel_registerName("operatingSystemVersion"));
        string osVersionStr = $"{osVer.Major}.{osVer.Minor}.{osVer.Patch}";
        string expectedOs = $"Mac OS X {osVersionStr}";

        string osModel = SysctlString("hw.model") ?? "";
        string osCpuBrandRaw = SysctlString("machdep.cpu.brand_string");
        string osCpuBrand = osCpuBrandRaw != null ? CollapseWhitespace(osCpuBrandRaw) : "<unknown>";
        string osCpuMfg = ClassifyManufacturer(osCpuBrand);
        int osNcpu = SysctlInt("hw.ncpu") ?? 1;
        long? osMemBytes = SysctlLong("hw.memsize");
        int osMemMiB = osMemBytes.HasValue ? (int)((ulong)osMemBytes.Value >> 20) : 1024;
        long? osTbFreq = SysctlLong("hw.tbfrequency");
        int osCpuFreqMHz = osTbFreq.HasValue ? (int)((double)osTbFreq.Value / 10000.0) : 0;

        string osComputerName = ReadComputerName() ?? "";
        string osPlatformUuid = ReadPlatformUuid() ?? "";

        ReadMetal(out string osMetalName, out int osMetalMemMiB, out long osMetalMaxBuf);
        ReadBattery(
            out bool osBattPresent,
            out string osBattPowerSource,
            out bool? osBattCharged,
            out bool? osBattCharging,
            out int osBattCur,
            out int osBattMax,
            out float expectedBattLevel,
            out BatteryStatus expectedBattStatus);

        Rec(sb, "os.version", osVersionStr);
        Rec(sb, "os.model", osModel);
        Rec(sb, "os.cpuBrand", osCpuBrand);
        RecInt(sb, "os.ncpu", osNcpu);
        RecInt(sb, "os.memMiB", osMemMiB);
        RecLong(sb, "os.tbfreq", osTbFreq ?? 0);
        Rec(sb, "os.metal.name", osMetalName);
        RecInt(sb, "os.metal.workingSetMiB", osMetalMemMiB);
        RecLong(sb, "os.metal.maxBufferLength", osMetalMaxBuf);
        RecBool(sb, "os.battery.present", osBattPresent);
        Rec(sb, "os.battery.powerSourceState", osBattPowerSource);
        Rec(sb, "os.battery.isCharged", osBattCharged.HasValue ? osBattCharged.Value.ToString() : "none");
        Rec(sb, "os.battery.isCharging", osBattCharging.HasValue ? osBattCharging.Value.ToString() : "none");
        Rec(sb, "os.battery.capacity", osBattPresent && osBattCur >= 0 && osBattMax > 0 ? $"{osBattCur}/{osBattMax}" : "none");

        // Unity SystemInfo queries.
        string uOs = SystemInfo.operatingSystem;
        var uOsFamily = SystemInfo.operatingSystemFamily;
        string uProcType = SystemInfo.processorType;
        string uProcModel = SystemInfo.processorModel;
        string uProcMfg = SystemInfo.processorManufacturer;
        int uProcCount = SystemInfo.processorCount;
        int uProcFreq = SystemInfo.processorFrequency;
        int uMem = SystemInfo.systemMemorySize;
        string uDevModel = SystemInfo.deviceModel;
        string uDevName = SystemInfo.deviceName;
        var uDevType = SystemInfo.deviceType;
        string uDevUuid = SystemInfo.deviceUniqueIdentifier;
        float uBattLevel = SystemInfo.batteryLevel;
        var uBattStatus = SystemInfo.batteryStatus;
        var uGfxType = SystemInfo.graphicsDeviceType;
        string uGfxName = SystemInfo.graphicsDeviceName;
        string uGfxVendor = SystemInfo.graphicsDeviceVendor;
        string uGfxVersion = SystemInfo.graphicsDeviceVersion;
        int uGfxId = SystemInfo.graphicsDeviceID;
        int uGfxVendorId = SystemInfo.graphicsDeviceVendorID;
        int uGfxMem = SystemInfo.graphicsMemorySize;
        long uMaxBuf = SystemInfo.maxGraphicsBufferSize;

        rawName = uDevName ?? "";
        rawUuid = uDevUuid ?? "";

        Rec(sb, "unity.operatingSystem", uOs);
        Rec(sb, "unity.operatingSystemFamily", uOsFamily.ToString());
        Rec(sb, "unity.processorType", uProcType);
        Rec(sb, "unity.processorModel", uProcModel);
        Rec(sb, "unity.processorManufacturer", uProcMfg);
        RecInt(sb, "unity.processorCount", uProcCount);
        RecInt(sb, "unity.processorFrequency", uProcFreq);
        RecInt(sb, "unity.systemMemorySize", uMem);
        Rec(sb, "unity.deviceModel", uDevModel);
        Rec(sb, "unity.deviceType", uDevType.ToString());
        Rec(sb, "unity.batteryLevel", uBattLevel.ToString("R", CultureInfo.InvariantCulture));
        Rec(sb, "unity.batteryStatus", uBattStatus.ToString());
        Rec(sb, "unity.graphicsDeviceType", uGfxType.ToString());
        Rec(sb, "unity.graphicsDeviceName", uGfxName);
        Rec(sb, "unity.graphicsDeviceVendor", uGfxVendor);
        Rec(sb, "unity.graphicsDeviceVersion", uGfxVersion);
        RecInt(sb, "unity.graphicsDeviceID", uGfxId);
        RecInt(sb, "unity.graphicsDeviceVendorID", uGfxVendorId);
        RecInt(sb, "unity.graphicsMemorySize", uGfxMem);
        RecLong(sb, "unity.maxGraphicsBufferSize", uMaxBuf);

        // Machine-independent match flags (including redacted PII checks).
        RecBool(sb, "unity.operatingSystem.matchesOs", uOs == expectedOs);
        RecBool(sb, "unity.processorType.matchesOs", uProcType == osCpuBrand);
        RecBool(sb, "unity.processorModel.matchesOs", uProcModel == osCpuBrand);
        RecBool(sb, "unity.processorManufacturer.matchesOs", uProcMfg == osCpuMfg);
        RecBool(sb, "unity.processorCount.matchesOs", uProcCount == osNcpu);
        RecBool(sb, "unity.processorFrequency.matchesOs", uProcFreq == osCpuFreqMHz);
        RecBool(sb, "unity.systemMemorySize.matchesOs", uMem == osMemMiB);
        RecBool(sb, "unity.deviceModel.matchesOs", uDevModel == osModel);
        RecBool(sb, "unity.deviceName.nonEmpty", !string.IsNullOrEmpty(uDevName));
        RecBool(sb, "unity.deviceName.matchesComputerName", uDevName == osComputerName);
        RecBool(sb, "unity.deviceName.utf8ByteLengthMatches",
            Encoding.UTF8.GetByteCount(uDevName ?? "") == Encoding.UTF8.GetByteCount(osComputerName));
        RecBool(sb, "unity.deviceUniqueIdentifier.matchesPlatformUuid", uDevUuid == osPlatformUuid);
        Rec(sb, "unity.deviceUniqueIdentifier.format", ClassifyUuidFormat(uDevUuid));
        RecBool(sb, "unity.batteryLevel.matchesOs", uBattLevel == expectedBattLevel);
        RecBool(sb, "unity.batteryStatus.matchesOs", uBattStatus == expectedBattStatus);
        RecBool(sb, "unity.graphicsDeviceName.matchesOs", uGfxName == osMetalName);
        RecBool(sb, "unity.graphicsMemorySize.matchesOs", uGfxMem == osMetalMemMiB);
        RecBool(sb, "unity.maxGraphicsBufferSize.matchesOs", uMaxBuf == osMetalMaxBuf);
    }

    static string CollapseWhitespace(string s)
    {
        var sb = new StringBuilder(s.Length);
        for (int i = 0; i < s.Length; i++)
        {
            if (IsAsciiSpace(s[i]) && i + 1 < s.Length && IsAsciiSpace(s[i + 1]))
                continue;
            sb.Append(s[i]);
        }
        return sb.ToString();
    }

    static bool IsAsciiSpace(char c) => c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\v' || c == '\f';

    static string ClassifyManufacturer(string brand)
    {
        string lower = brand.ToLowerInvariant();
        if (lower.Contains("intel")) return "Intel";
        if (lower.Contains("apple")) return "Apple";
        return "<unknown>";
    }

    static string ClassifyUuidFormat(string value)
    {
        if (string.IsNullOrEmpty(value)) return "empty";
        if (value.Length == 36 && Guid.TryParseExact(value, "D", out _))
            return value == value.ToUpperInvariant() ? "uuid-36-upper" : "uuid-36-other";
        return "non-uuid";
    }

    static string SysctlString(string name)
    {
        UIntPtr len = UIntPtr.Zero;
        if (sysctlbyname(name, (byte[])null, ref len, IntPtr.Zero, UIntPtr.Zero) != 0) return null;
        int n = checked((int)(ulong)len);
        if (n <= 0) return null;
        var buf = new byte[n];
        if (sysctlbyname(name, buf, ref len, IntPtr.Zero, UIntPtr.Zero) != 0) return null;
        int actual = Math.Min(n, (int)(ulong)len);
        int end = Array.IndexOf(buf, (byte)0, 0, actual);
        return Encoding.UTF8.GetString(buf, 0, end < 0 ? actual : end);
    }

    static int? SysctlInt(string name)
    {
        UIntPtr len = (UIntPtr)sizeof(int);
        return sysctlbyname(name, out int value, ref len, IntPtr.Zero, UIntPtr.Zero) == 0 ? value : (int?)null;
    }

    static long? SysctlLong(string name)
    {
        UIntPtr len = (UIntPtr)sizeof(long);
        return sysctlbyname(name, out long value, ref len, IntPtr.Zero, UIntPtr.Zero) == 0 ? value : (long?)null;
    }

    static string CfStringToManaged(IntPtr cfStr)
    {
        if (cfStr == IntPtr.Zero || CFGetTypeID(cfStr) != CFStringGetTypeID()) return null;
        long chars = CFStringGetLength(cfStr);
        long maxBytes = CFStringGetMaximumSizeForEncoding(chars, kCFStringEncodingUTF8) + 1;
        if (maxBytes <= 0) return "";
        var buf = new byte[maxBytes];
        if (!CFStringGetCString(cfStr, buf, maxBytes, kCFStringEncodingUTF8)) return null;
        int end = Array.IndexOf(buf, (byte)0);
        return Encoding.UTF8.GetString(buf, 0, end < 0 ? buf.Length : end);
    }

    static string ReadComputerName()
    {
        IntPtr cf = SCDynamicStoreCopyComputerName(IntPtr.Zero, IntPtr.Zero);
        if (cf == IntPtr.Zero) return null;
        try { return CfStringToManaged(cf); }
        finally { CFRelease(cf); }
    }

    static string ReadPlatformUuid()
    {
        uint entry = IORegistryEntryFromPath(0, "IOService:/");
        if (entry == 0) return null;
        IntPtr key = CFStringCreateWithCString(IntPtr.Zero, "IOPlatformUUID", kCFStringEncodingUTF8);
        try
        {
            IntPtr prop = IORegistryEntryCreateCFProperty(entry, key, IntPtr.Zero, 0);
            if (prop == IntPtr.Zero) return null;
            try { return CfStringToManaged(prop); }
            finally { CFRelease(prop); }
        }
        finally
        {
            if (key != IntPtr.Zero) CFRelease(key);
            IOObjectRelease(entry);
        }
    }

    static void ReadMetal(out string name, out int memoryMiB, out long maxBufferLength)
    {
        name = "";
        memoryMiB = 0;
        maxBufferLength = 0;
        IntPtr device = MTLCreateSystemDefaultDevice();
        if (device == IntPtr.Zero) return;
        try
        {
            IntPtr nsName = SendPtr(device, sel_registerName("name"));
            IntPtr utf8 = SendPtr(nsName, sel_registerName("UTF8String"));
            name = Marshal.PtrToStringAnsi(utf8) ?? "";
            ulong workingSet = SendUInt64(device, sel_registerName("recommendedMaxWorkingSetSize"));
            memoryMiB = (int)(workingSet >> 20);
            maxBufferLength = (long)SendUInt64(device, sel_registerName("maxBufferLength"));
        }
        finally
        {
            SendVoid(device, sel_registerName("release"));
        }
    }

    static void ReadBattery(
        out bool present,
        out string powerSourceState,
        out bool? isCharged,
        out bool? isCharging,
        out int curCap,
        out int maxCap,
        out float level,
        out BatteryStatus status)
    {
        present = false;
        powerSourceState = "none";
        isCharged = null;
        isCharging = null;
        curCap = -1;
        maxCap = -1;
        level = -1f;
        status = BatteryStatus.Unknown;

        IntPtr blob = IOPSCopyPowerSourcesInfo();
        if (blob == IntPtr.Zero) return;
        IntPtr list = IntPtr.Zero;
        IntPtr kType = CFStringCreateWithCString(IntPtr.Zero, "Type", kCFStringEncodingUTF8);
        IntPtr kCur = CFStringCreateWithCString(IntPtr.Zero, "Current Capacity", kCFStringEncodingUTF8);
        IntPtr kMax = CFStringCreateWithCString(IntPtr.Zero, "Max Capacity", kCFStringEncodingUTF8);
        IntPtr kState = CFStringCreateWithCString(IntPtr.Zero, "Power Source State", kCFStringEncodingUTF8);
        IntPtr kCharged = CFStringCreateWithCString(IntPtr.Zero, "Is Charged", kCFStringEncodingUTF8);
        IntPtr kCharging = CFStringCreateWithCString(IntPtr.Zero, "Is Charging", kCFStringEncodingUTF8);
        try
        {
            list = IOPSCopyPowerSourcesList(blob);
            if (list == IntPtr.Zero) return;
            long count = CFArrayGetCount(list);
            for (long i = 0; i < count; i++)
            {
                IntPtr elem = CFArrayGetValueAtIndex(list, i);
                IntPtr desc = IOPSGetPowerSourceDescription(blob, elem);
                if (desc == IntPtr.Zero) continue;
                string type = CfStringToManaged(CFDictionaryGetValue(desc, kType));
                if (type != "InternalBattery") continue;

                present = true;
                IntPtr curObj = CFDictionaryGetValue(desc, kCur);
                IntPtr maxObj = CFDictionaryGetValue(desc, kMax);
                if (curObj != IntPtr.Zero && maxObj != IntPtr.Zero
                    && CFGetTypeID(curObj) == CFNumberGetTypeID()
                    && CFGetTypeID(maxObj) == CFNumberGetTypeID()
                    && CFNumberGetValue(curObj, kCFNumberIntType, out int c)
                    && CFNumberGetValue(maxObj, kCFNumberIntType, out int m)
                    && m != 0)
                {
                    curCap = c;
                    maxCap = m;
                    level = (float)c / (float)m;
                }

                powerSourceState = CfStringToManaged(CFDictionaryGetValue(desc, kState)) ?? "";
                IntPtr chargedObj = CFDictionaryGetValue(desc, kCharged);
                IntPtr chargingObj = CFDictionaryGetValue(desc, kCharging);
                if (chargedObj != IntPtr.Zero && CFGetTypeID(chargedObj) == CFBooleanGetTypeID())
                    isCharged = CFBooleanGetValue(chargedObj);
                if (chargingObj != IntPtr.Zero && CFGetTypeID(chargingObj) == CFBooleanGetTypeID())
                    isCharging = CFBooleanGetValue(chargingObj);

                if (powerSourceState != "AC Power")
                    status = BatteryStatus.Discharging;
                else if (isCharged == true)
                    status = BatteryStatus.Full;
                else if (isCharging == true)
                    status = BatteryStatus.Charging;
                else
                    status = BatteryStatus.NotCharging;
                break;
            }
        }
        finally
        {
            if (kType != IntPtr.Zero) CFRelease(kType);
            if (kCur != IntPtr.Zero) CFRelease(kCur);
            if (kMax != IntPtr.Zero) CFRelease(kMax);
            if (kState != IntPtr.Zero) CFRelease(kState);
            if (kCharged != IntPtr.Zero) CFRelease(kCharged);
            if (kCharging != IntPtr.Zero) CFRelease(kCharging);
            if (list != IntPtr.Zero) CFRelease(list);
            CFRelease(blob);
        }
    }

    static string JsonString(string s)
    {
        var sb = new StringBuilder((s?.Length ?? 0) + 2);
        sb.Append('"');
        if (s != null)
        {
            foreach (char c in s)
            {
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\b': sb.Append("\\b"); break;
                    case '\f': sb.Append("\\f"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                        else sb.Append(c);
                        break;
                }
            }
        }
        sb.Append('"');
        return sb.ToString();
    }

    static void Rec(StringBuilder sb, string key, string value) =>
        sb.Append("{\"k\":").Append(JsonString(key)).Append(",\"v\":").Append(JsonString(value)).Append("}\n");
    static void RecInt(StringBuilder sb, string key, int value) =>
        sb.Append("{\"k\":").Append(JsonString(key)).Append(",\"v\":").Append(value.ToString(CultureInfo.InvariantCulture)).Append("}\n");
    static void RecLong(StringBuilder sb, string key, long value) =>
        sb.Append("{\"k\":").Append(JsonString(key)).Append(",\"v\":").Append(value.ToString(CultureInfo.InvariantCulture)).Append("}\n");
    static void RecBool(StringBuilder sb, string key, bool value) =>
        sb.Append("{\"k\":").Append(JsonString(key)).Append(",\"v\":").Append(value ? "true" : "false").Append("}\n");
}
