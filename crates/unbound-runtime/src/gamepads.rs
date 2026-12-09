//! Gamepads and joysticks, as the Unity Editor reads them on Linux: through SDL. Unbound loads
//! the system's SDL2, feeds it the upstream `SDL_GameControllerDB`
//! (`data/profiles/sdl-gamecontrollerdb.txt`), and layers per-family overrides from
//! `unbound_compat::sdl_controller_overrides`. The managed engine polls once per frame and turns
//! the snapshots into Input System devices and legacy joystick input.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::Mutex;

use serde_json::{Value, json};

const SDL_INIT_JOYSTICK: u32 = 0x200;
const SDL_INIT_HAPTIC: u32 = 0x1000;
const SDL_INIT_GAMECONTROLLER: u32 = 0x2000;
const SDL_INIT_EVENTS: u32 = 0x4000;
const SDL_HAPTIC_LEFTRIGHT: u16 = 4;
const SDL_HAPTIC_INFINITY: u32 = u32::MAX;
/// SDL's controller buttons (A..DPAD_RIGHT) and axes (LEFTX..TRIGGERRIGHT).
const CONTROLLER_BUTTONS: c_int = 15;
const CONTROLLER_AXES: c_int = 6;

/// Upstream `SDL_GameControllerDB` (`https://github.com/mdqinc/SDL_GameControllerDB`, zlib
/// license; see `data/profiles/SDL_GameControllerDB-LICENSE.txt`).
const UPSTREAM_MAPPINGS: &str = include_str!("../../../data/profiles/sdl-gamecontrollerdb.txt");

// SDL2's SDL_HapticLeftRight and SDL_HapticEffect union (72 bytes on 64-bit hosts; padded to 80).
#[repr(C)]
#[derive(Clone, Copy)]
struct SdlHapticLeftRight {
    effect_type: u16,
    length: u32,
    large_magnitude: u16,
    small_magnitude: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlGuid {
    data: [u8; 16],
}

#[repr(C)]
union SdlHapticEffect {
    leftright: SdlHapticLeftRight,
    storage: [u64; 10],
}

macro_rules! sdl_api {
    (
        required { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* }
        optional { $($opt_name:ident: fn($($opt_arg:ty),*) $(-> $opt_ret:ty)?;)* }
    ) => {
        #[allow(non_snake_case)]
        struct Api {
            _library: libloading::Library,
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            $($opt_name: Option<unsafe extern "C" fn($($opt_arg),*) $(-> $opt_ret)?>,)*
        }

        impl Api {
            unsafe fn load(library: libloading::Library) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($name: unsafe { *library.get(concat!(stringify!($name), "\0").as_bytes())? },)*
                    $($opt_name: unsafe { library.get(concat!(stringify!($opt_name), "\0").as_bytes()).ok().map(|s| *s) },)*
                    _library: library,
                })
            }
        }
    };
}

sdl_api! {
    required {
        SDL_SetHint: fn(*const c_char, *const c_char) -> c_int;
        SDL_Init: fn(u32) -> c_int;
        SDL_GetError: fn() -> *const c_char;
        SDL_GameControllerAddMapping: fn(*const c_char) -> c_int;
        SDL_PumpEvents: fn();
        SDL_FlushEvents: fn(u32, u32);
        SDL_PeepEvents: fn(*mut SdlEvent, c_int, c_int, u32, u32) -> c_int;
        SDL_NumJoysticks: fn() -> c_int;
        SDL_JoystickGetDeviceInstanceID: fn(c_int) -> i32;
        SDL_IsGameController: fn(c_int) -> c_int;
        SDL_GameControllerOpen: fn(c_int) -> *mut c_void;
        SDL_GameControllerGetJoystick: fn(*mut c_void) -> *mut c_void;
        SDL_GameControllerName: fn(*mut c_void) -> *const c_char;
        SDL_GameControllerGetButton: fn(*mut c_void, c_int) -> u8;
        SDL_GameControllerGetAxis: fn(*mut c_void, c_int) -> i16;
        SDL_GameControllerClose: fn(*mut c_void);
        SDL_JoystickOpen: fn(c_int) -> *mut c_void;
        SDL_JoystickClose: fn(*mut c_void);
        SDL_JoystickName: fn(*mut c_void) -> *const c_char;
        SDL_JoystickGetAttached: fn(*mut c_void) -> c_int;
        SDL_JoystickNumAxes: fn(*mut c_void) -> c_int;
        SDL_JoystickNumButtons: fn(*mut c_void) -> c_int;
        SDL_JoystickNumHats: fn(*mut c_void) -> c_int;
        SDL_JoystickGetAxis: fn(*mut c_void, c_int) -> i16;
        SDL_JoystickGetButton: fn(*mut c_void, c_int) -> u8;
        SDL_JoystickGetHat: fn(*mut c_void, c_int) -> u8;
        SDL_JoystickGetVendor: fn(*mut c_void) -> u16;
        SDL_JoystickGetProduct: fn(*mut c_void) -> u16;
        SDL_JoystickGetProductVersion: fn(*mut c_void) -> u16;
    }
    optional {
        SDL_JoystickIsHaptic: fn(*mut c_void) -> c_int;
        SDL_HapticOpenFromJoystick: fn(*mut c_void) -> *mut c_void;
        SDL_HapticClose: fn(*mut c_void);
        SDL_HapticNewEffect: fn(*mut c_void, *mut SdlHapticEffect) -> c_int;
        SDL_HapticUpdateEffect: fn(*mut c_void, c_int, *mut SdlHapticEffect) -> c_int;
        SDL_HapticRunEffect: fn(*mut c_void, c_int, u32) -> c_int;
        SDL_JoystickPath: fn(*mut c_void) -> *const c_char;
        SDL_JoystickGetDeviceGUID: fn(c_int) -> SdlGuid;
        SDL_GameControllerMappingForGUID: fn(SdlGuid) -> *mut c_char;
        SDL_free: fn(*mut c_void);
    }
}

