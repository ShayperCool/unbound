//! `TextureImporter` orchestration, storage execution, and `AssetCache` integration.

use super::{
    BlockFormat, Crunched, GitLfsPointerError, ImportedTexture, MobileCompressionBypass,
    ProjectCompression, Storage, TEXTURE_MIPS_BLOB_KIND, TEXTURE_MIPS_BLOB_VERSION, TextureFormat,
    TextureSettings, TextureShape, TextureSourceHeader, TextureType, bcn, compress_bc7,
    compress_blocks, crunch, desktop_mobile_compression_bypass, encode_crunch, encode_lighting,
    force_exact_mobile_active, guid_only_cube_measured, ihv, import_texture, is_git_lfs_pointer,
    normalize_bypassed_mips, resize, rgbm, storage, stored_as_bytes, usage_mode,
};
use crate::Importer;
use anyhow::Result;
use std::path::Path;
use unbound_yaml::Value;

/// The texture importer. Its option is the build target whose platform overrides apply.
#[derive(Debug, Clone)]
pub struct TextureImporter {
    pub build_target: String,
    /// Also compress textures whose target format Unbound does not produce to BC7 for the GPU
    /// ([`ImportedTexture::bc7`]).
    pub compress: bool,
    /// The project works in gamma color space: HDR colour textures are stored gamma-encoded.
    pub gamma: bool,
    /// The build target encodes normal maps XYZ (its shaders define `UNITY_NO_DXT5nm`), not
    /// DXT5nm.
    pub normal_maps_xyz: bool,
    /// The project's settings for the target's compressed formats.
    pub project: ProjectCompression,
    /// How the build target stores lightmaps and HDR cubemaps.
    pub lighting: unbound_compat::LightingEncodings,
    /// The textures the project's SpeedTree 9 trees use, which import with the settings the
    /// trees give them.
    pub tree_textures: std::sync::Arc<crate::speedtree9_textures::TreeTextures>,
    /// Import as `OnPostprocessTexture` gets the texture: its pixels before any compression
    /// (stored RGB24 or RGBA32, matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/assetpostprocessors Plain.png and Sprite.png), the rest as imported.
    pub before_compression: bool,
    /// The release families where the oldest settings are measured: a `.meta` that names no
    /// importer imports with them ([`crate::new_meta::guid_only_section`]), and a section of no
    /// serialized version reads its importer's added default entry ([`TextureSettings::read_measured`]).
    pub oldest_settings_measured: bool,
    /// Optional explicit override for desktop mobile block compression bypass. `None` inherits
    /// [`desktop_mobile_compression_bypass`] (unless [`super::ForceExactMobileCompressionGuard`] is
    /// active on the current thread).
    pub mobile_compression_bypass: Option<MobileCompressionBypass>,
}

impl Default for TextureImporter {
    fn default() -> Self {
        Self {
            build_target: "Standalone".into(),
            compress: false,
            gamma: false,
            normal_maps_xyz: false,
            project: ProjectCompression::default(),
            lighting: unbound_compat::LightingEncodings::default(),
            tree_textures: Default::default(),
            before_compression: false,
            oldest_settings_measured: false,
            mobile_compression_bypass: None,
        }
    }
}

impl TextureImporter {
    /// The settings a `.meta` imports with for this importer's build target and project.
    /// `meta` with the oldest settings where it holds its GUID alone
    /// ([`crate::new_meta::with_guid_only_section`]) and the cube map they make has a measured
    /// layout for the image ([`guid_only_cube_measured`]), where that is measured; `None` otherwise.
    fn oldest(&self, source: &Path, bytes: &[u8], meta: &Value) -> Option<Value> {
        if !self.oldest_settings_measured {
            return None;
        }
        let oldest = crate::new_meta::with_guid_only_section(
            meta,
            crate::new_meta::NewImporter::Texture,
            "TextureImporter",
        )?;
        guid_only_cube_measured(source, bytes).then_some(oldest)
    }

