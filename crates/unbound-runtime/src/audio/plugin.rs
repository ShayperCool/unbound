//! Native audio plugin ABI (`AudioPluginInterface.h`), plugin registry and per-source DSP
//! instances for spatializer and ambisonic decoder plugins.
//!
//! Layout and semantics match the Unity 6000.0.71f1 Editor (`tests/projects/audiospatializer`).
use std::ffi::{c_char, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::mixer::MixerConfig;

/// Whether the unmeasured output layout notice was given (once per process).
static LAYOUT_SAID: AtomicBool = AtomicBool::new(false);

/// `UNITY_AUDIODSP_OK`.
pub const UNITY_AUDIODSP_OK: i32 = 0;

/// Host API version reported in `UnityAudioEffectState::hostapiversion`
/// (`tests/projects/audiospatializer` `spat.play_state`: `66562` = `0x010402`).
pub const HOST_API_VERSION: u32 = 0x010402;

/// `UnityAudioEffectDefinitionFlags`.
pub mod definition_flags {
    pub const IS_SIDECHAIN_TARGET: u64 = 1 << 0;
    pub const IS_SPATIALIZER: u64 = 1 << 1;
    pub const IS_AMBISONIC_DECODER: u64 = 1 << 2;
    pub const APPLIES_DISTANCE_ATTENUATION: u64 = 1 << 3;
    pub const NEEDS_SPATIALIZER_DATA: u64 = 1 << 4;
    pub const USE_OUTPUT_CHANNEL_COUNT: u64 = 1 << 5;
}

/// `UnityAudioEffectStateFlags`.
pub mod state_flags {
    pub const IS_PLAYING: u32 = 1 << 0;
    pub const IS_PAUSED: u32 = 1 << 1;
    pub const IS_MUTED: u32 = 1 << 2;
    pub const IS_SIDECHAIN_TARGET: u32 = 1 << 3;
}

pub type CreateCallback = unsafe extern "C" fn(*mut UnityAudioEffectState) -> i32;
pub type ReleaseCallback = unsafe extern "C" fn(*mut UnityAudioEffectState) -> i32;
pub type ResetCallback = unsafe extern "C" fn(*mut UnityAudioEffectState) -> i32;
pub type ProcessCallback =
    unsafe extern "C" fn(*mut UnityAudioEffectState, *mut f32, *mut f32, u32, i32, i32) -> i32;
pub type SetPositionCallback = unsafe extern "C" fn(*mut UnityAudioEffectState, u32) -> i32;
pub type SetFloatParameterCallback =
    unsafe extern "C" fn(*mut UnityAudioEffectState, i32, f32) -> i32;
pub type GetFloatParameterCallback =
    unsafe extern "C" fn(*mut UnityAudioEffectState, i32, *mut f32, *mut c_char) -> i32;
pub type GetFloatBufferCallback =
    unsafe extern "C" fn(*mut UnityAudioEffectState, *const c_char, *mut f32, i32) -> i32;
pub type DistanceAttenuationCallback =
    unsafe extern "C" fn(*mut UnityAudioEffectState, f32, f32, *mut f32) -> i32;
pub type GetAudioEffectDefinitionsFn =
    unsafe extern "C" fn(*mut *mut *mut UnityAudioEffectDefinition) -> i32;

pub const IDENTITY_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnityAudioSpatializerData {
    pub listenermatrix: [f32; 16],
    pub sourcematrix: [f32; 16],
    pub spatialblend: f32,
    pub reverbzonemix: f32,
    pub spread: f32,
    pub stereopan: f32,
    pub distanceattenuationcallback: Option<DistanceAttenuationCallback>,
    pub min_distance: f32,
    pub max_distance: f32,
}

impl Default for UnityAudioSpatializerData {
    fn default() -> Self {
        Self {
            listenermatrix: IDENTITY_MATRIX,
            sourcematrix: IDENTITY_MATRIX,
            spatialblend: 0.0,
            reverbzonemix: 1.0,
            spread: 0.0,
            stereopan: 0.0,
            distanceattenuationcallback: None,
            min_distance: 1.0,
            max_distance: 500.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnityAudioAmbisonicData {
    pub listenermatrix: [f32; 16],
    pub sourcematrix: [f32; 16],
    pub spatialblend: f32,
    pub reverbzonemix: f32,
    pub spread: f32,
    pub stereopan: f32,
    pub distanceattenuationcallback: Option<DistanceAttenuationCallback>,
    pub ambisonic_out_channels: i32,
    pub volume: f32,
}

impl Default for UnityAudioAmbisonicData {
    fn default() -> Self {
        Self {
            listenermatrix: IDENTITY_MATRIX,
            sourcematrix: IDENTITY_MATRIX,
            spatialblend: 0.0,
            reverbzonemix: 1.0,
            spread: 0.0,
            stereopan: 0.0,
            distanceattenuationcallback: None,
            ambisonic_out_channels: 2,
            volume: 1.0,
        }
    }
}

#[repr(C)]
pub struct UnityAudioEffectState {
    pub structsize: u32,
    pub samplerate: u32,
    pub currdsptick: u64,
    pub prevdsptick: u64,
    pub sidechainbuffer: *mut f32,
    pub effectdata: *mut c_void,
    pub flags: u32,
    pub _pad0: u32,
    pub internal: *mut c_void,
    pub spatializerdata: *mut UnityAudioSpatializerData,
    pub dspbuffersize: u32,
    pub hostapiversion: u32,
    pub ambisonicdata: *mut UnityAudioAmbisonicData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnityAudioParameterDefinition {
    pub name: [c_char; 16],
    pub unit: [c_char; 16],
    pub description: *const c_char,
    pub min: f32,
    pub max: f32,
    pub defaultval: f32,
    pub displayscale: f32,
    pub displayexponent: f32,
}

#[repr(C)]
pub struct UnityAudioEffectDefinition {
    pub structsize: u32,
    pub paramstructsize: u32,
    pub apiversion: u32,
    pub pluginversion: u32,
    pub channels: u32,
    pub numparameters: u32,
    pub flags: u64,
    pub name: [c_char; 32],
    pub create: Option<CreateCallback>,
    pub release: Option<ReleaseCallback>,
    pub reset: Option<ResetCallback>,
    pub process: Option<ProcessCallback>,
    pub setposition: Option<SetPositionCallback>,
    pub paramdefs: *const UnityAudioParameterDefinition,
    pub setfloatparameter: Option<SetFloatParameterCallback>,
    pub getfloatparameter: Option<GetFloatParameterCallback>,
    pub getfloatbuffer: Option<GetFloatBufferCallback>,
}

/// Copied parameter range metadata from a plugin's `UnityAudioParameterDefinition`.
#[derive(Debug, Clone, Copy)]
pub struct ParamDef {
    pub min: f32,
    pub max: f32,
    pub default_val: f32,
}

/// One registered native audio effect definition.
pub struct EffectDef {
    pub name: String,
    pub flags: u64,
    pub channels: u32,
    pub num_parameters: u32,
    pub params: Vec<ParamDef>,
    pub create: Option<CreateCallback>,
    pub release: Option<ReleaseCallback>,
    pub reset: Option<ResetCallback>,
    pub process: Option<ProcessCallback>,
    pub set_float: Option<SetFloatParameterCallback>,
    pub get_float: Option<GetFloatParameterCallback>,
}

impl std::fmt::Debug for EffectDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EffectDef")
            .field("name", &self.name)
            .field("flags", &self.flags)
            .field("channels", &self.channels)
            .field("num_parameters", &self.num_parameters)
            .finish()
    }
}

// Function pointers in loaded native libraries stay valid for the process lifetime
// (Unbound never unloads native plugins).
unsafe impl Send for EffectDef {}
unsafe impl Sync for EffectDef {}

impl EffectDef {
    pub fn is_spatializer(&self) -> bool {
        self.flags & definition_flags::IS_SPATIALIZER != 0
    }

    pub fn is_ambisonic_decoder(&self) -> bool {
        self.flags & definition_flags::IS_AMBISONIC_DECODER != 0
    }

    pub fn applies_distance_attenuation(&self) -> bool {
        self.flags & definition_flags::APPLIES_DISTANCE_ATTENUATION != 0
    }

    pub fn clamp_parameter(&self, index: usize, value: f32) -> f32 {
        if let Some(p) = self.params.get(index)
            && p.min.is_finite()
            && p.max.is_finite()
            && p.min <= p.max
        {
            return value.clamp(p.min, p.max);
        }
        value
    }
}

/// Loaded native audio effect definitions and the currently selected spatializer & ambisonic
/// decoder names (from `ProjectSettings/AudioManager.asset` and `AudioSettings.SetSpatializerPluginName`).
#[derive(Debug, Default)]
pub struct PluginRegistry {
    definitions: Vec<Arc<EffectDef>>,
    selected_spatializer: String,
    selected_ambisonic: String,
}

impl PluginRegistry {
    pub fn new(spatializer: String, ambisonic: String) -> Self {
        Self {
            definitions: Vec::new(),
            selected_spatializer: spatializer,
            selected_ambisonic: ambisonic,
        }
    }

    /// Invokes a native library's `UnityGetAudioEffectDefinitions` export and registers any new
    /// definitions. Returns the number of newly registered definitions.
    ///
    /// # Safety
    /// `get_defs_ptr` must be a valid `UnityGetAudioEffectDefinitions` function pointer exported
    /// by a loaded native library that stays mapped for the lifetime of the process.
    pub unsafe fn register_from_export(&mut self, get_defs_ptr: *const c_void) -> usize {
        if get_defs_ptr.is_null() {
            return 0;
        }
        let get_defs: GetAudioEffectDefinitionsFn = unsafe { std::mem::transmute(get_defs_ptr) };
        let mut list_ptr: *mut *mut UnityAudioEffectDefinition = std::ptr::null_mut();
        let count = unsafe { get_defs(&mut list_ptr) };
        if count <= 0 || list_ptr.is_null() {
            return 0;
        }
        let mut added = 0;
        let min_struct_size = std::mem::size_of::<UnityAudioEffectDefinition>() as u32;
        let min_param_size = std::mem::size_of::<UnityAudioParameterDefinition>() as u32;
        for i in 0..(count as usize) {
            let def_ptr = unsafe { *list_ptr.add(i) };
            if def_ptr.is_null() {
                continue;
            }
            let def = unsafe { &*def_ptr };
            if def.structsize < min_struct_size {
                tracing::warn!(
                    "Unbound: skipping native audio plugin definition with structsize {} (< {})",
                    def.structsize,
                    min_struct_size
                );
                continue;
            }
            let name = c_name(&def.name);
            if name.is_empty() || self.definitions.iter().any(|d| d.name == name) {
                continue;
            }
            let mut params = Vec::new();
            if def.numparameters > 0
                && !def.paramdefs.is_null()
                && def.paramstructsize >= min_param_size
            {
                let param_stride = def.paramstructsize as usize;
                let base = def.paramdefs as *const u8;
                params.reserve(def.numparameters as usize);
                for p in 0..(def.numparameters as usize) {
                    // SAFETY: `paramdefs` holds `numparameters` elements spaced by `paramstructsize`.
                    let pd = unsafe {
                        &*(base.add(p * param_stride) as *const UnityAudioParameterDefinition)
                    };
                    params.push(ParamDef {
                        min: pd.min,
                        max: pd.max,
                        default_val: pd.defaultval,
                    });
                }
            }
            self.definitions.push(Arc::new(EffectDef {
                name,
                flags: def.flags,
                channels: def.channels,
                num_parameters: def.numparameters,
                params,
                create: def.create,
                release: def.release,
                reset: def.reset,
                process: def.process,
                set_float: def.setfloatparameter,
                get_float: def.getfloatparameter,
            }));
            added += 1;
        }
        added
    }

    pub fn spatializer_names(&self) -> Vec<String> {
        self.definitions
            .iter()
            .filter(|d| d.is_spatializer())
            .map(|d| d.name.clone())
            .collect()
    }

    pub fn spatializer_name(&self) -> String {
        if self.selected_spatializer.is_empty() {
            return String::new();
        }
        self.definitions
            .iter()
            .find(|d| d.is_spatializer() && d.name == self.selected_spatializer)
            .map(|d| d.name.clone())
            .unwrap_or_default()
    }

    pub fn set_spatializer_name(&mut self, name: &str) -> bool {
        if name.is_empty() {
            self.selected_spatializer.clear();
            return true;
        }
        if self
            .definitions
            .iter()
            .any(|d| d.is_spatializer() && d.name == name)
        {
            self.selected_spatializer = name.to_string();
            true
        } else {
            false
        }
    }

    pub fn active_spatializer(&self) -> Option<Arc<EffectDef>> {
        if self.selected_spatializer.is_empty() {
            return None;
        }
        self.definitions
            .iter()
            .find(|d| d.is_spatializer() && d.name == self.selected_spatializer)
            .cloned()
    }

    pub fn active_ambisonic(&self) -> Option<Arc<EffectDef>> {
        if self.selected_ambisonic.is_empty() {
            return None;
        }
        self.definitions
            .iter()
            .find(|d| d.is_ambisonic_decoder() && d.name == self.selected_ambisonic)
            .cloned()
    }
}

fn c_name(buf: &[c_char; 32]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    if bytes.is_empty() {
        return String::new();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether a [`PluginInstance`] serves as a spatializer or an ambisonic decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceKind {
    Spatializer,
    Ambisonic,
}

/// Live DSP instance owned by a single `AudioSource`.
///
/// The `state`, `spatializer_data` and `ambisonic_data` boxes keep stable heap addresses across
/// moves so pointers cached inside `UnityAudioEffectState` remain valid until `Drop`.
pub struct PluginInstance {
    def: Arc<EffectDef>,
    state: Box<UnityAudioEffectState>,
    spatializer_data: Option<Box<UnityAudioSpatializerData>>,
    ambisonic_data: Option<Box<UnityAudioAmbisonicData>>,
    kind: InstanceKind,
}

// Owned exclusively inside the mixer's Mutex; the underlying C plugin instance is only ever
// accessed while holding that lock.
unsafe impl Send for PluginInstance {}

impl std::fmt::Debug for PluginInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginInstance")
            .field("name", &self.def.name)
            .field("kind", &self.kind)
            .finish()
    }
}

impl PluginInstance {
    /// Creates the plugin's instance for a source on `config` (its `create` callback), or None
    /// when `create` fails (said).
    pub fn new(def: Arc<EffectDef>, kind: InstanceKind, config: &MixerConfig) -> Option<Self> {
        let (sample_rate, buffer_size) = (config.sample_rate, config.buffer_size);
        let channels = config.output_channels();
        if channels != 2 && !LAYOUT_SAID.swap(true, Ordering::Relaxed) {
            // Plugins were measured on a stereo output only (tests/projects/audiospatializer).
            tracing::warn!(
                "Unbound: native audio spatializer and ambisonic decoder plugins are measured \
                 on a stereo output only; on this {channels}-channel output a spatializer \
                 processes the front pair and a decoder writes the channels it is given, \
                 which may differ from Unity"
            );
        }
        let mut spatializer_data = (kind == InstanceKind::Spatializer)
            .then(|| Box::new(UnityAudioSpatializerData::default()));
        let mut ambisonic_data =
            (kind == InstanceKind::Ambisonic).then(|| Box::new(UnityAudioAmbisonicData::default()));
        let spat_ptr = spatializer_data
            .as_deref_mut()
            .map_or(std::ptr::null_mut(), |d| {
                d as *mut UnityAudioSpatializerData
            });
        let ambi_ptr = ambisonic_data
            .as_deref_mut()
            .map_or(std::ptr::null_mut(), |d| d as *mut UnityAudioAmbisonicData);
        let mut state = Box::new(UnityAudioEffectState {
            structsize: std::mem::size_of::<UnityAudioEffectState>() as u32,
            samplerate: sample_rate,
            currdsptick: 0,
            prevdsptick: 0,
            sidechainbuffer: std::ptr::null_mut(),
            effectdata: std::ptr::null_mut(),
            flags: 0,
            _pad0: 0,
            internal: std::ptr::null_mut(),
            spatializerdata: spat_ptr,
            dspbuffersize: buffer_size,
            hostapiversion: HOST_API_VERSION,
            ambisonicdata: ambi_ptr,
        });
        if let Some(create) = def.create {
            // SAFETY: `state` and its sub-structs are initialized and heap-pinned for the call.
            let res = unsafe { create(state.as_mut() as *mut UnityAudioEffectState) };
            if res != UNITY_AUDIODSP_OK {
                tracing::warn!(
                    "Unbound: native audio plugin '{}' failed to create an instance (result {res}); \
                     the source plays without it",
                    def.name
                );
                return None;
            }
        }
        Some(Self {
            def,
            state,
            spatializer_data,
            ambisonic_data,
            kind,
        })
    }

    pub fn def(&self) -> &EffectDef {
        &self.def
    }

    pub fn applies_distance_attenuation(&self) -> bool {
        self.def.applies_distance_attenuation()
    }

    pub fn set_float(&mut self, index: i32, value: f32) -> bool {
        if index < 0 || (index as u32) >= self.def.num_parameters {
            return false;
        }
        let Some(set_fn) = self.def.set_float else {
            return false;
        };
        let clamped = self.def.clamp_parameter(index as usize, value);
        // SAFETY: `self.state` is a valid live instance created by `self.def.create`.
        let res = unsafe {
            set_fn(
                self.state.as_mut() as *mut UnityAudioEffectState,
                index,
                clamped,
            )
        };
        res == UNITY_AUDIODSP_OK
    }

    pub fn get_float(&mut self, index: i32) -> Option<f32> {
        if index < 0 || (index as u32) >= self.def.num_parameters {
            return None;
        }
        let get_fn = self.def.get_float?;
        let mut out = 0.0f32;
        // SAFETY: `self.state` is live; `valuestr` is allowed to be null per AudioPluginInterface.h.
        let res = unsafe {
            get_fn(
                self.state.as_mut() as *mut UnityAudioEffectState,
                index,
                &mut out,
                std::ptr::null_mut(),
            )
        };
        (res == UNITY_AUDIODSP_OK).then_some(out)
    }

    pub fn spatializer_data_mut(&mut self) -> Option<&mut UnityAudioSpatializerData> {
        self.spatializer_data.as_deref_mut()
    }

    pub fn ambisonic_data_mut(&mut self) -> Option<&mut UnityAudioAmbisonicData> {
        self.ambisonic_data.as_deref_mut()
    }

    pub fn eval_distance_attenuation(&mut self, distance: f32, attenuation_in: f32) -> f32 {
        let cb = self
            .spatializer_data
            .as_deref()
            .and_then(|d| d.distanceattenuationcallback);
        self.run_distance_attenuation(cb, distance, attenuation_in)
    }

    pub fn eval_ambisonic_distance_attenuation(
        &mut self,
        distance: f32,
        attenuation_in: f32,
    ) -> f32 {
        let cb = self
            .ambisonic_data
            .as_deref()
            .and_then(|d| d.distanceattenuationcallback);
        self.run_distance_attenuation(cb, distance, attenuation_in)
    }

    fn run_distance_attenuation(
        &mut self,
        cb: Option<DistanceAttenuationCallback>,
        distance: f32,
        attenuation_in: f32,
    ) -> f32 {
        if let Some(cb) = cb {
            let mut out = attenuation_in;
            // SAFETY: `self.state` is live and `cb` was installed by the plugin.
            let res = unsafe {
                cb(
                    self.state.as_mut() as *mut UnityAudioEffectState,
                    distance,
                    attenuation_in,
                    &mut out,
                )
            };
            if res == UNITY_AUDIODSP_OK && out.is_finite() {
                return out;
            }
        }
        attenuation_in
    }

    pub fn reset(&mut self) {
        if let Some(reset_fn) = self.def.reset {
            // SAFETY: `self.state` is a live instance created by `self.def.create`.
            unsafe {
                let _ = reset_fn(self.state.as_mut() as *mut UnityAudioEffectState);
            }
        }
    }

    /// Runs the plugin's `process` callback on `in_buf` -> `out_buf`.
    /// Returns `true` if `process` ran and returned `UNITY_AUDIODSP_OK`.
    #[allow(clippy::too_many_arguments)]
    pub fn process(
        &mut self,
        in_buf: &mut [f32],
        out_buf: &mut [f32],
        frames: u32,
        in_channels: i32,
        out_channels: i32,
        dsp_tick: u64,
        flags: u32,
    ) -> bool {
        let Some(process_fn) = self.def.process else {
            return false;
        };
        debug_assert!(in_buf.len() >= frames as usize * in_channels.max(0) as usize);
        debug_assert!(out_buf.len() >= frames as usize * out_channels.max(0) as usize);
        self.state.prevdsptick = self.state.currdsptick;
        self.state.currdsptick = dsp_tick;
        self.state.flags = flags;
        // SAFETY: buffers are sized for `frames * in_channels` and `frames * out_channels`.
        let res = unsafe {
            process_fn(
                self.state.as_mut() as *mut UnityAudioEffectState,
                in_buf.as_mut_ptr(),
                out_buf.as_mut_ptr(),
                frames,
                in_channels,
                out_channels,
            )
        };
        res == UNITY_AUDIODSP_OK
    }
}

impl Drop for PluginInstance {
    fn drop(&mut self) {
        if let Some(release_fn) = self.def.release {
            // SAFETY: `self.state` is live and dropped at most once.
            unsafe {
                let _ = release_fn(self.state.as_mut() as *mut UnityAudioEffectState);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn abi_layouts_match_audio_plugin_interface_header() {
        assert_eq!(size_of::<UnityAudioEffectState>(), 80);
        assert_eq!(offset_of!(UnityAudioEffectState, structsize), 0);
        assert_eq!(offset_of!(UnityAudioEffectState, samplerate), 4);
        assert_eq!(offset_of!(UnityAudioEffectState, currdsptick), 8);
        assert_eq!(offset_of!(UnityAudioEffectState, prevdsptick), 16);
        assert_eq!(offset_of!(UnityAudioEffectState, sidechainbuffer), 24);
        assert_eq!(offset_of!(UnityAudioEffectState, effectdata), 32);
        assert_eq!(offset_of!(UnityAudioEffectState, flags), 40);
        assert_eq!(offset_of!(UnityAudioEffectState, internal), 48);
        assert_eq!(offset_of!(UnityAudioEffectState, spatializerdata), 56);
        assert_eq!(offset_of!(UnityAudioEffectState, dspbuffersize), 64);
        assert_eq!(offset_of!(UnityAudioEffectState, hostapiversion), 68);
        assert_eq!(offset_of!(UnityAudioEffectState, ambisonicdata), 72);

        assert_eq!(size_of::<UnityAudioSpatializerData>(), 160);
        assert_eq!(offset_of!(UnityAudioSpatializerData, sourcematrix), 64);
        assert_eq!(offset_of!(UnityAudioSpatializerData, spatialblend), 128);
        assert_eq!(
            offset_of!(UnityAudioSpatializerData, distanceattenuationcallback),
            144
        );
        assert_eq!(offset_of!(UnityAudioSpatializerData, min_distance), 152);
        assert_eq!(offset_of!(UnityAudioSpatializerData, max_distance), 156);

        assert_eq!(size_of::<UnityAudioAmbisonicData>(), 160);
        assert_eq!(
            offset_of!(UnityAudioAmbisonicData, ambisonic_out_channels),
            152
        );
        assert_eq!(offset_of!(UnityAudioAmbisonicData, volume), 156);
    }

    #[test]
    fn registry_filters_spatializers_and_validates_selection() {
        static mut PARAMS: [UnityAudioParameterDefinition; 1] = [UnityAudioParameterDefinition {
            name: [0; 16],
            unit: [0; 16],
            description: std::ptr::null(),
            min: 0.0,
            max: 4.0,
            defaultval: 0.5,
            displayscale: 1.0,
            displayexponent: 1.0,
        }];
        static mut DEFS: [UnityAudioEffectDefinition; 3] = unsafe { std::mem::zeroed() };
        static mut PTRS: [*mut UnityAudioEffectDefinition; 3] = [std::ptr::null_mut(); 3];

        unsafe extern "C" fn get_defs(out: *mut *mut *mut UnityAudioEffectDefinition) -> i32 {
            unsafe {
                let names = [b"TestSpat\0".as_slice(), b"TestAmbi\0", b"TestPlain\0"];
                let flags = [
                    definition_flags::IS_SPATIALIZER,
                    definition_flags::IS_AMBISONIC_DECODER,
                    0,
                ];
                for i in 0..3 {
                    DEFS[i].structsize = size_of::<UnityAudioEffectDefinition>() as u32;
                    DEFS[i].paramstructsize = size_of::<UnityAudioParameterDefinition>() as u32;
                    DEFS[i].numparameters = 1;
                    DEFS[i].flags = flags[i];
                    DEFS[i].paramdefs = (&raw const PARAMS).cast();
                    for (j, &b) in names[i].iter().enumerate() {
                        DEFS[i].name[j] = b as c_char;
                    }
                    PTRS[i] = &raw mut DEFS[i];
                }
                *out = (&raw mut PTRS).cast();
            }
            3
        }

        let mut reg = PluginRegistry::new("TestSpat".into(), "TestAmbi".into());
        assert_eq!(reg.spatializer_name(), "");
        let added = unsafe { reg.register_from_export(get_defs as *const c_void) };
        assert_eq!(added, 3);
        assert_eq!(reg.spatializer_names(), vec!["TestSpat"]);
        assert_eq!(reg.spatializer_name(), "TestSpat");
        assert!(!reg.set_spatializer_name("TestAmbi"));
        assert!(!reg.set_spatializer_name("TestPlain"));
        assert!(!reg.set_spatializer_name("Missing"));
        assert_eq!(reg.spatializer_name(), "TestSpat");
        assert!(reg.set_spatializer_name(""));
        assert_eq!(reg.spatializer_name(), "");
        assert!(reg.set_spatializer_name("TestSpat"));
        assert_eq!(reg.spatializer_name(), "TestSpat");
        assert!(reg.active_ambisonic().is_some());
    }

    #[test]
    fn mixer_runs_spatializer_pre_post_attenuation_and_ambisonic_plugins() {
        use super::super::{
            Clip, Mixer, MixerConfig, SourceParams,
            protocol::{AudioSourceCommand, command, source_flags},
            spatial::Listener,
        };
        use crate::render_protocol::Vector3;
        use std::sync::atomic::{AtomicI32, Ordering};

        static RELEASES: AtomicI32 = AtomicI32::new(0);
        static ATTN_CALLS: AtomicI32 = AtomicI32::new(0);

        struct Inst {
            p0: f32,
            p1: f32,
            kind: i32,
        }

        unsafe extern "C" fn create_kind(
            state: *mut UnityAudioEffectState,
            kind: i32,
            p0: f32,
            p1: f32,
        ) -> i32 {
            let inst = Box::new(Inst { p0, p1, kind });
            unsafe {
                (*state).effectdata = Box::into_raw(inst) as *mut c_void;
                if kind == 1 && !(*state).spatializerdata.is_null() {
                    (*(*state).spatializerdata).distanceattenuationcallback = Some(attn_cb);
                }
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn create_spat(s: *mut UnityAudioEffectState) -> i32 {
            unsafe { create_kind(s, 0, 0.5, 0.25) }
        }
        unsafe extern "C" fn create_attn(s: *mut UnityAudioEffectState) -> i32 {
            unsafe { create_kind(s, 1, 0.4, 0.8) }
        }
        unsafe extern "C" fn create_ambi(s: *mut UnityAudioEffectState) -> i32 {
            unsafe { create_kind(s, 2, 1.5, 0.5) }
        }
        unsafe extern "C" fn release_inst(state: *mut UnityAudioEffectState) -> i32 {
            unsafe {
                if !(*state).effectdata.is_null() {
                    drop(Box::from_raw((*state).effectdata as *mut Inst));
                    (*state).effectdata = std::ptr::null_mut();
                    RELEASES.fetch_add(1, Ordering::Relaxed);
                }
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn set_p(state: *mut UnityAudioEffectState, idx: i32, val: f32) -> i32 {
            let inst = unsafe { &mut *((*state).effectdata as *mut Inst) };
            match idx {
                0 => inst.p0 = val,
                1 => inst.p1 = val,
                _ => return 1,
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn get_p(
            state: *mut UnityAudioEffectState,
            idx: i32,
            val: *mut f32,
            _: *mut c_char,
        ) -> i32 {
            let inst = unsafe { &*((*state).effectdata as *const Inst) };
            unsafe {
                *val = match idx {
                    0 => inst.p0,
                    1 => inst.p1,
                    _ => return 1,
                };
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn attn_cb(
            _: *mut UnityAudioEffectState,
            dist: f32,
            attn_in: f32,
            attn_out: *mut f32,
        ) -> i32 {
            assert!((dist - 5.0).abs() < 1e-4);
            assert!((attn_in - 0.7).abs() < 1e-4);
            ATTN_CALLS.fetch_add(1, Ordering::Relaxed);
            unsafe {
                *attn_out = 0.28;
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn proc_spat(
            state: *mut UnityAudioEffectState,
            inbuf: *mut f32,
            outbuf: *mut f32,
            len: u32,
            inch: i32,
            outch: i32,
        ) -> i32 {
            let inst = unsafe { &*((*state).effectdata as *const Inst) };
            assert_eq!(inch, 2);
            assert_eq!(outch, 2);
            for i in 0..(len as usize) {
                unsafe {
                    let l = *inbuf.add(i * 2);
                    let r = *inbuf.add(i * 2 + 1);
                    if inst.kind == 1 {
                        *outbuf.add(i * 2) = l * inst.p1;
                        *outbuf.add(i * 2 + 1) = r * inst.p1;
                    } else {
                        *outbuf.add(i * 2) = l * inst.p0;
                        *outbuf.add(i * 2 + 1) = r * (inst.p0 + inst.p1);
                    }
                }
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn proc_ambi(
            state: *mut UnityAudioEffectState,
            inbuf: *mut f32,
            outbuf: *mut f32,
            len: u32,
            inch: i32,
            outch: i32,
        ) -> i32 {
            let inst = unsafe { &*((*state).effectdata as *const Inst) };
            assert_eq!(inch, 4);
            assert_eq!(outch, 4);
            let data = unsafe { &*(*state).ambisonicdata };
            assert_eq!(data.ambisonic_out_channels, 2);
            for i in 0..(len as usize) {
                unsafe {
                    let w = *inbuf.add(i * 4);
                    let y = *inbuf.add(i * 4 + 1);
                    let x = *inbuf.add(i * 4 + 3);
                    *outbuf.add(i * 4) = (w + inst.p1 * y) * inst.p0;
                    *outbuf.add(i * 4 + 1) = (w - inst.p1 * y + 0.1 * x) * inst.p0;
                    *outbuf.add(i * 4 + 2) = 0.0;
                    *outbuf.add(i * 4 + 3) = 0.0;
                }
            }
            UNITY_AUDIODSP_OK
        }

        static mut PARAMS: [UnityAudioParameterDefinition; 2] = [
            UnityAudioParameterDefinition {
                name: [0; 16],
                unit: [0; 16],
                description: std::ptr::null(),
                min: 0.0,
                max: 4.0,
                defaultval: 0.5,
                displayscale: 1.0,
                displayexponent: 1.0,
            },
            UnityAudioParameterDefinition {
                name: [0; 16],
                unit: [0; 16],
                description: std::ptr::null(),
                min: -2.0,
                max: 2.0,
                defaultval: 0.25,
                displayscale: 1.0,
                displayexponent: 1.0,
            },
        ];
        static mut DEFS: [UnityAudioEffectDefinition; 3] = unsafe { std::mem::zeroed() };
        static mut PTRS: [*mut UnityAudioEffectDefinition; 3] = [std::ptr::null_mut(); 3];

        unsafe extern "C" fn get_defs(out: *mut *mut *mut UnityAudioEffectDefinition) -> i32 {
            unsafe {
                let specs: [(&[u8], u64, CreateCallback, ProcessCallback); 3] = [
                    (
                        b"MixSpat\0",
                        definition_flags::IS_SPATIALIZER,
                        create_spat,
                        proc_spat,
                    ),
                    (
                        b"MixSpatAttn\0",
                        definition_flags::IS_SPATIALIZER
                            | definition_flags::APPLIES_DISTANCE_ATTENUATION,
                        create_attn,
                        proc_spat,
                    ),
                    (
                        b"MixAmbi\0",
                        definition_flags::IS_AMBISONIC_DECODER
                            | definition_flags::USE_OUTPUT_CHANNEL_COUNT,
                        create_ambi,
                        proc_ambi,
                    ),
                ];
                for (i, (name, flags, create_fn, proc_fn)) in specs.into_iter().enumerate() {
                    DEFS[i].structsize = size_of::<UnityAudioEffectDefinition>() as u32;
                    DEFS[i].paramstructsize = size_of::<UnityAudioParameterDefinition>() as u32;
                    DEFS[i].numparameters = 2;
                    DEFS[i].flags = flags;
                    DEFS[i].create = Some(create_fn);
                    DEFS[i].release = Some(release_inst);
                    DEFS[i].process = Some(proc_fn);
                    DEFS[i].setfloatparameter = Some(set_p);
                    DEFS[i].getfloatparameter = Some(get_p);
                    DEFS[i].paramdefs = (&raw const PARAMS).cast();
                    for (j, &b) in name.iter().enumerate() {
                        DEFS[i].name[j] = b as c_char;
                    }
                    PTRS[i] = &raw mut DEFS[i];
                }
                *out = (&raw mut PTRS).cast();
            }
            3
        }

        RELEASES.store(0, Ordering::Relaxed);
        ATTN_CALLS.store(0, Ordering::Relaxed);
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.plugins = PluginRegistry::new("MixSpat".into(), "MixAmbi".into());
        assert_eq!(
            unsafe { mixer.register_audio_plugin(get_defs as *const c_void) },
            3
        );
        mixer.listener = Listener {
            position: Vector3 {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            ..Listener::default()
        };
        mixer.add_clip(1, Clip::new(1, 48000, vec![0.5; 48000]));
        let mut ambi_clip = Clip::new(
            4,
            48000,
            (0..48000).flat_map(|_| [0.4, 0.2, 0.1, 0.3]).collect(),
        );
        ambi_clip.ambisonic = true;
        mixer.add_clip(2, ambi_clip);

        // 1. Spatializer with linear rolloff attenuation (dist 5, min 2, max 12 => 0.7).
        mixer.update_source(
            10,
            SourceParams {
                clip: 1,
                position: Vector3 {
                    x: 6.0,
                    y: 2.0,
                    z: 3.0,
                },
                volume: 1.0,
                spatial_blend: 1.0,
                min_distance: 2.0,
                max_distance: 12.0,
                rolloff_mode: super::super::spatial::LINEAR,
                flags: source_flags::SPATIALIZE | source_flags::LOOP | source_flags::SPATIAL_STEREO,
                ..Default::default()
            },
        );
        assert!(mixer.set_spatializer_float(10, 0, 1.0));
        assert!(mixer.set_spatializer_float(10, 1, 0.0));
        assert!(mixer.command(
            10,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            }
        ));
        let mut out = vec![0.0; 2048 * 2];
        mixer.render(&mut out, 2);
        let expected_no_attn = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * 0.7;
        assert!(
            (out[out.len() - 2] - expected_no_attn).abs() < 1e-3,
            "got {}, expected {expected_no_attn}",
            out[out.len() - 2]
        );

        // 2. Switch to MixSpatAttn (AppliesDistanceAttenuation + callback); toggle spatialize.
        assert!(mixer.plugins.set_spatializer_name("MixSpatAttn"));
        mixer.source_set_spatialize(10, false);
        mixer.source_set_spatialize(10, true);
        mixer.render(&mut out, 2);
        assert!(ATTN_CALLS.load(Ordering::Relaxed) > 0);
        let expected_attn = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * 0.8;
        assert!(
            (out[out.len() - 2] - expected_attn).abs() < 1e-3,
            "got {}, expected {expected_attn}",
            out[out.len() - 2]
        );
        mixer.release_source(10);

        // 3. Ambisonic clip decoded by MixAmbi + volume 0.6.
        assert_eq!(mixer.get_ambisonic_float(20, 0), None);
        assert!(mixer.set_ambisonic_float(20, 0, 1.5));
        assert!(mixer.set_ambisonic_float(20, 1, 0.5));
        assert_eq!(mixer.get_ambisonic_float(20, 0), Some(1.5));
        mixer.update_source(
            20,
            SourceParams {
                clip: 2,
                volume: 0.6,
                min_distance: 100.0,
                max_distance: 200.0,
                flags: source_flags::LOOP | source_flags::SPATIAL_STEREO,
                ..Default::default()
            },
        );
        assert!(mixer.command(
            20,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            }
        ));
        mixer.render(&mut out, 2);
        assert!((out[out.len() - 2] - 0.45).abs() < 1e-3);
        assert!((out[out.len() - 1] - 0.297).abs() < 1e-3);

        // 4. Ambisonic cached value keeps unclamped value while DSP receives clamped value, and
        //    +Infinity acts as unset sentinel.
        assert!(mixer.set_ambisonic_float(20, 0, 99.0));
        assert_eq!(mixer.get_ambisonic_float(20, 0), Some(99.0));
        assert!(mixer.set_ambisonic_float(20, 0, f32::INFINITY));
        assert_eq!(mixer.get_ambisonic_float(20, 0), None);
        assert!(mixer.set_ambisonic_float(20, 0, 1.5));

        // 5. AudioSettings.Reset (reconfigure) clears DSPs; subsequent Play recreates spatializer.
        assert!(mixer.plugins.set_spatializer_name("MixSpat"));
        mixer.reconfigure(MixerConfig::default()).unwrap();
        mixer.update_source(
            30,
            SourceParams {
                clip: 1,
                position: Vector3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                },
                volume: 1.0,
                spatial_blend: 1.0,
                min_distance: 100.0,
                max_distance: 200.0,
                flags: source_flags::SPATIALIZE | source_flags::LOOP | source_flags::SPATIAL_STEREO,
                ..Default::default()
            },
        );
        mixer.reconfigure(MixerConfig::default()).unwrap();
        assert!(mixer.command(
            30,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            }
        ));
        mixer.render(&mut out, 2);
        // Default MixSpat p0=0.5, p1=0.25 => L = 0.5*FRAC_1_SQRT_2*0.5, R = 0.5*FRAC_1_SQRT_2*0.75
        let base_in = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((out[out.len() - 2] - base_in * 0.5).abs() < 1e-3);
        assert!((out[out.len() - 1] - base_in * 0.75).abs() < 1e-3);

        drop(mixer);
        assert!(RELEASES.load(Ordering::Relaxed) >= 4);
    }

    #[test]
    fn spatialized_source_sends_to_reverb_zone_without_script_filter() {
        use super::super::{
            Clip, Mixer, MixerConfig, SourceParams,
            protocol::{
                AudioFilterDescriptor, AudioSourceCommand, command, filter_kind, source_flags,
            },
        };

        unsafe extern "C" fn create_pass(s: *mut UnityAudioEffectState) -> i32 {
            unsafe {
                (*s).effectdata = std::ptr::null_mut();
            }
            UNITY_AUDIODSP_OK
        }
        unsafe extern "C" fn proc_pass(
            _: *mut UnityAudioEffectState,
            inbuf: *mut f32,
            outbuf: *mut f32,
            len: u32,
            inch: i32,
            outch: i32,
        ) -> i32 {
            let n = (len as usize) * (inch.min(outch).max(0) as usize);
            unsafe {
                std::ptr::copy_nonoverlapping(inbuf, outbuf, n);
            }
            UNITY_AUDIODSP_OK
        }

        static mut DEF: UnityAudioEffectDefinition = unsafe { std::mem::zeroed() };
        static mut PTR: *mut UnityAudioEffectDefinition = std::ptr::null_mut();

        unsafe extern "C" fn get_defs(out: *mut *mut *mut UnityAudioEffectDefinition) -> i32 {
            unsafe {
                DEF.structsize = size_of::<UnityAudioEffectDefinition>() as u32;
                DEF.paramstructsize = size_of::<UnityAudioParameterDefinition>() as u32;
                DEF.flags = definition_flags::IS_SPATIALIZER;
                DEF.create = Some(create_pass);
                DEF.process = Some(proc_pass);
                for (j, &b) in b"PassSpat\0".iter().enumerate() {
                    DEF.name[j] = b as c_char;
                }
                PTR = &raw mut DEF;
                *out = &raw mut PTR;
            }
            1
        }

        let render = |send: f32| {
            let mut m = Mixer::new(MixerConfig::default());
            m.plugins = PluginRegistry::new("PassSpat".into(), String::new());
            assert_eq!(
                unsafe { m.register_audio_plugin(get_defs as *const c_void) },
                1
            );
            let mut impulse = vec![0.0; 2048];
            impulse[100] = 1.0;
            m.add_clip(1, Clip::new(1, 48000, impulse));
            m.update_zone(
                &AudioFilterDescriptor {
                    id: 1,
                    kind: filter_kind::REVERB,
                    reverb: [
                        -10000.0, -1000.0, -99.0, 1.49, 0.83, -2601.0, 0.007, 200.0, 0.011, 100.0,
                        100.0, 5000.0, 0.0, 250.0,
                    ],
                    ..Default::default()
                },
                true,
            );
            m.update_source(
                10,
                SourceParams {
                    clip: 1,
                    volume: 1.0,
                    spatial_blend: 1.0,
                    reverb_zone_mix: send,
                    flags: source_flags::SPATIALIZE
                        | source_flags::SPATIAL_STEREO
                        | source_flags::ZONE_VOICE_SEND,
                    ..Default::default()
                },
            );
            assert!(m.command(
                10,
                &AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                }
            ));
            let mut out = vec![0.0; 2 * 4096];
            m.render(&mut out, 2);
            out
        };

        let with_send = render(1.0);
        let without_send = render(0.0);
        // After the 2048-frame clip ends, the reverb tail must be present when send == 1.0
        // and absent when send == 0.0.
        assert!(with_send[2 * 2500..].iter().any(|v| v.abs() > 1e-6));
        assert!(without_send[2 * 2500..].iter().all(|v| *v == 0.0));
    }
}
