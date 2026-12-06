# SystemInfo machine identity, hardware, Metal GPU and battery on macOS

The answers about the host's hardware, OS, Metal GPU and battery are decided by macOS, so they
follow the Unity 6000.0.71f1 macOS Editor. `Assets/Scripts/MacSysInfoProbe.cs` records:

- `SystemInfo.operatingSystem`, `operatingSystemFamily`, `processorType`, `processorModel`,
  `processorManufacturer`, `processorCount`, `processorFrequency`, `systemMemorySize`,
  `deviceModel`, `deviceType`, `batteryLevel`, `batteryStatus`, `graphicsDeviceType`,
  `graphicsDeviceName`, `graphicsDeviceVendor`, `graphicsDeviceVersion`, `graphicsDeviceID`,
  `graphicsDeviceVendorID`, `graphicsMemorySize` and `maxGraphicsBufferSize`;
- in-process OS readings (`os.*`) from `NSProcessInfo`, `sysctlbyname`, Metal, IOKit
  (`IOPSCopyPowerSourcesInfo` / `IOPlatformUUID`) and SystemConfiguration
  (`SCDynamicStoreCopyComputerName`);
- redacted exact-equality checks for `deviceName` and `deviceUniqueIdentifier` (personal machine
  names and hardware UUIDs are never written to `values.jsonl` or committed to `Reference/`;
  `run.py check` additionally cross-checks a private `raw.json` in the run directory against
  `scutil --get ComputerName` and `ioreg -rd1 -c IOPlatformExpertDevice`);
- `unity.unboundWarnings`: zero `Unbound:` diagnostics emitted while reading these properties.

Matches the Unity 6000.0.71f1 macOS Editor (two identical batchmode captures on an Apple M2 Pro
MacBook Pro). Machine-independent contract checks and `*.matchesOs` checks always run on macOS;
hardware and battery literals are additionally compared directly against the reference when the
host's `os.*` readings match the reference machine. On other operating systems the probe reports
not applicable and exits 0.

    python3 tests/projects/macsysinfo/run.py native --label L    # two macOS Editor captures
    python3 tests/projects/macsysinfo/run.py publish L-1 L-2
    python3 tests/projects/macsysinfo/run.py check               # the engine against the reference
