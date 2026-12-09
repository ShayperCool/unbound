//! Structured YAML emitters for default `.meta` importer sections (Unity 6000.0.71f1).
//!
//! Each emitter builds the importer's default settings from typed Rust structs and serializes them
//! in the exact key order, formatting, and LF line endings written by the Editor
//! (`tests/projects/projectwrites`).
use std::fmt::{Display, Write};
use std::sync::OnceLock;

/// Minimal writer for Unity's 2-space indented YAML `.meta` format.
struct YamlWriter {
    buf: String,
    indent: usize,
}

impl YamlWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            buf: String::with_capacity(cap),
            indent: 0,
        }
    }

    fn push_indent(&mut self) {
        for _ in 0..self.indent {
            self.buf.push_str("  ");
        }
    }

    fn section(&mut self, name: &str, f: impl FnOnce(&mut Self)) {
        self.push_indent();
        let _ = writeln!(self.buf, "{name}:");
        self.indent += 1;
        f(self);
        self.indent -= 1;
    }

    fn kv(&mut self, key: &str, value: impl Display) {
        self.push_indent();
        let _ = writeln!(self.buf, "{key}: {value}");
    }

    fn flag(&mut self, key: &str, value: bool) {
        self.kv(key, u8::from(value));
    }

    fn empty(&mut self, key: &str) {
        self.push_indent();
        let _ = writeln!(self.buf, "{key}: ");
    }

    fn empty_seq(&mut self, key: &str) {
        self.kv(key, "[]");
    }

    fn empty_map(&mut self, key: &str) {
        self.kv(key, "{}");
    }

    fn instance_id_zero(&mut self, key: &str) {
        self.kv(key, "{instanceID: 0}");
    }

    fn vec2(&mut self, key: &str, x: f32, y: f32) {
        self.push_indent();
        let _ = writeln!(self.buf, "{key}: {{x: {x}, y: {y}}}");
    }

    fn vec4(&mut self, key: &str, x: f32, y: f32, z: f32, w: f32) {
        self.push_indent();
        let _ = writeln!(self.buf, "{key}: {{x: {x}, y: {y}, z: {z}, w: {w}}}");
    }

    /// Writes a block sequence item whose first key shares the `- ` prefix line.
    fn seq_map_item(
        &mut self,
        first_key: &str,
        first_val: impl Display,
        f: impl FnOnce(&mut Self),
    ) {
        self.push_indent();
        let _ = writeln!(self.buf, "- {first_key}: {first_val}");
        self.indent += 1;
        f(self);
        self.indent -= 1;
    }

    fn seq_scalar(&mut self, value: impl Display) {
        self.push_indent();
        let _ = writeln!(self.buf, "- {value}");
    }

    /// Standard trailing keys shared by Unity importer `.meta` sections.
    fn trailer(&mut self) {
        self.empty("userData");
        self.empty("assetBundleName");
        self.empty("assetBundleVariant");
    }

    fn finish(self) -> String {
        self.buf
    }
}

/// Shared `textureSettings` block (`GLTextureSettings`, serializedVersion 2) used by both
/// `TextureImporter` and `IHVImageFormatImporter`.
#[derive(Debug, Clone, Copy)]
struct TextureSettingsDefaults {
    serialized_version: u32,
    filter_mode: i32,
    aniso: i32,
    mip_bias: f32,
    wrap_u: i32,
    wrap_v: i32,
    wrap_w: i32,
}

impl Default for TextureSettingsDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 2,
            filter_mode: 1,
            aniso: 1,
            mip_bias: 0.0,
            wrap_u: 0,
            wrap_v: 0,
            wrap_w: 0,
        }
    }
}

impl TextureSettingsDefaults {
    fn write(&self, w: &mut YamlWriter) {
        w.section("textureSettings", |w| {
            w.kv("serializedVersion", self.serialized_version);
            w.kv("filterMode", self.filter_mode);
            w.kv("aniso", self.aniso);
            w.kv("mipBias", self.mip_bias);
            w.kv("wrapU", self.wrap_u);
            w.kv("wrapV", self.wrap_v);
            w.kv("wrapW", self.wrap_w);
        });
    }
}

/// Default `AudioImporterSampleSettings` block.
#[derive(Debug, Clone, Copy)]
struct AudioSampleSettingsDefaults {
    serialized_version: u32,
    load_type: i32,
    sample_rate_setting: i32,
    sample_rate_override: u32,
    compression_format: i32,
    quality: f32,
    conversion_mode: i32,
    preload_audio_data: bool,
}

impl Default for AudioSampleSettingsDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 2,
            load_type: 0,
            sample_rate_setting: 0,
            sample_rate_override: 44100,
            compression_format: 1,
            quality: 1.0,
            conversion_mode: 0,
            preload_audio_data: false,
        }
    }
}

/// Default `AudioImporter` section.
#[derive(Debug, Clone, Copy)]
struct AudioImporterDefaults {
    serialized_version: u32,
    default_settings: AudioSampleSettingsDefaults,
    force_to_mono: bool,
    normalize: bool,
    load_in_background: bool,
    ambisonic: bool,
    spatial_3d: bool,
}

impl Default for AudioImporterDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 8,
            default_settings: AudioSampleSettingsDefaults::default(),
            force_to_mono: false,
            normalize: true,
            load_in_background: false,
            ambisonic: false,
            spatial_3d: true,
        }
    }
}