    pub fn settings(&self, meta: &Value) -> TextureSettings {
        let mut settings =
            TextureSettings::read_measured(meta, &self.build_target, self.oldest_settings_measured);
        if self.before_compression {
            settings.uncompressed = true;
            settings.explicit_format = None;
            settings.compression = 0;
            settings.crunched = false;
        }
        // A linear project's sRGB ETC Crunch selection needs the alpha-capable ETC2 archive.
        if self.project.encoders.measured_import_encoders
            && self.build_target == "Android"
            && !self.gamma
            && settings.srgb_flag
            && settings.explicit_format == Some(64)
        {
            settings.explicit_format = Some(65);
            settings.format_alpha = Some(true);
        }
        // A Standalone RGB24 override of a normal map falls back to DXT5 in the measured
        // profile (texturecompression NormalsASTC6Q0); Default textures keep RGB24.
        if self.project.encoders.measured_import_encoders
            && self.build_target == "Standalone"
            && settings.texture_type == TextureType::NormalMap
            && settings.explicit_format == Some(3)
        {
            settings.explicit_format = Some(12);
            settings.uncompressed = false;
            settings.format_alpha = Some(true);
        }
        settings.single_channel_mip_srgb = self.project.encoders.measured_import_encoders
            && settings.shape == TextureShape::Texture2D
            && settings.texture_type == TextureType::SingleChannel
            && settings.single_channel_component == 1
            && settings.explicit_format.is_none()
            && settings.compression != 0
            && settings.srgb_flag;
        // Measured 2D HDR colour follows the project's colour space independently of the
        // authored sRGB flag. Other contexts retain their previous selection.
        settings.gamma_hdr =
            settings.resolve_gamma_hdr(self.gamma, self.project.encoders.measured_import_encoders);
        let astc_fallback = self.project.encoders.measured_astc_encoders
            && settings.shape == TextureShape::Texture2D
            && match settings.explicit_format {
                Some(format) => {
                    BlockFormat::from_unity_format(format as i32).is_some_and(BlockFormat::is_astc)
                }
                None => {
                    !settings.uncompressed
                        && self.project.is_android_astc_default(&self.build_target)
                }
            };
        let bc6h_fallback = self.project.encoders.measured_import_encoders
            && settings.shape == TextureShape::Texture2D
            && settings.texture_type == TextureType::Default
            && (settings.explicit_format == Some(24)
                || (self.build_target == "Standalone"
                    && settings.explicit_format.is_none()
                    && !settings.uncompressed));
        settings.compressed_fallback_alpha = if astc_fallback {
            Some(true)
        } else if bc6h_fallback {
            Some(false)
        } else {
            None
        };
        settings.rgbm_encoding = self.project.encoders.measured_import_encoders
            && !self.before_compression
            && self.build_target == "Android"
            && settings.shape == TextureShape::Texture2D
            && settings.texture_type == TextureType::Default
            && (settings.explicit_format == Some(65) || settings.explicit_format.is_none());
        settings.normal_maps_xyz = self.normal_maps_xyz;
        // A lightmap follows the target's lightmap encoding, any other HDR cubemap but a normal
        // map its HDR cubemap encoding (applied to float sources alone, import_texture). An
        // explicit format keeps half floats (unmeasured).
        settings.hdr_encoding = settings.resolve_hdr_encoding(self.lighting);
        settings
    }

    /// Effective mobile compression bypass policy for this importer invocation.
    pub fn effective_mobile_bypass(&self) -> MobileCompressionBypass {
        self.effective_mobile_bypass_with(desktop_mobile_compression_bypass())
    }

    pub(super) fn effective_mobile_bypass_with(
        &self,
        process_policy: MobileCompressionBypass,
    ) -> MobileCompressionBypass {
        if self.before_compression {
            return MobileCompressionBypass::NONE;
        }
        if let Some(explicit) = self.mobile_compression_bypass {
            return explicit;
        }
        if force_exact_mobile_active() {
            return MobileCompressionBypass::NONE;
        }
        process_policy
    }

    /// Stores an imported texture as the build target stores it: compressed to the target's
    /// format (its mips then hold the decoded blocks), or kept uncompressed.
    pub fn store(&self, texture: &mut ImportedTexture) -> Result<()> {
        self.store_with_hydrate(texture, true)
    }

