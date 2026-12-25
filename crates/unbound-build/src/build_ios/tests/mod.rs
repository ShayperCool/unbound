use super::aot::*;
use super::finalize::*;
use super::macho::*;
use super::macho_reloc::*;
use super::pbxproj_sanitize::*;
use super::physx::*;
use super::pipeline::*;
use super::plugins::*;
use super::pods::*;
use super::resources::*;
use super::scripts::*;
use super::trim_roots::*;
use super::xcode_project::*;
use super::*;
use crate::ios_incremental::{blake3_file_hex, blake3_hex};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

mod macho_and_sanitize;
mod pods_and_plugins;
mod trim_and_aot;
mod xcode_and_pipeline;

fn make_synthetic_macho64_object(
    cputype: u32,
    platform: Option<u32>,
    legacy_iphoneos: bool,
    entries: &[(&str, u8)],
) -> Vec<u8> {
    let with_desc: Vec<(&str, u8, u16)> =
        entries.iter().map(|&(name, ty)| (name, ty, 0u16)).collect();
    make_synthetic_macho64_object_with_desc(cputype, platform, legacy_iphoneos, &with_desc)
}

fn make_synthetic_macho64_object_with_desc(
    cputype: u32,
    platform: Option<u32>,
    legacy_iphoneos: bool,
    entries: &[(&str, u8, u16)],
) -> Vec<u8> {
    let mut cmds = Vec::new();
    let mut ncmds = 0u32;
    if let Some(plat) = platform {
        cmds.extend_from_slice(&MACHO_LC_BUILD_VERSION.to_le_bytes());
        cmds.extend_from_slice(&24u32.to_le_bytes());
        cmds.extend_from_slice(&plat.to_le_bytes());
        cmds.extend_from_slice(&0x000d_0000u32.to_le_bytes());
        cmds.extend_from_slice(&0x0012_0000u32.to_le_bytes());
        cmds.extend_from_slice(&0u32.to_le_bytes());
        ncmds += 1;
    }
    if legacy_iphoneos {
        cmds.extend_from_slice(&MACHO_LC_VERSION_MIN_IPHONEOS.to_le_bytes());
        cmds.extend_from_slice(&16u32.to_le_bytes());
        cmds.extend_from_slice(&0x000c_0000u32.to_le_bytes());
        cmds.extend_from_slice(&0x000c_0000u32.to_le_bytes());
        ncmds += 1;
    }
    let mut symtab_bytes = Vec::new();
    let mut strtab_bytes = vec![0u8];
    if !entries.is_empty() {
        for &(name, n_type, n_desc) in entries {
            let strx = strtab_bytes.len() as u32;
            strtab_bytes.extend_from_slice(name.as_bytes());
            strtab_bytes.push(0);
            symtab_bytes.extend_from_slice(&strx.to_le_bytes());
            symtab_bytes.push(n_type);
            symtab_bytes.push(1); // n_sect
            symtab_bytes.extend_from_slice(&n_desc.to_le_bytes());
            symtab_bytes.extend_from_slice(&0u64.to_le_bytes());
        }
        ncmds += 1;
    }
    let symtab_cmd_size = if !entries.is_empty() { 24u32 } else { 0 };
    let sizeofcmds = cmds.len() as u32 + symtab_cmd_size;
    let symoff = 32u32 + sizeofcmds;
    let stroff = symoff + symtab_bytes.len() as u32;

    if !entries.is_empty() {
        cmds.extend_from_slice(&MACHO_LC_SYMTAB.to_le_bytes());
        cmds.extend_from_slice(&24u32.to_le_bytes());
        cmds.extend_from_slice(&symoff.to_le_bytes());
        cmds.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        cmds.extend_from_slice(&stroff.to_le_bytes());
        cmds.extend_from_slice(&(strtab_bytes.len() as u32).to_le_bytes());
    }

    let mut out = Vec::new();
    // MH_MAGIC_64 in little-endian (`0xcf, 0xfa, 0xed, 0xfe`) -> read as BE is MACHO_MH_CIGAM_64.
    out.extend_from_slice(&MACHO_MH_MAGIC_64.to_le_bytes());
    out.extend_from_slice(&cputype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // cpusubtype
    out.extend_from_slice(&1u32.to_le_bytes()); // MH_OBJECT
    out.extend_from_slice(&ncmds.to_le_bytes());
    out.extend_from_slice(&sizeofcmds.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&cmds);
    out.extend_from_slice(&symtab_bytes);
    out.extend_from_slice(&strtab_bytes);
    out
}

fn make_synthetic_ar_archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for &(name, data) in members {
        let (hdr_name, ext_name_bytes) = if name.len() > 16 || name.contains(' ') {
            let mut padded = name.as_bytes().to_vec();
            padded.push(0);
            while !padded.len().is_multiple_of(4) {
                padded.push(0);
            }
            (format!("#1/{}", padded.len()), padded)
        } else {
            (name.to_string(), Vec::new())
        };
        let total_size = ext_name_bytes.len() + data.len();
        let hdr = format!("{hdr_name:<16}0           0     0     100644  {total_size:<10}`\n");
        assert_eq!(hdr.len(), 60);
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(&ext_name_bytes);
        out.extend_from_slice(data);
        if total_size % 2 == 1 {
            out.push(b'\n');
        }
    }
    out
}