pub(crate) fn audio_importer_section() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let d = AudioImporterDefaults::default();
        let s = d.default_settings;
        let mut w = YamlWriter::with_capacity(512);
        w.section("AudioImporter", |w| {
            w.empty_map("externalObjects");
            w.kv("serializedVersion", d.serialized_version);
            w.section("defaultSettings", |w| {
                w.kv("serializedVersion", s.serialized_version);
                w.kv("loadType", s.load_type);
                w.kv("sampleRateSetting", s.sample_rate_setting);
                w.kv("sampleRateOverride", s.sample_rate_override);
                w.kv("compressionFormat", s.compression_format);
                w.kv("quality", s.quality);
                w.kv("conversionMode", s.conversion_mode);
                w.flag("preloadAudioData", s.preload_audio_data);
            });
            w.empty_map("platformSettingOverrides");
            w.flag("forceToMono", d.force_to_mono);
            w.flag("normalize", d.normalize);
            w.flag("loadInBackground", d.load_in_background);
            w.flag("ambisonic", d.ambisonic);
            w.flag("3D", d.spatial_3d);
            w.trailer();
        });
        w.finish()
    })
}

/// Default `TrueTypeFontImporter` section.
#[derive(Debug, Clone, Copy)]
struct FontImporterDefaults {
    serialized_version: u32,
    font_size: i32,
    force_texture_case: i32,
    character_spacing: i32,
    character_padding: i32,
    include_font_data: bool,
    font_rendering_mode: i32,
    ascent_calculation_mode: i32,
    use_legacy_bounds_calculation: bool,
    should_round_advance_value: bool,
}

impl Default for FontImporterDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 4,
            font_size: 16,
            force_texture_case: -2,
            character_spacing: 0,
            character_padding: 1,
            include_font_data: true,
            font_rendering_mode: 0,
            ascent_calculation_mode: 1,
            use_legacy_bounds_calculation: false,
            should_round_advance_value: true,
        }
    }
}

pub(crate) fn font_importer_section(family: Option<&str>) -> String {
    let d = FontImporterDefaults::default();
    let mut w = YamlWriter::with_capacity(512);
    w.section("TrueTypeFontImporter", |w| {
        w.empty_map("externalObjects");
        w.kv("serializedVersion", d.serialized_version);
        w.kv("fontSize", d.font_size);
        w.kv("forceTextureCase", d.force_texture_case);
        w.kv("characterSpacing", d.character_spacing);
        w.kv("characterPadding", d.character_padding);
        w.flag("includeFontData", d.include_font_data);
        match family {
            Some(name) => {
                w.push_indent();
                let _ = writeln!(w.buf, "fontNames:");
                w.seq_scalar(name);
            }
            None => w.empty_seq("fontNames"),
        }
        w.empty_seq("fallbackFontReferences");
        w.empty("customCharacters");
        w.kv("fontRenderingMode", d.font_rendering_mode);
        w.kv("ascentCalculationMode", d.ascent_calculation_mode);
        w.flag(
            "useLegacyBoundsCalculation",
            d.use_legacy_bounds_calculation,
        );
        w.flag("shouldRoundAdvanceValue", d.should_round_advance_value);
        w.trailer();
    });
    w.finish()
}

/// Default `IHVImageFormatImporter` section.
#[derive(Debug, Clone, Copy)]
struct IhvImageImporterDefaults {
    texture_settings: TextureSettingsDefaults,
    is_readable: bool,
    srgb_texture: bool,
    streaming_mipmaps: bool,
    streaming_mipmaps_priority: i32,
    ignore_mipmap_limit: bool,
}

impl Default for IhvImageImporterDefaults {
    fn default() -> Self {
        Self {
            texture_settings: TextureSettingsDefaults::default(),
            is_readable: false,
            srgb_texture: true,
            streaming_mipmaps: false,
            streaming_mipmaps_priority: 0,
            ignore_mipmap_limit: false,
        }
    }
}

pub(crate) fn ihv_image_importer_section() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let d = IhvImageImporterDefaults::default();
        let mut w = YamlWriter::with_capacity(400);
        w.section("IHVImageFormatImporter", |w| {
            w.empty_map("externalObjects");
            d.texture_settings.write(w);
            w.flag("isReadable", d.is_readable);
            w.flag("sRGBTexture", d.srgb_texture);
            w.flag("streamingMipmaps", d.streaming_mipmaps);
            w.kv("streamingMipmapsPriority", d.streaming_mipmaps_priority);
            w.flag("ignoreMipmapLimit", d.ignore_mipmap_limit);
            w.empty("mipmapLimitGroupName");
            w.trailer();
        });
        w.finish()
    })
}

/// Default `SpriteAtlasImporter` texture settings.
#[derive(Debug, Clone, Copy)]
struct SpriteAtlasTextureSettingsDefaults {
    serialized_version: u32,
    aniso_level: i32,
    compression_quality: i32,
    max_texture_size: i32,
    texture_compression: i32,
    filter_mode: i32,
    generate_mip_maps: bool,
    readable: bool,
    crunched_compression: bool,
    srgb: bool,
}

impl Default for SpriteAtlasTextureSettingsDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 2,
            aniso_level: 1,
            compression_quality: 50,
            max_texture_size: 2048,
            texture_compression: 0,
            filter_mode: 1,
            generate_mip_maps: false,
            readable: false,
            crunched_compression: false,
            srgb: true,
        }
    }
}

