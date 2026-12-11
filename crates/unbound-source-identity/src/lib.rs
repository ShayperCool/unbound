//! The identity of the code that produces a cache's entries: a hash of the files that output is
//! made by and of the workspace's locked packages. A cache keyed by it is never read by a build
//! whose producing code differs, whatever format number each build declares (two branches
//! raising it to the same number, a land gate beside a worker's build: the caches are shared by
//! every build on a machine).
//!
//! The files are those of the producer's workspace crate and of every workspace crate it
//! depends on (found through their manifests; a crate a manifest merely names counts too),
//! whole, with every file outside them that a string of their code names (included data, a
//! module at another path). No reading of the code decides what to leave out: what an output
//! must not depend on stays in crates of its own (the device rules, `unbound-graphics`, apart
//! from the rest of `unbound-compat`). The workspace's manifest and every directory it patches
//! packages with are hashed too. What a build script reads outside its crate by a computed path
//! is not hashed.
//!
//! The identities are made by the build script, one per cache producer, from the workspace the
//! crate is built in: [`SHADER_COMPILER`] (`unbound-shaders`, the program and kernel cache),
//! [`BUILTIN_SHADERS`] (`unbound-assets`, whose built-in shader generator makes the generated
//! sources and declarations caches), [`ASSET_IMPORTERS`] (`unbound-assets`, `unbound-scene`, and
//! native decoder/importer sources for `AssetCache`), and [`YAML_SCENE`] (`unbound-scene` and
//! `unbound-yaml`, for expanded YAML scene/prefab caches).
use std::path::{Path, PathBuf};

pub mod prune;
mod scan;
pub use prune::claim;
pub use scan::{identity, producing_sources, producing_sources_for};

/// The identity of the shader compiler: `unbound-shaders` and the workspace crates it depends
/// on.
pub const SHADER_COMPILER: &str = env!("UNBOUND_IDENTITY_SHADER_COMPILER");

/// The identity of the built-in shader generator: `unbound-assets` and the workspace crates it
/// depends on.
pub const BUILTIN_SHADERS: &str = env!("UNBOUND_IDENTITY_BUILTIN_SHADERS");

/// The identity of the asset importers: `unbound-assets`, `unbound-scene`, their workspace
/// dependencies (including `unbound-yaml` and `unbound-bundle`), and native decoder sources.
pub const ASSET_IMPORTERS: &str = env!("UNBOUND_IDENTITY_ASSET_IMPORTERS");

/// The identity of YAML scene/prefab parsing and flattening: `unbound-scene` and `unbound-yaml`.
pub const YAML_SCENE: &str = env!("UNBOUND_IDENTITY_YAML_SCENE");

/// The identity of runtime sprite-atlas packing (`crates/unbound-runtime/src/sprite_atlases.rs`),
/// mixed into `AtlasImporter::options_key()` alongside [`ASSET_IMPORTERS`].
pub const SPRITE_ATLASES: &str = env!("UNBOUND_IDENTITY_SPRITE_ATLASES");

include!("producers.rs");

/// The directory below `parent` of a cache's entries made by code of `identity` in `format`:
/// named by the first 128 bits of their hash. Builds whose producing code differs use
/// directories of their own.
pub fn keyed_dir(parent: &Path, format: u32, identity: &str) -> PathBuf {
    let mut h = blake3::Hasher::new();
    h.update(&format.to_le_bytes());
    h.update(identity.as_bytes());
    parent.join(&h.finalize().to_hex()[..32])
}

#[cfg(test)]
mod keyed_tests {
    use super::*;

    /// A cache's directory follows both the format and the producing code.
    #[test]
    fn keyed_directories_follow_the_format_and_the_identity() {
        let parent = Path::new("cache");
        let dir = keyed_dir(parent, 3, "abc");
        assert_eq!(dir.parent(), Some(parent));
        assert_eq!(dir.file_name().unwrap().len(), 32);
        assert_eq!(keyed_dir(parent, 3, "abc"), dir);
        assert_ne!(keyed_dir(parent, 4, "abc"), dir);
        assert_ne!(keyed_dir(parent, 3, "abd"), dir);
    }

    /// The identities built in are those of the sources the producers are made of now.
    #[test]
    fn the_built_identities_are_those_of_the_sources() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let built = [
            SHADER_COMPILER,
            BUILTIN_SHADERS,
            ASSET_IMPORTERS,
            YAML_SCENE,
            SPRITE_ATLASES,
        ];
        assert_eq!(PRODUCERS.len(), built.len());
        for (producer, built) in PRODUCERS.iter().zip(built) {
            let (files, _) =
                producing_sources_for(&root, producer.crates, producer.extra_paths).unwrap();
            assert_eq!(identity(&root, &files).unwrap(), built, "{}", producer.env);
        }
    }
}