fn make_synthetic_fat_binary(slices: &[(u32, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MACHO_FAT_MAGIC.to_be_bytes());
    out.extend_from_slice(&(slices.len() as u32).to_be_bytes());
    let mut offset = (8 + slices.len() * 20) as u32;
    for &(cpu, data) in slices {
        out.extend_from_slice(&cpu.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes()); // cpusubtype
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes()); // align
        offset += data.len() as u32;
    }
    for &(_, data) in slices {
        out.extend_from_slice(data);
    }
    out
}

fn make_ranlib_valid_macho64_object(entries: &[&str]) -> Vec<u8> {
    const LC_SEGMENT_64: u32 = 0x19;
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;

    let mut symtab_bytes = Vec::new();
    let mut strtab_bytes = vec![0u8];
    for &name in entries {
        let strx = strtab_bytes.len() as u32;
        strtab_bytes.extend_from_slice(name.as_bytes());
        strtab_bytes.push(0);
        symtab_bytes.extend_from_slice(&strx.to_le_bytes());
        symtab_bytes.push(N_SECT_EXT);
        symtab_bytes.push(1); // section 1 (__TEXT,__text)
        symtab_bytes.extend_from_slice(&0u16.to_le_bytes());
        symtab_bytes.extend_from_slice(&0u64.to_le_bytes());
    }
    while !strtab_bytes.len().is_multiple_of(8) {
        strtab_bytes.push(0);
    }

    let seg_cmd_size = 72u32 + 80u32;
    let symtab_cmd_size = 24u32;
    let sizeofcmds = seg_cmd_size + symtab_cmd_size;
    let text_off = 32u32 + sizeofcmds;
    let text_bytes: [u8; 8] = [0x1f, 0x20, 0x03, 0xd5, 0xc0, 0x03, 0x5f, 0xd6];
    let symoff = text_off + text_bytes.len() as u32;
    let stroff = symoff + symtab_bytes.len() as u32;

    let mut out = Vec::new();
    out.extend_from_slice(&MACHO_MH_MAGIC_64.to_le_bytes());
    out.extend_from_slice(&MACHO_CPU_TYPE_ARM64.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // MH_OBJECT
    out.extend_from_slice(&2u32.to_le_bytes()); // LC_SEGMENT_64 + LC_SYMTAB
    out.extend_from_slice(&sizeofcmds.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    out.extend_from_slice(&LC_SEGMENT_64.to_le_bytes());
    out.extend_from_slice(&seg_cmd_size.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&(text_off as u64).to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&7u32.to_le_bytes());
    out.extend_from_slice(&5u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut sectname = [0u8; 16];
    sectname[..6].copy_from_slice(b"__text");
    let mut segname = [0u8; 16];
    segname[..6].copy_from_slice(b"__TEXT");
    out.extend_from_slice(&sectname);
    out.extend_from_slice(&segname);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&text_off.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0x8000_0400u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    out.extend_from_slice(&MACHO_LC_SYMTAB.to_le_bytes());
    out.extend_from_slice(&symtab_cmd_size.to_le_bytes());
    out.extend_from_slice(&symoff.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&stroff.to_le_bytes());
    out.extend_from_slice(&(strtab_bytes.len() as u32).to_le_bytes());

    out.extend_from_slice(&text_bytes);
    out.extend_from_slice(&symtab_bytes);
    out.extend_from_slice(&strtab_bytes);
    out
}
