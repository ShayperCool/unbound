//! Asset importers: turn a source asset and its `.meta` import settings into engine-ready data, the
//! way Unity's importers do, plus the content-addressed cache that keeps their outputs.
//!
//! * [`texture`]: png/jpg/tga/bmp/gif/psd/tiff/hdr/exr with `TextureImporter` settings (alpha
//!   source, NPOT scaling, max size, mipmaps, sampler state) and the [`sprite`]s it defines.
//! * [`audio`]: wav/mp3/ogg/aiff/flac with `AudioImporter` settings.
//! * [`model`]: FBX/OBJ with `ModelImporter` settings, converted to Unity's coordinate system, with
//!   the sub-asset fileIDs the project's scenes and prefabs reference.
//! * [`font`]: TrueType/OpenType faces rasterized like Unity's FreeType dynamic fonts, the
//!   `TrueTypeFontImporter` settings and the built-in `LegacyRuntime.ttf` data.
//! * [`image_io`]: runtime image decoding and encoding (`ImageConversion`).
//! * [`cache`]: imports keyed by the content hash of the source, its `.meta`, the importer kind and
//!   version, stored under `<project>/Library/Unbound/Imports/`.
//!
//! The library has no engine dependency: the runtime converts these outputs to its own types.
#[cfg(feature = "full")]
pub mod audio;
#[cfg(feature = "full")]
pub mod audio_download;
#[cfg(any(feature = "full", feature = "audio-stream"))]
pub mod audio_stream;
#[cfg(feature = "full")]
pub mod builtin_shaders;
pub use unbound_bundle::bundle;
#[cfg(feature = "full")]
pub mod bundle_cache;
#[cfg(feature = "full")]
pub mod cache;
#[cfg(feature = "full")]
pub mod color;
#[cfg(all(feature = "full", any(test, feature = "test-util")))]
pub mod cpu_time;
#[cfg(feature = "full")]
pub mod dilate;
#[cfg(feature = "full")]
pub mod exr_writer;
#[cfg(feature = "full")]
pub mod font;
#[cfg(feature = "full")]
mod font_features;
#[cfg(feature = "full")]
mod font_freetype;
#[cfg(feature = "full")]
mod font_legacy;
#[cfg(feature = "full")]
mod font_textcore;
#[cfg(any(feature = "full", feature = "fsb5"))]
pub use unbound_bundle::fsb5;
#[cfg(feature = "full")]
pub mod image_io;
#[cfg(feature = "full")]
pub mod lighting;
#[cfg(feature = "full")]
pub mod lighting_data;
#[cfg(feature = "full")]
pub mod meta;
#[cfg(feature = "full")]
pub mod model;
#[cfg(feature = "full")]
pub mod new_meta;
#[cfg(feature = "full")]
pub mod png_writer;
pub use unbound_bundle::serialized;
#[cfg(feature = "full")]
pub mod serialized_mesh;
#[cfg(feature = "full")]
pub mod serialized_texture;
#[cfg(feature = "full")]
pub mod serialized_writer;
#[cfg(feature = "full")]
pub mod speedtree7_meta;
#[cfg(feature = "full")]
pub mod speedtree8_meta;
#[cfg(feature = "full")]
pub mod speedtree9_textures;
#[cfg(feature = "full")]
mod speedtree_tables;
#[cfg(feature = "full")]
pub mod sprite;
#[cfg(feature = "full")]
pub mod sprite_atlas;
#[cfg(any(feature = "full", feature = "sprite-mesh"))]
pub mod sprite_mesh;
#[cfg(feature = "full")]
pub mod sprite_slice;
#[cfg(feature = "full")]
pub mod texture;
#[cfg(feature = "full")]
pub mod tracker;

#[cfg(feature = "full")]
pub use audio::{AudioImporter, AudioSettings, ImportedAudio};
#[cfg(feature = "full")]
pub use cache::{AssetCache, FileMetadataStamp, Outcome};
#[cfg(feature = "full")]
pub use meta::{FileIdSource, FileIdTable};
#[cfg(feature = "full")]
pub use model::{ImportedModel, ModelImporter, ModelSettings};
#[cfg(feature = "full")]
pub use sprite::{SpriteDef, SpriteMeshType, SpriteMode};
#[cfg(feature = "full")]
pub use texture::{ImportedTexture, TextureImporter, TextureSettings};

#[cfg(feature = "full")]
use anyhow::Result;
#[cfg(feature = "full")]
use serde::{Serialize, de::DeserializeOwned};
#[cfg(feature = "full")]
use std::path::Path;
#[cfg(feature = "full")]
use unbound_yaml::Value;

