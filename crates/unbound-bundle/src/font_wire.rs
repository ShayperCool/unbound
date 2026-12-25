//! Binary wire codec for font FFI (`font-*-bin` over `NativeApi.CallBinary`).
//!
//! Shared by desktop (`unbound-runtime`) and mobile (`unbound-mobile-runtime`) so font opening,
//! face/strike metrics, kerning, OpenType shaping tables (`GPOS`/`GSUB`/`kern`), and OS font
//! listings transfer compact little-endian `#[repr(C)]` structs and length-prefixed buffers with
//! zero JSON serialization or Base64 encoding on the runtime hot path.

use crate::font_features::{AdjustmentRecord, LigatureRecord, MarkRecord, PairRecord};

pub const OPEN_KIND_GUID: u8 = 0;
pub const OPEN_KIND_FILE: u8 = 1;
pub const OPEN_KIND_DATA: u8 = 2;
pub const OPEN_KIND_BUILTIN: u8 = 3;
pub const OPEN_KIND_NAMES: u8 = 4;
pub const OPEN_KIND_EDITOR_RESOURCE: u8 = 5;

pub const KERNING_FLAG_HAS_FIRSTS: u8 = 1 << 0;
pub const KERNING_FLAG_HAS_SECONDS: u8 = 1 << 1;

pub const PAIR_FLAG_HAS_GLYPHS: u8 = 1 << 0;
pub const PAIR_FLAG_HAS_LOOKUP: u8 = 1 << 1;
pub const PAIR_FLAG_HAS_SECOND: u8 = 1 << 2;

pub const LIGATURE_FLAG_HAS_GLYPHS: u8 = 1 << 0;
pub const LIGATURE_FLAG_HAS_LOOKUP: u8 = 1 << 1;

pub const MARK_FLAG_HAS_GLYPHS: u8 = 1 << 0;
pub const MARK_FLAG_HAS_LOOKUP: u8 = 1 << 1;
pub const MARK_FLAG_MARK_TO_MARK: u8 = 1 << 2;
pub const MARK_FLAG_ZERO_TERMINATED: u8 = 1 << 3;
pub const MARK_FLAG_PRESERVE_MISSING: u8 = 1 << 4;

/// Fixed 40-byte header for `font-open-bin` replies, followed by length-prefixed UTF-8 strings
/// (`family`, `style`, `path`) and optional `FontSettingsBinHeader` + string arrays.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontOpenReplyHeader {
    pub handle: u64,
    pub units_per_em: i32,
    pub ascender: i32,
    pub descender: i32,
    pub line_gap: i32,
    pub y_max: i32,
    pub y_min: i32,
    pub found: u8,
    pub has_settings: u8,
    pub reserved: u16,
    pub reserved2: u32,
}

/// Fixed 28-byte header for TrueTypeFontImporter settings attached to `font-open-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontSettingsBinHeader {
    pub font_size: i32,
    pub texture_case: i32,
    pub character_spacing: i32,
    pub character_padding: i32,
    pub rendering_mode: i32,
    pub ascent_calculation_mode: i32,
    pub should_round_advance_value: u8,
    pub reserved: [u8; 3],
}

/// Fixed 60-byte header for `font-face-bin` replies, followed by length-prefixed `family` and
/// `style` UTF-8 strings.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontFaceMetricsHeader {
    pub units_per_em: i32,
    pub ascender: i32,
    pub descender: i32,
    pub line_gap: i32,
    pub underline_position: i32,
    pub underline_thickness: i32,
    pub strikeout_position: i32,
    pub strikeout_thickness: i32,
    pub superscript_offset: i32,
    pub superscript_size: i32,
    pub subscript_offset: i32,
    pub subscript_size: i32,
    pub glyph_count: u32,
    pub face_count: u32,
    pub color: u8,
    pub reserved: [u8; 3],
}

/// Fixed 20-byte reply for `font-strike-bin`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FontStrikeBin {
    pub has_strike: u8,
    pub reserved: [u8; 3],
    pub point_size: i32,
    pub ascender: f32,
    pub descender: f32,
    pub line_height: f32,
}

/// Fixed 8-byte record for `font-kerning-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontKerningPairBin {
    pub first: u16,
    pub second: u16,
    pub advance: i16,
    pub reserved: u16,
}