// SDL2's event ABI. The union is 56 bytes on the supported 64-bit hosts.
#[repr(C)]
#[derive(Clone, Copy)]
struct ControllerButtonEvent {
    event_type: u32,
    timestamp: u32,
    instance: i32,
    button: u8,
    state: u8,
}

#[repr(C)]
union SdlEvent {
    controller_button: ControllerButtonEvent,
    storage: [u64; 7],
}

struct Device {
    /// The controller when SDL knows the device's mapping, else null.
    controller: *mut c_void,
    joystick: *mut c_void,
    /// SDL haptic handle for mapped gamepads that support force feedback, else null.
    haptic: *mut c_void,
    /// Uploaded SDL left/right rumble effect id, or -1 before the first upload.
    rumble_effect: c_int,
    /// Whether `rumble_effect` has been started with `SDL_HapticRunEffect`.
    rumble_running: bool,
    name: String,
    manufacturer: String,
    vendor: u16,
    product: u16,
    version: u16,
    /// Linux evdev usage hints aligned with SDL's joystick axes and buttons (unmapped devices).
    axis_usages: Vec<i32>,
    button_usages: Vec<i32>,
    /// Signed X/Y of the ordered controller button transitions.
    legacy_dpad: [i8; 2],
}

struct Sdl {
    api: Api,
    devices: HashMap<i32, Device>,
    /// CRC-qualified GUIDs from the loaded controller mappings (`crc:XXXX` entries).
    crc_guids: HashSet<[u8; 16]>,
    /// Counts the changes to the attached set: the managed side asks for the devices' names and
    /// ids (`poll`) only when it moved.
    generation: u32,
    /// Instance ids attached and detached since the last `poll`.
    added: Vec<i32>,
    removed: Vec<i32>,
}

// SDL's handles are used under the mutex only.
unsafe impl Send for Sdl {}

enum State {
    Uninitialized,
    Unavailable,
    Ready(Box<Sdl>),
}

static STATE: Mutex<State> = Mutex::new(State::Uninitialized);

fn text(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn mapping_lines(family: &str) -> impl Iterator<Item = &'static str> {
    UPSTREAM_MAPPINGS.lines().chain(
        unbound_compat::sdl_controller_overrides(family)
            .iter()
            .copied(),
    )
}

fn init(family: &str) -> Option<Box<Sdl>> {
    let names: &[&str] = if cfg!(target_os = "macos") {
        // Homebrew's prefixes are not on the default search path.
        &[
            "libSDL2-2.0.0.dylib",
            "libSDL2.dylib",
            "/opt/homebrew/lib/libSDL2-2.0.0.dylib",
            "/usr/local/lib/libSDL2-2.0.0.dylib",
        ]
    } else {
        &["libSDL2-2.0.so.0", "libSDL2-2.0.so", "libSDL2.so"]
    };
    let library = names
        .iter()
        .find_map(|name| unsafe { libloading::Library::new(name) }.ok());
    let Some(library) = library else {
        tracing::warn!(
            "libSDL2 is not installed: gamepads and joysticks are not read (install SDL2 to use them)"
        );
        return None;
    };
    let api = match unsafe { Api::load(library) } {
        Ok(api) => api,
        Err(e) => {
            tracing::warn!(
                "libSDL2 lacks a function Unbound needs ({e}): gamepads and joysticks are not read"
            );
            return None;
        }
    };
    unsafe {
        // The Editor reads its pads whether or not it has the focus.
        let hint = |name: &str, value: &str| {
            let (name, value) = (CString::new(name).unwrap(), CString::new(value).unwrap());
            (api.SDL_SetHint)(name.as_ptr(), value.as_ptr());
        };
        hint("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
        if cfg!(target_os = "macos") {
            // SDL's HIDAPI backend runs the main thread's default run loop while it enumerates
            // devices, from inside the window's event handling, which the windowing layer does not
            // allow (it panics); the IOKit backend runs a run loop mode of its own.
            hint("SDL_JOYSTICK_HIDAPI", "0");
        }
        let base_flags = SDL_INIT_JOYSTICK | SDL_INIT_GAMECONTROLLER | SDL_INIT_EVENTS;
        if (api.SDL_Init)(base_flags | SDL_INIT_HAPTIC) != 0 {
            let haptic_err = text((api.SDL_GetError)());
            if (api.SDL_Init)(base_flags) != 0 {
                tracing::warn!(
                    "SDL could not start its joystick subsystem: {}",
                    text((api.SDL_GetError)())
                );
                return None;
            }
            tracing::warn!(
                "SDL could not start its haptic subsystem (gamepad rumble disabled): {haptic_err}"
            );
        }
        // Upstream mappings plus any per-family overrides (SDL keeps the last mapping per GUID).
        for line in mapping_lines(family) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Ok(line) = CString::new(line) {
                (api.SDL_GameControllerAddMapping)(line.as_ptr());
            }
        }
    }
    let crc_guids = parse_crc_mappings(mapping_lines(family));
    Some(Box::new(Sdl {
        api,
        devices: HashMap::new(),
        crc_guids,
        generation: 0,
        added: Vec::new(),
        removed: Vec::new(),
    }))
}