    fn store_with_hydrate(&self, texture: &mut ImportedTexture, hydrate: bool) -> Result<()> {
        encode_lighting(texture);
        let selected = storage(texture, &self.build_target, &self.project, self.gamma);
        let bypass = self.effective_mobile_bypass();
        if texture.format == TextureFormat::Rgba32F
            && texture.settings.rgbm_encoding
            && matches!(
                selected,
                Storage::Uncompressed
                    | Storage::Crunched(crunch::CrunchFormat::Etc2Rgba8)
                    | Storage::Blocks(BlockFormat::Etc2Rgba8)
            )
        {
            for mip in &mut texture.mips {
                mip.data = rgbm::encode(&mip.data, !texture.settings.srgb_flag);
            }
            stored_as_bytes(texture, usage_mode::RGBM, true);
        }
        match selected {
            fallback @ (Storage::Uncompressed | Storage::UncompressedRgba) => {
                if fallback == Storage::UncompressedRgba {
                    // ASTC's non-power-of-two mip fallback retains RGBA32, including opaque
                    // sources (texturecompression NpotOpaqueNormal in the ASTC-default profile).
                    texture.settings.format_alpha = Some(true);
                    texture.import_settings_hash = texture.settings.hash();
                }
                texture.uncompressed = true;
                // An explicit compressed format without alpha that the size keeps uncompressed
                // stores RGB24: opaque texels (Unity 6000.0.71f1, tests/projects/
                // texturecompression NpotNoMips, ETC_RGB4 at 20x12 on Android in Gamma).
                if texture.opaque_fallback() {
                    for mip in &mut texture.mips {
                        for texel in mip.data.chunks_exact_mut(4) {
                            texel[3] = 255;
                        }
                    }
                    texture.has_alpha = false;
                }
            }
            Storage::Crunched(format) if bypass.should_skip_crunch(format) => {
                let block_format = format.blocks();
                normalize_bypassed_mips(texture, block_format);
                texture.deferred_crunch_format = Some(format);
                texture.deferred_block_format = Some(block_format);
                texture.stored_mip_count = texture.mip_count() as u32;
                texture.blocks = None;
                texture.crunched = None;
                texture.bc7 = None;
            }
            Storage::Crunched(format) => {
                let (archive, transcoded) = encode_crunch(texture, format)?;
                let defer_decode = !hydrate
                    && matches!(
                        texture.settings.shape,
                        TextureShape::Texture2D | TextureShape::Cube
                    )
                    && (transcoded.blocks.format.is_bc()
                        || transcoded.blocks.format.is_astc()
                        || (transcoded.blocks.format.is_etc()
                            && !transcoded.blocks.format.is_eac()
                            && transcoded.blocks.format != BlockFormat::Etc2Rgba1));
                if defer_decode {
                    texture.stored_mip_count = texture.mip_count() as u32;
                    texture.mips.clear();
                    texture.mips.shrink_to_fit();
                } else {
                    for (mip, bytes) in texture.mips.iter_mut().zip(&transcoded.blocks.mips) {
                        mip.data = bcn::decode_level(
                            transcoded.blocks.format,
                            bytes,
                            mip.width,
                            mip.height,
                        );
                    }
                }
                texture.blocks_top_down = false;
                texture.blocks = Some(transcoded.blocks);
                texture.crunched = Some(Crunched {
                    format,
                    data: serde_bytes::ByteBuf::from(archive),
                });
            }
            Storage::Blocks(format) if bypass.should_skip_blocks(format) => {
                normalize_bypassed_mips(texture, format);
                texture.deferred_block_format = Some(format);
                texture.stored_mip_count = texture.mip_count() as u32;
                texture.blocks = None;
                texture.bc7 = None;
            }
            Storage::Blocks(format) => {
                let needs_bc7 = format.is_etc()
                    && !format.is_eac()
                    && format != BlockFormat::Etc2Rgba1
                    && self.compress;
                let defer_decode = !hydrate
                    && !needs_bc7
                    && matches!(
                        texture.settings.shape,
                        TextureShape::Texture2D | TextureShape::Cube
                    )
                    && (format.is_bc()
                        || format.is_astc()
                        || (format.is_etc()
                            && !format.is_eac()
                            && format != BlockFormat::Etc2Rgba1));
                compress_blocks(texture, format, &self.project, !defer_decode);
                // ETC1/ETC2_RGB/ETC2_RGBA8 use the existing BC7 fallback. EAC uploads normalized
                // 16-bit channels; ETC2_RGBA1 uploads decoded RGBA8; ASTC retains blocks for
                // capable devices and decodes unsupported footprints without another lossy encoding.
                if needs_bc7 {
                    texture.bc7 = compress_bc7(texture);
                    if !hydrate && texture.can_decode_mips_from_blocks() {
                        texture.stored_mip_count = texture.mip_count() as u32;
                        texture.mips.clear();
                        texture.mips.shrink_to_fit();
                    }
                }
            }
            Storage::Unsupported(why) => {
                texture.approximation = Some(format!(
                    "{why} are not produced: such textures keep their pixels uncompressed (their \
                     format reads RGBA32 or RGB24)"
                ));
                let skip_mobile_bc7 =
                    bypass.any() && matches!(self.build_target.as_str(), "Android" | "iOS");
                if self.compress && !skip_mobile_bc7 {
                    texture.bc7 = compress_bc7(texture);
                }
            }
        }
        Ok(())
    }
}