/// Default `SpriteAtlasImporter` packing settings.
#[derive(Debug, Clone, Copy)]
struct SpriteAtlasPackingSettingsDefaults {
    serialized_version: u32,
    padding: i32,
    block_offset: i32,
    allow_alpha_splitting: bool,
    enable_rotation: bool,
    enable_tight_packing: bool,
    enable_alpha_dilation: bool,
}

impl Default for SpriteAtlasPackingSettingsDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 2,
            padding: 4,
            block_offset: 1,
            allow_alpha_splitting: false,
            enable_rotation: true,
            enable_tight_packing: true,
            enable_alpha_dilation: false,
        }
    }
}

/// Default `SpriteAtlasImporter` section.
#[derive(Debug, Clone, Copy)]
struct SpriteAtlasImporterDefaults {
    texture_settings: SpriteAtlasTextureSettingsDefaults,
    packing_settings: SpriteAtlasPackingSettingsDefaults,
    variant_multiplier: f32,
    bind_as_default: bool,
}

impl Default for SpriteAtlasImporterDefaults {
    fn default() -> Self {
        Self {
            texture_settings: SpriteAtlasTextureSettingsDefaults::default(),
            packing_settings: SpriteAtlasPackingSettingsDefaults::default(),
            variant_multiplier: 1.0,
            bind_as_default: true,
        }
    }
}

pub(crate) fn sprite_atlas_importer_section() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let d = SpriteAtlasImporterDefaults::default();
        let t = d.texture_settings;
        let p = d.packing_settings;
        let mut w = YamlWriter::with_capacity(640);
        w.section("SpriteAtlasImporter", |w| {
            w.empty_map("externalObjects");
            w.section("textureSettings", |w| {
                w.kv("serializedVersion", t.serialized_version);
                w.kv("anisoLevel", t.aniso_level);
                w.kv("compressionQuality", t.compression_quality);
                w.kv("maxTextureSize", t.max_texture_size);
                w.kv("textureCompression", t.texture_compression);
                w.kv("filterMode", t.filter_mode);
                w.flag("generateMipMaps", t.generate_mip_maps);
                w.flag("readable", t.readable);
                w.flag("crunchedCompression", t.crunched_compression);
                w.flag("sRGB", t.srgb);
            });
            w.empty_seq("platformSettings");
            w.section("packingSettings", |w| {
                w.kv("serializedVersion", p.serialized_version);
                w.kv("padding", p.padding);
                w.kv("blockOffset", p.block_offset);
                w.flag("allowAlphaSplitting", p.allow_alpha_splitting);
                w.flag("enableRotation", p.enable_rotation);
                w.flag("enableTightPacking", p.enable_tight_packing);
                w.flag("enableAlphaDilation", p.enable_alpha_dilation);
            });
            w.empty_map("secondaryTextureSettings");
            w.kv("variantMultiplier", d.variant_multiplier);
            w.flag("bindAsDefault", d.bind_as_default);
            w.trailer();
        });
        w.finish()
    })
}

/// Default per-platform entry of `TextureImporter.platformSettings`.
#[derive(Debug, Clone, Copy)]
struct TexturePlatformDefaults {
    serialized_version: u32,
    max_texture_size: i32,
    resize_algorithm: i32,
    texture_format: i32,
    texture_compression: i32,
    compression_quality: i32,
    crunched_compression: bool,
    allows_alpha_splitting: bool,
    overridden: bool,
    ignore_platform_support: bool,
    android_etc2_fallback_override: i32,
    force_max_compression_quality_bc6h_bc7: bool,
}

impl Default for TexturePlatformDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 4,
            max_texture_size: 2048,
            resize_algorithm: 0,
            texture_format: -1,
            texture_compression: 1,
            compression_quality: 50,
            crunched_compression: false,
            allows_alpha_splitting: false,
            overridden: false,
            ignore_platform_support: false,
            android_etc2_fallback_override: 0,
            force_max_compression_quality_bc6h_bc7: false,
        }
    }
}

impl TexturePlatformDefaults {
    fn write(&self, w: &mut YamlWriter, platform: &str) {
        w.seq_map_item("serializedVersion", self.serialized_version, |w| {
            w.kv("buildTarget", platform);
            w.kv("maxTextureSize", self.max_texture_size);
            w.kv("resizeAlgorithm", self.resize_algorithm);
            w.kv("textureFormat", self.texture_format);
            w.kv("textureCompression", self.texture_compression);
            w.kv("compressionQuality", self.compression_quality);
            w.flag("crunchedCompression", self.crunched_compression);
            w.flag("allowsAlphaSplitting", self.allows_alpha_splitting);
            w.flag("overridden", self.overridden);
            w.flag("ignorePlatformSupport", self.ignore_platform_support);
            w.kv(
                "androidETC2FallbackOverride",
                self.android_etc2_fallback_override,
            );
            w.flag(
                "forceMaximumCompressionQuality_BC6H_BC7",
                self.force_max_compression_quality_bc6h_bc7,
            );
        });
    }
}

pub(crate) fn texture_platform_entry(name: &str) -> String {
    let mut w = YamlWriter::with_capacity(400);
    w.indent = 1;
    TexturePlatformDefaults::default().write(&mut w, name);
    w.finish()
}

/// Default `TextureImporter.mipmaps` block.
#[derive(Debug, Clone, Copy)]
struct TextureMipmapsDefaults {
    mip_map_mode: i32,
    enable_mip_map: bool,
    srgb_texture: bool,
    linear_texture: bool,
    fade_out: bool,
    border_mip_map: bool,
    mip_maps_preserve_coverage: bool,
    alpha_test_reference_value: f32,
    mip_map_fade_distance_start: i32,
    mip_map_fade_distance_end: i32,
}