/// Bumped whenever the layout of any cached output changes; part of every cache key.
pub const IMPORTER_FORMAT_VERSION: u32 = 2;

/// Content hash of the Rust asset-importer and bundle source trees, so downstream build caches
/// can invalidate whenever importer code changes without performing filesystem probes.
#[cfg(feature = "full")]
pub const IMPORTER_SOURCE_IDENTITY: &str = unbound_source_identity::ASSET_IMPORTERS;

/// An importer: a pure function of the source bytes, the parsed `.meta` and its own options.
#[cfg(feature = "full")]
pub trait Importer: Sync {
    type Output: Serialize + DeserializeOwned + Send + Sync + 'static;
    /// Directory name in the cache and part of the cache key: `textures`, `audio`, `models`.
    const KIND: &'static str;
    /// Bumped whenever this importer's output for the same inputs changes.
    const VERSION: u32;

    /// `source` supplies the name, extension and location; its content is `bytes`. Additional
    /// authored files read here must be declared by `dependencies`. `meta` is the parsed `.meta`
    /// file, or [`Value::Null`] when the asset has none (defaults apply).
    fn import(&self, source: &Path, bytes: &[u8], meta: &Value) -> Result<Self::Output>;

    /// Additional authored files read by the importer. Missing paths are part of the key too.
    fn dependencies(&self, _source: &Path) -> Result<Vec<std::path::PathBuf>> {
        Ok(Vec::new())
    }

    /// Options of this importer instance that change its output (the build target, ...). They are
    /// part of the cache key.
    fn options_key(&self) -> String {
        String::new()
    }

    /// What decides `source`'s output besides its content, its dependencies and the options: a
    /// tool that converts it, by its identity. Part of the key of that source's entry (an empty
    /// key leaves the entry's key as it is without one).
    fn source_key(&self, _source: &Path) -> Result<String> {
        Ok(String::new())
    }

    /// Whether a cached output decoded from disk is still complete and usable (for importers that
    /// store auxiliary blobs alongside the main entry). Returning `false` re-imports the asset.
    fn is_cache_valid(&self, _output: &Self::Output) -> bool {
        true
    }

    /// Whether a cached output decoded from `cache` is still complete and usable. Defaults to
    /// [`Importer::is_cache_valid`].
    fn is_cache_valid_in(&self, output: &Self::Output, _cache: &AssetCache) -> bool {
        self.is_cache_valid(output)
    }

    /// Optional small uncompressed metadata header stored at the front of the cache entry so
    /// header-only queries can answer without reading or decompressing the full entry payload.
    fn cache_header(&self, _output: &Self::Output) -> Option<Vec<u8>> {
        None
    }

    /// Encodes `output` for disk storage, optionally offloading bulky lazy payloads into auxiliary
    /// blobs in `cache`. When `keep_in_memory` is true, `output` remains hydrated in memory; when
    /// false, offloaded payloads may be dropped from `output`.
    fn encode_for_cache(
        &self,
        output: &mut Self::Output,
        _cache: &AssetCache,
        _keep_in_memory: bool,
    ) -> Result<Vec<u8>> {
        Ok(postcard::to_allocvec(output)?)
    }

    /// Restores any lazy auxiliary blobs omitted from a cached entry when a caller requests the
    /// full output via [`AssetCache::get_or_import`].
    fn hydrate(&self, _output: &mut Self::Output, _cache: &AssetCache) -> Result<()> {
        Ok(())
    }

    /// Runs `import` with a hint indicating whether lazy CPU-only payloads are needed immediately
    /// (`hydrate == true`) or may be deferred until [`Importer::hydrate`] (`hydrate == false`).
    fn import_with_hydrate(
        &self,
        source: &Path,
        bytes: &[u8],
        meta: &Value,
        hydrate: bool,
    ) -> Result<Self::Output> {
        let _ = hydrate;
        self.import(source, bytes, meta)
    }
}

/// What kind of asset a file is, by extension, as far as these importers are concerned.
#[cfg(feature = "full")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Texture,
    Audio,
    Model,
}

#[cfg(feature = "full")]
impl AssetKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if texture::EXTENSIONS.contains(&ext.as_str()) {
            Some(Self::Texture)
        } else if audio::EXTENSIONS.contains(&ext.as_str()) {
            Some(Self::Audio)
        } else if model::EXTENSIONS.contains(&ext.as_str()) {
            Some(Self::Model)
        } else {
            None
        }
    }
}

/// The asset name Unity gives a main object: the file name without its extension.
#[cfg(feature = "full")]
pub(crate) fn asset_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}
