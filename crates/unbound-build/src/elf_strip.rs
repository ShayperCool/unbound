//! Pure-Rust ELF shared-library (`ET_DYN`) debug & `SHT_SYMTAB` stripper for Android release
//! builds.
//!
//! Android Gradle Plugin's `stripReleaseDebugSymbols` strips `.debug_*` and `.symtab`/`.strtab`
//! sections from native `.so` libraries when an Android NDK is installed, but silently skips
//! stripping whenever builds run without a local NDK (for example with a precompiled Android
//! PlaybackEngine). Third-party Android SDKs frequently ship unstripped `.so` files containing
//! tens of megabytes of DWARF debug info and static `.symtab` tables.
//!
//! This module strips non-allocatable debug and static `SHT_SYMTAB` sections from little-endian
//! ELF32/ELF64 `ET_DYN` shared libraries without requiring an NDK or external `llvm-strip` binary:
//! - Preserves the ELF header, program headers, all `PT_LOAD`/`PT_DYNAMIC` segments, and every
//!   `SHF_ALLOC` section (`.dynsym`, `.dynstr`, `.gnu.hash`, `.text`, `.rodata`, `.data`,
//!   `.eh_frame`, `.note.gnu.build-id`, etc.) byte-for-byte at their original file offsets and
//!   virtual addresses.
//! - Drops non-`SHF_ALLOC` `SHT_SYMTAB`, `SHT_SYMTAB_SHNDX`, their unreferenced `SHT_STRTAB`,
//!   and `.debug_*`/`.zdebug_*`/`.gnu.debuglto_*` sections (plus non-alloc relocations targeting
//!   dropped sections).
//! - Rebuilds `.shstrtab` and the section header table with remapped `sh_link`/`sh_info` indices.
//! - Falls back cleanly (`None`) on any non-ELF, non-`ET_DYN`, big-endian, extended-index,
//!   already-stripped, or unexpected overlapping layout.

use anyhow::{Context, Result};
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Cache format version for content-hash-cached stripped Android `.so` libraries.
pub const ELF_STRIP_CACHE_VERSION: u32 = 1;

const ELF_MAGIC: &[u8; 4] = b"\x7fELF";
const ELFCLASS32: u8 = 1;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_DYN: u16 = 3;

const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_RELA: u32 = 4;
const SHT_NOBITS: u32 = 8;
const SHT_REL: u32 = 9;
const SHT_GROUP: u32 = 17;
const SHT_SYMTAB_SHNDX: u32 = 18;
const SHT_ANDROID_REL: u32 = 0x6000_0001;
const SHT_ANDROID_RELA: u32 = 0x6000_0002;

const SHF_ALLOC: u64 = 0x2;
const SHF_INFO_LINK: u64 = 0x40;

const SHN_LORESERVE: u16 = 0xff00;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElfClass {
    Elf32,
    Elf64,
}

#[derive(Clone, Debug)]
struct SectionHeader {
    sh_name: u32,
    sh_type: u32,
    sh_flags: u64,
    sh_addr: u64,
    sh_offset: u64,
    sh_size: u64,
    sh_link: u32,
    sh_info: u32,
    sh_addralign: u64,
    sh_entsize: u64,
}

#[derive(Clone, Copy, Debug)]
struct ProgramHeaderSpan {
    p_offset: u64,
    p_filesz: u64,
}

struct ParsedElf {
    class: ElfClass,
    e_phoff: u64,
    e_phentsize: u16,
    e_phnum: u16,
    e_shstrndx: u16,
    phdrs: Vec<ProgramHeaderSpan>,
    shdrs: Vec<SectionHeader>,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], off: usize) -> Option<u64> {
    let slice = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn write_u16_le(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
}

fn write_u32_le(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn write_u64_le(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
}

fn parse_elf_shared(bytes: &[u8]) -> Option<ParsedElf> {
    if bytes.len() < 52 || &bytes[0..4] != ELF_MAGIC {
        return None;
    }
    if bytes[5] != ELFDATA2LSB {
        return None;
    }
    let class = match bytes[4] {
        ELFCLASS32 => ElfClass::Elf32,
        ELFCLASS64 => ElfClass::Elf64,
        _ => return None,
    };
    if read_u16_le(bytes, 16)? != ET_DYN {
        return None;
    }

    let (e_phoff, e_shoff, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx) = match class {
        ElfClass::Elf64 => {
            if bytes.len() < 64 {
                return None;
            }
            let phoff = read_u64_le(bytes, 32)?;
            let shoff = read_u64_le(bytes, 40)?;
            let phentsize = read_u16_le(bytes, 54)?;
            let phnum = read_u16_le(bytes, 56)?;
            let shentsize = read_u16_le(bytes, 58)?;
            let shnum = read_u16_le(bytes, 60)?;
            let shstrndx = read_u16_le(bytes, 62)?;
            if (phnum > 0 && phentsize != 56) || shentsize != 64 {
                return None;
            }
            (phoff, shoff, phentsize, phnum, shentsize, shnum, shstrndx)
        }
        ElfClass::Elf32 => {
            let phoff = u64::from(read_u32_le(bytes, 28)?);
            let shoff = u64::from(read_u32_le(bytes, 32)?);
            let phentsize = read_u16_le(bytes, 42)?;
            let phnum = read_u16_le(bytes, 44)?;
            let shentsize = read_u16_le(bytes, 46)?;
            let shnum = read_u16_le(bytes, 48)?;
            let shstrndx = read_u16_le(bytes, 50)?;
            if (phnum > 0 && phentsize != 32) || shentsize != 40 {
                return None;
            }
            (phoff, shoff, phentsize, phnum, shentsize, shnum, shstrndx)
        }
    };

    if e_shoff == 0
        || e_shnum == 0
        || e_phnum >= SHN_LORESERVE
        || e_shnum >= SHN_LORESERVE
        || e_shstrndx >= e_shnum
        || e_shstrndx >= SHN_LORESERVE
    {
        return None;
    }

    let file_len = bytes.len() as u64;
    let ph_table_end =
        e_phoff.checked_add(u64::from(e_phnum).checked_mul(u64::from(e_phentsize))?)?;
    let sh_table_end =
        e_shoff.checked_add(u64::from(e_shnum).checked_mul(u64::from(e_shentsize))?)?;
    if ph_table_end > file_len || sh_table_end > file_len {
        return None;
    }

    let mut phdrs = Vec::with_capacity(usize::from(e_phnum));
    for i in 0..usize::from(e_phnum) {
        let base = usize::try_from(e_phoff)
            .ok()?
            .checked_add(i * usize::from(e_phentsize))?;
        let (p_offset, p_filesz) = match class {
            ElfClass::Elf64 => (
                read_u64_le(bytes, base + 8)?,
                read_u64_le(bytes, base + 32)?,
            ),
            ElfClass::Elf32 => (
                u64::from(read_u32_le(bytes, base + 4)?),
                u64::from(read_u32_le(bytes, base + 16)?),
            ),
        };
        if p_filesz > 0 && p_offset.checked_add(p_filesz)? > file_len {
            return None;
        }
        phdrs.push(ProgramHeaderSpan { p_offset, p_filesz });
    }

    let mut shdrs = Vec::with_capacity(usize::from(e_shnum));
    for i in 0..usize::from(e_shnum) {
        let base = usize::try_from(e_shoff)
            .ok()?
            .checked_add(i * usize::from(e_shentsize))?;
        let sh = match class {
            ElfClass::Elf64 => SectionHeader {
                sh_name: read_u32_le(bytes, base)?,
                sh_type: read_u32_le(bytes, base + 4)?,
                sh_flags: read_u64_le(bytes, base + 8)?,
                sh_addr: read_u64_le(bytes, base + 16)?,
                sh_offset: read_u64_le(bytes, base + 24)?,
                sh_size: read_u64_le(bytes, base + 32)?,
                sh_link: read_u32_le(bytes, base + 40)?,
                sh_info: read_u32_le(bytes, base + 44)?,
                sh_addralign: read_u64_le(bytes, base + 48)?,
                sh_entsize: read_u64_le(bytes, base + 56)?,
            },
            ElfClass::Elf32 => SectionHeader {
                sh_name: read_u32_le(bytes, base)?,
                sh_type: read_u32_le(bytes, base + 4)?,
                sh_flags: u64::from(read_u32_le(bytes, base + 8)?),
                sh_addr: u64::from(read_u32_le(bytes, base + 12)?),
                sh_offset: u64::from(read_u32_le(bytes, base + 16)?),
                sh_size: u64::from(read_u32_le(bytes, base + 20)?),
                sh_link: read_u32_le(bytes, base + 24)?,
                sh_info: read_u32_le(bytes, base + 28)?,
                sh_addralign: u64::from(read_u32_le(bytes, base + 32)?),
                sh_entsize: u64::from(read_u32_le(bytes, base + 36)?),
            },
        };
        if sh.sh_type != SHT_NOBITS
            && sh.sh_size > 0
            && sh.sh_offset.checked_add(sh.sh_size)? > file_len
        {
            return None;
        }
        shdrs.push(sh);
    }

    Some(ParsedElf {
        class,
        e_phoff,
        e_phentsize,
        e_phnum,
        e_shstrndx,
        phdrs,
        shdrs,
    })
}

fn section_name<'a>(bytes: &'a [u8], shstrtab: &SectionHeader, name_off: u32) -> Option<&'a str> {
    if shstrtab.sh_type != SHT_STRTAB {
        return None;
    }
    let start = usize::try_from(shstrtab.sh_offset).ok()?;
    let end = start.checked_add(usize::try_from(shstrtab.sh_size).ok()?)?;
    let table = bytes.get(start..end)?;
    let rel = usize::try_from(name_off).ok()?;
    let tail = table.get(rel..)?;
    let nul = tail.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&tail[..nul]).ok()
}