impl Default for TextureMipmapsDefaults {
    fn default() -> Self {
        Self {
            mip_map_mode: 0,
            enable_mip_map: true,
            srgb_texture: true,
            linear_texture: false,
            fade_out: false,
            border_mip_map: false,
            mip_maps_preserve_coverage: false,
            alpha_test_reference_value: 0.5,
            mip_map_fade_distance_start: 1,
            mip_map_fade_distance_end: 3,
        }
    }
}

/// Default `TextureImporter.bumpmap` block.
#[derive(Debug, Clone, Copy)]
struct TextureBumpmapDefaults {
    convert_to_normal_map: bool,
    external_normal_map: bool,
    height_scale: f32,
    normal_map_filter: i32,
    flip_green_channel: bool,
}

impl Default for TextureBumpmapDefaults {
    fn default() -> Self {
        Self {
            convert_to_normal_map: false,
            external_normal_map: false,
            height_scale: 0.25,
            normal_map_filter: 0,
            flip_green_channel: false,
        }
    }
}

/// Default `TextureImporter` section.
#[derive(Debug, Clone, Copy)]
struct TextureImporterDefaults {
    serialized_version: u32,
    mipmaps: TextureMipmapsDefaults,
    bumpmap: TextureBumpmapDefaults,
    is_readable: bool,
    streaming_mipmaps: bool,
    streaming_mipmaps_priority: i32,
    vt_only: bool,
    ignore_mipmap_limit: bool,
    gray_scale_to_alpha: bool,
    generate_cubemap: i32,
    cubemap_convolution: i32,
    seamless_cubemap: bool,
    texture_format: i32,
    max_texture_size: i32,
    texture_settings: TextureSettingsDefaults,
    npot_scale: i32,
    lightmap: bool,
    compression_quality: i32,
    sprite_mode: i32,
    sprite_extrude: u32,
    sprite_mesh_type: i32,
    alignment: i32,
    sprite_pivot: (f32, f32),
    sprite_pixels_to_units: f32,
    sprite_border: (f32, f32, f32, f32),
    sprite_generate_fallback_physics_shape: bool,
    alpha_usage: i32,
    alpha_is_transparency: bool,
    sprite_tessellation_detail: f32,
    texture_type: i32,
    texture_shape: i32,
    single_channel_component: i32,
    flipbook_rows: i32,
    flipbook_columns: i32,
    max_texture_size_set: bool,
    compression_quality_set: bool,
    texture_format_set: bool,
    ignore_png_gamma: bool,
    apply_gamma_decoding: bool,
    /// Packed RGBA identity swizzle (`0x03020100` = R=0, G=1, B=2, A=3).
    swizzle: u32,
    cookie_light_type: i32,
    sprite_sheet_version: u32,
    psd_remove_matte: bool,
}

impl Default for TextureImporterDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 13,
            mipmaps: TextureMipmapsDefaults::default(),
            bumpmap: TextureBumpmapDefaults::default(),
            is_readable: false,
            streaming_mipmaps: false,
            streaming_mipmaps_priority: 0,
            vt_only: false,
            ignore_mipmap_limit: false,
            gray_scale_to_alpha: false,
            generate_cubemap: 6,
            cubemap_convolution: 0,
            seamless_cubemap: false,
            texture_format: 1,
            max_texture_size: 2048,
            texture_settings: TextureSettingsDefaults::default(),
            npot_scale: 1,
            lightmap: false,
            compression_quality: 50,
            sprite_mode: 0,
            sprite_extrude: 1,
            sprite_mesh_type: 1,
            alignment: 0,
            sprite_pivot: (0.5, 0.5),
            sprite_pixels_to_units: 100.0,
            sprite_border: (0.0, 0.0, 0.0, 0.0),
            sprite_generate_fallback_physics_shape: true,
            alpha_usage: 1,
            alpha_is_transparency: false,
            sprite_tessellation_detail: -1.0,
            texture_type: 0,
            texture_shape: 1,
            single_channel_component: 0,
            flipbook_rows: 1,
            flipbook_columns: 1,
            max_texture_size_set: false,
            compression_quality_set: false,
            texture_format_set: false,
            ignore_png_gamma: false,
            apply_gamma_decoding: false,
            swizzle: 0x0302_0100,
            cookie_light_type: 0,
            sprite_sheet_version: 2,
            psd_remove_matte: false,
        }
    }
}

