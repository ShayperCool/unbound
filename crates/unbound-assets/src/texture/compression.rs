//! Compression format selection, project compression settings, and desktop mobile bypass policy.

use super::{
    BlockFormat, ImportedTexture, Storage, TextureFormat, TextureShape, TextureType, crunch,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use unbound_yaml::Value;

/// The project settings that choose a build target's compressed formats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProjectCompression {
    /// Each build target's default texture compression format (`TextureCompressionFormat`:
    /// 1 ETC, 2 ETC2, 3 ASTC, 5 DXTC, ...): the first of ProjectSettings'
    /// `m_BuildTargetDefaultTextureCompressionFormat` entry for it.
    pub default_formats: Vec<(String, i32)>,
    #[serde(default)]
    pub encoders: unbound_compat::TextureCompressionRules,
    /// EditorSettings.bc7TextureCompressor: 1 selects ISPC, 0 or 2 selects bc7e.
    #[serde(default)]
    pub bc7_compressor: i32,
}

/// `TextureCompressionFormat.Unknown` (`0`, serialized as `m_Formats: 00000000` in
/// `ProjectSettings/ProjectSettings.asset`). Unity 6000.0.71f1 resolves Android `Unknown`
/// identically to [`COMPRESSION_ASTC`] (automatic `ASTC_4x4` / `ASTC_6x6` / `ASTC_8x8`),
/// whereas an absent Android entry defaults to [`COMPRESSION_ETC`].
pub const COMPRESSION_UNKNOWN: i32 = 0;
/// `TextureCompressionFormat.ETC`.
pub const COMPRESSION_ETC: i32 = 1;
/// `TextureCompressionFormat.ETC2`.
pub const COMPRESSION_ETC2: i32 = 2;
/// `TextureCompressionFormat.ASTC`.
pub const COMPRESSION_ASTC: i32 = 3;

impl ProjectCompression {
    /// Reads `ProjectSettings/ProjectSettings.asset` of a project (no entries when missing).
    pub fn read(project: &Path) -> Self {
        let mut out = Self::default();
        out.encoders = std::fs::read_to_string(project.join("ProjectSettings/ProjectVersion.txt"))
            .ok()
            .and_then(|text| {
                text.lines().find_map(|line| {
                    line.strip_prefix("m_EditorVersion: ")
                        .and_then(|v| v.trim().parse().ok())
                })
            })
            .map(unbound_compat::TextureCompressionRules::for_version)
            .unwrap_or_default();
        out.bc7_compressor =
            std::fs::read_to_string(project.join("ProjectSettings/EditorSettings.asset"))
                .ok()
                .and_then(|text| {
                    text.lines().find_map(|line| {
                        line.trim()
                            .strip_prefix("m_Bc7TextureCompressor: ")
                            .and_then(|v| v.parse().ok())
                    })
                })
                .unwrap_or(0);
        let player = std::fs::read_to_string(project.join("ProjectSettings/ProjectSettings.asset"))
            .ok()
            .and_then(|text| unbound_yaml::parse_documents(&text).ok())
            .and_then(|docs| docs.into_iter().next().map(|d| d.body));
        for entry in player
            .as_ref()
            .and_then(|p| p.get("m_BuildTargetDefaultTextureCompressionFormat"))
            .and_then(Value::as_seq)
            .unwrap_or_default()
        {
            let target = entry.get("m_BuildTarget").and_then(Value::as_str);
            // `m_Formats`: little-endian 32-bit values in hex, the first the default; older
            // projects keep one `m_Format`.
            let first = entry
                .get("m_Formats")
                .and_then(Value::as_str)
                .and_then(|hex| hex.get(..8))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .map(|v| v.swap_bytes() as i32)
                .or_else(|| {
                    entry
                        .get("m_Format")
                        .and_then(Value::as_i64)
                        .map(|v| v as i32)
                });
            if let (Some(target), Some(first)) = (target, first) {
                out.default_formats.push((target.to_string(), first));
            }
        }
        out
    }