/// Parses `crc:XXXX`-qualified entries in gamecontrollerdb mapping lines into SDL GUID byte arrays
/// (with the 16-bit CRC stored little-endian in bytes 2..4, matching SDL 2.26+).
fn parse_crc_mappings<'a>(lines: impl IntoIterator<Item = &'a str>) -> HashSet<[u8; 16]> {
    let mut set = HashSet::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((guid_hex, rest)) = line.split_once(',') else {
            continue;
        };
        if guid_hex.len() != 32 {
            continue;
        }
        let Some(crc_hex) = rest.split(',').find_map(|field| field.strip_prefix("crc:")) else {
            continue;
        };
        let Ok(crc) = u16::from_str_radix(crc_hex, 16) else {
            continue;
        };
        let mut bytes = [0u8; 16];
        let mut ok = true;
        for (i, slot) in bytes.iter_mut().enumerate() {
            match u8::from_str_radix(&guid_hex[2 * i..2 * i + 2], 16) {
                Ok(b) => *slot = b,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            let [lo, hi] = crc.to_le_bytes();
            bytes[2] = lo;
            bytes[3] = hi;
            set.insert(bytes);
        }
    }
    set
}

/// The manufacturer udev's USB database names for a vendor ("Microsoft Corp." for 045e).
fn manufacturer(vendor: u16) -> String {
    use std::sync::OnceLock;
    static VENDORS: OnceLock<HashMap<u16, String>> = OnceLock::new();
    let vendors = VENDORS.get_or_init(|| {
        let mut map = HashMap::new();
        for path in [
            "/usr/lib/udev/hwdb.d/20-usb-vendor-model.hwdb",
            "/lib/udev/hwdb.d/20-usb-vendor-model.hwdb",
        ] {
            let Ok(db) = std::fs::read_to_string(path) else {
                continue;
            };
            let mut current = None;
            for line in db.lines() {
                if let Some(id) = line.strip_prefix("usb:v").and_then(|r| r.strip_suffix('*')) {
                    current = (id.len() == 4)
                        .then(|| u16::from_str_radix(id, 16).ok())
                        .flatten();
                } else if let (Some(id), Some(name)) = (
                    current,
                    line.trim().strip_prefix("ID_VENDOR_FROM_DATABASE="),
                ) {
                    map.insert(id, name.to_string());
                    current = None;
                } else if !line.starts_with(' ') {
                    current = None;
                }
            }
            break;
        }
        map
    });
    vendors.get(&vendor).cloned().unwrap_or_default()
}

impl Sdl {
    /// The Legacy Input axes retain the result of the last transition on each D-pad axis.
    /// The Input System still reads the current set of pressed buttons.
    fn read_dpad_events(&mut self) {
        const SDL_GETEVENT: c_int = 2;
        const SDL_CONTROLLERBUTTONDOWN: u32 = 0x651;
        const SDL_CONTROLLERBUTTONUP: u32 = 0x652;
        const SDL_DPAD_UP: u8 = 11;
        const SDL_DPAD_DOWN: u8 = 12;
        const SDL_DPAD_LEFT: u8 = 13;
        const SDL_DPAD_RIGHT: u8 = 14;
        let mut events = std::mem::MaybeUninit::<[SdlEvent; 32]>::uninit();
        let events = events.as_mut_ptr().cast::<SdlEvent>();
        loop {
            let count = unsafe {
                (self.api.SDL_PeepEvents)(
                    events,
                    32,
                    SDL_GETEVENT,
                    SDL_CONTROLLERBUTTONDOWN,
                    SDL_CONTROLLERBUTTONUP,
                )
            };
            if count <= 0 {
                break;
            }
            // SDL initializes each returned event. The requested range only contains buttons.
            let batch = unsafe { std::slice::from_raw_parts(events, count as usize) };
            for event in batch {
                let button = unsafe { event.controller_button };
                let (axis, direction) = match button.button {
                    SDL_DPAD_UP => (1, -1),
                    SDL_DPAD_DOWN => (1, 1),
                    SDL_DPAD_LEFT => (0, -1),
                    SDL_DPAD_RIGHT => (0, 1),
                    _ => continue,
                };
                if let Some(device) = self.devices.get_mut(&button.instance) {
                    device.legacy_dpad[axis] = if button.state == 0 { 0 } else { direction };
                }
            }
        }
    }