pub(crate) fn texture_importer_section<'a>(platforms: impl IntoIterator<Item = &'a str>) -> String {
    let d = TextureImporterDefaults::default();
    let m = d.mipmaps;
    let b = d.bumpmap;
    let plat_defaults = TexturePlatformDefaults::default();
    let mut w = YamlWriter::with_capacity(2800);
    w.section("TextureImporter", |w| {
        w.empty_seq("internalIDToNameTable");
        w.empty_map("externalObjects");
        w.kv("serializedVersion", d.serialized_version);
        w.section("mipmaps", |w| {
            w.kv("mipMapMode", m.mip_map_mode);
            w.flag("enableMipMap", m.enable_mip_map);
            w.flag("sRGBTexture", m.srgb_texture);
            w.flag("linearTexture", m.linear_texture);
            w.flag("fadeOut", m.fade_out);
            w.flag("borderMipMap", m.border_mip_map);
            w.flag("mipMapsPreserveCoverage", m.mip_maps_preserve_coverage);
            w.kv("alphaTestReferenceValue", m.alpha_test_reference_value);
            w.kv("mipMapFadeDistanceStart", m.mip_map_fade_distance_start);
            w.kv("mipMapFadeDistanceEnd", m.mip_map_fade_distance_end);
        });
        w.section("bumpmap", |w| {
            w.flag("convertToNormalMap", b.convert_to_normal_map);
            w.flag("externalNormalMap", b.external_normal_map);
            w.kv("heightScale", b.height_scale);
            w.kv("normalMapFilter", b.normal_map_filter);
            w.flag("flipGreenChannel", b.flip_green_channel);
        });
        w.flag("isReadable", d.is_readable);
        w.flag("streamingMipmaps", d.streaming_mipmaps);
        w.kv("streamingMipmapsPriority", d.streaming_mipmaps_priority);
        w.flag("vTOnly", d.vt_only);
        w.flag("ignoreMipmapLimit", d.ignore_mipmap_limit);
        w.flag("grayScaleToAlpha", d.gray_scale_to_alpha);
        w.kv("generateCubemap", d.generate_cubemap);
        w.kv("cubemapConvolution", d.cubemap_convolution);
        w.flag("seamlessCubemap", d.seamless_cubemap);
        w.kv("textureFormat", d.texture_format);
        w.kv("maxTextureSize", d.max_texture_size);
        d.texture_settings.write(w);
        w.kv("nPOTScale", d.npot_scale);
        w.flag("lightmap", d.lightmap);
        w.kv("compressionQuality", d.compression_quality);
        w.kv("spriteMode", d.sprite_mode);
        w.kv("spriteExtrude", d.sprite_extrude);
        w.kv("spriteMeshType", d.sprite_mesh_type);
        w.kv("alignment", d.alignment);
        w.vec2("spritePivot", d.sprite_pivot.0, d.sprite_pivot.1);
        w.kv("spritePixelsToUnits", d.sprite_pixels_to_units);
        w.vec4(
            "spriteBorder",
            d.sprite_border.0,
            d.sprite_border.1,
            d.sprite_border.2,
            d.sprite_border.3,
        );
        w.flag(
            "spriteGenerateFallbackPhysicsShape",
            d.sprite_generate_fallback_physics_shape,
        );
        w.kv("alphaUsage", d.alpha_usage);
        w.flag("alphaIsTransparency", d.alpha_is_transparency);
        w.kv("spriteTessellationDetail", d.sprite_tessellation_detail);
        w.kv("textureType", d.texture_type);
        w.kv("textureShape", d.texture_shape);
        w.kv("singleChannelComponent", d.single_channel_component);
        w.kv("flipbookRows", d.flipbook_rows);
        w.kv("flipbookColumns", d.flipbook_columns);
        w.flag("maxTextureSizeSet", d.max_texture_size_set);
        w.flag("compressionQualitySet", d.compression_quality_set);
        w.flag("textureFormatSet", d.texture_format_set);
        w.flag("ignorePngGamma", d.ignore_png_gamma);
        w.flag("applyGammaDecoding", d.apply_gamma_decoding);
        w.kv("swizzle", d.swizzle);
        w.kv("cookieLightType", d.cookie_light_type);
        w.push_indent();
        let _ = writeln!(w.buf, "platformSettings:");
        for name in platforms {
            plat_defaults.write(w, name);
        }
        w.section("spriteSheet", |w| {
            w.kv("serializedVersion", d.sprite_sheet_version);
            w.empty_seq("sprites");
            w.empty_seq("outline");
            w.empty("customData");
            w.empty_seq("physicsShape");
            w.empty_seq("bones");
            w.empty("spriteID");
            w.kv("internalID", 0);
            w.empty_seq("vertices");
            w.empty("indices");
            w.empty_seq("edges");
            w.empty_seq("weights");
            w.empty_seq("secondaryTextures");
            w.section("spriteCustomMetadata", |w| {
                w.empty_seq("entries");
            });
            w.empty_map("nameFileIdTable");
        });
        w.empty("mipmapLimitGroupName");
        w.flag("pSDRemoveMatte", d.psd_remove_matte);
        w.trailer();
    });
    w.finish()
}

/// Default `ModelImporter.materials` block.
#[derive(Debug, Clone, Copy)]
struct ModelMaterialsDefaults {
    material_import_mode: i32,
    material_name: i32,
    material_search: i32,
    material_location: i32,
}

impl Default for ModelMaterialsDefaults {
    fn default() -> Self {
        Self {
            material_import_mode: 2,
            material_name: 0,
            material_search: 1,
            material_location: 1,
        }
    }
}

/// Default `ModelImporter.animations` block.
#[derive(Debug, Clone, Copy)]
struct ModelAnimationsDefaults {
    legacy_generate_animations: i32,
    bake_simulation: bool,
    resample_curves: bool,
    optimize_game_objects: bool,
    remove_constant_scale_curves: bool,
    animation_do_retargeting_warnings: bool,
    import_animated_custom_properties: bool,
    import_constraints: bool,
    animation_compression: i32,
    animation_rotation_error: f32,
    animation_position_error: f32,
    animation_scale_error: f32,
    animation_wrap_mode: i32,
    is_readable: bool,
}

