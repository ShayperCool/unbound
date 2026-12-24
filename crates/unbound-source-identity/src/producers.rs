/// A cache producer whose source identity the build script compiles into the crate.
pub struct Producer {
    pub env: &'static str,
    /// Workspace crates under `crates/` whose sources (and transitive workspace dependencies) make
    /// the cached outputs.
    pub crates: &'static [&'static str],
    /// Additional workspace-relative files or directories (for example, `native/` decoder sources
    /// compiled by `build.rs` via computed paths) included in the identity.
    pub extra_paths: &'static [&'static str],
}

/// Native decoder and importer sources compiled by `unbound-assets` and `unbound-bundle` build
/// scripts.
const ASSET_NATIVE_SOURCES: &[&str] = &[
    "native/amd_bc4",
    "native/astcenc",
    "native/bc7e",
    "native/crunch",
    "native/freetype",
    "native/glu_tess",
    "native/libtess2",
    "native/libxmp_lite",
    "native/stb_dxt",
    "native/vorbis",
    "native/pinned_source.py",
    "native/unbound_astc.cpp",
    "native/unbound_astc_avx2.cpp",
    "native/unbound_bc7e.cpp",
    "native/unbound_crunch.cpp",
    "native/unbound_crunch_threading.h",
    "native/unbound_model_tess.c",
    "native/unbound_runtime_dxt.cpp",
    "native/unbound_tracker.c",
    "native/unbound_vorbis.c",
];

/// The producers whose identities the build script makes.
pub const PRODUCERS: [Producer; 5] = [
    Producer {
        env: "UNBOUND_IDENTITY_SHADER_COMPILER",
        crates: &["unbound-shaders"],
        extra_paths: &[],
    },
    Producer {
        env: "UNBOUND_IDENTITY_BUILTIN_SHADERS",
        crates: &["unbound-assets"],
        extra_paths: &[],
    },
    Producer {
        env: "UNBOUND_IDENTITY_ASSET_IMPORTERS",
        crates: &["unbound-assets", "unbound-scene"],
        extra_paths: ASSET_NATIVE_SOURCES,
    },
    Producer {
        env: "UNBOUND_IDENTITY_YAML_SCENE",
        crates: &["unbound-scene"],
        extra_paths: &[],
    },
    Producer {
        env: "UNBOUND_IDENTITY_SPRITE_ATLASES",
        crates: &[],
        extra_paths: &["crates/unbound-runtime/src/sprite_atlases.rs"],
    },
];
