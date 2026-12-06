//! macOS host system, hardware, Metal GPU identity/memory, and battery queries for `SystemInfo`.
//!
//! Matches the Unity 6000.0.71f1 macOS Editor (`tests/projects/macsysinfo`):
//! - OS version from `NSProcessInfo.operatingSystemVersion` formatted as `Mac OS X major.minor.patch`;
//! - processor brand (`machdep.cpu.brand_string`, collapsing consecutive ASCII whitespace),
//!   manufacturer (`Intel` / `Apple` / `<unknown>`), logical CPU count (`hw.ncpu`), frequency
//!   (`hw.tbfrequency / 10000`), physical memory (`hw.memsize >> 20`, fallback `1024` MiB), and
//!   hardware model (`hw.model`) from `sysctlbyname`;
//! - computer name from `SCDynamicStoreCopyComputerName` and hardware UUID from IOKit
//!   `IOService:/` property `IOPlatformUUID`;
//! - Metal GPU name, vendor (`Apple`), version (`Metal`), vendor/device IDs (`0`), memory
//!   (`recommendedMaxWorkingSetSize >> 20`) and `maxBufferLength` from the default `MTLDevice`;
//! - battery level and status from IOKit `IOPSCopyPowerSourcesInfo` / `IOPSCopyPowerSourcesList`,
//!   reading the first `InternalBattery` power source (`Unknown` and `-1` when none is present).

use anyhow::Result;
use serde::Serialize;

/// Unity `BatteryStatus` integer values.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacBatteryStatus {
    Unknown = 0,
    Charging = 1,
    Discharging = 2,
    NotCharging = 3,
    Full = 4,
}

/// Snapshot of Metal GPU identity and limits reported by `SystemInfo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacMetalGpu {
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub vendor_id: i32,
    pub device_id: i32,
    pub memory_mb: i32,
    pub max_buffer_bytes: i64,
}

/// Immutable macOS machine and Metal GPU facts reported by `SystemInfo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSystemInfo {
    pub operating_system: String,
    pub processor_type: String,
    pub processor_manufacturer: String,
    pub processor_count: i32,
    pub processor_frequency: i32,
    pub system_memory_mb: i32,
    pub device_model: String,
    pub device_name: String,
    pub device_unique_identifier: String,
    pub metal: Option<MacMetalGpu>,
}

/// Live macOS battery reading reported by `SystemInfo.batteryLevel` / `SystemInfo.batteryStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacBatteryReading {
    pub level: f32,
    pub status: i32,
}

/// Fields extracted from a single IOKit power-source dictionary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PowerSourceSnapshot {
    pub source_type: Option<String>,
    pub power_source_state: Option<String>,
    pub is_charged: Option<bool>,
    pub is_charging: Option<bool>,
    pub current_capacity: Option<i32>,
    pub max_capacity: Option<i32>,
}

/// Formats `NSProcessInfo.operatingSystemVersion` as `Mac OS X major.minor.patch`.
pub fn format_operating_system(major: i64, minor: i64, patch: i64) -> String {
    format!("Mac OS X {major}.{minor}.{patch}")
}

