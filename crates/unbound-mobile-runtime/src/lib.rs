//! Platform-neutral mobile engine runtime shared by `unbound-android` and `unbound-ios`.
//!
//! Owns all shared mobile rendering orchestration, frustum culling, draw sorting & batching,
//! 3D lighting & directional shadow frustum packing, skybox geometry, particle/line vertex
//! packing, software audio mixing & clip decoding, UnityFS AssetBundle & binary asset decoding,
//! multi-touch/safe-area/cutout input state, and lifecycle/message queues.

pub mod assets;
pub mod audio;
pub mod batching;
pub mod bundles;
pub mod culling;
pub mod input;
pub mod lifecycle;
pub mod lighting;
pub mod particles;
pub mod render_state;
pub mod skybox;