impl Importer for TextureImporter {
    type Output = ImportedTexture;
    const KIND: &'static str = "textures";
    // 12: Texture2DArray and Texture3D shapes import their flipbook cells (were a 2D texture).
    // 13: single-cell arrays and volumes are no longer BC7-compressed.
    // 14: Cookie textures keep their alpha in every channel and are not sRGB.
    // 15: Lightmap and Shadowmask textures keep their input alpha under "Alpha Source: None".
    // 16: Single Channel textures are linear and, as one-channel imports, not BC7-compressed.
    // 17: a Single Channel texture of an explicit format keeps its sRGB setting.
    // 18: glossy-convolved cubemaps follow the Editor's specular convolution; byte faces stay
    //     gamma-encoded bytes.
    // 19: Standalone imports are block-compressed in the Editor's format (`blocks`); BC7 for the
    //     GPU only where the target's format is not produced.
    // 20: mipless textures of multiple-of-4 sizes are compressed; Cursor textures keep their
    //     pixels; the import records why it is not stored as the target stores it.
    // 21: Photoshop files are read by Unbound's own reader (16-bit channels round to bytes).
    // 22: Photoshop gray reads opaque, Remove Matte applies.
    // 23: Android imports are ETC1/ETC2-compressed in the Editor's formats (`blocks`).
    // 25: measured BC import encoders and per-platform compressor quality.
    // 26: the compression cache key also records the runtime encoder profile.
    // 27: Fast LDR ASTC storage, clamped edges and the normal-map RGB24 fallback.
    // 28: malformed ASTC mode budgets decode to the format's error colour.
    // 29: BC4/BC5 compare continuous ramp fits and preserve channel-fit rounding.
    // 30: compressed automatic Single Channel red mips retain their source colour-space filtering.
    // 36: release-scoped Crunch archives and transcoded blocks, runtime EAC and compressed GPU uploads.
    // 37: Polygon-mode sprites are always Tight and get their mesh's boundary as the default
    //     physics shape.
    // 38: runtime three-column block padding repeats the middle texel.
    // 39: Android HDR colour sources and their uncompressed fallbacks retain RGBM bytes.
    // 40: RGBM retains high/nonfinite radiance and the authored colour-flag transform.
    // 41: RGBM multiplier normalization preserves division rounding.
    // 42: gray and RGB TIFFs with extra samples read their first extra sample as alpha.
    // 43: TIFF tags stored once per sample (SampleFormat) are read (such files failed to import).
    // 44: float lightmaps and HDR cubemaps take the build target's double LDR or RGBM encoding;
    //     8-bit lightmap mips are filtered as stored.
    // 45: cubemaps are block-compressed as the build target stores them, faces top-down.
    // 46: BC6H imports' pixels are what their blocks decode to (floats).
    // 47: the maps of SpeedTree 9 trees import with the settings the trees give them.
    // 49: a SpeedTree 9 tree's normal map is also marked linear (its import settings' hash).
    // 50: cubemaps from images: faces the next power of two up, panoramas half the image's
    //     width, sphere maps and the corner square; AutoCubemap by measured aspect bands.
    // 51: a wrap key a serializedVersion 13 .meta lacks reads Repeat for the UI types too (was Clamp).
    // 52: a PNG's gamma (gAMA) applies unless ignorePngGamma.
    // 53: a .meta that names no importer imports with the oldest settings (a cube map).
    // 54: that .meta's image size is read for the format the decoder takes it as.
    // 55: the settings keep the importer's ignoreMipmapLimit.
    // 56: a normal map carries its usage mode (DXT5nm or plain).
    // 57: textureSettings without their own serialized version wrap by their wrapMode alone, and a
    //     wrap no settings hold reads Repeat in the oldest layout too (a sprite's was Clamp); an
    //     oldest section without a default entry is uncompressed.
    // 58: a DDS, KTX or ASTC source file keeps its own data (the IHVImageFormatImporter's).
    // 59: Android imports produce EAC_R, EAC_RG, ETC2_RGBA1 blocks and uncompressed Automatic 2D
    //     Default HDR RGBM bytes.
    // 60: BC1/BC3 blocks whose projected endpoints collapse to one RGB565 value encode the
    //     truncated block mean via the solid-colour table.
    // 61: 24-bit truecolor TGAs with nonzero attribute bits decode as opaque RGB.
    // 63: Android HDR RGBM uses ties-to-even byte rounding, BC6H byte reads decode through
    //     bcdec_rs, and invalid LDR ASTC blocks decode to opaque white.
    // 64: block-compressed texture cache entries carry a fast TextureSourceHeader and offload CPU
    //     mips into a lazy auxiliary blob.
    // 65: block-compressed texture entries reconstruct CPU mips on demand from stored GPU blocks
    //     instead of writing redundant `texture-mips` blobs; `blocks_top_down` records cube orientation.
    // 66: serializedVersion >= 4 TextureImporter metas without a DefaultTexturePlatform entry use
    //     Unity's default platform settings (Automatic, Compressed, 2048) rather than falling back
    //     to legacy top-level textureFormat/maxTextureSize/compressionQuality unless their *Set
    //     flag is nonzero.
    // 68: ImportedTexture carries optional deferred mobile block/Crunch format metadata for
    //     desktop rendering bypasses that skip CPU ASTC/ETC2 encode->decode round-trips.
    // 69: desktop mobile compression bypass also skips CPU BC7 encoding on unsupported mobile
    //     storage fallbacks (such as automatic NPOT ETC_RGB4).
    // 71: downscaled LatLong/SphereMap cubemaps project at natural face size before resizing to
    //     maxTextureSize so sub-texel HDR peaks (such as solar disks) are filtered instead of missed.
    // 72: clamp downscaled sprite texture_rect to imported texture bounds in f64 to avoid float32
    //     overshoot (e.g. 990 * (512f/990f) = 512.00003 > 512).
    // 73: downscaled sprite texture_pixels_per_unit uses min(scale_x, scale_y) matching Unity 6000.0
    //     so rounding a narrow odd axis at maxTextureSize does not skew sprite world dimensions.
    // 74: linear_to_gamma_channel sanitizes NaN HDR channels to 0.0 during Gamma-space HDR texture
    //     and reflection cubemap encoding.
    // 75: downscaled sprite texture_rect scales in float32 while clamping to imported bounds,
    //     matching Unity 6000.0.71f1 precision (tests/projects/spritemeta).
    // 76: preserve DirectionalLightmap alpha under AlphaSource::None and treat legacy ASTC_RGBA_*
    //     explicit formats (54..=59) as alpha-bearing so alpha preservation and dilation apply.
    // 77: deterministic horizontal-strip fast LDR ASTC compression (eliminates whole-image padding
    //     buffers and parallelizes across strips; uniform strips reuse one encoded block).
    // 78: guid-only image size reads PNG IHDR directly and retries full slices for >1 MiB headers,
    //     so guid-only PNGs/JPEGs with large metadata chunks resolve auto-cubemap layouts accurately.
    // 79: resolve Android TextureCompressionFormat.Unknown (m_Formats: 00000000) identically to
    //     ASTC (automatic ASTC_4x4/6x6/8x8 and NPOT-with-mips RGBA32 fallback), matching Unity 6000.0.
    // 80: normalize 32-bit truecolor TGA headers with partial alpha attribute bits (1..=7) to 8.
    const VERSION: u32 = 80;