impl Default for ModelAnimationsDefaults {
    fn default() -> Self {
        Self {
            legacy_generate_animations: 4,
            bake_simulation: false,
            resample_curves: true,
            optimize_game_objects: false,
            remove_constant_scale_curves: false,
            animation_do_retargeting_warnings: false,
            import_animated_custom_properties: false,
            import_constraints: false,
            animation_compression: 1,
            animation_rotation_error: 0.5,
            animation_position_error: 0.5,
            animation_scale_error: 0.5,
            animation_wrap_mode: 0,
            is_readable: false,
        }
    }
}

/// Default `ModelImporter.meshes` block.
#[derive(Debug, Clone, Copy)]
struct ModelMeshesDefaults {
    global_scale: f32,
    mesh_compression: i32,
    add_colliders: bool,
    use_srgb_material_color: bool,
    sort_hierarchy_by_name: bool,
    import_physical_cameras: bool,
    import_visibility: bool,
    import_blend_shapes: bool,
    import_cameras: bool,
    import_lights: bool,
    node_name_collision_strategy: i32,
    file_ids_generation: i32,
    swap_uv_channels: bool,
    generate_secondary_uv: bool,
    use_file_units: bool,
    keep_quads: bool,
    weld_vertices: bool,
    bake_axis_conversion: bool,
    preserve_hierarchy: bool,
    skin_weights_mode: i32,
    max_bones_per_vertex: i32,
    min_bone_weight: f32,
    optimize_bones: bool,
    mesh_optimization_flags: i32,
    index_format: i32,
    secondary_uv_angle_distortion: f32,
    secondary_uv_area_distortion: f32,
    secondary_uv_hard_angle: f32,
    secondary_uv_margin_method: i32,
    secondary_uv_min_lightmap_resolution: f32,
    secondary_uv_min_object_scale: f32,
    secondary_uv_pack_margin: f32,
    use_file_scale: bool,
    strict_vertex_data_checks: bool,
}

impl Default for ModelMeshesDefaults {
    fn default() -> Self {
        Self {
            global_scale: 1.0,
            mesh_compression: 0,
            add_colliders: false,
            use_srgb_material_color: true,
            sort_hierarchy_by_name: true,
            import_physical_cameras: true,
            import_visibility: true,
            import_blend_shapes: true,
            import_cameras: true,
            import_lights: true,
            node_name_collision_strategy: 1,
            file_ids_generation: 2,
            swap_uv_channels: false,
            generate_secondary_uv: false,
            use_file_units: true,
            keep_quads: false,
            weld_vertices: true,
            bake_axis_conversion: false,
            preserve_hierarchy: false,
            skin_weights_mode: 0,
            max_bones_per_vertex: 4,
            min_bone_weight: 0.001,
            optimize_bones: true,
            mesh_optimization_flags: -1,
            index_format: 0,
            secondary_uv_angle_distortion: 8.0,
            secondary_uv_area_distortion: 15.000001,
            secondary_uv_hard_angle: 88.0,
            secondary_uv_margin_method: 1,
            secondary_uv_min_lightmap_resolution: 40.0,
            secondary_uv_min_object_scale: 1.0,
            secondary_uv_pack_margin: 4.0,
            use_file_scale: true,
            strict_vertex_data_checks: false,
        }
    }
}

/// Default `ModelImporter.tangentSpace` block.
#[derive(Debug, Clone, Copy)]
struct ModelTangentSpaceDefaults {
    normal_smooth_angle: f32,
    normal_import_mode: i32,
    tangent_import_mode: i32,
    normal_calculation_mode: i32,
    legacy_compute_normals_blend_shapes: bool,
    blend_shape_normal_import_mode: i32,
    normal_smoothing_source: i32,
}

impl Default for ModelTangentSpaceDefaults {
    fn default() -> Self {
        Self {
            normal_smooth_angle: 60.0,
            normal_import_mode: 0,
            tangent_import_mode: 3,
            normal_calculation_mode: 4,
            legacy_compute_normals_blend_shapes: false,
            blend_shape_normal_import_mode: 1,
            normal_smoothing_source: 0,
        }
    }
}

/// Default `ModelImporter.humanDescription` block.
#[derive(Debug, Clone, Copy)]
struct HumanDescriptionDefaults {
    serialized_version: u32,
    arm_twist: f32,
    fore_arm_twist: f32,
    upper_leg_twist: f32,
    leg_twist: f32,
    arm_stretch: f32,
    leg_stretch: f32,
    feet_spacing: f32,
    global_scale: f32,
    has_translation_dof: bool,
    has_extra_root: bool,
    skeleton_has_parents: bool,
}

impl Default for HumanDescriptionDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 3,
            arm_twist: 0.5,
            fore_arm_twist: 0.5,
            upper_leg_twist: 0.5,
            leg_twist: 0.5,
            arm_stretch: 0.05,
            leg_stretch: 0.05,
            feet_spacing: 0.0,
            global_scale: 1.0,
            has_translation_dof: false,
            has_extra_root: false,
            skeleton_has_parents: true,
        }
    }
}

/// Default `ModelImporter` section.
#[derive(Debug, Clone, Copy)]
struct ModelImporterDefaults {
    serialized_version: u32,
    materials: ModelMaterialsDefaults,
    animations: ModelAnimationsDefaults,
    meshes: ModelMeshesDefaults,
    tangent_space: ModelTangentSpaceDefaults,
    import_animation: bool,
    human_description: HumanDescriptionDefaults,
    auto_generate_avatar_mapping_if_unspecified: bool,
    animation_type: i32,
    humanoid_oversampling: i32,
    avatar_setup: i32,
    add_humanoid_extra_root_only_when_using_avatar: bool,
    import_blend_shape_deform_percent: bool,
    remap_materials_if_material_import_mode_is_none: bool,
    additional_bone: bool,
}

