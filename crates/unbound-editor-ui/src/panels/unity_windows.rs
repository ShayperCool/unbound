//! Built-in Unity 6000.0 Core Editor Windows backed by live engine state & direct binary FFI
//! (100% zero JSON strings, zero `McpCommand` / `EditMcpBridge` routing):
//! - Lighting (`RenderSettings`, `LightingSettings`, live GI Bake/Clear & Baked Lightmaps)
//! - Light Explorer (live `Light`, `ReflectionProbe`, `LightProbeGroup` & Static Emissive tables)
//! - Frame Debugger (live native Rust renderer pass/draw capture + interactive `1..N` draw stepper)
//! - Animation (Dopesheet + Curves `.anim` editor with live Scene View `SampleAnimation` preview)
//! - Animator (`.controller` layers, parameters, & pannable/zoomable state graph)
//! - Audio Mixer (live `.mixer` groups, dB faders, Mute/Solo/Bypass, Snapshots & native VU meters)
//! - Navigation (`Bake` / `Object` / `Areas` + live `NavMeshBuilder` bake/clear + Scene View overlay)
//! - Profiler (240-frame stacked CPU timeline + GPU/Render + Memory/GC + Scene breakdown)
//! - Physics Debugger & Occlusion Culling (re-exported from `physics_occlusion_windows`)

mod animation;
mod animation_views;
#[path = "animator.rs"]
mod animator;
mod audio_mixer;
mod frame_debugger;
mod helpers;
mod light_explorer;
mod lighting;
mod navigation;

pub use super::physics_occlusion_windows::{show_occlusion_culling, show_physics_debugger};
pub use super::profiler::show_profiler;
pub(crate) use animation::ClipView;
pub use animation::show_animation;
pub use animator::{show_animator, show_parameters};
pub use audio_mixer::show_audio_mixer;
pub use frame_debugger::show_frame_debugger;
pub(crate) use helpers::{kv_row, panel_header, section_heading, stat_tile};
pub use light_explorer::show_light_explorer;
pub use lighting::show_lighting;
pub use navigation::show_navigation;