/// Fixed 8-byte record for `font-legacy-kerning-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FontLegacyKerningPairBin {
    pub first: u16,
    pub second: u16,
    pub value: f32,
}

/// Fixed 24-byte record for `font-pair-adjustments-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontPairAdjustmentBin {
    pub first: u32,
    pub second: u32,
    pub first_values: [i16; 4],
    pub second_values: [i16; 4],
}

/// Fixed 12-byte record for `font-single-adjustments-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontSingleAdjustmentBin {
    pub glyph: u32,
    pub values: [i16; 4],
}

/// Fixed 20-byte record for `font-marks-bin` replies.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontMarkBin {
    pub base: u32,
    pub mark: u32,
    pub base_anchor: [i16; 2],
    pub mark_anchor: [i16; 2],
    pub missing_anchor: u8,
    pub reserved: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenSourceBin<'a> {
    Guid(&'a str),
    File(&'a str),
    Data(&'a [u8]),
    Builtin(&'a str),
    Names(Vec<String>),
    EditorResource { path_id: i64, names: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequestBin<'a> {
    pub face_index: u32,
    pub source: OpenSourceBin<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontSettingsBin {
    pub header: FontSettingsBinHeader,
    pub font_names: Vec<String>,
    pub fallback_fonts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenReplyBin<'a> {
    pub header: FontOpenReplyHeader,
    pub family: &'a str,
    pub style: &'a str,
    pub path: &'a str,
    pub settings: Option<FontSettingsBin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KerningRequestBin {
    pub handle: u64,
    pub firsts: Option<Vec<u16>>,
    pub seconds: Option<Vec<u16>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyKerningRequestBin {
    pub handle: u64,
    pub pixels: i32,
    pub unscaled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairAdjustmentsRequestBin {
    pub handle: u64,
    pub glyphs: Option<Vec<u32>>,
    pub lookup: Option<i32>,
    pub second: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LigaturesRequestBin {
    pub handle: u64,
    pub glyphs: Option<Vec<u32>>,
    pub lookup: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleAdjustmentsRequestBin {
    pub handle: u64,
    pub glyphs: Vec<u32>,
    pub lookup: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarksRequestBin {
    pub handle: u64,
    pub glyphs: Option<Vec<u32>>,
    pub lookup: Option<i32>,
    pub mark_to_mark: bool,
    pub zero_terminated: bool,
    pub preserve_missing: bool,
}

pub struct OsFontEntryRef<'a> {
    pub index: u32,
    pub family: &'a str,
    pub style: &'a str,
    pub path: &'a str,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "binary font request length overflow".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "truncated binary font payload: need {n} bytes at offset {}, len {}",
                self.pos,
                self.buf.len()
            ));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn bytes_u32(&mut self) -> Result<&'a [u8], String> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    fn str_u32(&mut self) -> Result<&'a str, String> {
        let raw = self.bytes_u32()?;
        std::str::from_utf8(raw).map_err(|e| format!("invalid UTF-8 in binary font payload: {e}"))
    }

    fn strings_u32(&mut self) -> Result<Vec<String>, String> {
        let count = self.u32()? as usize;
        let max_possible = (self.buf.len() - self.pos) / 4;
        if count > max_possible {
            return Err(format!(
                "string count {count} exceeds remaining payload ({max_possible} max)"
            ));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.str_u32()?.to_owned());
        }
        Ok(out)
    }

    fn u16_vec(&mut self, count: usize) -> Result<Vec<u16>, String> {
        let byte_len = count
            .checked_mul(2)
            .ok_or_else(|| "u16 list overflow".to_string())?;
        let slice = self.take(byte_len)?;
        let mut out = Vec::with_capacity(count);
        for c in slice.chunks_exact(2) {
            out.push(u16::from_le_bytes([c[0], c[1]]));
        }
        Ok(out)
    }

    fn u32_vec(&mut self, count: usize) -> Result<Vec<u32>, String> {
        let byte_len = count
            .checked_mul(4)
            .ok_or_else(|| "u32 list overflow".to_string())?;
        let slice = self.take(byte_len)?;
        let mut out = Vec::with_capacity(count);
        for c in slice.chunks_exact(4) {
            out.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
        }
        Ok(out)
    }
}

fn push_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

// ---- Request decoders ----

pub fn decode_open_request(blob: &[u8]) -> Result<OpenRequestBin<'_>, String> {
    let mut r = Reader::new(blob);
    let kind = r.u8()?;
    let _reserved = r.take(3)?;
    let face_index = r.u32()?;
    let source = match kind {
        OPEN_KIND_GUID => OpenSourceBin::Guid(r.str_u32()?),
        OPEN_KIND_FILE => OpenSourceBin::File(r.str_u32()?),
        OPEN_KIND_DATA => OpenSourceBin::Data(r.bytes_u32()?),
        OPEN_KIND_BUILTIN => OpenSourceBin::Builtin(r.str_u32()?),
        OPEN_KIND_NAMES => OpenSourceBin::Names(r.strings_u32()?),
        OPEN_KIND_EDITOR_RESOURCE => {
            let path_id = r.i64()?;
            let names = r.strings_u32()?;
            OpenSourceBin::EditorResource { path_id, names }
        }
        other => return Err(format!("unknown font-open-bin kind {other}")),
    };
    Ok(OpenRequestBin { face_index, source })
}

pub fn decode_handle_request(blob: &[u8]) -> Result<u64, String> {
    let mut r = Reader::new(blob);
    r.u64()
}

pub fn decode_strike_request(blob: &[u8]) -> Result<(u64, i32), String> {
    let mut r = Reader::new(blob);
    Ok((r.u64()?, r.i32()?))
}

pub fn decode_kerning_request(blob: &[u8]) -> Result<KerningRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let flags = r.u8()?;
    let _reserved = r.take(3)?;
    let firsts_count = r.u32()? as usize;
    let seconds_count = r.u32()? as usize;
    let firsts = if (flags & KERNING_FLAG_HAS_FIRSTS) != 0 {
        Some(r.u16_vec(firsts_count)?)
    } else {
        None
    };
    let seconds = if (flags & KERNING_FLAG_HAS_SECONDS) != 0 {
        Some(r.u16_vec(seconds_count)?)
    } else {
        None
    };
    Ok(KerningRequestBin {
        handle,
        firsts,
        seconds,
    })
}

pub fn decode_legacy_kerning_request(blob: &[u8]) -> Result<LegacyKerningRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let pixels = r.i32()?;
    let unscaled = r.u8()? != 0;
    let _reserved = r.take(3)?;
    Ok(LegacyKerningRequestBin {
        handle,
        pixels,
        unscaled,
    })
}

pub fn decode_pair_adjustments_request(blob: &[u8]) -> Result<PairAdjustmentsRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let flags = r.u8()?;
    let _reserved = r.take(3)?;
    let lookup_val = r.i32()?;
    let second_val = r.u32()?;
    let glyphs_count = r.u32()? as usize;
    let glyphs = if (flags & PAIR_FLAG_HAS_GLYPHS) != 0 {
        Some(r.u32_vec(glyphs_count)?)
    } else {
        None
    };
    Ok(PairAdjustmentsRequestBin {
        handle,
        glyphs,
        lookup: ((flags & PAIR_FLAG_HAS_LOOKUP) != 0).then_some(lookup_val),
        second: ((flags & PAIR_FLAG_HAS_SECOND) != 0).then_some(second_val),
    })
}

pub fn decode_ligatures_request(blob: &[u8]) -> Result<LigaturesRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let flags = r.u8()?;
    let _reserved = r.take(3)?;
    let lookup_val = r.i32()?;
    let glyphs_count = r.u32()? as usize;
    let glyphs = if (flags & LIGATURE_FLAG_HAS_GLYPHS) != 0 {
        Some(r.u32_vec(glyphs_count)?)
    } else {
        None
    };
    Ok(LigaturesRequestBin {
        handle,
        glyphs,
        lookup: ((flags & LIGATURE_FLAG_HAS_LOOKUP) != 0).then_some(lookup_val),
    })
}

pub fn decode_single_adjustments_request(
    blob: &[u8],
) -> Result<SingleAdjustmentsRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let lookup = r.i32()?;
    let glyphs_count = r.u32()? as usize;
    let glyphs = r.u32_vec(glyphs_count)?;
    Ok(SingleAdjustmentsRequestBin {
        handle,
        glyphs,
        lookup,
    })
}

pub fn decode_marks_request(blob: &[u8]) -> Result<MarksRequestBin, String> {
    let mut r = Reader::new(blob);
    let handle = r.u64()?;
    let flags = r.u8()?;
    let _reserved = r.take(3)?;
    let lookup_val = r.i32()?;
    let glyphs_count = r.u32()? as usize;
    let glyphs = if (flags & MARK_FLAG_HAS_GLYPHS) != 0 {
        Some(r.u32_vec(glyphs_count)?)
    } else {
        None
    };
    Ok(MarksRequestBin {
        handle,
        glyphs,
        lookup: ((flags & MARK_FLAG_HAS_LOOKUP) != 0).then_some(lookup_val),
        mark_to_mark: (flags & MARK_FLAG_MARK_TO_MARK) != 0,
        zero_terminated: (flags & MARK_FLAG_ZERO_TERMINATED) != 0,
        preserve_missing: (flags & MARK_FLAG_PRESERVE_MISSING) != 0,
    })
}

// ---- Reply encoders ----

pub fn encode_open_reply(reply: &OpenReplyBin<'_>) -> Vec<u8> {
    let mut cap = 40 + 12 + reply.family.len() + reply.style.len() + reply.path.len();
    if let Some(s) = &reply.settings {
        cap += 28 + 8;
        for n in &s.font_names {
            cap += 4 + n.len();
        }
        for f in &s.fallback_fonts {
            cap += 4 + f.len();
        }
    }
    let mut out = Vec::with_capacity(cap);
    let h = &reply.header;
    out.extend_from_slice(&h.handle.to_le_bytes());
    out.extend_from_slice(&h.units_per_em.to_le_bytes());
    out.extend_from_slice(&h.ascender.to_le_bytes());
    out.extend_from_slice(&h.descender.to_le_bytes());
    out.extend_from_slice(&h.line_gap.to_le_bytes());
    out.extend_from_slice(&h.y_max.to_le_bytes());
    out.extend_from_slice(&h.y_min.to_le_bytes());
    out.push(h.found);
    out.push(u8::from(reply.settings.is_some()));
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    push_str(&mut out, reply.family);
    push_str(&mut out, reply.style);
    push_str(&mut out, reply.path);
    if let Some(s) = &reply.settings {
        let sh = &s.header;
        out.extend_from_slice(&sh.font_size.to_le_bytes());
        out.extend_from_slice(&sh.texture_case.to_le_bytes());
        out.extend_from_slice(&sh.character_spacing.to_le_bytes());
        out.extend_from_slice(&sh.character_padding.to_le_bytes());
        out.extend_from_slice(&sh.rendering_mode.to_le_bytes());
        out.extend_from_slice(&sh.ascent_calculation_mode.to_le_bytes());
        out.push(sh.should_round_advance_value);
        out.extend_from_slice(&[0u8; 3]);
        out.extend_from_slice(&(s.font_names.len() as u32).to_le_bytes());
        for name in &s.font_names {
            push_str(&mut out, name);
        }
        out.extend_from_slice(&(s.fallback_fonts.len() as u32).to_le_bytes());
        for fb in &s.fallback_fonts {
            push_str(&mut out, fb);
        }
    }
    out
}

pub fn encode_face_reply(header: &FontFaceMetricsHeader, family: &str, style: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(60 + 8 + family.len() + style.len());
    out.extend_from_slice(&header.units_per_em.to_le_bytes());
    out.extend_from_slice(&header.ascender.to_le_bytes());
    out.extend_from_slice(&header.descender.to_le_bytes());
    out.extend_from_slice(&header.line_gap.to_le_bytes());
    out.extend_from_slice(&header.underline_position.to_le_bytes());
    out.extend_from_slice(&header.underline_thickness.to_le_bytes());
    out.extend_from_slice(&header.strikeout_position.to_le_bytes());
    out.extend_from_slice(&header.strikeout_thickness.to_le_bytes());
    out.extend_from_slice(&header.superscript_offset.to_le_bytes());
    out.extend_from_slice(&header.superscript_size.to_le_bytes());
    out.extend_from_slice(&header.subscript_offset.to_le_bytes());
    out.extend_from_slice(&header.subscript_size.to_le_bytes());
    out.extend_from_slice(&header.glyph_count.to_le_bytes());
    out.extend_from_slice(&header.face_count.to_le_bytes());
    out.push(header.color);
    out.extend_from_slice(&[0u8; 3]);
    push_str(&mut out, family);
    push_str(&mut out, style);
    out
}

pub fn encode_strike_reply(strike: Option<FontStrikeBin>) -> Vec<u8> {
    let s = strike.unwrap_or_default();
    let mut out = Vec::with_capacity(20);
    out.push(s.has_strike);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&s.point_size.to_le_bytes());
    out.extend_from_slice(&s.ascender.to_le_bytes());
    out.extend_from_slice(&s.descender.to_le_bytes());
    out.extend_from_slice(&s.line_height.to_le_bytes());
    out
}