    /// The build target's default compression format (Android: ETC when unset, as an empty
    /// list imports in the Unity 6000.0.71f1 Editor).
    pub fn default_format(&self, build_target: &str) -> Option<i32> {
        self.default_formats
            .iter()
            .find(|(t, _)| t == build_target)
            .map(|(_, f)| *f)
            .or((build_target == "Android").then_some(COMPRESSION_ETC))
    }

    /// True when `build_target` is `"Android"` and the project's Android default compression
    /// format resolves to automatic ASTC (`COMPRESSION_ASTC` or `COMPRESSION_UNKNOWN` = `0`,
    /// matching the Unity 6000.0.71f1 Editor).
    pub fn is_android_astc_default(&self, build_target: &str) -> bool {
        build_target == "Android"
            && matches!(
                self.default_format(build_target),
                Some(COMPRESSION_ASTC | COMPRESSION_UNKNOWN)
            )
    }

    /// What of the settings imports for `build_target` depend on (part of the cache key).
    pub(super) fn key(&self, build_target: &str) -> String {
        format!(
            "compression{:?}/{:?}/bc7{}",
            self.default_format(build_target),
            self.encoders,
            self.bc7_compressor
        )
    }
}

/// How the Unity 6000.0.71f1 Editor stores an import on the Standalone and Android targets
/// (tests/projects/texturecompression): only 2D textures whose sides are multiples of 4 are
/// compressed, and with mipmaps only when they are also powers of two (20x12 and 30x18 with
/// mips and 2x2 stay uncompressed, automatic or explicit; 64x16, and 20x12 without mips, are
/// compressed). An explicit DXT1, DXT5, BC4, BC5, BC6H or BC7 (Standalone) or ETC_RGB4,
/// ETC2_RGB or ETC2_RGBA8 (Android) is taken as it is.
///
/// Standalone's automatic format with compression on is BC6H for HDR data, BC4 for a Single
/// Channel texture's red (its alpha stays Alpha8), BC7 at High Quality and otherwise DXT1, or
/// DXT5 when a texel is not opaque (a normal map: DXT5 at Normal and Low Quality, BC7 at High;
/// Sprite and GUI textures as Default ones). Compressor quality does not change the DXT and
/// BC4 blocks.
///
/// Android's automatic format follows the project's default compression format at every
/// compression level: ETC gives ETC_RGB4, or ETC2_RGBA8 when a texel is not opaque; ETC2 gives
/// ETC2_RGB or ETC2_RGBA8; normal maps (stored XYZ) are opaque; a Single Channel texture's
/// alpha stays Alpha8 and its red is EAC_R under ETC/ETC2 defaults (or automatic ASTC under ASTC).
/// Explicit EAC_R, EAC_RG and ETC2_RGBA1 overrides compress to those formats with Unbound's own
/// encoders. ETC_RGB4, automatic or explicit, is ETC2_RGB in a linear project when
/// the `.meta`'s sRGB flag is on (normal maps too, whose flag stays on); an explicit one stays
/// uncompressed unless both sides are powers of two (20x12 without mips: RGB24 in Gamma,
/// ETC2_RGB in Linear). Other targets and default formats, automatic ETC_RGB4 at sizes that are
/// not powers of two, arrays, volumes, Crunch-compressed cubemaps and the other texture types are
/// unmeasured. A cubemap's faces are stored as 2D textures of the face size (a float cubemap on
/// Android as a float lightmap). The 6000.0.71f1 profile
/// supports all six square LDR/HDR ASTC footprints and importer quality settings. Android
/// ASTC defaults use 4x4 at High, 8x8 at Low and 6x6 at Normal, including Single Channel
/// textures. ASTC sub-block mips clamp their edges; other releases keep uncompressed storage.
pub fn storage(
    texture: &ImportedTexture,
    build_target: &str,
    project: &ProjectCompression,
    gamma: bool,
) -> Storage {
    let s = &texture.settings;
    let unsupported = |why: &str| Storage::Unsupported(why.to_string());
    let hdr = texture.format == TextureFormat::Rgba32F;
    if let Some(alpha) = s.compressed_fallback_alpha {
        return if alpha {
            Storage::UncompressedRgba
        } else {
            Storage::Uncompressed
        };
    }
    let automatic_astc = || match s.compression {
        2 => BlockFormat::Astc4x4,
        3 => BlockFormat::Astc8x8,
        _ => BlockFormat::Astc6x6,
    };
    if s.uncompressed && s.explicit_format.is_none() {
        return Storage::Uncompressed;
    }
    let android = build_target == "Android";
    let explicit_crunch = s
        .explicit_format
        .and_then(|f| crunch::CrunchFormat::from_unity(f as i32))
        .is_some();
    if (s.crunched || explicit_crunch) && !project.encoders.measured_import_encoders {
        return unsupported("Crunch format selection of this release");
    }
    let format = match s.explicit_format {
        Some(10) => BlockFormat::Bc1,
        Some(12) => BlockFormat::Bc3,
        Some(26) => BlockFormat::Bc4,
        Some(27) => BlockFormat::Bc5,
        Some(24) => BlockFormat::Bc6h,
        Some(25) => BlockFormat::Bc7,
        Some(34) => BlockFormat::Etc1,
        Some(41) => BlockFormat::EacR,
        Some(43) => BlockFormat::EacRg,
        Some(45) => BlockFormat::Etc2Rgb,
        Some(46) => BlockFormat::Etc2Rgba1,
        Some(47) => BlockFormat::Etc2Rgba8,
        Some(48) => BlockFormat::Astc4x4,
        Some(49) => BlockFormat::Astc5x5,
        Some(50) => BlockFormat::Astc6x6,
        Some(51) => BlockFormat::Astc8x8,
        Some(52) => BlockFormat::Astc10x10,
        Some(53) => BlockFormat::Astc12x12,
        Some(f @ 66..=71) => BlockFormat::from_unity_format(f as i32).unwrap(),
        Some(f @ (28 | 29 | 64 | 65)) => {
            crunch::CrunchFormat::from_unity(f as i32).unwrap().blocks()
        }
        Some(_) if s.uncompressed => return Storage::Uncompressed,
        Some(f) => return unsupported(&format!("TextureImporterFormat {f}")),
        None if android && hdr && s.rgbm_encoding => BlockFormat::Etc2Rgba8,
        // A float lightmap or cubemap (High quality encoding) is ASTC HDR whatever the default
        // format: measured at 6x6 for Normal compression (tests/projects/lightmapencoding,
        // Lightmap- and ReflectionCompressed); the other qualities take the block sizes of
        // automatic LDR ASTC (unmeasured).
        None if android
            && hdr
            && (s.texture_type == TextureType::Lightmap || s.shape == TextureShape::Cube) =>
        {
            match s.compression {
                2 => BlockFormat::AstcHdr4x4,
                3 => BlockFormat::AstcHdr8x8,
                _ => BlockFormat::AstcHdr6x6,
            }
        }
        None if android && hdr => return unsupported("HDR textures of the Android target"),
        None if hdr => BlockFormat::Bc6h,
        None => match s.texture_type {
            TextureType::SingleChannel if project.is_android_astc_default(build_target) => {
                automatic_astc()
            }
            TextureType::SingleChannel if s.single_channel_component == 0 => {
                return Storage::Uncompressed;
            }
            TextureType::SingleChannel if android => match project.default_format(build_target) {
                Some(COMPRESSION_ETC | COMPRESSION_ETC2) => BlockFormat::EacR,
                f => {
                    return unsupported(&format!(
                        "the Android target's default compression format {f:?}"
                    ));
                }
            },
            TextureType::SingleChannel => BlockFormat::Bc4,
            // Lightmaps compress as colour (measured for their double LDR and RGBM bytes,
            // tests/projects/lightmapencoding).
            TextureType::Default
            | TextureType::NormalMap
            | TextureType::Sprite
            | TextureType::Gui
            | TextureType::Lightmap
                if android =>
            {
                let alpha = texture.has_alpha && s.texture_type != TextureType::NormalMap;
                match project.default_format(build_target) {
                    Some(COMPRESSION_ETC) if alpha => BlockFormat::Etc2Rgba8,
                    Some(COMPRESSION_ETC) => BlockFormat::Etc1,
                    Some(COMPRESSION_ETC2) if alpha => BlockFormat::Etc2Rgba8,
                    Some(COMPRESSION_ETC2) => BlockFormat::Etc2Rgb,
                    Some(COMPRESSION_ASTC | COMPRESSION_UNKNOWN) => automatic_astc(),
                    f => {
                        return unsupported(&format!(
                            "the Android target's default compression format {f:?}"
                        ));
                    }
                }
            }
            TextureType::Default
            | TextureType::NormalMap
            | TextureType::Sprite
            | TextureType::Gui
            | TextureType::Lightmap => {
                if s.compression == 2 {
                    BlockFormat::Bc7
                } else if texture.has_alpha || s.texture_type == TextureType::NormalMap {
                    BlockFormat::Bc3
                } else {
                    BlockFormat::Bc1
                }
            }
            other => return unsupported(&format!("automatic compression of {other:?} textures")),
        },
    };
    let measured = match build_target {
        "Standalone" => format.is_bc(),
        "Android" => format.is_etc() || format.is_astc(),
        _ => false,
    };
    if !measured {
        return unsupported(&format!("{format:?} textures of the {build_target} target"));
    }
    // A cubemap's faces are compressed as 2D textures of the face size are (Unity 6000.0.71f1,
    // tests/projects/cubecompression and lightmapencoding ReflectionCompressed); arrays and
    // volumes are unmeasured.
    let faces = s.shape == TextureShape::Cube && texture.layers == 6;
    if !faces && (s.shape != TextureShape::Texture2D || texture.layers != 1) {
        return unsupported(&format!("compressed {:?} textures", s.shape));
    }
    // Faces of the sizes a 2D texture would keep uncompressed are unmeasured for cubemaps: their
    // pixels stay uncompressed, with the warning.
    let unmeasured_faces = || {
        unsupported(
            "compressed cubemaps whose faces are not a multiple of 4 texels (or, with mips, not a \
             power of two)",
        )
    };
    if format.is_astc() {
        if !project.encoders.measured_astc_encoders {
            return unsupported("ASTC encoders of this release");
        }
        // ASTC accepts sub-block levels, but an odd source with mips stays uncompressed.
        // texturecompression: TinyASTC6Q0, NpotASTC6Q0 and OddASTC6Q0.
        if texture.mip_count() > 1
            && (!texture.width.is_power_of_two() || !texture.height.is_power_of_two())
        {
            return if faces {
                unmeasured_faces()
            } else {
                Storage::UncompressedRgba
            };
        }
        if format.is_astc_hdr() != hdr {
            return unsupported(&format!("{format:?} from {:?} data", texture.format));
        }
        return Storage::Blocks(format);
    }
    let wants_crunch = explicit_crunch
        || (s.explicit_format.is_none()
            && s.crunched
            && matches!(
                format,
                BlockFormat::Bc1 | BlockFormat::Bc3 | BlockFormat::Etc1 | BlockFormat::Etc2Rgba8
            ));
    if faces && wants_crunch {
        return unsupported("Crunch-compressed cubemaps");
    }
    let rgbm_encoding = hdr && s.rgbm_encoding && format == BlockFormat::Etc2Rgba8;
    if (format == BlockFormat::Bc6h) != hdr && !rgbm_encoding {
        return unsupported(&format!("{format:?} from {:?} data", texture.format));
    }
    // ETC1 has no sRGB variant: a linear project stores sRGB-flagged textures as ETC2. Split
    // Alpha Channel splits nothing in the Editor (a sprite has no associated alpha texture): an
    // ETC_RGB4 texture drops its alpha as ETC1 does, and one promoted to ETC2 keeps it as
    // ETC2_RGBA8 (matches the Unity 6000.0.71f1 Editor, tests/projects/uialphaborders).
    let format = if format == BlockFormat::Etc1 && !gamma && s.srgb_flag {
        if s.split_alpha && texture.has_alpha {
            BlockFormat::Etc2Rgba8
        } else {
            BlockFormat::Etc2Rgb
        }
    } else {
        format
    };

    let format = if wants_crunch && format == BlockFormat::Etc2Rgb {
        BlockFormat::Etc2Rgba8
    } else {
        format
    };
    let mipmapped = texture.mip_count() > 1;
    let pot = format == BlockFormat::Etc1 || mipmapped;
    let compressible = |side: u32| side % 4 == 0 && (side.is_power_of_two() || !pot);
    if faces && (!compressible(texture.width) || !compressible(texture.height)) {
        return unmeasured_faces();
    }
    if !compressible(texture.width) || !compressible(texture.height) {
        // An automatic ETC_RGB4 at mipless multiple-of-4 sizes that are not powers of two is
        // unmeasured (only the explicit one is).
        if format == BlockFormat::Etc1
            && s.explicit_format.is_none()
            && !mipmapped
            && texture.width % 4 == 0
            && texture.height % 4 == 0
        {
            return unsupported("automatic ETC_RGB4 textures whose sides are not powers of two");
        }
        // Uncompressible-size fallback formats for EAC_R, EAC_RG and ETC2_RGBA1 (automatic or
        // explicit) are unmeasured in Unity 6000.0.71f1; stay loudly unsupported instead of
        // guessing R8/RGB24/RGBA32.
        if format.is_eac() || format == BlockFormat::Etc2Rgba1 {
            return unsupported(&format!(
                "uncompressible size {}x{} for {format:?}",
                texture.width, texture.height
            ));
        }
        return Storage::Uncompressed;
    }
    if wants_crunch {
        if texture.width > crunch::MAX_RESOLUTION || texture.height > crunch::MAX_RESOLUTION {
            return unsupported("Crunch dimensions above the library's 4096 limit");
        }
        let format = match format {
            BlockFormat::Bc1 => crunch::CrunchFormat::Dxt1,
            BlockFormat::Bc3 => crunch::CrunchFormat::Dxt5,
            BlockFormat::Etc1 => crunch::CrunchFormat::Etc1,
            BlockFormat::Etc2Rgba8 => crunch::CrunchFormat::Etc2Rgba8,
            _ => unreachable!(),
        };
        Storage::Crunched(format)
    } else {
        Storage::Blocks(format)
    }
}