fn is_debug_section_name(name: &str) -> bool {
    name.starts_with(".debug_")
        || name.starts_with(".zdebug_")
        || name.starts_with(".gnu.debuglto_")
        || name.starts_with(".rel.debug_")
        || name.starts_with(".rela.debug_")
        || name.starts_with(".rel.zdebug_")
        || name.starts_with(".rela.zdebug_")
}

fn sh_info_is_section_index(sh: &SectionHeader) -> bool {
    (sh.sh_flags & SHF_INFO_LINK) != 0
        || matches!(
            sh.sh_type,
            SHT_REL | SHT_RELA | SHT_ANDROID_REL | SHT_ANDROID_RELA
        )
}

fn compute_drop_mask(bytes: &[u8], elf: &ParsedElf) -> Option<Vec<bool>> {
    let shstr_idx = usize::from(elf.e_shstrndx);
    let shstrtab = elf.shdrs.get(shstr_idx)?;
    if (shstrtab.sh_flags & SHF_ALLOC) != 0 || shstrtab.sh_type != SHT_STRTAB {
        return None;
    }

    let n = elf.shdrs.len();
    let mut drop_mask = vec![false; n];
    let mut candidate_strtabs = vec![false; n];

    for (idx, sh) in elf.shdrs.iter().enumerate() {
        if idx == 0 || idx == shstr_idx || (sh.sh_flags & SHF_ALLOC) != 0 {
            continue;
        }
        let name = section_name(bytes, shstrtab, sh.sh_name)?;
        if sh.sh_type == SHT_SYMTAB {
            drop_mask[idx] = true;
            if let Ok(link_idx) = usize::try_from(sh.sh_link)
                && link_idx > 0
                && link_idx < n
                && link_idx != shstr_idx
            {
                let linked = &elf.shdrs[link_idx];
                if linked.sh_type == SHT_STRTAB && (linked.sh_flags & SHF_ALLOC) == 0 {
                    candidate_strtabs[link_idx] = true;
                }
            }
        } else if sh.sh_type == SHT_SYMTAB_SHNDX || is_debug_section_name(name) {
            drop_mask[idx] = true;
        }
    }

    // Drop any non-alloc relocation section whose target section is being dropped.
    for (idx, sh) in elf.shdrs.iter().enumerate() {
        if idx == 0 || idx == shstr_idx || (sh.sh_flags & SHF_ALLOC) != 0 || drop_mask[idx] {
            continue;
        }
        if matches!(
            sh.sh_type,
            SHT_REL | SHT_RELA | SHT_ANDROID_REL | SHT_ANDROID_RELA
        ) && let Ok(target) = usize::try_from(sh.sh_info)
            && target < n
            && drop_mask[target]
        {
            drop_mask[idx] = true;
        }
    }

    // Tentatively mark symtab-linked .strtab sections for dropping, then un-drop any section
    // referenced by a kept section's sh_link or sh_info.
    for idx in 0..n {
        if candidate_strtabs[idx] {
            drop_mask[idx] = true;
        }
    }
    loop {
        let mut changed = false;
        for (idx, sh) in elf.shdrs.iter().enumerate() {
            if drop_mask[idx] {
                continue;
            }
            if sh.sh_link != 0
                && let Ok(link_idx) = usize::try_from(sh.sh_link)
                && link_idx < n
                && drop_mask[link_idx]
            {
                drop_mask[link_idx] = false;
                changed = true;
            }
            if sh_info_is_section_index(sh)
                && sh.sh_info != 0
                && let Ok(info_idx) = usize::try_from(sh.sh_info)
                && info_idx < n
                && drop_mask[info_idx]
            {
                drop_mask[info_idx] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Refuse to strip if any kept section is an SHT_GROUP, whose payload embeds raw section
    // indices that would be invalidated by section-header compaction.
    if elf
        .shdrs
        .iter()
        .enumerate()
        .any(|(idx, sh)| !drop_mask[idx] && sh.sh_type == SHT_GROUP)
    {
        return None;
    }

    Some(drop_mask)
}

/// Fast check for whether an ELF shared library contains strippable non-`SHF_ALLOC` debug or
/// static `SHT_SYMTAB` sections.
pub fn elf_has_strippable_sections(bytes: &[u8]) -> bool {
    let Some(elf) = parse_elf_shared(bytes) else {
        return false;
    };
    let Some(drop_mask) = compute_drop_mask(bytes, &elf) else {
        return false;
    };
    drop_mask.into_iter().any(|d| d)
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    if align <= 1 {
        return Some(value);
    }
    if !align.is_power_of_two() {
        let rem = value % align;
        return if rem == 0 {
            Some(value)
        } else {
            value.checked_add(align - rem)
        };
    }
    let mask = align - 1;
    value.checked_add(mask).map(|v| v & !mask)
}

/// Strips non-`SHF_ALLOC` debug sections (`.debug_*`, `.zdebug_*`) and static `SHT_SYMTAB` tables
/// (`.symtab`, unreferenced `.strtab`, `SHT_SYMTAB_SHNDX`) from a little-endian ELF32/ELF64
/// `ET_DYN` shared library.
///
/// Returns `Some(stripped_bytes)` only when the input is a valid little-endian `ET_DYN` ELF,
/// stripping preserves every `PT_LOAD`/`SHF_ALLOC` segment byte-for-byte, and the resulting file
/// is strictly smaller than `bytes`.
pub fn strip_elf_shared_library(bytes: &[u8]) -> Option<Vec<u8>> {
    let elf = parse_elf_shared(bytes)?;
    let drop_mask = compute_drop_mask(bytes, &elf)?;
    if !drop_mask.iter().any(|&d| d) {
        return None;
    }

    let shstr_idx = usize::from(elf.e_shstrndx);
    let shstrtab = &elf.shdrs[shstr_idx];

    // Determine the immutable prefix covering the ELF header, program headers, every PT_* segment,
    // and every kept SHF_ALLOC section.
    let ehdr_len: u64 = match elf.class {
        ElfClass::Elf64 => 64,
        ElfClass::Elf32 => 52,
    };
    let ph_end = elf
        .e_phoff
        .checked_add(u64::from(elf.e_phnum).checked_mul(u64::from(elf.e_phentsize))?)?;
    let mut alloc_end = ehdr_len.max(ph_end);
    for ph in &elf.phdrs {
        if ph.p_filesz > 0 {
            alloc_end = alloc_end.max(ph.p_offset.checked_add(ph.p_filesz)?);
        }
    }
    for (idx, sh) in elf.shdrs.iter().enumerate() {
        if !drop_mask[idx]
            && (sh.sh_flags & SHF_ALLOC) != 0
            && sh.sh_type != SHT_NOBITS
            && sh.sh_size > 0
        {
            alloc_end = alloc_end.max(sh.sh_offset.checked_add(sh.sh_size)?);
        }
    }

    // Refuse to strip if any dropped section overlaps the immutable loaded prefix.
    for (idx, sh) in elf.shdrs.iter().enumerate() {
        if drop_mask[idx] && sh.sh_type != SHT_NOBITS && sh.sh_size > 0 && sh.sh_offset < alloc_end
        {
            return None;
        }
    }
    // Also refuse if a kept non-alloc section (other than rebuilt .shstrtab) straddles alloc_end.
    for (idx, sh) in elf.shdrs.iter().enumerate() {
        if !drop_mask[idx]
            && idx != shstr_idx
            && (sh.sh_flags & SHF_ALLOC) == 0
            && sh.sh_type != SHT_NOBITS
            && sh.sh_size > 0
            && sh.sh_offset < alloc_end
            && sh.sh_offset.checked_add(sh.sh_size)? > alloc_end
        {
            return None;
        }
    }

    // Build old_index -> new_index map for kept sections.
    let mut old_to_new: Vec<Option<u32>> = vec![None; elf.shdrs.len()];
    let mut kept_old_indices: Vec<usize> = Vec::with_capacity(elf.shdrs.len());
    for (idx, &dropped) in drop_mask.iter().enumerate() {
        if !dropped {
            let new_idx = u32::try_from(kept_old_indices.len()).ok()?;
            old_to_new[idx] = Some(new_idx);
            kept_old_indices.push(idx);
        }
    }
    let new_shnum = u16::try_from(kept_old_indices.len()).ok()?;
    let new_shstrndx = u16::try_from(old_to_new[shstr_idx]?).ok()?;
    if new_shnum >= SHN_LORESERVE || new_shstrndx >= new_shnum {
        return None;
    }

    // Start output with the exact immutable prefix [0..alloc_end].
    let alloc_end_usize = usize::try_from(alloc_end).ok()?;
    let mut out = Vec::with_capacity(alloc_end_usize.saturating_add(4096));
    out.extend_from_slice(bytes.get(..alloc_end_usize)?);

    // Prepare updated section headers, compacting .shstrtab and repacking kept non-alloc sections
    // that originally lived at or after alloc_end.
    let mut new_shstrtab = vec![0u8];
    let mut new_shdrs: Vec<SectionHeader> = Vec::with_capacity(kept_old_indices.len());

    for &old_idx in &kept_old_indices {
        let old = &elf.shdrs[old_idx];
        let mut sh = old.clone();

        if old_idx == 0 {
            sh.sh_name = 0;
            new_shdrs.push(sh);
            continue;
        }

        let name = section_name(bytes, shstrtab, old.sh_name)?;
        if name.is_empty() {
            sh.sh_name = 0;
        } else {
            sh.sh_name = u32::try_from(new_shstrtab.len()).ok()?;
            new_shstrtab.extend_from_slice(name.as_bytes());
            new_shstrtab.push(0);
        }

        // Remap sh_link and sh_info where they refer to section indices.
        if sh.sh_link != 0 {
            let old_link = usize::try_from(sh.sh_link).ok()?;
            sh.sh_link = old_to_new.get(old_link).copied().flatten()?;
        }
        if sh_info_is_section_index(&sh) && sh.sh_info != 0 {
            let old_info = usize::try_from(sh.sh_info).ok()?;
            sh.sh_info = old_to_new.get(old_info).copied().flatten()?;
        }

        if old_idx == shstr_idx {
            // Offset and size filled after all section names are collected.
            sh.sh_offset = 0;
            sh.sh_size = 0;
        } else if (sh.sh_flags & SHF_ALLOC) == 0 && sh.sh_offset >= alloc_end {
            if sh.sh_type == SHT_NOBITS || sh.sh_size == 0 {
                sh.sh_offset = u64::try_from(out.len()).ok()?;
            } else {
                let align = usize::try_from(sh.sh_addralign)
                    .unwrap_or(1)
                    .max(1)
                    .min(4096);
                let aligned_off = align_up(out.len(), align)?;
                out.resize(aligned_off, 0);
                let src_start = usize::try_from(old.sh_offset).ok()?;
                let src_end = src_start.checked_add(usize::try_from(old.sh_size).ok()?)?;
                sh.sh_offset = u64::try_from(out.len()).ok()?;
                out.extend_from_slice(bytes.get(src_start..src_end)?);
            }
        }

        new_shdrs.push(sh);
    }

    // Emit the compacted .shstrtab section.
    let shstr_out_off = out.len();
    out.extend_from_slice(&new_shstrtab);
    let shstr_new = &mut new_shdrs[usize::from(new_shstrndx)];
    shstr_new.sh_offset = u64::try_from(shstr_out_off).ok()?;
    shstr_new.sh_size = u64::try_from(new_shstrtab.len()).ok()?;

    // Emit the aligned section header table.
    let sh_align = match elf.class {
        ElfClass::Elf64 => 8,
        ElfClass::Elf32 => 4,
    };
    let new_shoff_usize = align_up(out.len(), sh_align)?;
    out.resize(new_shoff_usize, 0);
    let new_shoff = u64::try_from(new_shoff_usize).ok()?;

    for sh in &new_shdrs {
        match elf.class {
            ElfClass::Elf64 => {
                let mut entry = [0u8; 64];
                write_u32_le(&mut entry, 0, sh.sh_name);
                write_u32_le(&mut entry, 4, sh.sh_type);
                write_u64_le(&mut entry, 8, sh.sh_flags);
                write_u64_le(&mut entry, 16, sh.sh_addr);
                write_u64_le(&mut entry, 24, sh.sh_offset);
                write_u64_le(&mut entry, 32, sh.sh_size);
                write_u32_le(&mut entry, 40, sh.sh_link);
                write_u32_le(&mut entry, 44, sh.sh_info);
                write_u64_le(&mut entry, 48, sh.sh_addralign);
                write_u64_le(&mut entry, 56, sh.sh_entsize);
                out.extend_from_slice(&entry);
            }
            ElfClass::Elf32 => {
                let mut entry = [0u8; 40];
                write_u32_le(&mut entry, 0, sh.sh_name);
                write_u32_le(&mut entry, 4, sh.sh_type);
                write_u32_le(&mut entry, 8, u32::try_from(sh.sh_flags).ok()?);
                write_u32_le(&mut entry, 12, u32::try_from(sh.sh_addr).ok()?);
                write_u32_le(&mut entry, 16, u32::try_from(sh.sh_offset).ok()?);
                write_u32_le(&mut entry, 20, u32::try_from(sh.sh_size).ok()?);
                write_u32_le(&mut entry, 24, sh.sh_link);
                write_u32_le(&mut entry, 28, sh.sh_info);
                write_u32_le(&mut entry, 32, u32::try_from(sh.sh_addralign).ok()?);
                write_u32_le(&mut entry, 36, u32::try_from(sh.sh_entsize).ok()?);
                out.extend_from_slice(&entry);
            }
        }
    }

    // Patch e_shoff, e_shnum, e_shstrndx in the ELF header.
    match elf.class {
        ElfClass::Elf64 => {
            write_u64_le(&mut out, 40, new_shoff);
            write_u16_le(&mut out, 60, new_shnum);
            write_u16_le(&mut out, 62, new_shstrndx);
        }
        ElfClass::Elf32 => {
            write_u32_le(&mut out, 32, u32::try_from(new_shoff).ok()?);
            write_u16_le(&mut out, 48, new_shnum);
            write_u16_le(&mut out, 50, new_shstrndx);
        }
    }

    if out.len() < bytes.len() {
        Some(out)
    } else {
        None
    }
}

/// Result of content-hash-cached ELF `.so` stripping on disk.
#[derive(Debug, Clone)]
pub struct StrippedElfFile {
    pub path: PathBuf,
    pub original_bytes: u64,
    pub stripped_bytes: u64,
}

/// Strips debug & static `SHT_SYMTAB` sections from `source_path` into a versioned BLAKE3 cache
/// under `cache_dir`.
///
/// Returns `None` when `source_path` is already stripped, non-ELF, or cannot be stripped cleanly.
pub fn strip_elf_file_cached(source_path: &Path, cache_dir: &Path) -> Option<StrippedElfFile> {
    let source_bytes = fs::read(source_path).ok()?;
    let original_bytes = source_bytes.len() as u64;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-elf-strip\0");
    hasher.update(&ELF_STRIP_CACHE_VERSION.to_le_bytes());
    hasher.update(&source_bytes);
    let key = hasher.finalize().to_hex();

    let clean_marker = cache_dir.join(format!("elf-strip-{key}.clean"));
    let stripped_file = cache_dir.join(format!("elf-strip-{key}.so"));
    if clean_marker.is_file() {
        return None;
    }
    if let Ok(meta) = fs::metadata(&stripped_file)
        && meta.is_file()
        && meta.len() > 0
        && meta.len() < original_bytes
    {
        return Some(StrippedElfFile {
            path: stripped_file,
            original_bytes,
            stripped_bytes: meta.len(),
        });
    }

    match strip_elf_shared_library(&source_bytes) {
        Some(stripped) => {
            let _ = fs::create_dir_all(cache_dir);
            crate::incremental::write_cache_bytes_atomic(&stripped_file, &stripped).ok()?;
            Some(StrippedElfFile {
                path: stripped_file,
                original_bytes,
                stripped_bytes: stripped.len() as u64,
            })
        }
        None => {
            let _ = fs::create_dir_all(cache_dir);
            let _ = crate::incremental::write_cache_bytes_atomic(&clean_marker, b"1");
            None
        }
    }
}

/// Summary of stripping unstripped `lib/*/*.so` entries inside an APK zip archive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ApkElfStripStats {
    pub stripped_count: usize,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

fn is_apk_native_so_entry(name: &str) -> bool {
    let mut parts = name.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("lib"), Some(abi), Some(file), None) if !abi.is_empty() && file.ends_with(".so")
    )
}

fn is_apk_v1_signature_entry(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("META-INF/")
        .or_else(|| name.strip_prefix("meta-inf/"))
    else {
        return false;
    };
    if rest.contains('/') {
        return false;
    }
    let upper = rest.to_ascii_uppercase();
    upper == "MANIFEST.MF"
        || upper.ends_with(".SF")
        || upper.ends_with(".RSA")
        || upper.ends_with(".DSA")
        || upper.ends_with(".EC")
}

/// Inspects `lib/*/*.so` entries inside `src_apk` and, if any contain strippable debug or static
/// `SHT_SYMTAB` sections, rewrites an unsigned APK to `dst_unsigned_apk` with those `.so` entries
/// stripped and all other non-signature entries raw-copied without recompression.
///
/// When every `.so` in `src_apk` is already stripped (for example when Gradle ran with an NDK),
/// `dst_unsigned_apk` is not created and `ApkElfStripStats::default()` (`stripped_count == 0`) is
/// returned.
pub fn strip_unstripped_so_in_apk_zip(
    src_apk: &Path,
    dst_unsigned_apk: &Path,
) -> Result<ApkElfStripStats> {
    let file = File::open(src_apk)
        .with_context(|| format!("opening APK for ELF strip scan: {}", src_apk.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("reading APK zip archive: {}", src_apk.display()))?;

    let mut candidate_sos: Vec<(String, CompressionMethod, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.into_owned();
        if !is_apk_native_so_entry(&name) {
            continue;
        }
        let mut buf = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
        entry.read_to_end(&mut buf)?;
        candidate_sos.push((name, entry.compression(), buf));
    }

    let stripped_entries: Vec<(String, CompressionMethod, u64, Vec<u8>)> = candidate_sos
        .into_par_iter()
        .filter_map(|(name, method, orig)| {
            let orig_len = orig.len() as u64;
            let stripped = strip_elf_shared_library(&orig)?;
            Some((name, method, orig_len, stripped))
        })
        .collect();

    if stripped_entries.is_empty() {
        return Ok(ApkElfStripStats::default());
    }

    let mut stats = ApkElfStripStats::default();
    let mut replacements: HashMap<String, (CompressionMethod, Vec<u8>)> =
        HashMap::with_capacity(stripped_entries.len());
    for (name, method, orig_len, stripped) in stripped_entries {
        stats.stripped_count += 1;
        stats.bytes_before += orig_len;
        stats.bytes_after += stripped.len() as u64;
        replacements.insert(name, (method, stripped));
    }

    if let Some(parent) = dst_unsigned_apk.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let out_file = File::create(dst_unsigned_apk).with_context(|| {
        format!(
            "creating stripped unsigned APK at {}",
            dst_unsigned_apk.display()
        )
    })?;
    let mut writer = ZipWriter::new(BufWriter::new(out_file));

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name()?.into_owned();
        if is_apk_v1_signature_entry(&name) {
            continue;
        }
        if let Some((method, stripped_bytes)) = replacements.get(&name) {
            let opts = SimpleFileOptions::default().compression_method(*method);
            writer.start_file(&name, opts)?;
            writer.write_all(stripped_bytes)?;
        } else {
            writer.raw_copy_file(entry)?;
        }
    }
    writer.finish()?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHT_NULL: u32 = 0;

    fn build_synthetic_elf64(
        e_type: u16,
        with_debug: bool,
        with_symtab: bool,
        with_comment: bool,
    ) -> Vec<u8> {
        let mut buf = vec![0u8; 64 + 56]; // Ehdr(64) + 1 Phdr(56)
        buf[0..4].copy_from_slice(ELF_MAGIC);
        buf[4] = ELFCLASS64;
        buf[5] = ELFDATA2LSB;
        buf[6] = 1; // EV_CURRENT
        write_u16_le(&mut buf, 16, e_type);
        write_u16_le(&mut buf, 18, 183); // EM_AARCH64
        write_u32_le(&mut buf, 20, 1);
        write_u64_le(&mut buf, 32, 64); // e_phoff
        write_u16_le(&mut buf, 52, 64); // e_ehsize
        write_u16_le(&mut buf, 54, 56); // e_phentsize
        write_u16_le(&mut buf, 56, 1); // e_phnum
        write_u16_le(&mut buf, 58, 64); // e_shentsize

        // Allocate .dynstr (SHF_ALLOC) and .dynsym (SHF_ALLOC, sh_link -> .dynstr) and .text
        let dynstr_off = buf.len() as u64;
        let dynstr_data = b"\0exported_fn\0";
        buf.extend_from_slice(dynstr_data);

        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let dynsym_off = buf.len() as u64;
        let dynsym_data = vec![0x11u8; 48];
        buf.extend_from_slice(&dynsym_data);

        let text_off = buf.len() as u64;
        let text_data = vec![0xd6u8; 256];
        buf.extend_from_slice(&text_data);

        let pt_load_end = buf.len() as u64;
        // Write PT_LOAD covering [0..pt_load_end]
        write_u32_le(&mut buf, 64, 1); // PT_LOAD
        write_u32_le(&mut buf, 68, 5); // PF_R | PF_X
        write_u64_le(&mut buf, 64 + 8, 0); // p_offset
        write_u64_le(&mut buf, 64 + 16, 0); // p_vaddr
        write_u64_le(&mut buf, 64 + 24, 0); // p_paddr
        write_u64_le(&mut buf, 64 + 32, pt_load_end); // p_filesz
        write_u64_le(&mut buf, 64 + 40, pt_load_end); // p_memsz
        write_u64_le(&mut buf, 64 + 48, 0x1000); // p_align

        let mut shstrtab = vec![0u8];
        let mut add_name = |name: &str| -> u32 {
            let off = shstrtab.len() as u32;
            shstrtab.extend_from_slice(name.as_bytes());
            shstrtab.push(0);
            off
        };

        let mut shdrs = Vec::new();
        // 0: SHT_NULL
        shdrs.push(SectionHeader {
            sh_name: 0,
            sh_type: SHT_NULL,
            sh_flags: 0,
            sh_addr: 0,
            sh_offset: 0,
            sh_size: 0,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 0,
            sh_entsize: 0,
        });
        // 1: .dynstr
        shdrs.push(SectionHeader {
            sh_name: add_name(".dynstr"),
            sh_type: SHT_STRTAB,
            sh_flags: SHF_ALLOC,
            sh_addr: dynstr_off,
            sh_offset: dynstr_off,
            sh_size: dynstr_data.len() as u64,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 1,
            sh_entsize: 0,
        });
        // 2: .dynsym (sh_link = 1)
        shdrs.push(SectionHeader {
            sh_name: add_name(".dynsym"),
            sh_type: 11, // SHT_DYNSYM
            sh_flags: SHF_ALLOC,
            sh_addr: dynsym_off,
            sh_offset: dynsym_off,
            sh_size: dynsym_data.len() as u64,
            sh_link: 1,
            sh_info: 1,
            sh_addralign: 8,
            sh_entsize: 24,
        });
        // 3: .text
        shdrs.push(SectionHeader {
            sh_name: add_name(".text"),
            sh_type: 1, // SHT_PROGBITS
            sh_flags: SHF_ALLOC | 0x4,
            sh_addr: text_off,
            sh_offset: text_off,
            sh_size: text_data.len() as u64,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 4,
            sh_entsize: 0,
        });

        if with_debug {
            let dbg_off = buf.len() as u64;
            let dbg_data = vec![0xABu8; 64 * 1024];
            buf.extend_from_slice(&dbg_data);
            shdrs.push(SectionHeader {
                sh_name: add_name(".debug_info"),
                sh_type: 1,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: dbg_off,
                sh_size: dbg_data.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });
        }

        if with_symtab {
            let str_off = buf.len() as u64;
            let str_data = vec![b'a'; 8192];
            buf.extend_from_slice(&str_data);
            let str_idx = shdrs.len() as u32;
            shdrs.push(SectionHeader {
                sh_name: add_name(".strtab"),
                sh_type: SHT_STRTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: str_off,
                sh_size: str_data.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });

            let sym_off = buf.len() as u64;
            let sym_data = vec![0x22u8; 16384];
            buf.extend_from_slice(&sym_data);
            shdrs.push(SectionHeader {
                sh_name: add_name(".symtab"),
                sh_type: SHT_SYMTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: sym_off,
                sh_size: sym_data.len() as u64,
                sh_link: str_idx,
                sh_info: 0,
                sh_addralign: 8,
                sh_entsize: 24,
            });
        }

        if with_comment {
            let c_off = buf.len() as u64;
            let c_data = b"clang version 18.0\0";
            buf.extend_from_slice(c_data);
            shdrs.push(SectionHeader {
                sh_name: add_name(".comment"),
                sh_type: 1,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: c_off,
                sh_size: c_data.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 1,
            });
        }

        let shstr_name = add_name(".shstrtab");
        let shstr_off = buf.len() as u64;
        buf.extend_from_slice(&shstrtab);
        let shstrndx = shdrs.len() as u16;
        shdrs.push(SectionHeader {
            sh_name: shstr_name,
            sh_type: SHT_STRTAB,
            sh_flags: 0,
            sh_addr: 0,
            sh_offset: shstr_off,
            sh_size: shstrtab.len() as u64,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 1,
            sh_entsize: 0,
        });

        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let shoff = buf.len() as u64;
        for sh in &shdrs {
            let mut e = [0u8; 64];
            write_u32_le(&mut e, 0, sh.sh_name);
            write_u32_le(&mut e, 4, sh.sh_type);
            write_u64_le(&mut e, 8, sh.sh_flags);
            write_u64_le(&mut e, 16, sh.sh_addr);
            write_u64_le(&mut e, 24, sh.sh_offset);
            write_u64_le(&mut e, 32, sh.sh_size);
            write_u32_le(&mut e, 40, sh.sh_link);
            write_u32_le(&mut e, 44, sh.sh_info);
            write_u64_le(&mut e, 48, sh.sh_addralign);
            write_u64_le(&mut e, 56, sh.sh_entsize);
            buf.extend_from_slice(&e);
        }

        write_u64_le(&mut buf, 40, shoff);
        write_u16_le(&mut buf, 60, shdrs.len() as u16);
        write_u16_le(&mut buf, 62, shstrndx);
        buf
    }

    #[test]
    fn strips_debug_and_symtab_while_preserving_alloc_segments_and_comment() {
        let bloated = build_synthetic_elf64(ET_DYN, true, true, true);
        assert!(elf_has_strippable_sections(&bloated));

        let stripped = strip_elf_shared_library(&bloated).expect("expected stripped ELF");
        assert!(
            stripped.len() + 80 * 1024 < bloated.len(),
            "stripped size {} should drop >80 KiB from {}",
            stripped.len(),
            bloated.len()
        );
        // Must be idempotent and valid ELF after stripping.
        assert!(!elf_has_strippable_sections(&stripped));
        assert!(strip_elf_shared_library(&stripped).is_none());

        let parsed = parse_elf_shared(&stripped).expect("stripped ELF must re-parse cleanly");
        assert_eq!(parsed.shdrs.len(), 6); // NULL, .dynstr, .dynsym, .text, .comment, .shstrtab
        let shstr = &parsed.shdrs[usize::from(parsed.e_shstrndx)];
        let names: Vec<&str> = parsed
            .shdrs
            .iter()
            .map(|sh| section_name(&stripped, shstr, sh.sh_name).unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["", ".dynstr", ".dynsym", ".text", ".comment", ".shstrtab"]
        );
        // .dynsym still links to .dynstr (index 1), and loaded segment bytes are identical.
        assert_eq!(parsed.shdrs[2].sh_link, 1);
        let load_end = parsed.phdrs[0].p_filesz as usize;
        assert_eq!(&stripped[64..load_end], &bloated[64..load_end]);
        // .comment payload preserved intact after repacking.
        let comment_sh = &parsed.shdrs[4];
        let c_start = comment_sh.sh_offset as usize;
        let c_end = c_start + comment_sh.sh_size as usize;
        assert_eq!(&stripped[c_start..c_end], b"clang version 18.0\0");
    }

    #[test]
    fn skips_already_stripped_and_non_dyn_and_non_elf() {
        let clean = build_synthetic_elf64(ET_DYN, false, false, true);
        assert!(!elf_has_strippable_sections(&clean));
        assert!(strip_elf_shared_library(&clean).is_none());

        let exec_elf = build_synthetic_elf64(2 /* ET_EXEC */, true, true, false);
        assert!(!elf_has_strippable_sections(&exec_elf));
        assert!(strip_elf_shared_library(&exec_elf).is_none());

        assert!(strip_elf_shared_library(b"not an elf file").is_none());
    }

    fn build_synthetic_elf32(with_debug: bool, with_symtab: bool) -> Vec<u8> {
        let mut buf = vec![0u8; 52 + 32]; // Ehdr(52) + 1 Phdr(32)
        buf[0..4].copy_from_slice(ELF_MAGIC);
        buf[4] = ELFCLASS32;
        buf[5] = ELFDATA2LSB;
        buf[6] = 1;
        write_u16_le(&mut buf, 16, ET_DYN);
        write_u16_le(&mut buf, 18, 40); // EM_ARM
        write_u32_le(&mut buf, 20, 1);
        write_u32_le(&mut buf, 28, 52); // e_phoff
        write_u16_le(&mut buf, 40, 52); // e_ehsize
        write_u16_le(&mut buf, 42, 32); // e_phentsize
        write_u16_le(&mut buf, 44, 1); // e_phnum
        write_u16_le(&mut buf, 46, 40); // e_shentsize

        let dynstr_off = buf.len() as u64;
        buf.extend_from_slice(b"\0arm_fn\0");
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        let dynsym_off = buf.len() as u64;
        buf.extend_from_slice(&[0x22u8; 32]);
        let pt_load_end = buf.len() as u64;

        write_u32_le(&mut buf, 52, 1); // PT_LOAD
        write_u32_le(&mut buf, 52 + 4, 0); // p_offset
        write_u32_le(&mut buf, 52 + 8, 0); // p_vaddr
        write_u32_le(&mut buf, 52 + 12, 0); // p_paddr
        write_u32_le(&mut buf, 52 + 16, pt_load_end as u32); // p_filesz
        write_u32_le(&mut buf, 52 + 20, pt_load_end as u32); // p_memsz
        write_u32_le(&mut buf, 52 + 24, 5); // PF_R | PF_X
        write_u32_le(&mut buf, 52 + 28, 0x1000);

        let mut shstrtab = vec![0u8];
        let mut add_name = |name: &str| -> u32 {
            let off = shstrtab.len() as u32;
            shstrtab.extend_from_slice(name.as_bytes());
            shstrtab.push(0);
            off
        };

        let mut shdrs = vec![
            SectionHeader {
                sh_name: 0,
                sh_type: SHT_NULL,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: 0,
                sh_size: 0,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 0,
                sh_entsize: 0,
            },
            SectionHeader {
                sh_name: add_name(".dynstr"),
                sh_type: SHT_STRTAB,
                sh_flags: SHF_ALLOC,
                sh_addr: dynstr_off,
                sh_offset: dynstr_off,
                sh_size: 8,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            },
            SectionHeader {
                sh_name: add_name(".dynsym"),
                sh_type: 11, // SHT_DYNSYM
                sh_flags: SHF_ALLOC,
                sh_addr: dynsym_off,
                sh_offset: dynsym_off,
                sh_size: 32,
                sh_link: 1,
                sh_info: 1,
                sh_addralign: 4,
                sh_entsize: 16,
            },
        ];

        if with_debug {
            let off = buf.len() as u64;
            buf.extend_from_slice(&vec![0xabu8; 8192]);
            shdrs.push(SectionHeader {
                sh_name: add_name(".debug_info"),
                sh_type: 1,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: off,
                sh_size: 8192,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });
        }
        if with_symtab {
            let str_off = buf.len() as u64;
            let str_data = b"\0internal_arm_sym\0".repeat(32);
            buf.extend_from_slice(&str_data);
            let str_idx = shdrs.len() as u32;
            shdrs.push(SectionHeader {
                sh_name: add_name(".strtab"),
                sh_type: SHT_STRTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: str_off,
                sh_size: str_data.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
            let sym_off = buf.len() as u64;
            buf.extend_from_slice(&vec![0x55u8; 4096]);
            shdrs.push(SectionHeader {
                sh_name: add_name(".symtab"),
                sh_type: SHT_SYMTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: sym_off,
                sh_size: 4096,
                sh_link: str_idx,
                sh_info: 1,
                sh_addralign: 4,
                sh_entsize: 16,
            });
        }

        // Add a zero-sized non-alloc section positioned after dropped sections to verify offset clamping.
        let empty_off = buf.len() as u64;
        shdrs.push(SectionHeader {
            sh_name: add_name(".comment"),
            sh_type: 1,
            sh_flags: 0,
            sh_addr: 0,
            sh_offset: empty_off,
            sh_size: 0,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 1,
            sh_entsize: 0,
        });

        let shstr_off = buf.len() as u64;
        let shstr_name = add_name(".shstrtab");
        buf.extend_from_slice(&shstrtab);
        let shstr_idx = shdrs.len() as u16;
        shdrs.push(SectionHeader {
            sh_name: shstr_name,
            sh_type: SHT_STRTAB,
            sh_flags: 0,
            sh_addr: 0,
            sh_offset: shstr_off,
            sh_size: shstrtab.len() as u64,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 1,
            sh_entsize: 0,
        });

        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        let shoff = buf.len() as u32;
        for sh in &shdrs {
            let mut e = [0u8; 40];
            write_u32_le(&mut e, 0, sh.sh_name);
            write_u32_le(&mut e, 4, sh.sh_type);
            write_u32_le(&mut e, 8, sh.sh_flags as u32);
            write_u32_le(&mut e, 12, sh.sh_addr as u32);
            write_u32_le(&mut e, 16, sh.sh_offset as u32);
            write_u32_le(&mut e, 20, sh.sh_size as u32);
            write_u32_le(&mut e, 24, sh.sh_link);
            write_u32_le(&mut e, 28, sh.sh_info);
            write_u32_le(&mut e, 32, sh.sh_addralign as u32);
            write_u32_le(&mut e, 36, sh.sh_entsize as u32);
            buf.extend_from_slice(&e);
        }
        write_u32_le(&mut buf, 32, shoff);
        write_u16_le(&mut buf, 48, shdrs.len() as u16);
        write_u16_le(&mut buf, 50, shstr_idx);
        buf
    }

    #[test]
    fn strips_elf32_shared_library_and_clamps_empty_non_alloc_offsets() {
        let bloated = build_synthetic_elf32(true, true);
        assert!(elf_has_strippable_sections(&bloated));
        let stripped = strip_elf_shared_library(&bloated).expect("ELF32 should strip");
        assert!(stripped.len() < 1024, "got {} bytes", stripped.len());
        assert!(!elf_has_strippable_sections(&stripped));
        let parsed = parse_elf_shared(&stripped).expect("stripped ELF32 must parse");
        assert_eq!(parsed.class, ElfClass::Elf32);
        // Every section offset must stay within file bounds.
        for sh in &parsed.shdrs {
            assert!(sh.sh_offset <= stripped.len() as u64);
        }
        assert_eq!(
            &stripped[52..parsed.phdrs[0].p_filesz as usize],
            &bloated[52..parsed.phdrs[0].p_filesz as usize]
        );
    }

    #[test]
    fn strips_apk_zip_so_entries_preserving_assets_and_removing_v1_signatures() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_elf_strip_apk_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let src_apk = tmp.join("in.apk");
        let dst_apk = tmp.join("out.apk");

        let bloated_so = build_synthetic_elf64(ET_DYN, true, true, true);
        let clean_so = build_synthetic_elf64(ET_DYN, false, false, true);
        let asset_payload = b"unchanged-asset-data-0123456789".repeat(32);

        {
            let f = File::create(&src_apk).unwrap();
            let mut zw = ZipWriter::new(f);
            let deflated =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zw.start_file("lib/arm64-v8a/libbloated.so", deflated)
                .unwrap();
            zw.write_all(&bloated_so).unwrap();
            zw.start_file("lib/arm64-v8a/libclean.so", stored).unwrap();
            zw.write_all(&clean_so).unwrap();
            zw.start_file("assets/unbound/data.bin", deflated).unwrap();
            zw.write_all(&asset_payload).unwrap();
            zw.start_file("META-INF/MANIFEST.MF", deflated).unwrap();
            zw.write_all(b"Manifest-Version: 1.0\n").unwrap();
            zw.start_file("META-INF/CERT.SF", deflated).unwrap();
            zw.write_all(b"Signature-Version: 1.0\n").unwrap();
            zw.start_file("META-INF/CERT.RSA", deflated).unwrap();
            zw.write_all(b"fake-sig").unwrap();
            zw.start_file("META-INF/services/com.example.Provider", deflated)
                .unwrap();
            zw.write_all(b"com.example.Impl\n").unwrap();
            zw.finish().unwrap();
        }

        let stats = strip_unstripped_so_in_apk_zip(&src_apk, &dst_apk).unwrap();
        assert_eq!(stats.stripped_count, 1);
        assert_eq!(stats.bytes_before, bloated_so.len() as u64);
        assert!(stats.bytes_after < stats.bytes_before);

        {
            let mut za = ZipArchive::new(File::open(&dst_apk).unwrap()).unwrap();
            assert!(za.by_name("META-INF/MANIFEST.MF").is_err());
            assert!(za.by_name("META-INF/CERT.SF").is_err());
            assert!(za.by_name("META-INF/CERT.RSA").is_err());
            assert!(za.by_name("META-INF/services/com.example.Provider").is_ok());

            let mut out_bloated = Vec::new();
            {
                let mut e = za.by_name("lib/arm64-v8a/libbloated.so").unwrap();
                assert_eq!(e.compression(), CompressionMethod::Deflated);
                e.read_to_end(&mut out_bloated).unwrap();
            }
            assert!(!elf_has_strippable_sections(&out_bloated));

            let mut out_clean = Vec::new();
            {
                let mut e = za.by_name("lib/arm64-v8a/libclean.so").unwrap();
                assert_eq!(e.compression(), CompressionMethod::Stored);
                e.read_to_end(&mut out_clean).unwrap();
            }
            assert_eq!(out_clean, clean_so);

            let mut out_asset = Vec::new();
            za.by_name("assets/unbound/data.bin")
                .unwrap()
                .read_to_end(&mut out_asset)
                .unwrap();
            assert_eq!(out_asset, asset_payload);
        }

        // Running a second time on the stripped APK must be a fast no-op.
        let dst_apk_2 = tmp.join("out2.apk");
        let stats2 = strip_unstripped_so_in_apk_zip(&dst_apk, &dst_apk_2).unwrap();
        assert_eq!(stats2.stripped_count, 0);
        assert!(!dst_apk_2.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn remaps_android_rela_sh_info_and_handles_sht_group_and_kept_symtab_links() {
        let build_custom_elf64 = |extra_shdr_kind: &str| -> Vec<u8> {
            let mut buf = vec![0u8; 64 + 56];
            buf[0..4].copy_from_slice(ELF_MAGIC);
            buf[4] = ELFCLASS64;
            buf[5] = ELFDATA2LSB;
            buf[6] = 1;
            write_u16_le(&mut buf, 16, ET_DYN);
            write_u16_le(&mut buf, 18, 183);
            write_u32_le(&mut buf, 20, 1);
            write_u64_le(&mut buf, 32, 64);
            write_u16_le(&mut buf, 52, 64);
            write_u16_le(&mut buf, 54, 56);
            write_u16_le(&mut buf, 56, 1);
            write_u16_le(&mut buf, 58, 64);

            let text_off = 0x100usize;
            buf.resize(text_off, 0);
            buf.extend_from_slice(&[0xc0, 0x03, 0x5f, 0xd6].repeat(64));
            let load_end = buf.len() as u64;
            write_u32_le(&mut buf, 64, 1); // PT_LOAD
            write_u32_le(&mut buf, 68, 5);
            write_u64_le(&mut buf, 72, 0);
            write_u64_le(&mut buf, 80, 0);
            write_u64_le(&mut buf, 88, 0);
            write_u64_le(&mut buf, 96, load_end);
            write_u64_le(&mut buf, 104, load_end);
            write_u64_le(&mut buf, 112, 0x1000);

            let mut shstrtab = vec![0u8];
            let mut add_name = |name: &str| -> u32 {
                let off = shstrtab.len() as u32;
                shstrtab.extend_from_slice(name.as_bytes());
                shstrtab.push(0);
                off
            };

            let mut shdrs: Vec<SectionHeader> = vec![SectionHeader {
                sh_name: 0,
                sh_type: SHT_NULL,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: 0,
                sh_size: 0,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 0,
                sh_entsize: 0,
            }];

            // Section 1: .debug_info (dropped) precedes kept sections to force index remapping.
            let dbg_off = if extra_shdr_kind == "overlap_pt_load" {
                0x80u64 // inside PT_LOAD [0..load_end]
            } else {
                let o = buf.len() as u64;
                buf.extend_from_slice(&vec![0xab; 512]);
                o
            };
            shdrs.push(SectionHeader {
                sh_name: add_name(".debug_info"),
                sh_type: 1,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: dbg_off,
                sh_size: 512.min(load_end - dbg_off),
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });

            // Section 2: .text (kept, SHF_ALLOC) — shifts from index 2 to index 1 after drop.
            shdrs.push(SectionHeader {
                sh_name: add_name(".text"),
                sh_type: 1,
                sh_flags: SHF_ALLOC | 0x4,
                sh_addr: text_off as u64,
                sh_offset: text_off as u64,
                sh_size: 256,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 16,
                sh_entsize: 0,
            });

            // Section 3: .strtab, Section 4: .symtab
            let str_off = buf.len() as u64;
            let str_data = b"\0func\0";
            buf.extend_from_slice(str_data);
            shdrs.push(SectionHeader {
                sh_name: add_name(".strtab"),
                sh_type: SHT_STRTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: str_off,
                sh_size: str_data.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });
            let sym_off = buf.len() as u64;
            buf.extend_from_slice(&[0u8; 48]);
            shdrs.push(SectionHeader {
                sh_name: add_name(".symtab"),
                sh_type: SHT_SYMTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: sym_off,
                sh_size: 48,
                sh_link: 3,
                sh_info: 0,
                sh_addralign: 8,
                sh_entsize: 24,
            });

            match extra_shdr_kind {
                "android_rela" => {
                    // Kept non-alloc SHT_ANDROID_RELA referencing .text (old idx 2 -> new idx 1)
                    // without SHF_INFO_LINK set.
                    let off = buf.len() as u64;
                    buf.extend_from_slice(b"APS2\x00\x00\x00\x00");
                    shdrs.push(SectionHeader {
                        sh_name: add_name(".rela.text"),
                        sh_type: SHT_ANDROID_RELA,
                        sh_flags: 0,
                        sh_addr: 0,
                        sh_offset: off,
                        sh_size: 8,
                        sh_link: 0,
                        sh_info: 2,
                        sh_addralign: 8,
                        sh_entsize: 1,
                    });
                }
                "kept_links_symtab" => {
                    // Kept .note section whose sh_link points to .symtab (idx 4), which must
                    // transitively un-drop both .symtab (idx 4) and .strtab (idx 3).
                    let off = buf.len() as u64;
                    buf.extend_from_slice(b"NOTE1234");
                    shdrs.push(SectionHeader {
                        sh_name: add_name(".note.custom"),
                        sh_type: 7,
                        sh_flags: 0,
                        sh_addr: 0,
                        sh_offset: off,
                        sh_size: 8,
                        sh_link: 4,
                        sh_info: 0,
                        sh_addralign: 4,
                        sh_entsize: 0,
                    });
                }
                "sht_group" => {
                    let off = buf.len() as u64;
                    buf.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
                    shdrs.push(SectionHeader {
                        sh_name: add_name(".group"),
                        sh_type: SHT_GROUP,
                        sh_flags: 0,
                        sh_addr: 0,
                        sh_offset: off,
                        sh_size: 8,
                        sh_link: 0,
                        sh_info: 0,
                        sh_addralign: 4,
                        sh_entsize: 4,
                    });
                }
                _ => {}
            }

            let shstr_name = add_name(".shstrtab");
            let shstr_off = buf.len() as u64;
            buf.extend_from_slice(&shstrtab);
            let shstrndx = shdrs.len() as u16;
            shdrs.push(SectionHeader {
                sh_name: shstr_name,
                sh_type: SHT_STRTAB,
                sh_flags: 0,
                sh_addr: 0,
                sh_offset: shstr_off,
                sh_size: shstrtab.len() as u64,
                sh_link: 0,
                sh_info: 0,
                sh_addralign: 1,
                sh_entsize: 0,
            });

            while !buf.len().is_multiple_of(8) {
                buf.push(0);
            }
            let shoff = buf.len() as u64;
            for sh in &shdrs {
                let mut e = [0u8; 64];
                write_u32_le(&mut e, 0, sh.sh_name);
                write_u32_le(&mut e, 4, sh.sh_type);
                write_u64_le(&mut e, 8, sh.sh_flags);
                write_u64_le(&mut e, 16, sh.sh_addr);
                write_u64_le(&mut e, 24, sh.sh_offset);
                write_u64_le(&mut e, 32, sh.sh_size);
                write_u32_le(&mut e, 40, sh.sh_link);
                write_u32_le(&mut e, 44, sh.sh_info);
                write_u64_le(&mut e, 48, sh.sh_addralign);
                write_u64_le(&mut e, 56, sh.sh_entsize);
                buf.extend_from_slice(&e);
            }
            write_u64_le(&mut buf, 40, shoff);
            write_u16_le(&mut buf, 60, shdrs.len() as u16);
            write_u16_le(&mut buf, 62, shstrndx);
            buf
        };

        // 1) SHT_ANDROID_RELA sh_info remaps old .text index 2 -> new index 1.
        let android_rela = build_custom_elf64("android_rela");
        let stripped = strip_elf_shared_library(&android_rela).expect("should strip");
        let parsed = parse_elf_shared(&stripped).unwrap();
        let rela_sh = parsed
            .shdrs
            .iter()
            .find(|s| s.sh_type == SHT_ANDROID_RELA)
            .expect("SHT_ANDROID_RELA kept");
        assert_eq!(
            rela_sh.sh_info, 1,
            "SHT_ANDROID_RELA sh_info must remap 2 -> 1"
        );

        // 2) Kept section linking to .symtab transitively un-drops .symtab and .strtab.
        let linked = build_custom_elf64("kept_links_symtab");
        let stripped_linked =
            strip_elf_shared_library(&linked).expect("should still drop .debug_info");
        let parsed_linked = parse_elf_shared(&stripped_linked).unwrap();
        assert!(parsed_linked.shdrs.iter().any(|s| s.sh_type == SHT_SYMTAB));
        let note_sh = parsed_linked
            .shdrs
            .iter()
            .find(|s| s.sh_type == 7)
            .expect(".note.custom kept");
        assert_eq!(
            parsed_linked.shdrs[note_sh.sh_link as usize].sh_type,
            SHT_SYMTAB
        );

        // 3) Kept SHT_GROUP must cause safe refusal (None).
        let with_group = build_custom_elf64("sht_group");
        assert!(strip_elf_shared_library(&with_group).is_none());

        // 4) Dropped section overlapping PT_LOAD (sh_offset < alloc_end) must refuse (None).
        let overlapping = build_custom_elf64("overlap_pt_load");
        assert!(strip_elf_shared_library(&overlapping).is_none());
    }
}