impl Default for ModelImporterDefaults {
    fn default() -> Self {
        Self {
            serialized_version: 22200,
            materials: ModelMaterialsDefaults::default(),
            animations: ModelAnimationsDefaults::default(),
            meshes: ModelMeshesDefaults::default(),
            tangent_space: ModelTangentSpaceDefaults::default(),
            import_animation: true,
            human_description: HumanDescriptionDefaults::default(),
            auto_generate_avatar_mapping_if_unspecified: true,
            animation_type: 2,
            humanoid_oversampling: 1,
            avatar_setup: 0,
            add_humanoid_extra_root_only_when_using_avatar: true,
            import_blend_shape_deform_percent: true,
            remap_materials_if_material_import_mode_is_none: false,
            additional_bone: false,
        }
    }
}

pub(crate) fn model_importer_section() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let d = ModelImporterDefaults::default();
        let mat = d.materials;
        let anim = d.animations;
        let mesh = d.meshes;
        let ts = d.tangent_space;
        let hd = d.human_description;
        let mut w = YamlWriter::with_capacity(2800);
        w.section("ModelImporter", |w| {
            w.kv("serializedVersion", d.serialized_version);
            w.empty_seq("internalIDToNameTable");
            w.empty_map("externalObjects");
            w.section("materials", |w| {
                w.kv("materialImportMode", mat.material_import_mode);
                w.kv("materialName", mat.material_name);
                w.kv("materialSearch", mat.material_search);
                w.kv("materialLocation", mat.material_location);
            });
            w.section("animations", |w| {
                w.kv("legacyGenerateAnimations", anim.legacy_generate_animations);
                w.flag("bakeSimulation", anim.bake_simulation);
                w.flag("resampleCurves", anim.resample_curves);
                w.flag("optimizeGameObjects", anim.optimize_game_objects);
                w.flag(
                    "removeConstantScaleCurves",
                    anim.remove_constant_scale_curves,
                );
                w.empty("motionNodeName");
                w.empty("animationImportErrors");
                w.empty("animationImportWarnings");
                w.empty("animationRetargetingWarnings");
                w.flag(
                    "animationDoRetargetingWarnings",
                    anim.animation_do_retargeting_warnings,
                );
                w.flag(
                    "importAnimatedCustomProperties",
                    anim.import_animated_custom_properties,
                );
                w.flag("importConstraints", anim.import_constraints);
                w.kv("animationCompression", anim.animation_compression);
                w.kv("animationRotationError", anim.animation_rotation_error);
                w.kv("animationPositionError", anim.animation_position_error);
                w.kv("animationScaleError", anim.animation_scale_error);
                w.kv("animationWrapMode", anim.animation_wrap_mode);
                w.empty_seq("extraExposedTransformPaths");
                w.empty_seq("extraUserProperties");
                w.empty_seq("clipAnimations");
                w.flag("isReadable", anim.is_readable);
            });
            w.section("meshes", |w| {
                w.empty_seq("lODScreenPercentages");
                w.kv("globalScale", mesh.global_scale);
                w.kv("meshCompression", mesh.mesh_compression);
                w.flag("addColliders", mesh.add_colliders);
                w.flag("useSRGBMaterialColor", mesh.use_srgb_material_color);
                w.flag("sortHierarchyByName", mesh.sort_hierarchy_by_name);
                w.flag("importPhysicalCameras", mesh.import_physical_cameras);
                w.flag("importVisibility", mesh.import_visibility);
                w.flag("importBlendShapes", mesh.import_blend_shapes);
                w.flag("importCameras", mesh.import_cameras);
                w.flag("importLights", mesh.import_lights);
                w.kv(
                    "nodeNameCollisionStrategy",
                    mesh.node_name_collision_strategy,
                );
                w.kv("fileIdsGeneration", mesh.file_ids_generation);
                w.flag("swapUVChannels", mesh.swap_uv_channels);
                w.flag("generateSecondaryUV", mesh.generate_secondary_uv);
                w.flag("useFileUnits", mesh.use_file_units);
                w.flag("keepQuads", mesh.keep_quads);
                w.flag("weldVertices", mesh.weld_vertices);
                w.flag("bakeAxisConversion", mesh.bake_axis_conversion);
                w.flag("preserveHierarchy", mesh.preserve_hierarchy);
                w.kv("skinWeightsMode", mesh.skin_weights_mode);
                w.kv("maxBonesPerVertex", mesh.max_bones_per_vertex);
                w.kv("minBoneWeight", mesh.min_bone_weight);
                w.flag("optimizeBones", mesh.optimize_bones);
                w.kv("meshOptimizationFlags", mesh.mesh_optimization_flags);
                w.kv("indexFormat", mesh.index_format);
                w.kv(
                    "secondaryUVAngleDistortion",
                    mesh.secondary_uv_angle_distortion,
                );
                w.kv(
                    "secondaryUVAreaDistortion",
                    mesh.secondary_uv_area_distortion,
                );
                w.kv("secondaryUVHardAngle", mesh.secondary_uv_hard_angle);
                w.kv("secondaryUVMarginMethod", mesh.secondary_uv_margin_method);
                w.kv(
                    "secondaryUVMinLightmapResolution",
                    mesh.secondary_uv_min_lightmap_resolution,
                );
                w.kv(
                    "secondaryUVMinObjectScale",
                    mesh.secondary_uv_min_object_scale,
                );
                w.kv("secondaryUVPackMargin", mesh.secondary_uv_pack_margin);
                w.flag("useFileScale", mesh.use_file_scale);
                w.flag("strictVertexDataChecks", mesh.strict_vertex_data_checks);
            });
            w.section("tangentSpace", |w| {
                w.kv("normalSmoothAngle", ts.normal_smooth_angle);
                w.kv("normalImportMode", ts.normal_import_mode);
                w.kv("tangentImportMode", ts.tangent_import_mode);
                w.kv("normalCalculationMode", ts.normal_calculation_mode);
                w.flag(
                    "legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes",
                    ts.legacy_compute_normals_blend_shapes,
                );
                w.kv(
                    "blendShapeNormalImportMode",
                    ts.blend_shape_normal_import_mode,
                );
                w.kv("normalSmoothingSource", ts.normal_smoothing_source);
            });
            w.empty_seq("referencedClips");
            w.flag("importAnimation", d.import_animation);
            w.section("humanDescription", |w| {
                w.kv("serializedVersion", hd.serialized_version);
                w.empty_seq("human");
                w.empty_seq("skeleton");
                w.kv("armTwist", hd.arm_twist);
                w.kv("foreArmTwist", hd.fore_arm_twist);
                w.kv("upperLegTwist", hd.upper_leg_twist);
                w.kv("legTwist", hd.leg_twist);
                w.kv("armStretch", hd.arm_stretch);
                w.kv("legStretch", hd.leg_stretch);
                w.kv("feetSpacing", hd.feet_spacing);
                w.kv("globalScale", hd.global_scale);
                w.empty("rootMotionBoneName");
                w.flag("hasTranslationDoF", hd.has_translation_dof);
                w.flag("hasExtraRoot", hd.has_extra_root);
                w.flag("skeletonHasParents", hd.skeleton_has_parents);
            });
            w.instance_id_zero("lastHumanDescriptionAvatarSource");
            w.flag(
                "autoGenerateAvatarMappingIfUnspecified",
                d.auto_generate_avatar_mapping_if_unspecified,
            );
            w.kv("animationType", d.animation_type);
            w.kv("humanoidOversampling", d.humanoid_oversampling);
            w.kv("avatarSetup", d.avatar_setup);
            w.flag(
                "addHumanoidExtraRootOnlyWhenUsingAvatar",
                d.add_humanoid_extra_root_only_when_using_avatar,
            );
            w.flag(
                "importBlendShapeDeformPercent",
                d.import_blend_shape_deform_percent,
            );
            w.flag(
                "remapMaterialsIfMaterialImportModeIsNone",
                d.remap_materials_if_material_import_mode_is_none,
            );
            w.flag("additionalBone", d.additional_bone);
            w.trailer();
        });
        w.finish()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    #[test]
    fn emitted_sections_match_measured_unity_6000_0_bytes() {
        let audio = audio_importer_section();
        assert_eq!(audio.len(), 425);
        assert_eq!(fnv1a_64(audio.as_bytes()), 0x0bc3_6c40_8362_70c5);

        let ihv = ihv_image_importer_section();
        assert_eq!(ihv.len(), 364);
        assert_eq!(fnv1a_64(ihv.as_bytes()), 0xe0c9_f238_d830_c24e);

        let model = model_importer_section();
        assert_eq!(model.len(), 2724);
        assert_eq!(fnv1a_64(model.as_bytes()), 0x3470_80eb_5695_2199);

        let atlas = sprite_atlas_importer_section();
        assert_eq!(atlas.len(), 611);
        assert_eq!(fnv1a_64(atlas.as_bytes()), 0x2bf1_c717_1e08_394d);

        let plat = texture_platform_entry("{platform}");
        assert_eq!(plat.len(), 360);
        assert_eq!(fnv1a_64(plat.as_bytes()), 0x44f3_a8f1_ad38_7051);

        let font_empty = font_importer_section(None);
        assert_eq!(font_empty.len(), 403);
        assert_eq!(fnv1a_64(font_empty.as_bytes()), 0xbaff_6b13_ff2d_ed52);
        assert!(font_empty.contains("  fontNames: []\n"));

        let font_named = font_importer_section(Some("Arial"));
        assert_eq!(font_named.len(), 410);
        assert_eq!(fnv1a_64(font_named.as_bytes()), 0x9847_0ae9_0989_6c42);
        assert!(font_named.contains("  fontNames:\n  - Arial\n"));

        let tex = texture_importer_section(["DefaultTexturePlatform", "Standalone"]);
        assert_eq!(tex.len(), 2592);
        assert_eq!(fnv1a_64(tex.as_bytes()), 0x0ecf_db68_bbfa_eb73);
        assert!(!tex.contains('\r'));
        assert!(tex.starts_with("TextureImporter:\n  internalIDToNameTable: []\n"));
        assert!(tex.ends_with("  userData: \n  assetBundleName: \n  assetBundleVariant: \n"));

        // Every emitted section parses cleanly with unbound_yaml and has LF-only line endings.
        for section in [audio, ihv, model, atlas, &font_empty, &font_named, &tex] {
            assert!(!section.contains('\r'));
            assert!(section.ends_with('\n'));
            assert!(
                unbound_yaml::parse_value(section).is_ok(),
                "failed to parse emitted YAML:\n{section}"
            );
        }
    }
}