pub fn encode_kerning_reply(pairs: &[(u16, u16, i16)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + pairs.len() * 8);
    out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for &(first, second, advance) in pairs {
        out.extend_from_slice(&first.to_le_bytes());
        out.extend_from_slice(&second.to_le_bytes());
        out.extend_from_slice(&advance.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

pub fn encode_legacy_kerning_reply(pairs: &[(u16, u16, f32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + pairs.len() * 8);
    out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for &(first, second, value) in pairs {
        out.extend_from_slice(&first.to_le_bytes());
        out.extend_from_slice(&second.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

pub fn encode_pair_adjustments_reply(records: &[PairRecord]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + records.len() * 24);
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for r in records {
        out.extend_from_slice(&r.first.to_le_bytes());
        out.extend_from_slice(&r.second.to_le_bytes());
        for v in r.first_values {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in r.second_values {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

pub fn encode_single_adjustments_reply(records: &[AdjustmentRecord]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + records.len() * 12);
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for r in records {
        out.extend_from_slice(&r.glyph.to_le_bytes());
        for v in r.values {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

pub fn encode_ligatures_reply(records: &[LigatureRecord]) -> Vec<u8> {
    let extra_comps: usize = records.iter().map(|r| r.components.len()).sum();
    let mut out = Vec::with_capacity(4 + records.len() * 8 + extra_comps * 4);
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for r in records {
        out.extend_from_slice(&r.glyph.to_le_bytes());
        out.extend_from_slice(&(r.components.len() as u32).to_le_bytes());
        for &c in &r.components {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out
}

pub fn encode_marks_reply(records: &[MarkRecord]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + records.len() * 20);
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for r in records {
        out.extend_from_slice(&r.base.to_le_bytes());
        out.extend_from_slice(&r.mark.to_le_bytes());
        out.extend_from_slice(&r.base_anchor[0].to_le_bytes());
        out.extend_from_slice(&r.base_anchor[1].to_le_bytes());
        out.extend_from_slice(&r.mark_anchor[0].to_le_bytes());
        out.extend_from_slice(&r.mark_anchor[1].to_le_bytes());
        out.push(u8::from(r.missing_anchor));
        out.extend_from_slice(&[0u8; 3]);
    }
    out
}

pub fn encode_os_fonts_reply(
    names: &[&str],
    paths: &[&str],
    faces: &[OsFontEntryRef<'_>],
) -> Vec<u8> {
    let cap = 12
        + names.iter().map(|s| 4 + s.len()).sum::<usize>()
        + paths.iter().map(|s| 4 + s.len()).sum::<usize>()
        + faces
            .iter()
            .map(|f| 16 + f.family.len() + f.style.len() + f.path.len())
            .sum::<usize>();
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(&(names.len() as u32).to_le_bytes());
    for s in names {
        push_str(&mut out, s);
    }
    out.extend_from_slice(&(paths.len() as u32).to_le_bytes());
    for s in paths {
        push_str(&mut out, s);
    }
    out.extend_from_slice(&(faces.len() as u32).to_le_bytes());
    for f in faces {
        out.extend_from_slice(&f.index.to_le_bytes());
        push_str(&mut out, f.family);
        push_str(&mut out, f.style);
        push_str(&mut out, f.path);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn wire_struct_sizes_and_alignment_match_abi_contract() {
        assert_eq!(size_of::<FontOpenReplyHeader>(), 40);
        assert_eq!(align_of::<FontOpenReplyHeader>(), 8);
        assert_eq!(offset_of!(FontOpenReplyHeader, handle), 0);
        assert_eq!(offset_of!(FontOpenReplyHeader, units_per_em), 8);
        assert_eq!(offset_of!(FontOpenReplyHeader, found), 32);
        assert_eq!(offset_of!(FontOpenReplyHeader, has_settings), 33);

        assert_eq!(size_of::<FontSettingsBinHeader>(), 28);
        assert_eq!(align_of::<FontSettingsBinHeader>(), 4);
        assert_eq!(
            offset_of!(FontSettingsBinHeader, should_round_advance_value),
            24
        );

        assert_eq!(size_of::<FontFaceMetricsHeader>(), 60);
        assert_eq!(align_of::<FontFaceMetricsHeader>(), 4);
        assert_eq!(offset_of!(FontFaceMetricsHeader, glyph_count), 48);
        assert_eq!(offset_of!(FontFaceMetricsHeader, color), 56);

        assert_eq!(size_of::<FontStrikeBin>(), 20);
        assert_eq!(align_of::<FontStrikeBin>(), 4);
        assert_eq!(offset_of!(FontStrikeBin, point_size), 4);
        assert_eq!(offset_of!(FontStrikeBin, line_height), 16);

        assert_eq!(size_of::<FontKerningPairBin>(), 8);
        assert_eq!(size_of::<FontLegacyKerningPairBin>(), 8);
        assert_eq!(size_of::<FontPairAdjustmentBin>(), 24);
        assert_eq!(size_of::<FontSingleAdjustmentBin>(), 12);
        assert_eq!(size_of::<FontMarkBin>(), 20);
    }

    #[test]
    fn decoders_reject_truncated_and_overflowing_payloads() {
        assert!(decode_open_request(&[]).is_err());
        assert!(decode_open_request(&[99, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(decode_handle_request(&[1, 2, 3]).is_err());
        assert!(decode_strike_request(&[0; 11]).is_err());
        assert!(decode_legacy_kerning_request(&[0; 12]).is_err());
        // Huge count must fail cleanly instead of panicking or OOMing.
        let mut bad_names = vec![OPEN_KIND_NAMES, 0, 0, 0, 0, 0, 0, 0];
        bad_names.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_open_request(&bad_names).is_err());
    }

    #[test]
    fn open_kerning_and_feature_requests_round_trip() {
        let mut req = vec![OPEN_KIND_DATA, 0, 0, 0];
        req.extend_from_slice(&2u32.to_le_bytes());
        req.extend_from_slice(&4u32.to_le_bytes());
        req.extend_from_slice(b"OTTO");
        let decoded = decode_open_request(&req).unwrap();
        assert_eq!(decoded.face_index, 2);
        assert_eq!(decoded.source, OpenSourceBin::Data(b"OTTO"));

        let mut pair_req = Vec::new();
        pair_req.extend_from_slice(&42u64.to_le_bytes());
        pair_req.push(PAIR_FLAG_HAS_GLYPHS | PAIR_FLAG_HAS_LOOKUP | PAIR_FLAG_HAS_SECOND);
        pair_req.extend_from_slice(&[0u8; 3]);
        pair_req.extend_from_slice(&(-1i32).to_le_bytes());
        pair_req.extend_from_slice(&99u32.to_le_bytes());
        pair_req.extend_from_slice(&2u32.to_le_bytes());
        pair_req.extend_from_slice(&10u32.to_le_bytes());
        pair_req.extend_from_slice(&20u32.to_le_bytes());
        let decoded_pair = decode_pair_adjustments_request(&pair_req).unwrap();
        assert_eq!(decoded_pair.handle, 42);
        assert_eq!(decoded_pair.lookup, Some(-1));
        assert_eq!(decoded_pair.second, Some(99));
        assert_eq!(decoded_pair.glyphs.as_deref(), Some(&[10u32, 20u32][..]));
    }
}
