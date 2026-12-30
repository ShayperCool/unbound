//! Persistent OpenGL / OpenGL ES program binary cache configuration (`glProgramBinary`).
//!
//! Stores driver-isolated `.ugpb` binaries under `<cache_dir>/gl-program-cache` on Android/mobile
//! or `<unbound_cache_root>/gl-program-cache` on desktop Linux OpenGL Core so warm startups and
//! scene transitions skip redundant GLSL driver compilation and linking.

use std::path::{Path, PathBuf};

/// Subdirectory under the cache root holding persistent GL / GLES program binaries.
const CACHE_SUBDIR: &str = "gl-program-cache";

/// Whether the persistent GL / GLES program binary cache is enabled for this process.
/// Defaults to enabled; set `UNBOUND_GLES_PROGRAM_CACHE=0` or `false` to disable.
pub fn is_enabled() -> bool {
    match std::env::var("UNBOUND_GLES_PROGRAM_CACHE") {
        Ok(val) => {
            let trimmed = val.trim();
            !(trimmed == "0" || trimmed.eq_ignore_ascii_case("false"))
        }
        Err(_) => true,
    }
}

/// Resolves the cache directory to use for GL / GLES program binaries.
pub fn resolve_cache_dir(base_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = base_dir {
        return Some(dir.join(CACHE_SUBDIR));
    }
    #[cfg(feature = "desktop")]
    {
        Some(unbound_project::cache_root().join(CACHE_SUBDIR))
    }
    #[cfg(not(feature = "desktop"))]
    {
        None
    }
}

/// Configures the persistent GL / GLES program binary (`.ugpb`) and translated GLSL (`.ugsl`)
/// cache on `device` when running on the OpenGL / OpenGL ES backend. Activates even when
/// `GL_NUM_PROGRAM_BINARY_FORMATS == 0` so warm runs skip Naga WGSL -> GLSL translation via the
/// `.ugsl` disk cache.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn configure_device(device: &wgpu::Device, base_dir: Option<&Path>) -> bool {
    if !is_enabled() {
        return false;
    }
    let Some(dir) = resolve_cache_dir(base_dir) else {
        return false;
    };
    let (configured, supports_binary) = unsafe {
        device
            .as_hal::<wgpu::hal::api::Gles>()
            .map_or((false, false), |hal| {
                (
                    hal.set_program_binary_cache_dir(dir.clone()),
                    hal.supports_program_binary(),
                )
            })
    };
    if configured {
        tracing::info!(
            "configured persistent GL/GLES shader cache at {} (program_binary={supports_binary})",
            dir.display()
        );
    }
    configured
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn configure_device(_device: &wgpu::Device, _base_dir: Option<&Path>) -> bool {
    false
}

/// Flushes any queued asynchronous GL / GLES program binary writes on `device` before shutdown.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn flush_device(device: &wgpu::Device) {
    unsafe {
        if let Some(hal) = device.as_hal::<wgpu::hal::api::Gles>() {
            hal.flush_program_binary_cache();
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn flush_device(_device: &wgpu::Device) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_cache_dir_appends_subdir_to_explicit_base() {
        let dir = resolve_cache_dir(Some(Path::new("/tmp/mobile-internal-data")))
            .expect("explicit base_dir must resolve");
        assert_eq!(
            dir,
            PathBuf::from("/tmp/mobile-internal-data/gl-program-cache")
        );
    }
}