/// Controls whether desktop Editor/Play rendering skips CPU software encoding of mobile block
/// formats (ASTC LDR/HDR, ETC1/ETC2/EAC, and ETC Crunch) that the host GPU does not natively
/// sample and would immediately software-decode back to RGBA8/RGBA32F on upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MobileCompressionBypass {
    /// Skip CPU software LDR ASTC encoding (`Astc4x4`..`Astc12x12`).
    pub skip_astc: bool,
    /// Skip CPU software HDR ASTC encoding (`AstcHdr4x4`..`AstcHdr12x12`).
    pub skip_astc_hdr: bool,
    /// Skip CPU software ETC1/ETC2/EAC (and ETC Crunch) encoding.
    pub skip_etc: bool,
}

impl MobileCompressionBypass {
    pub const NONE: Self = Self {
        skip_astc: false,
        skip_astc_hdr: false,
        skip_etc: false,
    };

    pub const ALL: Self = Self {
        skip_astc: true,
        skip_astc_hdr: true,
        skip_etc: true,
    };

    pub const fn any(self) -> bool {
        self.skip_astc || self.skip_astc_hdr || self.skip_etc
    }

    pub fn should_skip_blocks(self, format: BlockFormat) -> bool {
        if format.is_astc_hdr() {
            self.skip_astc_hdr
        } else if format.is_astc() {
            self.skip_astc
        } else if format.is_etc() {
            self.skip_etc
        } else {
            false
        }
    }