    fn cache_header(&self, output: &ImportedTexture) -> Option<Vec<u8>> {
        postcard::to_allocvec(&TextureSourceHeader::from_texture(output)).ok()
    }

    fn encode_for_cache(
        &self,
        output: &mut ImportedTexture,
        cache: &crate::AssetCache,
        keep_in_memory: bool,
    ) -> Result<Vec<u8>> {
        if output.can_decode_mips_from_blocks() {
            output.stored_mip_count = output.mip_count() as u32;
            output.mips_blob = None;
            let saved = if keep_in_memory {
                std::mem::take(&mut output.mips)
            } else {
                output.mips.clear();
                output.mips.shrink_to_fit();
                Vec::new()
            };
            let encoded = postcard::to_allocvec(output);
            if keep_in_memory {
                output.mips = saved;
            }
            return Ok(encoded?);
        }
        if !output.mips.is_empty() && output.can_offload_mips() {
            let key = cache.put_blob(
                TEXTURE_MIPS_BLOB_KIND,
                TEXTURE_MIPS_BLOB_VERSION,
                &output.mips,
            )?;
            output.stored_mip_count = output.mip_count() as u32;
            output.mips_blob = Some(key);
            let saved = if keep_in_memory {
                std::mem::take(&mut output.mips)
            } else {
                output.mips.clear();
                output.mips.shrink_to_fit();
                Vec::new()
            };
            let encoded = postcard::to_allocvec(output);
            if keep_in_memory {
                output.mips = saved;
            }
            return Ok(encoded?);
        }
        Ok(postcard::to_allocvec(output)?)
    }