/// Collapses consecutive ASCII whitespace characters in a CPU brand string.
pub fn collapse_brand_whitespace(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    for (i, &b) in bytes.iter().enumerate() {
        if is_c_space(b) && i + 1 < bytes.len() && is_c_space(bytes[i + 1]) {
            continue;
        }
        out.push(b);
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Classifies `SystemInfo.processorManufacturer` from the processor brand string.
pub fn classify_processor_manufacturer(brand: &str) -> &'static str {
    let lower = brand.to_ascii_lowercase();
    if lower.contains("intel") {
        "Intel"
    } else if lower.contains("apple") {
        "Apple"
    } else {
        "<unknown>"
    }
}

/// Converts `hw.tbfrequency` to the MHz integer reported by `SystemInfo.processorFrequency`.
pub fn processor_frequency_mhz_from_timebase(tbfrequency: Option<i64>) -> i32 {
    match tbfrequency {
        Some(freq) => (freq as f64 / 10_000.0) as i32,
        None => 0,
    }
}

/// Converts `hw.memsize` in bytes to `SystemInfo.systemMemorySize` in MiB (fallback `1024`).
pub fn memory_mb_from_bytes(bytes: Option<u64>) -> i32 {
    match bytes {
        Some(total) => (total >> 20).min(i32::MAX as u64) as i32,
        None => 1024,
    }
}

/// Builds a Metal GPU identity record from raw `MTLDevice` properties.
pub fn metal_gpu_from_raw(
    name: String,
    recommended_max_working_set: u64,
    max_buffer_length: u64,
    fallback_vram_mb: Option<i32>,
) -> MacMetalGpu {
    let working_set_mb = (recommended_max_working_set >> 20).min(i32::MAX as u64) as i32;
    let memory_mb = if working_set_mb > 0 {
        working_set_mb
    } else {
        fallback_vram_mb.unwrap_or(0).max(0)
    };
    MacMetalGpu {
        name,
        vendor: "Apple".to_string(),
        version: "Metal".to_string(),
        vendor_id: 0,
        device_id: 0,
        memory_mb,
        max_buffer_bytes: max_buffer_length.min(i64::MAX as u64) as i64,
    }
}

/// Evaluates `batteryLevel` and `batteryStatus` from IOKit power-source snapshots.
///
/// Picks the first source with `Type == "InternalBattery"`. When no internal battery is present
/// (desktop Macs or UPS/peripheral-only lists), answers `-1.0` and `BatteryStatus.Unknown`.
pub fn evaluate_battery(sources: &[PowerSourceSnapshot]) -> MacBatteryReading {
    let Some(battery) = sources
        .iter()
        .find(|s| s.source_type.as_deref() == Some("InternalBattery"))
    else {
        return MacBatteryReading {
            level: -1.0,
            status: MacBatteryStatus::Unknown as i32,
        };
    };

    let level = match (battery.current_capacity, battery.max_capacity) {
        (Some(cur), Some(max)) if max != 0 => (cur as f32) / (max as f32),
        _ => -1.0,
    };

    let status = if battery.power_source_state.as_deref() != Some("AC Power") {
        MacBatteryStatus::Discharging
    } else if battery.is_charged == Some(true) {
        MacBatteryStatus::Full
    } else if battery.is_charging == Some(true) {
        MacBatteryStatus::Charging
    } else {
        MacBatteryStatus::NotCharging
    };

    MacBatteryReading {
        level,
        status: status as i32,
    }
}

/// The `mac-system-info` control call: returns cached immutable macOS hardware and Metal GPU facts.
pub fn query_system_info() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        Ok(serde_json::to_string(platform::cached_system_info())?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        anyhow::bail!("mac-system-info is only available on macOS")
    }
}