    pub fn should_skip_crunch(self, format: crunch::CrunchFormat) -> bool {
        self.skip_etc
            && matches!(
                format,
                crunch::CrunchFormat::Etc1 | crunch::CrunchFormat::Etc2Rgba8
            )
    }

    fn to_bits(self) -> u8 {
        (u8::from(self.skip_astc))
            | (u8::from(self.skip_astc_hdr) << 1)
            | (u8::from(self.skip_etc) << 2)
    }

    fn from_bits(bits: u8) -> Self {
        Self {
            skip_astc: (bits & 1) != 0,
            skip_astc_hdr: (bits & 2) != 0,
            skip_etc: (bits & 4) != 0,
        }
    }

    pub(super) fn key_suffix(self) -> String {
        let mut out = String::new();
        if self.skip_astc {
            out.push_str("+bypass-astc");
        }
        if self.skip_astc_hdr {
            out.push_str("+bypass-astc-hdr");
        }
        if self.skip_etc {
            out.push_str("+bypass-etc");
        }
        out
    }
}

static DESKTOP_MOBILE_BYPASS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

thread_local! {
    static FORCE_EXACT_MOBILE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Sets the process-wide desktop mobile-texture compression bypass policy (disabled by default).
pub fn set_desktop_mobile_compression_bypass(bypass: MobileCompressionBypass) {
    DESKTOP_MOBILE_BYPASS.store(bypass.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Returns the active process-wide desktop mobile-texture compression bypass policy.
pub fn desktop_mobile_compression_bypass() -> MobileCompressionBypass {
    MobileCompressionBypass::from_bits(
        DESKTOP_MOBILE_BYPASS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// RAII guard that temporarily disables the process-wide desktop mobile compression bypass on the
/// current thread so lazy raw-block requests (`GetRawTextureData`) encode exact ASTC/ETC2 blocks
/// under their distinct exact cache key.
pub struct ForceExactMobileCompressionGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl ForceExactMobileCompressionGuard {
    pub fn enter() -> Self {
        FORCE_EXACT_MOBILE_DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for ForceExactMobileCompressionGuard {
    fn drop(&mut self) {
        FORCE_EXACT_MOBILE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub(super) fn force_exact_mobile_active() -> bool {
    FORCE_EXACT_MOBILE_DEPTH.with(|depth| depth.get() > 0)
}

/// Applies the lightweight channel semantics that the bypassed mobile block format would produce
/// upon decode (without running lossy block compression), so desktop RGBA8/R8/RG8 rendering and
/// CPU pixel reads match channel swizzles and alpha treatment.
pub(super) fn normalize_bypassed_mips(texture: &mut ImportedTexture, format: BlockFormat) {
    if texture.format != TextureFormat::Rgba8 {
        return;
    }
    if format.is_astc() {
        if texture.settings.texture_type == TextureType::SingleChannel {
            let red = texture.settings.single_channel_component == 1;
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    if red {
                        let r = texel[0];
                        texel[0] = r;
                        texel[1] = r;
                        texel[2] = r;
                        texel[3] = 255;
                    } else {
                        texel[0] = 0;
                        texel[1] = 0;
                        texel[2] = 0;
                    }
                }
            }
        } else if !texture.has_alpha {
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    texel[3] = 255;
                }
            }
        }
        return;
    }
    match format {
        BlockFormat::Etc1 | BlockFormat::Etc2Rgb => {
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    texel[3] = 255;
                }
            }
        }
        BlockFormat::Etc2Rgba1 => {
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    if texel[3] < 128 {
                        texel.copy_from_slice(&[0, 0, 0, 0]);
                    } else {
                        texel[3] = 255;
                    }
                }
            }
        }
        BlockFormat::EacR => {
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    texel[1] = 0;
                    texel[2] = 0;
                    texel[3] = 255;
                }
            }
        }
        BlockFormat::EacRg => {
            for mip in &mut texture.mips {
                for texel in mip.data.chunks_exact_mut(4) {
                    texel[2] = 0;
                    texel[3] = 255;
                }
            }
        }
        _ => {}
    }
}