    fn hydrate(&self, output: &mut ImportedTexture, cache: &crate::AssetCache) -> Result<()> {
        output.ensure_mips(cache)
    }

    fn is_cache_valid_in(&self, output: &ImportedTexture, cache: &crate::AssetCache) -> bool {
        output
            .mips_blob
            .as_deref()
            .is_none_or(|key| cache.has_blob(TEXTURE_MIPS_BLOB_KIND, key))
    }

    fn import(&self, source: &Path, bytes: &[u8], meta: &Value) -> Result<ImportedTexture> {
        self.import_with_hydrate(source, bytes, meta, true)
    }

    fn import_with_hydrate(
        &self,
        source: &Path,
        bytes: &[u8],
        meta: &Value,
        hydrate: bool,
    ) -> Result<ImportedTexture> {
        if is_git_lfs_pointer(bytes) {
            return Err(GitLfsPointerError.into());
        }
        // A DDS, KTX or ASTC file keeps its own data (the IHVImageFormatImporter's).
        if ihv::is_source(source) {
            return ihv::import(source, bytes, meta);
        }
        // A GUID-only .meta reads its oldest settings before the trees' settings apply.
        let oldest = self.oldest(source, bytes, meta);
        let meta = oldest.as_ref().unwrap_or(meta);
        let tree_meta = self.tree_textures.apply(source, meta);
        let meta = tree_meta.as_ref().unwrap_or(meta);
        let settings = self.settings(meta);
        let mut texture = import_texture(source, bytes, meta, settings)?;
        self.store_with_hydrate(&mut texture, hydrate)?;
        Ok(texture)
    }

    /// The trees that use the texture: their maps decide some of its settings.
    fn dependencies(&self, source: &Path) -> Result<Vec<std::path::PathBuf>> {
        Ok(self.tree_textures.trees(source).to_vec())
    }

    fn options_key(&self) -> String {
        // Resized textures depend on the Editor's job worker count, which follows the machine.
        format!(
            "{}{}{}{}{}{}{}+workers{}+{}+{:?}",
            self.build_target,
            if self.oldest_settings_measured {
                "+guid-only-section"
            } else {
                ""
            },
            if self.before_compression {
                "+before-compression"
            } else {
                ""
            },
            if self.compress { "+bc7" } else { "" },
            if self.gamma { "+gamma" } else { "" },
            if self.normal_maps_xyz { "+xyz" } else { "" },
            self.effective_mobile_bypass().key_suffix(),
            resize::job_workers(),
            self.project.key(&self.build_target),
            self.lighting
        )
    }
}