/// The `mac-battery` control call: returns a live macOS IOKit battery reading.
pub fn query_battery() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        Ok(serde_json::to_string(&platform::read_battery())?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        anyhow::bail!("mac-battery is only available on macOS")
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_INT_TYPE: i32 = 9;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSOperatingSystemVersion {
        major: isize,
        minor: isize,
        patch: isize,
    }

    #[link(name = "System")]
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> c_int;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetLength(the_string: *const c_void) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFArrayGetCount(the_array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
        fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFBooleanGetValue(boolean: *const c_void) -> u8;
        fn CFNumberGetValue(number: *const c_void, the_type: i32, value_ptr: *mut c_void) -> u8;
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegistryEntryFromPath(main_port: u32, path: *const c_char) -> u32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: *const c_void,
            allocator: *const c_void,
            options: u32,
        ) -> *const c_void;
        fn IOObjectRelease(object: u32) -> i32;
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSCopyPowerSourcesList(blob: *const c_void) -> *const c_void;
        fn IOPSGetPowerSourceDescription(blob: *const c_void, ps: *const c_void) -> *const c_void;
    }

    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyComputerName(
            store: *const c_void,
            name_encoding: *mut u32,
        ) -> *const c_void;
    }

    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {
        static NSFoundationVersionNumber: f64;
    }

    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut c_void;
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
    }

    struct CfGuard(*const c_void);

    impl CfGuard {
        fn new(ptr: *const c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }

        fn as_ptr(&self) -> *const c_void {
            self.0
        }
    }

    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    struct AutoreleasePool(*mut c_void);

    impl AutoreleasePool {
        fn new() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }

    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) };
        }
    }

    fn cf_string_literal(name: &CStr) -> Option<CfGuard> {
        CfGuard::new(unsafe {
            CFStringCreateWithCString(ptr::null(), name.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        })
    }

    fn cf_string_to_rust(cf: *const c_void) -> Option<String> {
        if cf.is_null() || unsafe { CFGetTypeID(cf) != CFStringGetTypeID() } {
            return None;
        }
        let length = unsafe { CFStringGetLength(cf) };
        let max_bytes =
            unsafe { CFStringGetMaximumSizeForEncoding(length, K_CF_STRING_ENCODING_UTF8) };
        if max_bytes < 0 {
            return None;
        }
        let cap = (max_bytes as usize).saturating_add(1);
        let mut buf = vec![0u8; cap];
        let ok = unsafe {
            CFStringGetCString(
                cf,
                buf.as_mut_ptr().cast::<c_char>(),
                cap as isize,
                K_CF_STRING_ENCODING_UTF8,
            ) != 0
        };
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    fn cf_bool_to_rust(cf: *const c_void) -> Option<bool> {
        if cf.is_null() || unsafe { CFGetTypeID(cf) != CFBooleanGetTypeID() } {
            return None;
        }
        Some(unsafe { CFBooleanGetValue(cf) != 0 })
    }

    fn cf_i32_to_rust(cf: *const c_void) -> Option<i32> {
        if cf.is_null() || unsafe { CFGetTypeID(cf) != CFNumberGetTypeID() } {
            return None;
        }
        let mut value: i32 = 0;
        let ok = unsafe {
            CFNumberGetValue(cf, K_CF_NUMBER_INT_TYPE, (&raw mut value).cast::<c_void>()) != 0
        };
        ok.then_some(value)
    }

    fn sysctl_string(name: &CStr) -> Option<String> {
        let mut len: usize = 0;
        if unsafe { sysctlbyname(name.as_ptr(), ptr::null_mut(), &raw mut len, ptr::null(), 0) }
            != 0
            || len == 0
            || len > 65536
        {
            return None;
        }
        let mut buf = vec![0u8; len];
        if unsafe {
            sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast::<c_void>(),
                &raw mut len,
                ptr::null(),
                0,
            )
        } != 0
        {
            return None;
        }
        let actual = len.min(buf.len());
        let end = buf[..actual].iter().position(|&b| b == 0).unwrap_or(actual);
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    fn sysctl_i32(name: &CStr) -> Option<i32> {
        let mut value: i32 = 0;
        let mut len = size_of::<i32>();
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
                ptr::null(),
                0,
            )
        };
        (rc == 0 && len == size_of::<i32>()).then_some(value)
    }

    fn sysctl_i64(name: &CStr) -> Option<i64> {
        let mut value: i64 = 0;
        let mut len = size_of::<i64>();
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
                ptr::null(),
                0,
            )
        };
        (rc == 0 && len == size_of::<i64>()).then_some(value)
    }

    fn sysctl_u64(name: &CStr) -> Option<u64> {
        let mut value: u64 = 0;
        let mut len = size_of::<u64>();
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
                ptr::null(),
                0,
            )
        };
        (rc == 0 && len == size_of::<u64>()).then_some(value)
    }

    fn read_os_version() -> Option<(i64, i64, i64)> {
        let _pool = AutoreleasePool::new();
        // Touch NSFoundationVersionNumber so Foundation.framework is linked and NSProcessInfo is loaded.
        let _ = unsafe { ptr::read_volatile(&raw const NSFoundationVersionNumber) };
        let cls = unsafe { objc_getClass(c"NSProcessInfo".as_ptr()) };
        if cls.is_null() {
            return None;
        }
        let sel_process_info = unsafe { sel_registerName(c"processInfo".as_ptr()) };
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let process_info = unsafe { msg_ptr(cls, sel_process_info) };
        if process_info.is_null() {
            return None;
        }
        let sel_version = unsafe { sel_registerName(c"operatingSystemVersion".as_ptr()) };
        #[cfg(target_arch = "aarch64")]
        let ver = {
            let msg_ver: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
            ) -> NSOperatingSystemVersion =
                unsafe { std::mem::transmute(objc_msgSend as *const ()) };
            unsafe { msg_ver(process_info, sel_version) }
        };
        #[cfg(target_arch = "x86_64")]
        let ver = {
            let mut out = NSOperatingSystemVersion {
                major: 0,
                minor: 0,
                patch: 0,
            };
            let msg_stret: unsafe extern "C" fn(
                *mut NSOperatingSystemVersion,
                *mut c_void,
                *mut c_void,
            ) = unsafe { std::mem::transmute(objc_msgSend_stret as *const ()) };
            unsafe { msg_stret(&raw mut out, process_info, sel_version) };
            out
        };
        Some((ver.major as i64, ver.minor as i64, ver.patch as i64))
    }

    fn read_computer_name() -> Option<String> {
        let name =
            CfGuard::new(unsafe { SCDynamicStoreCopyComputerName(ptr::null(), ptr::null_mut()) })?;
        cf_string_to_rust(name.as_ptr())
    }

    fn read_platform_uuid() -> Option<String> {
        let entry = unsafe { IORegistryEntryFromPath(0, c"IOService:/".as_ptr()) };
        if entry == 0 {
            return None;
        }
        let key = cf_string_literal(c"IOPlatformUUID");
        let prop = key.as_ref().and_then(|k| {
            CfGuard::new(unsafe {
                IORegistryEntryCreateCFProperty(entry, k.as_ptr(), ptr::null(), 0)
            })
        });
        unsafe { IOObjectRelease(entry) };
        prop.and_then(|p| cf_string_to_rust(p.as_ptr()))
    }

    fn read_metal_gpu() -> Option<MacMetalGpu> {
        let _pool = AutoreleasePool::new();
        let device = unsafe { MTLCreateSystemDefaultDevice() };
        if device.is_null() {
            return None;
        }
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let msg_u64: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u64 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let msg_void: unsafe extern "C" fn(*mut c_void, *mut c_void) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };

        let name = unsafe {
            let ns_name = msg_ptr(device, sel_registerName(c"name".as_ptr()));
            if ns_name.is_null() {
                String::new()
            } else {
                let c_str =
                    msg_ptr(ns_name, sel_registerName(c"UTF8String".as_ptr())).cast::<c_char>();
                if c_str.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(c_str).to_string_lossy().into_owned()
                }
            }
        };
        let working_set = unsafe {
            msg_u64(
                device,
                sel_registerName(c"recommendedMaxWorkingSetSize".as_ptr()),
            )
        };
        let max_buffer = unsafe { msg_u64(device, sel_registerName(c"maxBufferLength".as_ptr())) };
        unsafe { msg_void(device, sel_registerName(c"release".as_ptr())) };

        Some(metal_gpu_from_raw(name, working_set, max_buffer, None))
    }

    pub(super) fn read_power_sources() -> Vec<PowerSourceSnapshot> {
        let Some(blob) = CfGuard::new(unsafe { IOPSCopyPowerSourcesInfo() }) else {
            return Vec::new();
        };
        let Some(list) = CfGuard::new(unsafe { IOPSCopyPowerSourcesList(blob.as_ptr()) }) else {
            return Vec::new();
        };
        let count = unsafe { CFArrayGetCount(list.as_ptr()) };
        if count <= 0 {
            return Vec::new();
        }
        let (
            Some(k_type),
            Some(k_state),
            Some(k_charged),
            Some(k_charging),
            Some(k_cur),
            Some(k_max),
        ) = (
            cf_string_literal(c"Type"),
            cf_string_literal(c"Power Source State"),
            cf_string_literal(c"Is Charged"),
            cf_string_literal(c"Is Charging"),
            cf_string_literal(c"Current Capacity"),
            cf_string_literal(c"Max Capacity"),
        )
        else {
            return Vec::new();
        };

        let mut sources = Vec::with_capacity(count as usize);
        for i in 0..count {
            let elem = unsafe { CFArrayGetValueAtIndex(list.as_ptr(), i) };
            let desc = unsafe { IOPSGetPowerSourceDescription(blob.as_ptr(), elem) };
            if desc.is_null() {
                continue;
            }
            sources.push(PowerSourceSnapshot {
                source_type: cf_string_to_rust(unsafe {
                    CFDictionaryGetValue(desc, k_type.as_ptr())
                }),
                power_source_state: cf_string_to_rust(unsafe {
                    CFDictionaryGetValue(desc, k_state.as_ptr())
                }),
                is_charged: cf_bool_to_rust(unsafe {
                    CFDictionaryGetValue(desc, k_charged.as_ptr())
                }),
                is_charging: cf_bool_to_rust(unsafe {
                    CFDictionaryGetValue(desc, k_charging.as_ptr())
                }),
                current_capacity: cf_i32_to_rust(unsafe {
                    CFDictionaryGetValue(desc, k_cur.as_ptr())
                }),
                max_capacity: cf_i32_to_rust(unsafe { CFDictionaryGetValue(desc, k_max.as_ptr()) }),
            });
        }
        sources
    }

    pub(super) fn read_battery() -> MacBatteryReading {
        evaluate_battery(&read_power_sources())
    }

    pub(super) fn read_system_info() -> MacSystemInfo {
        let operating_system = match read_os_version() {
            Some((major, minor, patch)) => format_operating_system(major, minor, patch),
            None => format_operating_system(0, 0, 0),
        };
        let processor_type = sysctl_string(c"machdep.cpu.brand_string")
            .map(|s| collapse_brand_whitespace(&s))
            .unwrap_or_else(|| "<unknown>".to_string());
        let processor_manufacturer = classify_processor_manufacturer(&processor_type).to_string();
        let processor_count = sysctl_i32(c"hw.ncpu").unwrap_or(1);
        let processor_frequency =
            processor_frequency_mhz_from_timebase(sysctl_i64(c"hw.tbfrequency"));
        let system_memory_mb = memory_mb_from_bytes(sysctl_u64(c"hw.memsize"));
        let device_model = sysctl_string(c"hw.model").unwrap_or_default();
        let device_name = read_computer_name().unwrap_or_default();
        let device_unique_identifier = read_platform_uuid().unwrap_or_default();
        let metal = read_metal_gpu();

        MacSystemInfo {
            operating_system,
            processor_type,
            processor_manufacturer,
            processor_count,
            processor_frequency,
            system_memory_mb,
            device_model,
            device_name,
            device_unique_identifier,
            metal,
        }
    }

    pub(super) fn cached_system_info() -> &'static MacSystemInfo {
        static INFO: OnceLock<MacSystemInfo> = OnceLock::new();
        INFO.get_or_init(read_system_info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_mac_without_battery_answers_unknown_and_minus_one() {
        let empty = evaluate_battery(&[]);
        assert_eq!(empty.level, -1.0);
        assert_eq!(empty.status, MacBatteryStatus::Unknown as i32);

        // External UPS or peripheral battery is ignored; only InternalBattery counts.
        let ups_only = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("UPS".to_string()),
            power_source_state: Some("AC Power".to_string()),
            is_charged: Some(true),
            is_charging: Some(false),
            current_capacity: Some(100),
            max_capacity: Some(100),
        }]);
        assert_eq!(ups_only.level, -1.0);
        assert_eq!(ups_only.status, MacBatteryStatus::Unknown as i32);
    }

    #[test]
    fn laptop_battery_states_cover_full_charging_not_charging_and_discharging() {
        let full = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("InternalBattery".to_string()),
            power_source_state: Some("AC Power".to_string()),
            is_charged: Some(true),
            is_charging: Some(false),
            current_capacity: Some(100),
            max_capacity: Some(100),
        }]);
        assert_eq!(full.level, 1.0);
        assert_eq!(full.status, MacBatteryStatus::Full as i32);

        let charging = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("InternalBattery".to_string()),
            power_source_state: Some("AC Power".to_string()),
            is_charged: Some(false),
            is_charging: Some(true),
            current_capacity: Some(64),
            max_capacity: Some(100),
        }]);
        assert!((charging.level - 0.64).abs() < 1e-6);
        assert_eq!(charging.status, MacBatteryStatus::Charging as i32);

        // Plugged into AC power while holding charge (e.g. Optimized Battery Charging at 80%).
        let not_charging = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("InternalBattery".to_string()),
            power_source_state: Some("AC Power".to_string()),
            is_charged: Some(false),
            is_charging: Some(false),
            current_capacity: Some(80),
            max_capacity: Some(100),
        }]);
        assert!((not_charging.level - 0.80).abs() < 1e-6);
        assert_eq!(not_charging.status, MacBatteryStatus::NotCharging as i32);

        let discharging = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("InternalBattery".to_string()),
            power_source_state: Some("Battery Power".to_string()),
            is_charged: Some(false),
            is_charging: Some(false),
            current_capacity: Some(42),
            max_capacity: Some(100),
        }]);
        assert!((discharging.level - 0.42).abs() < 1e-6);
        assert_eq!(discharging.status, MacBatteryStatus::Discharging as i32);
    }

    #[test]
    fn battery_skips_non_internal_sources_and_handles_missing_or_zero_max_capacity() {
        let mixed = evaluate_battery(&[
            PowerSourceSnapshot {
                source_type: Some("UPS".to_string()),
                power_source_state: Some("Battery Power".to_string()),
                current_capacity: Some(10),
                max_capacity: Some(100),
                ..Default::default()
            },
            PowerSourceSnapshot {
                source_type: Some("InternalBattery".to_string()),
                power_source_state: Some("AC Power".to_string()),
                is_charged: Some(false),
                is_charging: Some(true),
                current_capacity: Some(50),
                max_capacity: Some(0),
            },
        ]);
        assert_eq!(mixed.level, -1.0);
        assert_eq!(mixed.status, MacBatteryStatus::Charging as i32);

        let missing_capacity = evaluate_battery(&[PowerSourceSnapshot {
            source_type: Some("InternalBattery".to_string()),
            power_source_state: Some("AC Power".to_string()),
            is_charged: None,
            is_charging: None,
            current_capacity: None,
            max_capacity: Some(100),
        }]);
        assert_eq!(missing_capacity.level, -1.0);
        assert_eq!(
            missing_capacity.status,
            MacBatteryStatus::NotCharging as i32
        );
    }

    #[test]
    fn brand_whitespace_manufacturer_frequency_os_and_memory_formatting() {
        assert_eq!(
            collapse_brand_whitespace("Intel(R) Core(TM)  i9-9980HK   CPU @ 2.40GHz"),
            "Intel(R) Core(TM) i9-9980HK CPU @ 2.40GHz"
        );
        assert_eq!(collapse_brand_whitespace("Apple M2 Pro"), "Apple M2 Pro");

        assert_eq!(classify_processor_manufacturer("Apple M2 Pro"), "Apple");
        assert_eq!(
            classify_processor_manufacturer("Intel(R) Core(TM) i7-9750H"),
            "Intel"
        );
        assert_eq!(classify_processor_manufacturer("ARM Neoverse"), "<unknown>");

        assert_eq!(
            processor_frequency_mhz_from_timebase(Some(24_000_000)),
            2400
        );
        assert_eq!(processor_frequency_mhz_from_timebase(None), 0);

        assert_eq!(format_operating_system(26, 6, 2), "Mac OS X 26.6.2");
        assert_eq!(format_operating_system(15, 3, 1), "Mac OS X 15.3.1");

        assert_eq!(memory_mb_from_bytes(Some(17_179_869_184)), 16384);
        assert_eq!(memory_mb_from_bytes(None), 1024);
    }

    #[test]
    fn metal_gpu_identity_unified_memory_and_fallback() {
        let apple_silicon = metal_gpu_from_raw(
            "Apple M2 Pro".to_string(),
            12_713_115_648,
            9_534_832_640,
            None,
        );
        assert_eq!(apple_silicon.name, "Apple M2 Pro");
        assert_eq!(apple_silicon.vendor, "Apple");
        assert_eq!(apple_silicon.version, "Metal");
        assert_eq!(apple_silicon.vendor_id, 0);
        assert_eq!(apple_silicon.device_id, 0);
        assert_eq!(apple_silicon.memory_mb, 12124);
        assert_eq!(apple_silicon.max_buffer_bytes, 9_534_832_640);

        let fallback = metal_gpu_from_raw("Discrete GPU".to_string(), 0, 268_435_456, Some(4096));
        assert_eq!(fallback.memory_mb, 4096);
        assert_eq!(fallback.vendor, "Apple");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_macos_reads_return_valid_host_identity() {
        let info = platform::cached_system_info();
        assert!(info.operating_system.starts_with("Mac OS X "));
        assert!(!info.processor_type.is_empty());
        assert_ne!(info.processor_type, "<unknown>");
        assert!(info.processor_count >= 1);
        assert!(info.system_memory_mb > 0);
        assert!(!info.device_model.is_empty());
        assert!(!info.device_name.is_empty());
        assert_eq!(info.device_unique_identifier.len(), 36);
        let metal = info.metal.as_ref().expect("macOS host has a Metal device");
        assert!(!metal.name.is_empty());
        assert_eq!(metal.vendor, "Apple");
        assert_eq!(metal.version, "Metal");
        assert_eq!(metal.vendor_id, 0);
        assert_eq!(metal.device_id, 0);
        assert!(metal.memory_mb > 0);
        assert!(metal.max_buffer_bytes > 0);

        let battery = platform::read_battery();
        assert!(battery.level == -1.0 || (0.0..=1.0).contains(&battery.level));
        assert!((0..=4).contains(&battery.status));
    }
}