    /// Pumps SDL's events and opens and closes the devices that came and went.
    fn update(&mut self) {
        unsafe { (self.api.SDL_PumpEvents)() };
        if cfg!(target_os = "linux") && !self.devices.is_empty() {
            self.read_dpad_events();
        }
        let api = &self.api;
        let added = &mut self.added;
        let removed = &mut self.removed;
        let before = (added.len(), removed.len());
        unsafe {
            (api.SDL_FlushEvents)(0, u32::MAX);
            // Pads that went away.
            self.devices.retain(|id, device| {
                if (api.SDL_JoystickGetAttached)(device.joystick) != 0 {
                    return true;
                }
                if !device.haptic.is_null() {
                    if let Some(close) = api.SDL_HapticClose {
                        close(device.haptic);
                    }
                    device.haptic = std::ptr::null_mut();
                }
                if device.controller.is_null() {
                    (api.SDL_JoystickClose)(device.joystick);
                } else {
                    (api.SDL_GameControllerClose)(device.controller);
                }
                removed.push(*id);
                false
            });
            // Pads that arrived.
            for index in 0..(api.SDL_NumJoysticks)() {
                let id = (api.SDL_JoystickGetDeviceInstanceID)(index);
                if id < 0 || self.devices.contains_key(&id) {
                    continue;
                }
                // System SDL 2.26+ auto-synthesizes a CRC-qualified mapping on Linux for evdev
                // sticks that expose gamepad button codes (e.g. BTN_SOUTH), appending it to SDL's
                // mapping table during joystick detection. Checking a zero-CRC GUID matches every
                // static non-CRC mapping in the loaded and SDL databases without matching Linux
                // auto-synthesized mappings; `self.crc_guids` covers explicit `crc:` entries.
                let is_controller = (api.SDL_IsGameController)(index) != 0
                    && (!cfg!(target_os = "linux")
                        || match (
                            api.SDL_JoystickGetDeviceGUID,
                            api.SDL_GameControllerMappingForGUID,
                            api.SDL_free,
                        ) {
                            (Some(get_guid), Some(mapping_for_guid), Some(sdl_free)) => {
                                let guid = get_guid(index);
                                if self.crc_guids.contains(&guid.data) {
                                    true
                                } else {
                                    let mut zero_crc = guid;
                                    zero_crc.data[2] = 0;
                                    zero_crc.data[3] = 0;
                                    let mapping = mapping_for_guid(zero_crc);
                                    if mapping.is_null() {
                                        false
                                    } else {
                                        sdl_free(mapping.cast());
                                        true
                                    }
                                }
                            }
                            _ => true,
                        });
                let (controller, joystick, name) = if is_controller {
                    let controller = (api.SDL_GameControllerOpen)(index);
                    if controller.is_null() {
                        continue;
                    }
                    let joystick = (api.SDL_GameControllerGetJoystick)(controller);
                    (
                        controller,
                        joystick,
                        text((api.SDL_GameControllerName)(controller)),
                    )
                } else {
                    let joystick = (api.SDL_JoystickOpen)(index);
                    if joystick.is_null() {
                        continue;
                    }
                    (
                        std::ptr::null_mut(),
                        joystick,
                        text((api.SDL_JoystickName)(joystick)),
                    )
                };
                let haptic = if !controller.is_null() {
                    match (api.SDL_JoystickIsHaptic, api.SDL_HapticOpenFromJoystick) {
                        (Some(is_haptic), Some(open_haptic)) if is_haptic(joystick) == 1 => {
                            open_haptic(joystick)
                        }
                        _ => std::ptr::null_mut(),
                    }
                } else {
                    std::ptr::null_mut()
                };
                let (axis_usages, button_usages) = if controller.is_null() {
                    let path = api
                        .SDL_JoystickPath
                        .map(|get_path| text(get_path(joystick)))
                        .unwrap_or_default();
                    let num_axes = (api.SDL_JoystickNumAxes)(joystick).max(0) as usize;
                    let num_buttons = (api.SDL_JoystickNumButtons)(joystick).max(0) as usize;
                    linux_evdev_usages(&name, &path, num_axes, num_buttons)
                } else {
                    (Vec::new(), Vec::new())
                };
                let vendor = (api.SDL_JoystickGetVendor)(joystick);
                let device = Device {
                    controller,
                    joystick,
                    haptic,
                    rumble_effect: -1,
                    rumble_running: false,
                    name,
                    manufacturer: manufacturer(vendor),
                    vendor,
                    product: (api.SDL_JoystickGetProduct)(joystick),
                    version: (api.SDL_JoystickGetProductVersion)(joystick),
                    axis_usages,
                    button_usages,
                    // Legacy axes start centered even when the physical hat is already held.
                    legacy_dpad: [0; 2],
                };
                added.push(id);
                self.devices.insert(id, device);
            }
        }
        if (added.len(), removed.len()) != before {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    fn sorted_ids(&self) -> Vec<i32> {
        let mut ids: Vec<_> = self.devices.keys().copied().collect();
        ids.sort();
        ids
    }

    fn poll(&mut self) -> Value {
        self.update();
        let api = &self.api;
        let added = std::mem::take(&mut self.added);
        let removed = std::mem::take(&mut self.removed);
        let ids = self.sorted_ids();
        let devices: Vec<Value> = ids
            .iter()
            .map(|id| {
                let d = &self.devices[id];
                unsafe {
                    let j = d.joystick;
                    let axes: Vec<i16> = (0..(api.SDL_JoystickNumAxes)(j))
                        .map(|i| (api.SDL_JoystickGetAxis)(j, i))
                        .collect();
                    let buttons: Vec<u8> = (0..(api.SDL_JoystickNumButtons)(j))
                        .map(|i| (api.SDL_JoystickGetButton)(j, i))
                        .collect();
                    let hats: Vec<u8> = (0..(api.SDL_JoystickNumHats)(j))
                        .map(|i| (api.SDL_JoystickGetHat)(j, i))
                        .collect();
                    let mut device = json!({
                        "id": id,
                        "name": d.name,
                        "manufacturer": d.manufacturer,
                        "vendor": d.vendor,
                        "product": d.product,
                        "version": d.version,
                        "axes": axes,
                        "buttons": buttons,
                        "hats": hats,
                    });
                    if !d.controller.is_null() {
                        let c = d.controller;
                        let pad_buttons: u32 = (0..CONTROLLER_BUTTONS)
                            .filter(|b| (api.SDL_GameControllerGetButton)(c, *b) != 0)
                            .fold(0, |bits, b| bits | 1 << b);
                        let pad_axes: Vec<i16> = (0..CONTROLLER_AXES)
                            .map(|a| (api.SDL_GameControllerGetAxis)(c, a))
                            .collect();
                        device["padButtons"] = json!(pad_buttons);
                        device["padAxes"] = json!(pad_axes);
                        device["legacyDpad"] = json!(d.legacy_dpad);
                    } else {
                        device["axisUsages"] = json!(d.axis_usages);
                        device["buttonUsages"] = json!(d.button_usages);
                    }
                    device
                }
            })
            .collect();
        json!({ "added": added, "removed": removed, "devices": devices, "generation": self.generation })
    }

    /// The frame's input of every device (see [`state`]), written into `out` when it fits;
    /// returns the bytes it takes.
    fn state(&mut self, out: &mut [u8]) -> usize {
        self.update();
        let api = &self.api;
        let mut bytes = Vec::with_capacity(out.len());
        bytes.extend_from_slice(&self.generation.to_le_bytes());
        bytes.extend_from_slice(&(self.devices.len() as i32).to_le_bytes());
        for id in self.sorted_ids() {
            let d = &self.devices[&id];
            unsafe {
                let j = d.joystick;
                let (axes, buttons, hats) = (
                    (api.SDL_JoystickNumAxes)(j).max(0),
                    (api.SDL_JoystickNumButtons)(j).max(0),
                    (api.SDL_JoystickNumHats)(j).max(0),
                );
                let c = d.controller;
                let pad_buttons: u32 = if c.is_null() {
                    0
                } else {
                    (0..CONTROLLER_BUTTONS)
                        .filter(|b| (api.SDL_GameControllerGetButton)(c, *b) != 0)
                        .fold(0, |bits, b| bits | 1 << b)
                };
                for value in [id, axes, buttons, hats, (!c.is_null()) as i32] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                bytes.extend_from_slice(&pad_buttons.to_le_bytes());
                for a in 0..CONTROLLER_AXES {
                    let v = if c.is_null() {
                        0
                    } else {
                        (api.SDL_GameControllerGetAxis)(c, a)
                    };
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
                bytes.extend(d.legacy_dpad.map(|value| value as u8));
                for i in 0..axes {
                    bytes.extend_from_slice(&(api.SDL_JoystickGetAxis)(j, i).to_le_bytes());
                }
                bytes.extend((0..buttons).map(|i| (api.SDL_JoystickGetButton)(j, i)));
                bytes.extend((0..hats).map(|i| (api.SDL_JoystickGetHat)(j, i)));
                while bytes.len() % 4 != 0 {
                    bytes.push(0);
                }
            }
        }
        if bytes.len() <= out.len() {
            out[..bytes.len()].copy_from_slice(&bytes);
        }
        bytes.len()
    }
    fn rumble(&mut self, id: i32, low: f32, high: f32) -> bool {
        let Some(device) = self.devices.get_mut(&id) else {
            return false;
        };
        if device.haptic.is_null() {
            return false;
        }
        let (Some(new_effect), Some(update_effect), Some(run_effect)) = (
            self.api.SDL_HapticNewEffect,
            self.api.SDL_HapticUpdateEffect,
            self.api.SDL_HapticRunEffect,
        ) else {
            return false;
        };
        let mut effect = SdlHapticEffect { storage: [0; 10] };
        effect.leftright = SdlHapticLeftRight {
            effect_type: SDL_HAPTIC_LEFTRIGHT,
            length: SDL_HAPTIC_INFINITY,
            large_magnitude: rumble_magnitude(low),
            small_magnitude: rumble_magnitude(high),
        };
        let haptic = device.haptic;
        let effect_ptr: *mut SdlHapticEffect = &mut effect;
        apply_rumble_effect(
            &mut device.rumble_effect,
            &mut device.rumble_running,
            || unsafe { new_effect(haptic, effect_ptr) },
            |effect_id| unsafe { update_effect(haptic, effect_id, effect_ptr) == 0 },
            |effect_id| unsafe { run_effect(haptic, effect_id, 1) == 0 },
        )
    }
}

/// Uploads or updates an SDL left/right haptic effect and ensures it is running. If `run` fails
/// after upload, `rumble_running` stays false so a subsequent call retries `run` after updating.
fn apply_rumble_effect(
    effect_id: &mut c_int,
    running: &mut bool,
    mut upload: impl FnMut() -> c_int,
    mut update: impl FnMut(c_int) -> bool,
    mut run: impl FnMut(c_int) -> bool,
) -> bool {
    if *effect_id < 0 {
        let id = upload();
        if id < 0 {
            return false;
        }
        *effect_id = id;
        *running = run(id);
        *running
    } else {
        if !update(*effect_id) {
            return false;
        }
        if !*running {
            *running = run(*effect_id);
            return *running;
        }
        true
    }
}

fn rumble_magnitude(speed: f32) -> u16 {
    if speed > 0.0 {
        (speed.min(1.0) * 65535.0) as u16
    } else {
        0
    }
}

fn test_bit(bits: &[u8], code: usize) -> bool {
    bits.get(code / 8)
        .is_some_and(|byte| (byte & (1u8 << (code % 8))) != 0)
}

/// Maps Linux evdev `EV_KEY` capability bits to Unity's Linux joystick usage hints in SDL's
/// button enumeration order (`0x120..KEY_MAX`, then `0..0x120`).
fn key_bits_to_button_usages(bits: &[u8], expected: usize) -> Vec<i32> {
    const BTN_JOYSTICK: usize = 0x120;
    const BTN_LAST_HINT: usize = 0x13e;
    const KEY_MAX: usize = 0x2ff;
    let mut usages = Vec::with_capacity(expected);
    for code in (BTN_JOYSTICK..KEY_MAX).chain(0..BTN_JOYSTICK) {
        if !test_bit(bits, code) {
            continue;
        }
        let hint = if usages.len() < 32 && (BTN_JOYSTICK..=BTN_LAST_HINT).contains(&code) {
            (code - 0x11f) as i32
        } else {
            0
        };
        usages.push(hint);
        if usages.len() == expected {
            break;
        }
    }
    usages.resize(expected, 0);
    usages
}

/// Maps Linux evdev `EV_ABS` capability bits to Unity's Linux joystick usage hints in SDL's
/// axis enumeration order (`0..ABS_MAX`, skipping hats `0x10..=0x17` and multitouch `0x2f..=0x3f`).
fn abs_bits_to_axis_usages(bits: &[u8], expected: usize) -> Vec<i32> {
    const ABS_BRAKE: usize = 0x0a;
    const ABS_HAT0X: usize = 0x10;
    const ABS_HAT3Y: usize = 0x17;
    const ABS_MT_SLOT: usize = 0x2f;
    const ABS_MAX: usize = 0x3f;
    let mut usages = Vec::with_capacity(expected);
    for code in 0..ABS_MAX {
        if (ABS_HAT0X..=ABS_HAT3Y).contains(&code) || code >= ABS_MT_SLOT {
            continue;
        }
        if !test_bit(bits, code) {
            continue;
        }
        let hint = if usages.len() < 32 && code <= ABS_BRAKE {
            (code + 1) as i32
        } else {
            0
        };
        usages.push(hint);
        if usages.len() == expected {
            break;
        }
    }
    usages.resize(expected, 0);
    usages
}

#[cfg(target_os = "linux")]
fn linux_evdev_usages(
    name: &str,
    path: &str,
    num_axes: usize,
    num_buttons: usize,
) -> (Vec<i32>, Vec<i32>) {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn ioctl(fd: c_int, request: std::ffi::c_ulong, ...) -> c_int;
    }
    // EVIOCGBIT(EV_KEY=1, 96) and EVIOCGBIT(EV_ABS=3, 8) on Linux x86_64.
    const EVIOCGBIT_KEY: std::ffi::c_ulong = 0x8060_4521;
    const EVIOCGBIT_ABS: std::ffi::c_ulong = 0x8008_4523;
    if path.is_empty() {
        tracing::warn!(
            "unmapped Linux joystick '{name}' has no evdev path (SDL_JoystickPath unavailable): control usage hints default to Unknown"
        );
        return (vec![0; num_axes], vec![0; num_buttons]);
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) => {
            tracing::warn!(
                "could not open evdev path '{path}' for unmapped Linux joystick '{name}' ({e}): control usage hints default to Unknown"
            );
            return (vec![0; num_axes], vec![0; num_buttons]);
        }
    };
    let fd = file.as_raw_fd();
    let mut key_bits = [0u8; 96];
    let mut abs_bits = [0u8; 8];
    let button_usages = if unsafe { ioctl(fd, EVIOCGBIT_KEY, key_bits.as_mut_ptr()) } >= 0 {
        key_bits_to_button_usages(&key_bits, num_buttons)
    } else {
        tracing::warn!(
            "EVIOCGBIT(EV_KEY) failed on '{path}' for unmapped Linux joystick '{name}': button usage hints default to Unknown"
        );
        vec![0; num_buttons]
    };
    let axis_usages = if unsafe { ioctl(fd, EVIOCGBIT_ABS, abs_bits.as_mut_ptr()) } >= 0 {
        abs_bits_to_axis_usages(&abs_bits, num_axes)
    } else {
        tracing::warn!(
            "EVIOCGBIT(EV_ABS) failed on '{path}' for unmapped Linux joystick '{name}': axis usage hints default to Unknown"
        );
        vec![0; num_axes]
    };
    (axis_usages, button_usages)
}

#[cfg(not(target_os = "linux"))]
fn linux_evdev_usages(
    _name: &str,
    _path: &str,
    num_axes: usize,
    num_buttons: usize,
) -> (Vec<i32>, Vec<i32>) {
    (vec![0; num_axes], vec![0; num_buttons])
}

/// Applies dual-motor rumble to a mapped gamepad by SDL instance id.
pub fn rumble(family: &str, id: i32, low: f32, high: f32) -> bool {
    match &mut *ready(family) {
        State::Ready(sdl) => sdl.rumble(id, low, high),
        _ => false,
    }
}

/// The frame's snapshot: the devices attached (in SDL instance order), their joystick axes,
/// buttons and hats, and for the pads SDL maps, the controller's buttons (SDL's
/// `SDL_GameControllerButton` bits) and axes.
pub fn poll(family: &str) -> Value {
    match &mut *ready(family) {
        State::Ready(sdl) => sdl.poll(),
        _ => json!({ "added": [], "removed": [], "devices": [], "generation": 0 }),
    }
}

/// The frame's input, the per-frame path that `poll` (names and ids, only when the attached set
/// changed) complements: `u32 generation` (of the attached set, as `poll` reports it), `i32
/// count`, then per device in instance-id order `i32 id, axes, buttons, hats, is_pad; u32
/// pad_buttons; i16 pad_axes[6]; i8 legacy_dpad[2]; i16 axes[axes]; u8 buttons[buttons];
/// u8 hats[hats]`, padded to
/// 4 bytes; little-endian. Written into `out` when it fits; returns the bytes it takes, 0 when
/// SDL is unavailable.
pub fn state(family: &str, out: &mut [u8]) -> usize {
    match &mut *ready(family) {
        State::Ready(sdl) => sdl.state(out),
        _ => 0,
    }
}

fn ready(family: &str) -> std::sync::MutexGuard<'static, State> {
    let mut state = STATE.lock().unwrap();
    if let State::Uninitialized = *state {
        *state = match init(family) {
            Some(sdl) => State::Ready(sdl),
            None => State::Unavailable,
        };
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_bit(bits: &mut [u8], code: usize) {
        bits[code / 8] |= 1u8 << (code % 8);
    }

    #[test]
    fn rumble_magnitude_clamps_and_truncates() {
        assert_eq!(rumble_magnitude(0.0), 0);
        assert_eq!(rumble_magnitude(-0.5), 0);
        assert_eq!(rumble_magnitude(f32::NAN), 0);
        assert_eq!(rumble_magnitude(f32::NEG_INFINITY), 0);
        assert_eq!(rumble_magnitude(0.1), 6553);
        assert_eq!(rumble_magnitude(0.25), 16383);
        assert_eq!(rumble_magnitude(0.3), 19660);
        assert_eq!(rumble_magnitude(1.0), 65535);
        assert_eq!(rumble_magnitude(1.5), 65535);
        assert_eq!(rumble_magnitude(f32::INFINITY), 65535);
    }

    #[test]
    fn key_bits_map_to_unity_linux_button_hints() {
        let mut bits = [0u8; 96];
        for code in [0x120, 0x121, 0x127, 0x130, 0x132, 0x13e, 0x13f, 0x100] {
            set_bit(&mut bits, code);
        }
        assert_eq!(
            key_bits_to_button_usages(&bits, 9),
            vec![1, 2, 8, 17, 19, 31, 0, 0, 0]
        );
    }

    #[test]
    fn abs_bits_skip_hats_and_multitouch_and_map_hints() {
        let mut bits = [0u8; 8];
        for code in [
            0, 1, 2, 3, 4, 5, 6, 0x0a, 0x0b, 0x10, 0x11, 0x12, 0x13, 0x28, 0x2f, 0x35,
        ] {
            set_bit(&mut bits, code);
        }
        assert_eq!(
            abs_bits_to_axis_usages(&bits, 10),
            vec![1, 2, 3, 4, 5, 6, 7, 11, 0, 0]
        );
    }

    #[test]
    fn apply_rumble_effect_retries_run_after_transient_start_failure() {
        let mut effect_id = -1;
        let mut running = false;
        let mut uploads = 0;
        let mut updates = 0;
        let mut runs = 0;

        // Upload succeeds (id 7), initial run fails -> returns false and leaves running = false.
        assert!(!apply_rumble_effect(
            &mut effect_id,
            &mut running,
            || {
                uploads += 1;
                7
            },
            |_| {
                updates += 1;
                true
            },
            |_| {
                runs += 1;
                false
            },
        ));
        assert_eq!(
            (effect_id, running, uploads, updates, runs),
            (7, false, 1, 0, 1)
        );

        // Next call updates effect 7 and retries run -> succeeds and marks running = true.
        assert!(apply_rumble_effect(
            &mut effect_id,
            &mut running,
            || {
                uploads += 1;
                99
            },
            |id| {
                assert_eq!(id, 7);
                updates += 1;
                true
            },
            |id| {
                assert_eq!(id, 7);
                runs += 1;
                true
            },
        ));
        assert_eq!(
            (effect_id, running, uploads, updates, runs),
            (7, true, 1, 1, 2)
        );

        // Once running, subsequent calls only update without calling run again.
        assert!(apply_rumble_effect(
            &mut effect_id,
            &mut running,
            || panic!("unexpected upload"),
            |_| {
                updates += 1;
                true
            },
            |_| panic!("unexpected run"),
        ));
        assert_eq!(
            (effect_id, running, uploads, updates, runs),
            (7, true, 1, 2, 2)
        );
    }

    #[test]
    fn parse_crc_mappings_extracts_little_endian_crc_guids() {
        let sample = [
            "# comment",
            "03000000790000001100000010010000,Sample Pad,crc:e86c,a:b2,b:b3,",
            "030000005e0400008e02000010010000,Xbox 360 Controller,a:b0,b:b1,platform:Linux,",
        ];
        let crcs = parse_crc_mappings(sample);
        let with_crc = [
            0x03, 0x00, 0x6c, 0xe8, 0x79, 0x00, 0x00, 0x00, 0x11, 0x00, 0x00, 0x00, 0x10, 0x01,
            0x00, 0x00,
        ];
        assert!(crcs.contains(&with_crc));
        // Non-CRC entries must not appear in crc_guids.
        let xbox360 = [
            0x03, 0x00, 0x00, 0x00, 0x5e, 0x04, 0x00, 0x00, 0x8e, 0x02, 0x00, 0x00, 0x10, 0x01,
            0x00, 0x00,
        ];
        assert!(!crcs.contains(&xbox360));
    }

    #[test]
    fn upstream_db_and_6000_0_overlay_contain_probe_controllers() {
        let lines: Vec<&str> = mapping_lines("6000.0").collect();
        // Logitech Dual Action comes directly from upstream SDL_GameControllerDB.
        assert!(lines.iter().any(|l| {
            l.starts_with("030000006d04000016c2000010010000,Logitech Dual Action,")
                && l.contains("platform:Linux")
        }));
        // The 6000.0 overlay overrides Xbox 360 to the measured Editor name after upstream entries.
        let last_xbox = lines
            .iter()
            .rfind(|l| {
                l.starts_with("030000005e0400008e02000010010000,") && l.contains("platform:Linux")
            })
            .copied();
        assert!(
            last_xbox.is_some_and(|l| l.contains(",X360 Controller,")),
            "expected 6000.0 overlay last, got {last_xbox:?}"
        );
        // Unmeasured families keep upstream's Xbox 360 name with no overlay.
        let unmeasured_xbox = mapping_lines("6000.3")
            .filter(|l| {
                l.starts_with("030000005e0400008e02000010010000,") && l.contains("platform:Linux")
            })
            .last();
        assert!(
            unmeasured_xbox.is_some_and(|l| l.contains(",Xbox 360 Controller,")),
            "expected upstream Xbox 360 Controller, got {unmeasured_xbox:?}"
        );
    }
}
