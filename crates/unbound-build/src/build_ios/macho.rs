use super::finalize::clear_xcode_phase_env;
use super::physx::ios_clang_target_triple;
use super::plugins::*;
use super::*;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

/// Pure-Rust Mach-O header inspection for `MH_DYLIB` (`filetype == 6`) across thin 32/64-bit and
/// universal (fat) Mach-O binaries, working identically on Linux, Windows, and macOS without `file`.
pub(super) fn is_macho_dylib(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    const MH_DYLIB: u32 = 6;

    fn check_thin(file: &mut fs::File, offset: u64) -> bool {
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return false;
        }
        let mut hdr = [0u8; 16];
        if file.read_exact(&mut hdr).is_err() {
            return false;
        }
        let magic_be = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let filetype = match magic_be {
            MACHO_MH_MAGIC | MACHO_MH_MAGIC_64 => {
                u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]])
            }
            MACHO_MH_CIGAM | MACHO_MH_CIGAM_64 => {
                u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]])
            }
            _ => return false,
        };
        filetype == MH_DYLIB
    }

    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    let magic_be = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    match magic_be {
        MACHO_MH_MAGIC | MACHO_MH_MAGIC_64 | MACHO_MH_CIGAM | MACHO_MH_CIGAM_64 => {
            check_thin(&mut file, 0)
        }
        MACHO_FAT_MAGIC => {
            let nfat = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).min(32);
            for i in 0..nfat {
                let entry_off = 8u64 + u64::from(i) * 20;
                if file.seek(SeekFrom::Start(entry_off)).is_err() {
                    break;
                }
                let mut arch = [0u8; 20];
                if file.read_exact(&mut arch).is_err() {
                    break;
                }
                let slice_off = u32::from_be_bytes([arch[8], arch[9], arch[10], arch[11]]) as u64;
                if check_thin(&mut file, slice_off) {
                    return true;
                }
            }
            false
        }
        MACHO_FAT_MAGIC_64 => {
            let nfat = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).min(32);
            for i in 0..nfat {
                let entry_off = 8u64 + u64::from(i) * 32;
                if file.seek(SeekFrom::Start(entry_off)).is_err() {
                    break;
                }
                let mut arch = [0u8; 32];
                if file.read_exact(&mut arch).is_err() {
                    break;
                }
                let slice_off = u64::from_be_bytes([
                    arch[8], arch[9], arch[10], arch[11], arch[12], arch[13], arch[14], arch[15],
                ]);
                if check_thin(&mut file, slice_off) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

/// Returns `true` if an `.xcframework` contains a dynamically linked `.framework` binary
/// (which iOS requires to be copied into `App.app/Frameworks/` at runtime).
pub(super) fn xcframework_is_dynamic(xcframework_dir: &Path) -> bool {
    for entry in WalkDir::new(xcframework_dir)
        .max_depth(3)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_dir()
            && entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("framework"))
            && let Some(stem) = entry.path().file_stem().and_then(|s| s.to_str())
        {
            let bin = entry.path().join(stem);
            if bin.is_file() && is_macho_dylib(&bin) {
                return true;
            }
        }
    }
    false
}

pub(super) const MACHO_MH_MAGIC: u32 = 0xfeed_face;
pub(super) const MACHO_MH_CIGAM: u32 = 0xcefa_edfe;
pub(super) const MACHO_MH_MAGIC_64: u32 = 0xfeed_facf;
pub(super) const MACHO_MH_CIGAM_64: u32 = 0xcffa_edfe;
pub(super) const MACHO_FAT_MAGIC: u32 = 0xcafe_babe;
pub(super) const MACHO_FAT_MAGIC_64: u32 = 0xcafe_babf;
pub(super) const MACHO_CPU_TYPE_ARM64: u32 = 0x0100_000c;
pub(super) const MACHO_LC_SEGMENT: u32 = 0x0000_0001;
pub(super) const MACHO_LC_SYMTAB: u32 = 0x0000_0002;
pub(super) const MACHO_LC_SEGMENT_64: u32 = 0x0000_0019;
pub(super) const MACHO_LC_VERSION_MIN_IPHONEOS: u32 = 0x0000_0025;
pub(super) const MACHO_LC_SOURCE_VERSION: u32 = 0x0000_002a;
pub(super) const MACHO_LC_BUILD_VERSION: u32 = 0x0000_0032;
pub(super) const MACHO_PLATFORM_IOS: u32 = 2;
pub(super) const MACHO_PLATFORM_IOSSIMULATOR: u32 = 7;
pub(super) const MACHO_N_STAB: u8 = 0xe0;
pub(super) const MACHO_N_TYPE: u8 = 0x0e;
pub(super) const MACHO_N_EXT: u8 = 0x01;
pub(super) const MACHO_N_UNDF: u8 = 0x00;
pub(super) const MACHO_N_WEAK_REF: u16 = 0x0040;
pub(super) const MACHO_N_WEAK_DEF: u16 = 0x0080;

pub(super) fn read_u16_endian(bytes: &[u8], little_endian: bool) -> u16 {
    let arr = [bytes[0], bytes[1]];
    if little_endian {
        u16::from_le_bytes(arr)
    } else {
        u16::from_be_bytes(arr)
    }
}

pub(super) fn read_u32_endian(bytes: &[u8], little_endian: bool) -> u32 {
    let arr = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if little_endian {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    }
}

pub(super) fn read_fat_slices(file: &mut fs::File, file_len: u64) -> Option<Vec<(u32, u64, u64)>> {
    use std::io::{Read, Seek, SeekFrom};

    if file.seek(SeekFrom::Start(0)).is_err() {
        return None;
    }
    let mut head = [0u8; 8];
    if file.read_exact(&mut head).is_err() {
        return None;
    }
    let magic_be = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    match magic_be {
        MACHO_FAT_MAGIC => {
            let nfat = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).min(64);
            let mut slices = Vec::with_capacity(nfat as usize);
            for i in 0..nfat {
                let entry_off = 8u64 + u64::from(i) * 20;
                if file.seek(SeekFrom::Start(entry_off)).is_err() {
                    break;
                }
                let mut arch = [0u8; 20];
                if file.read_exact(&mut arch).is_err() {
                    break;
                }
                let cputype = u32::from_be_bytes([arch[0], arch[1], arch[2], arch[3]]);
                let offset = u32::from_be_bytes([arch[8], arch[9], arch[10], arch[11]]) as u64;
                let size = u32::from_be_bytes([arch[12], arch[13], arch[14], arch[15]]) as u64;
                if offset <= file_len {
                    slices.push((cputype, offset, size.min(file_len - offset)));
                }
            }
            Some(slices)
        }
        MACHO_FAT_MAGIC_64 => {
            let nfat = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).min(64);
            let mut slices = Vec::with_capacity(nfat as usize);
            for i in 0..nfat {
                let entry_off = 8u64 + u64::from(i) * 32;
                if file.seek(SeekFrom::Start(entry_off)).is_err() {
                    break;
                }
                let mut arch = [0u8; 32];
                if file.read_exact(&mut arch).is_err() {
                    break;
                }
                let cputype = u32::from_be_bytes([arch[0], arch[1], arch[2], arch[3]]);
                let offset = u64::from_be_bytes([
                    arch[8], arch[9], arch[10], arch[11], arch[12], arch[13], arch[14], arch[15],
                ]);
                let size = u64::from_be_bytes([
                    arch[16], arch[17], arch[18], arch[19], arch[20], arch[21], arch[22], arch[23],
                ]);
                if offset <= file_len {
                    slices.push((cputype, offset, size.min(file_len - offset)));
                }
            }
            Some(slices)
        }
        _ => None,
    }
}

pub(super) fn for_each_ar_member(
    file: &mut fs::File,
    ar_offset: u64,
    ar_size: u64,
    mut f: impl FnMut(&mut fs::File, u64, u64) -> bool,
) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    if ar_size < 8 || file.seek(SeekFrom::Start(ar_offset)).is_err() {
        return false;
    }
    let mut magic = [0u8; 8];
    if file.read_exact(&mut magic).is_err() || &magic != b"!<arch>\n" {
        return false;
    }
    let ar_end = ar_offset.saturating_add(ar_size);
    let mut pos = ar_offset + 8;
    while pos.saturating_add(60) <= ar_end {
        if file.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 60];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        if hdr[58] != b'`' || hdr[59] != b'\n' {
            break;
        }
        let Ok(size_str) = std::str::from_utf8(&hdr[48..58]) else {
            break;
        };
        let Ok(member_size) = size_str.trim().parse::<u64>() else {
            break;
        };
        let Some(payload_start) = pos.checked_add(60) else {
            break;
        };
        let Some(payload_end) = payload_start.checked_add(member_size) else {
            break;
        };
        if payload_end > ar_end {
            break;
        }

        let raw_name = std::str::from_utf8(&hdr[0..16]).unwrap_or_default().trim();
        let (name_owned, data_start, data_size) = if let Some(ext_str) =
            raw_name.strip_prefix("#1/")
            && let Ok(ext_len) = ext_str.parse::<u64>()
            && ext_len <= member_size
            && ext_len <= 4096
        {
            let mut name_buf = vec![0u8; ext_len as usize];
            let name = if file.read_exact(&mut name_buf).is_ok() {
                let nul = name_buf
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(name_buf.len());
                String::from_utf8_lossy(&name_buf[..nul]).into_owned()
            } else {
                String::new()
            };
            (name, payload_start + ext_len, member_size - ext_len)
        } else {
            (raw_name.to_string(), payload_start, member_size)
        };

        let is_symtab =
            name_owned.starts_with("__.SYMDEF") || name_owned == "/" || name_owned == "//";
        if !is_symtab && data_size >= 28 && !f(file, data_start, data_size) {
            break;
        }

        let aligned_size = member_size.saturating_add(member_size & 1);
        let Some(next_pos) = payload_start.checked_add(aligned_size) else {
            break;
        };
        pos = next_pos;
    }
    true
}

/// Returns `true` when `bytes` begins with an LLVM bitcode wrapper (`0x0B17C0DE` little-endian)
/// or raw LLVM bitcode (`"BC\xC0\xDE"`) header.
pub(super) fn is_llvm_bitcode_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (bytes[0..4] == [0xDE, 0xC0, 0x17, 0x0B] || bytes[0..4] == [b'B', b'C', 0xC0, 0xDE])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MachoArm64Check {
    NotMacho,
    OtherArch,
    LlvmBitcode,
    Arm64 { has_sim: bool, has_device: bool },
}

pub(super) fn inspect_macho_arm64_sim_support(
    file: &mut fs::File,
    offset: u64,
    size: u64,
) -> MachoArm64Check {
    use std::io::{Read, Seek, SeekFrom};

    if size < 4 || file.seek(SeekFrom::Start(offset)).is_err() {
        return MachoArm64Check::NotMacho;
    }
    let mut hdr = [0u8; 32];
    let to_read = size.min(32) as usize;
    if file.read_exact(&mut hdr[..to_read]).is_err() {
        return MachoArm64Check::NotMacho;
    }
    if is_llvm_bitcode_magic(&hdr[..to_read]) {
        return MachoArm64Check::LlvmBitcode;
    }
    if to_read < 28 {
        return MachoArm64Check::NotMacho;
    }
    let magic_be = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let (little_endian, hdr_len) = match magic_be {
        MACHO_MH_MAGIC => (false, 28usize),
        MACHO_MH_CIGAM => (true, 28usize),
        MACHO_MH_MAGIC_64 if to_read >= 32 => (false, 32usize),
        MACHO_MH_CIGAM_64 if to_read >= 32 => (true, 32usize),
        _ => return MachoArm64Check::NotMacho,
    };
    let cputype = read_u32_endian(&hdr[4..8], little_endian);
    if cputype != MACHO_CPU_TYPE_ARM64 {
        return MachoArm64Check::OtherArch;
    }
    let ncmds = read_u32_endian(&hdr[16..20], little_endian);
    let sizeofcmds = read_u32_endian(&hdr[20..24], little_endian) as usize;
    let avail = usize::try_from(size.saturating_sub(hdr_len as u64)).unwrap_or(usize::MAX);
    let cmd_bytes_len = sizeofcmds.min(avail).min(16 * 1024 * 1024);
    if file.seek(SeekFrom::Start(offset + hdr_len as u64)).is_err() {
        return MachoArm64Check::Arm64 {
            has_sim: false,
            has_device: false,
        };
    }
    let mut cmds = vec![0u8; cmd_bytes_len];
    if file.read_exact(&mut cmds).is_err() {
        return MachoArm64Check::Arm64 {
            has_sim: false,
            has_device: false,
        };
    }
    let mut has_sim = false;
    let mut has_device = false;
    let mut pos = 0usize;
    for _ in 0..ncmds {
        if pos.checked_add(8).is_none_or(|end| end > cmds.len()) {
            break;
        }
        let cmd = read_u32_endian(&cmds[pos..pos + 4], little_endian);
        let cmdsize = read_u32_endian(&cmds[pos + 4..pos + 8], little_endian) as usize;
        let Some(next_pos) = pos.checked_add(cmdsize) else {
            break;
        };
        if cmdsize < 8 || next_pos > cmds.len() {
            break;
        }
        if cmd == MACHO_LC_BUILD_VERSION && cmdsize >= 12 {
            let platform = read_u32_endian(&cmds[pos + 8..pos + 12], little_endian);
            if platform == MACHO_PLATFORM_IOSSIMULATOR {
                has_sim = true;
            } else if platform == MACHO_PLATFORM_IOS {
                has_device = true;
            }
        } else if cmd == MACHO_LC_VERSION_MIN_IPHONEOS {
            has_device = true;
        }
        pos = next_pos;
    }
    MachoArm64Check::Arm64 {
        has_sim,
        has_device,
    }
}

pub(super) fn slice_supports_ios_simulator_arm64(
    file: &mut fs::File,
    offset: u64,
    size: u64,
) -> bool {
    let mut found_macho = false;
    let mut found_arm64 = false;
    let mut has_device_only = false;

    let is_ar = for_each_ar_member(file, offset, size, |f, m_off, m_size| {
        match inspect_macho_arm64_sim_support(f, m_off, m_size) {
            MachoArm64Check::NotMacho => {}
            MachoArm64Check::OtherArch => {
                found_macho = true;
            }
            MachoArm64Check::LlvmBitcode => {
                found_macho = true;
                has_device_only = true;
                return false;
            }
            MachoArm64Check::Arm64 {
                has_sim: s,
                has_device: d,
            } => {
                found_macho = true;
                found_arm64 = true;
                // Stop scanning as soon as a device-only arm64 object is found.
                if d && !s {
                    has_device_only = true;
                    return false;
                }
            }
        }
        true
    });
    if is_ar {
        if !found_macho {
            return true;
        }
        if !found_arm64 {
            return false;
        }
        return !has_device_only;
    }

    match inspect_macho_arm64_sim_support(file, offset, size) {
        MachoArm64Check::NotMacho => true,
        MachoArm64Check::OtherArch | MachoArm64Check::LlvmBitcode => false,
        MachoArm64Check::Arm64 {
            has_sim,
            has_device,
        } => has_sim || !has_device,
    }
}

pub(super) struct MachoExtSym<'a> {
    pub(super) name: &'a str,
    pub(super) is_defined: bool,
    pub(super) is_text: bool,
    pub(super) is_weak_ref: bool,
    pub(super) is_weak_def: bool,
}

/// Shared pure-Rust Mach-O external entry visitor.
/// Invokes `visitor` for every non-STAB external entry in `LC_SYMTAB` without external tools.
pub(super) fn visit_macho_ext_symbols(
    file: &mut fs::File,
    offset: u64,
    size: u64,
    visitor: &mut impl FnMut(MachoExtSym<'_>),
) {
    use std::io::{Read, Seek, SeekFrom};

    if size < 28 || file.seek(SeekFrom::Start(offset)).is_err() {
        return;
    }
    let mut hdr = [0u8; 32];
    let to_read = (size as usize).min(32);
    if file.read_exact(&mut hdr[..to_read]).is_err() {
        return;
    }
    let magic_be = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let (little_endian, is_64, hdr_len) = match magic_be {
        MACHO_MH_MAGIC => (false, false, 28usize),
        MACHO_MH_CIGAM => (true, false, 28usize),
        MACHO_MH_MAGIC_64 if to_read >= 32 => (false, true, 32usize),
        MACHO_MH_CIGAM_64 if to_read >= 32 => (true, true, 32usize),
        _ => return,
    };
    let ncmds = read_u32_endian(&hdr[16..20], little_endian);
    let sizeofcmds = read_u32_endian(&hdr[20..24], little_endian) as usize;
    let avail = usize::try_from(size.saturating_sub(hdr_len as u64)).unwrap_or(usize::MAX);
    let cmd_bytes_len = sizeofcmds.min(avail).min(16 * 1024 * 1024);
    if file.seek(SeekFrom::Start(offset + hdr_len as u64)).is_err() {
        return;
    }
    let mut cmds = vec![0u8; cmd_bytes_len];
    if file.read_exact(&mut cmds).is_err() {
        return;
    }

    let mut symtab_info: Option<(u64, u32, u64, usize)> = None;
    let mut section_is_text: Vec<bool> = Vec::new();
    let mut pos = 0usize;
    for _ in 0..ncmds {
        if pos.checked_add(8).is_none_or(|end| end > cmds.len()) {
            break;
        }
        let cmd = read_u32_endian(&cmds[pos..pos + 4], little_endian);
        let cmdsize = read_u32_endian(&cmds[pos + 4..pos + 8], little_endian) as usize;
        let Some(next_pos) = pos.checked_add(cmdsize) else {
            break;
        };
        if cmdsize < 8 || next_pos > cmds.len() {
            break;
        }
        if cmd == MACHO_LC_SEGMENT && cmdsize >= 56 {
            let nsects = read_u32_endian(&cmds[pos + 48..pos + 52], little_endian) as usize;
            let mut s_pos = pos + 56;
            for _ in 0..nsects {
                if s_pos + 68 > next_pos {
                    break;
                }
                let seg = &cmds[s_pos + 16..s_pos + 32];
                section_is_text.push(seg.starts_with(b"__TEXT\0"));
                s_pos += 68;
            }
        } else if cmd == MACHO_LC_SEGMENT_64 && cmdsize >= 72 {
            let nsects = read_u32_endian(&cmds[pos + 64..pos + 68], little_endian) as usize;
            let mut s_pos = pos + 72;
            for _ in 0..nsects {
                if s_pos + 80 > next_pos {
                    break;
                }
                let seg = &cmds[s_pos + 16..s_pos + 32];
                section_is_text.push(seg.starts_with(b"__TEXT\0"));
                s_pos += 80;
            }
        } else if cmd == MACHO_LC_SYMTAB && cmdsize >= 24 {
            let symoff = read_u32_endian(&cmds[pos + 8..pos + 12], little_endian) as u64;
            let nsyms = read_u32_endian(&cmds[pos + 12..pos + 16], little_endian);
            let stroff = read_u32_endian(&cmds[pos + 16..pos + 20], little_endian) as u64;
            let strsize = read_u32_endian(&cmds[pos + 20..pos + 24], little_endian) as usize;
            symtab_info = Some((symoff, nsyms, stroff, strsize));
        }
        pos = next_pos;
    }
    let Some((symoff, nsyms, stroff, strsize)) = symtab_info else {
        return;
    };
    let entry_size = if is_64 { 16usize } else { 12usize };
    let Some(syms_bytes_len) = (nsyms as usize).checked_mul(entry_size) else {
        return;
    };
    if symoff.saturating_add(syms_bytes_len as u64) > size
        || stroff.saturating_add(strsize as u64) > size
        || syms_bytes_len > 64 * 1024 * 1024
        || strsize > 64 * 1024 * 1024
    {
        return;
    }
    let mut sym_buf = vec![0u8; syms_bytes_len];
    let mut str_buf = vec![0u8; strsize];
    if file.seek(SeekFrom::Start(offset + symoff)).is_err()
        || file.read_exact(&mut sym_buf).is_err()
        || file.seek(SeekFrom::Start(offset + stroff)).is_err()
        || file.read_exact(&mut str_buf).is_err()
    {
        return;
    }

    for chunk in sym_buf.chunks_exact(entry_size) {
        let n_type = chunk[4];
        if (n_type & MACHO_N_STAB) != 0 || (n_type & MACHO_N_EXT) == 0 {
            continue;
        }
        let is_undef_type = (n_type & MACHO_N_TYPE) == MACHO_N_UNDF;
        let has_nonzero_value = chunk[8..entry_size].iter().any(|&b| b != 0);
        // Tentative/common definitions encode N_UNDF with non-zero size in n_value.
        let is_defined = !is_undef_type || has_nonzero_value;
        let n_sect = chunk[5] as usize;
        let n_desc = read_u16_endian(&chunk[6..8], little_endian);
        let n_strx = read_u32_endian(&chunk[0..4], little_endian) as usize;
        if n_strx >= str_buf.len() {
            continue;
        }
        let tail = &str_buf[n_strx..];
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        let Ok(sym_str) = std::str::from_utf8(&tail[..end]) else {
            continue;
        };
        let is_text =
            !(n_sect > 0 && n_sect <= section_is_text.len() && !section_is_text[n_sect - 1]);
        visitor(MachoExtSym {
            name: sym_str,
            is_defined,
            is_text,
            is_weak_ref: (n_desc & MACHO_N_WEAK_REF) != 0,
            is_weak_def: (n_desc & MACHO_N_WEAK_DEF) != 0,
        });
    }
}

/// Shared pure-Rust Mach-O defined external export visitor.
/// Invokes `visitor(name, is_text_section)` for every non-STAB, defined external entry in
/// `LC_SYMTAB` without external tools (`nm`/`otool`).
pub(super) fn visit_defined_macho_exports(
    file: &mut fs::File,
    offset: u64,
    size: u64,
    visitor: &mut impl FnMut(&str, bool),
) {
    visit_macho_ext_symbols(file, offset, size, &mut |sym| {
        if sym.is_defined {
            visitor(sym.name, sym.is_text);
        }
    });
}

/// Visits defined external Mach-O exports across thin, fat/universal (visiting arm64 first and
/// then peer slices so incomplete arm64 slices still expose exports from peer slices), and `ar`
/// static-archive binaries.
pub(super) fn visit_defined_binary_exports(path: &Path, visitor: &mut impl FnMut(&str, bool)) {
    let Ok(mut file) = fs::File::open(path) else {
        return;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    let mut ranges: Vec<(u64, u64)> = if let Some(slices) = read_fat_slices(&mut file, file_len) {
        let mut ordered: Vec<(u64, u64)> = slices
            .iter()
            .copied()
            .filter(|(cpu, _, _)| *cpu == MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        ordered.extend(
            slices
                .into_iter()
                .filter(|(cpu, _, _)| *cpu != MACHO_CPU_TYPE_ARM64)
                .map(|(_, off, sz)| (off, sz)),
        );
        ordered
    } else {
        vec![(0, file_len)]
    };

    for (slice_off, slice_size) in ranges.drain(..) {
        let is_ar = for_each_ar_member(&mut file, slice_off, slice_size, |f, m_off, m_size| {
            visit_defined_macho_exports(f, m_off, m_size, visitor);
            true
        });
        if !is_ar {
            visit_defined_macho_exports(&mut file, slice_off, slice_size, visitor);
        }
    }
}

/// Checks whether an `arm64` static archive slice inside a universal binary is complete relative to
/// peer architecture slices (e.g. `x86_64`).
///
/// Some universal simulator static libraries ship a truncated `arm64` slice containing only thin
/// wrapper objects while omitting the core engine objects present in `x86_64`. When any unresolved
/// external reference in the `arm64` slice is strongly defined in a peer slice of the same archive,
/// the `arm64` slice cannot link cleanly and must be treated as unsupported for arm64 Simulator.
pub(super) fn arm64_ar_slice_is_complete_against_peers(
    file: &mut fs::File,
    arm64_offset: u64,
    arm64_size: u64,
    peer_slices: &[(u64, u64)],
) -> bool {
    if peer_slices.is_empty() {
        return true;
    }
    let mut arm64_defined = HashSet::<String>::new();
    let mut arm64_undef = HashSet::<String>::new();
    let is_ar = for_each_ar_member(file, arm64_offset, arm64_size, |f, m_off, m_size| {
        visit_macho_ext_symbols(f, m_off, m_size, &mut |sym| {
            if sym.is_defined {
                arm64_defined.insert(sym.name.to_string());
            } else if !sym.is_weak_ref {
                arm64_undef.insert(sym.name.to_string());
            }
        });
        true
    });
    if !is_ar {
        return true;
    }
    arm64_undef.retain(|name| !arm64_defined.contains(name));
    if arm64_undef.is_empty() {
        return true;
    }

    for &(peer_off, peer_sz) in peer_slices {
        let mut missing_from_arm64 = false;
        let _ = for_each_ar_member(file, peer_off, peer_sz, |f, m_off, m_size| {
            visit_macho_ext_symbols(f, m_off, m_size, &mut |sym| {
                if !missing_from_arm64
                    && sym.is_defined
                    && !sym.is_weak_def
                    && arm64_undef.contains(sym.name)
                {
                    missing_from_arm64 = true;
                }
            });
            !missing_from_arm64
        });
        if missing_from_arm64 {
            return false;
        }
    }
    true
}

pub(super) fn extract_defined_sim_exports_from_binary(
    path: &Path,
    out: &mut BTreeMap<String, SimExportKind>,
) {
    visit_defined_binary_exports(path, &mut |sym_str, is_text| {
        if let Some(cls) = sym_str
            .strip_prefix("_OBJC_CLASS_$_")
            .or_else(|| sym_str.strip_prefix("_OBJC_METACLASS_$_"))
            && is_valid_c_ident(cls)
        {
            // `@implementation <cls>` defines both class and metaclass linker entries; register
            // both so subclassing a skipped Objective-C class also resolves cleanly.
            out.entry(format!("_OBJC_CLASS_$_{cls}"))
                .or_insert(SimExportKind::ObjcClass);
            out.entry(format!("_OBJC_METACLASS_$_{cls}"))
                .or_insert(SimExportKind::ObjcClass);
        } else if filter_stubbable_c_export(sym_str).is_some() {
            let kind = if is_text {
                SimExportKind::CFunc
            } else {
                SimExportKind::CData
            };
            out.entry(sym_str.to_string()).or_insert(kind);
        }
    });
}

/// Pure-Rust Mach-O / `ar` export extractor for skipped iOS static archives, working identically
/// on Linux, macOS, and Windows without invoking `nm`.
pub(super) fn extract_defined_c_exports_from_archive(path: &Path, out: &mut BTreeSet<String>) {
    visit_defined_binary_exports(path, &mut |sym_str, _| {
        if let Some(c_name) = filter_stubbable_c_export(sym_str) {
            out.insert(c_name.to_string());
        }
    });
}

pub(super) fn xcframework_plist_supports_ios_simulator_arm64(plist: &str) -> bool {
    // Check each library <dict> entry independently so an xcframework containing device `arm64`
    // plus simulator `x86_64`, or tvos/watchos simulator `arm64`, does not false-positive.
    let mut found_dict = false;
    for segment in plist.split("<dict>").skip(1) {
        let block = segment.split("</dict>").next().unwrap_or(segment);
        if block.contains("<key>SupportedPlatform</key>") {
            found_dict = true;
            if block.contains("<string>ios</string>")
                && block.contains("<string>simulator</string>")
                && block.contains("<string>arm64</string>")
            {
                return true;
            }
        }
    }
    if found_dict {
        return false;
    }
    plist.contains("<string>ios</string>")
        && plist.contains("<string>simulator</string>")
        && plist.contains("<string>arm64</string>")
}

/// Checks whether a prebuilt native iOS binary plugin (`.a`, `.dylib`, `.framework`,
/// `.xcframework`) contains an `arm64` slice built for `iOS-simulator` (`PLATFORM_IOSSIMULATOR`).
/// Pure-Rust Mach-O and `ar` inspection works identically on Linux, macOS, and Windows.
pub(super) fn binary_supports_ios_simulator_arm64(path: &Path, kind: IosPluginKind) -> bool {
    if kind == IosPluginKind::XcFramework {
        let info = path.join("Info.plist");
        if let Ok(text) = fs::read_to_string(&info) {
            return xcframework_plist_supports_ios_simulator_arm64(&text);
        }
        return true;
    }
    let bin_path = if kind == IosPluginKind::Framework {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let inner = path.join(stem);
        if inner.is_file() {
            inner
        } else {
            return true;
        }
    } else {
        path.to_path_buf()
    };

    let Ok(mut file) = fs::File::open(&bin_path) else {
        return true;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return true;
    };
    if let Some(slices) = read_fat_slices(&mut file, file_len) {
        let arm64_slices: Vec<(u64, u64)> = slices
            .iter()
            .copied()
            .filter(|(cpu, _, _)| *cpu == MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        if arm64_slices.is_empty() {
            return false;
        }
        let peer_slices: Vec<(u64, u64)> = slices
            .into_iter()
            .filter(|(cpu, _, _)| *cpu != MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        return arm64_slices.into_iter().any(|(off, sz)| {
            slice_supports_ios_simulator_arm64(&mut file, off, sz)
                && arm64_ar_slice_is_complete_against_peers(&mut file, off, sz, &peer_slices)
        });
    }
    slice_supports_ios_simulator_arm64(&mut file, 0, file_len)
}

/// Checks whether a Mach-O member slice in a static archive is a 64-bit `arm64` object whose
/// platform tag can be safely retagged in-place for Apple Silicon iOS Simulator
/// (`LC_BUILD_VERSION` with `PLATFORM_IOS`/`PLATFORM_IOSSIMULATOR`, or legacy 16-byte
/// `LC_VERSION_MIN_IPHONEOS`), or an LLVM bitcode member when `allow_bitcode_recompile` is enabled.
pub(super) fn inspect_macho_arm64_retaggable(
    file: &mut fs::File,
    offset: u64,
    size: u64,
    allow_bitcode_recompile: bool,
) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};

    if size < 4 || file.seek(SeekFrom::Start(offset)).is_err() {
        return None;
    }
    let mut hdr = [0u8; 32];
    let to_read = size.min(32) as usize;
    if file.read_exact(&mut hdr[..to_read]).is_err() {
        return None;
    }
    if is_llvm_bitcode_magic(&hdr[..to_read]) {
        // Legacy iOS static plugins compiled with `-fembed-bitcode` / `-flto` store LLVM bitcode
        // members; during full macOS builds (`allow_bitcode_recompile`), Xcode's `clang -x ir`
        // recompiles them to native `arm64` iOS Simulator Mach-O objects. Portable Xcode exports
        // keep `allow_bitcode_recompile == false` so they stay pure Rust and host-identical.
        return Some(allow_bitcode_recompile);
    }
    if to_read < 32 {
        return None;
    }
    let magic_be = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let little_endian = match magic_be {
        MACHO_MH_MAGIC_64 => false,
        MACHO_MH_CIGAM_64 => true,
        MACHO_MH_MAGIC | MACHO_MH_CIGAM => return Some(false),
        _ => return None,
    };
    let cputype = read_u32_endian(&hdr[4..8], little_endian);
    if cputype != MACHO_CPU_TYPE_ARM64 {
        return Some(false);
    }
    let ncmds = read_u32_endian(&hdr[16..20], little_endian);
    let sizeofcmds = read_u32_endian(&hdr[20..24], little_endian) as usize;
    let avail = usize::try_from(size.saturating_sub(32)).unwrap_or(usize::MAX);
    let cmd_bytes_len = sizeofcmds.min(avail).min(16 * 1024 * 1024);
    let mut cmds = vec![0u8; cmd_bytes_len];
    if file.read_exact(&mut cmds).is_err() {
        return Some(false);
    }
    let mut has_retaggable_tag = false;
    let mut pos = 0usize;
    for _ in 0..ncmds {
        if pos.checked_add(8).is_none_or(|end| end > cmds.len()) {
            break;
        }
        let cmd = read_u32_endian(&cmds[pos..pos + 4], little_endian);
        let cmdsize = read_u32_endian(&cmds[pos + 4..pos + 8], little_endian) as usize;
        let Some(next_pos) = pos.checked_add(cmdsize) else {
            break;
        };
        if cmdsize < 8 || next_pos > cmds.len() {
            break;
        }
        if cmd == MACHO_LC_BUILD_VERSION && cmdsize >= 12 {
            let platform = read_u32_endian(&cmds[pos + 8..pos + 12], little_endian);
            if platform == MACHO_PLATFORM_IOS || platform == MACHO_PLATFORM_IOSSIMULATOR {
                has_retaggable_tag = true;
            }
        } else if cmd == MACHO_LC_VERSION_MIN_IPHONEOS && cmdsize == 16 {
            has_retaggable_tag = true;
        }
        pos = next_pos;
    }
    Some(has_retaggable_tag)
}

pub(super) fn ar_slice_is_retaggable_arm64(
    file: &mut fs::File,
    offset: u64,
    size: u64,
    allow_bitcode_recompile: bool,
) -> bool {
    let mut found_member = false;
    let mut all_retaggable = true;
    let is_ar = for_each_ar_member(file, offset, size, |f, m_off, m_size| {
        if let Some(ok) = inspect_macho_arm64_retaggable(f, m_off, m_size, allow_bitcode_recompile)
        {
            found_member = true;
            if !ok {
                all_retaggable = false;
                return false;
            }
        }
        true
    });
    is_ar && found_member && all_retaggable
}

/// Checks whether a static archive (`.a`, thin or universal) contains a complete `arm64` archive
/// slice whose Mach-O members can be safely retagged (or bitcode-recompiled when
/// `allow_bitcode_recompile` is true) for Apple Silicon iOS Simulator (`PLATFORM_IOSSIMULATOR`).
pub(super) fn archive_has_retaggable_iphoneos_arm64(
    path: &Path,
    allow_bitcode_recompile: bool,
) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if let Some(slices) = read_fat_slices(&mut file, file_len) {
        let arm64_slices: Vec<(u64, u64)> = slices
            .iter()
            .copied()
            .filter(|(cpu, _, _)| *cpu == MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        if arm64_slices.is_empty() {
            return false;
        }
        let peer_slices: Vec<(u64, u64)> = slices
            .into_iter()
            .filter(|(cpu, _, _)| *cpu != MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        return arm64_slices.into_iter().any(|(off, sz)| {
            ar_slice_is_retaggable_arm64(&mut file, off, sz, allow_bitcode_recompile)
                && arm64_ar_slice_is_complete_against_peers(&mut file, off, sz, &peer_slices)
        });
    }
    ar_slice_is_retaggable_arm64(&mut file, 0, file_len, allow_bitcode_recompile)
}

/// When an `iphonesimulator` static archive lacks a complete `arm64` Simulator slice, looks for a
/// sibling `iphoneos` static archive at the matching relative subpath (e.g.
/// `.../iphonesimulator/Profile/libFoo.a` -> `.../iphoneos/Profile/libFoo.a`) with a complete,
/// retaggable `arm64` slice.
pub(super) fn find_sibling_iphoneos_arm64_archive(
    path: &Path,
    allow_bitcode_recompile: bool,
) -> Option<PathBuf> {
    let components: Vec<std::ffi::OsString> = path
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    let sim_idx = components.iter().rposition(|c| {
        c.to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("iphonesimulator"))
    })?;
    for replacement in ["iphoneos", "iPhoneOS"] {
        let mut candidate = PathBuf::new();
        for (i, comp) in components.iter().enumerate() {
            if i == sim_idx {
                candidate.push(replacement);
            } else {
                candidate.push(comp);
            }
        }
        if candidate.is_file()
            && archive_has_retaggable_iphoneos_arm64(&candidate, allow_bitcode_recompile)
        {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn write_u32_endian(bytes: &mut [u8], value: u32, little_endian: bool) {
    let encoded = if little_endian {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    };
    bytes[0..4].copy_from_slice(&encoded);
}

pub(super) fn retag_macho64_arm64_member_in_place(buf: &mut [u8]) -> usize {
    if buf.len() < 32 {
        return 0;
    }
    let magic_be = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let little_endian = match magic_be {
        MACHO_MH_MAGIC_64 => false,
        MACHO_MH_CIGAM_64 => true,
        _ => return 0,
    };
    if read_u32_endian(&buf[4..8], little_endian) != MACHO_CPU_TYPE_ARM64 {
        return 0;
    }
    let ncmds = read_u32_endian(&buf[16..20], little_endian);
    let sizeofcmds = read_u32_endian(&buf[20..24], little_endian) as usize;
    let cmd_end = 32usize.saturating_add(sizeofcmds).min(buf.len());
    let mut pos = 32usize;
    let mut changed = 0usize;
    for _ in 0..ncmds {
        if pos.checked_add(8).is_none_or(|end| end > cmd_end) {
            break;
        }
        let cmd = read_u32_endian(&buf[pos..pos + 4], little_endian);
        let cmdsize = read_u32_endian(&buf[pos + 4..pos + 8], little_endian) as usize;
        let Some(next_pos) = pos.checked_add(cmdsize) else {
            break;
        };
        if cmdsize < 8 || next_pos > cmd_end {
            break;
        }
        if cmd == MACHO_LC_BUILD_VERSION && cmdsize >= 12 {
            let platform = read_u32_endian(&buf[pos + 8..pos + 12], little_endian);
            if platform == MACHO_PLATFORM_IOS {
                write_u32_endian(
                    &mut buf[pos + 8..pos + 12],
                    MACHO_PLATFORM_IOSSIMULATOR,
                    little_endian,
                );
                changed += 1;
            }
        } else if cmd == MACHO_LC_VERSION_MIN_IPHONEOS && cmdsize == 16 {
            // Mach-O has no 16-byte simulator counterpart for legacy `LC_VERSION_MIN_IPHONEOS`
            // (unlike `LC_BUILD_VERSION`). Replacing it in-place with a canonical 16-byte
            // `LC_SOURCE_VERSION` (version=0) strips the device-only tag on relocatable `.o`
            // archive members so Apple's linker links them cleanly for `iOS-simulator`.
            write_u32_endian(
                &mut buf[pos..pos + 4],
                MACHO_LC_SOURCE_VERSION,
                little_endian,
            );
            buf[pos + 8..pos + 16].fill(0);
            changed += 1;
        }
        pos = next_pos;
    }
    changed
}

pub(super) fn is_macho64_arm64_member(buf: &[u8]) -> bool {
    if buf.len() < 32 {
        return false;
    }
    let magic_be = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let little_endian = match magic_be {
        MACHO_MH_MAGIC_64 => false,
        MACHO_MH_CIGAM_64 => true,
        _ => return false,
    };
    read_u32_endian(&buf[4..8], little_endian) == MACHO_CPU_TYPE_ARM64
}

pub(super) fn archive_contains_llvm_bitcode(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    let ranges: Vec<(u64, u64)> = if let Some(slices) = read_fat_slices(&mut file, file_len) {
        slices
            .into_iter()
            .filter(|(cpu, _, _)| *cpu == MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect()
    } else {
        vec![(0, file_len)]
    };
    for (off, sz) in ranges {
        let mut found_bc = false;
        let _ = for_each_ar_member(&mut file, off, sz, |f, m_off, m_size| {
            use std::io::{Read, Seek, SeekFrom};
            if m_size >= 4 && f.seek(SeekFrom::Start(m_off)).is_ok() {
                let mut hdr = [0u8; 4];
                if f.read_exact(&mut hdr).is_ok() && is_llvm_bitcode_magic(&hdr) {
                    found_bc = true;
                    return false;
                }
            }
            true
        });
        if found_bc {
            return true;
        }
    }
    false
}

/// Copies a static archive (`.a`, thinning to `arm64` if universal) to `dest` and retags every
/// `arm64` Mach-O member's `LC_BUILD_VERSION` platform from `PLATFORM_IOS` (2) to
/// `PLATFORM_IOSSIMULATOR` (7) in place without modifying the source archive (or recompiles LLVM
/// bitcode members for `iphonesimulator` using `deployment_target` on full macOS builds).
pub(super) fn copy_and_retag_archive_for_ios_simulator(
    src: &Path,
    dest: &Path,
    deployment_target: &str,
    allow_bitcode_recompile: bool,
) -> Result<usize> {
    let mut file =
        fs::File::open(src).with_context(|| format!("opening archive {}", src.display()))?;
    let file_len = file
        .metadata()
        .with_context(|| format!("stat archive {}", src.display()))?
        .len();
    let slice_range = if let Some(slices) = read_fat_slices(&mut file, file_len) {
        let arm64_slices: Vec<(u64, u64)> = slices
            .iter()
            .copied()
            .filter(|(cpu, _, _)| *cpu == MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        let peer_slices: Vec<(u64, u64)> = slices
            .into_iter()
            .filter(|(cpu, _, _)| *cpu != MACHO_CPU_TYPE_ARM64)
            .map(|(_, off, sz)| (off, sz))
            .collect();
        arm64_slices
            .into_iter()
            .find(|&(off, sz)| {
                ar_slice_is_retaggable_arm64(&mut file, off, sz, allow_bitcode_recompile)
                    && arm64_ar_slice_is_complete_against_peers(&mut file, off, sz, &peer_slices)
            })
            .with_context(|| {
                format!(
                    "no complete retaggable arm64 slice in universal archive {}",
                    src.display()
                )
            })?
    } else {
        (0, file_len)
    };

    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(slice_range.0))?;
    let slice_len = usize::try_from(slice_range.1).context("archive slice size overflow")?;
    let mut data = vec![0u8; slice_len];
    file.read_exact(&mut data)
        .with_context(|| format!("reading arm64 slice of {}", src.display()))?;

    if !data.starts_with(b"!<arch>\n") {
        bail!("expected ar archive header in {}", src.display());
    }

    let mut pos = 8usize;
    let mut member_spans: Vec<(usize, usize)> = Vec::new();
    let mut has_bitcode = false;
    while pos.checked_add(60).is_some_and(|end| end <= data.len()) {
        let hdr = &data[pos..pos + 60];
        if hdr[58] != b'`' || hdr[59] != b'\n' {
            break;
        }
        let raw_name = std::str::from_utf8(&hdr[0..16]).unwrap_or("").trim();
        let Ok(member_size) = std::str::from_utf8(&hdr[48..58])
            .unwrap_or("")
            .trim()
            .parse::<usize>()
        else {
            break;
        };
        let payload_start = pos + 60;
        let Some(payload_end) = payload_start.checked_add(member_size) else {
            break;
        };
        if payload_end > data.len() {
            break;
        }
        let (data_start, is_symtab) = if let Some(ext) = raw_name.strip_prefix("#1/") {
            let ext_len = ext.trim().parse::<usize>().unwrap_or(0).min(member_size);
            let name_bytes = &data[payload_start..payload_start + ext_len];
            let nul = name_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_bytes.len());
            let name = std::str::from_utf8(&name_bytes[..nul]).unwrap_or("");
            (
                payload_start + ext_len,
                name.starts_with("__.SYMDEF") || name == "/" || name == "//",
            )
        } else {
            (
                payload_start,
                raw_name.starts_with("__.SYMDEF") || raw_name == "/" || raw_name == "//",
            )
        };
        if !is_symtab && data_start < payload_end {
            if is_llvm_bitcode_magic(&data[data_start..payload_end]) {
                has_bitcode = true;
            }
            member_spans.push((data_start, payload_end));
        }
        let aligned = member_size.saturating_add(member_size & 1);
        let Some(next_pos) = payload_start.checked_add(aligned) else {
            break;
        };
        pos = next_pos;
    }

    if has_bitcode {
        if !allow_bitcode_recompile {
            bail!(
                "LLVM bitcode archive {} cannot be recompiled outside full macOS Simulator builds",
                src.display()
            );
        }
        return recompile_bitcode_arm64_archive_for_ios_simulator(
            src,
            dest,
            &data,
            &member_spans,
            deployment_target,
        );
    }

    let mut retagged_members = 0usize;
    for (start, end) in member_spans {
        retagged_members += retag_macho64_arm64_member_in_place(&mut data[start..end]);
    }

    fs::write(dest, &data)
        .with_context(|| format!("writing retagged simulator archive {}", dest.display()))?;
    Ok(retagged_members)
}

/// Recompiles LLVM bitcode members (and retags any `arm64` Mach-O members) from an `arm64` static
/// archive into native `arm64-apple-ios<deployment_target>-simulator` Mach-O objects and repacks
/// them with `libtool`.
pub(super) fn recompile_bitcode_arm64_archive_for_ios_simulator(
    src: &Path,
    dest: &Path,
    ar_data: &[u8],
    member_spans: &[(usize, usize)],
    deployment_target: &str,
) -> Result<usize> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static BITCODE_RETAG_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    if member_spans.is_empty() {
        bail!(
            "no archive members found while recompiling LLVM bitcode archive {}",
            src.display()
        );
    }
    let seq = BITCODE_RETAG_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_ios_bc_retag_{}_{}",
        std::process::id(),
        seq
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    let target_triple = ios_clang_target_triple(IosSdk::Simulator, deployment_target);

    let result = (|| -> Result<usize> {
        let mut work_items: Vec<(usize, PathBuf, PathBuf, bool)> =
            Vec::with_capacity(member_spans.len());
        for (idx, &(start, end)) in member_spans.iter().enumerate() {
            let member = &ar_data[start..end];
            let is_bc = is_llvm_bitcode_magic(member);
            if !is_bc && !is_macho64_arm64_member(member) {
                // Skip non-object archive metadata members so `libtool -static` only sees object files.
                continue;
            }
            let in_path = tmp_dir.join(format!("m_{idx:04}.in"));
            let out_path = tmp_dir.join(format!("m_{idx:04}.o"));
            if is_bc {
                fs::write(&in_path, member)?;
            } else {
                let mut buf = member.to_vec();
                retag_macho64_arm64_member_in_place(&mut buf);
                fs::write(&out_path, &buf)?;
            }
            work_items.push((idx, in_path, out_path, is_bc));
        }
        if work_items.is_empty() {
            bail!(
                "no bitcode or arm64 Mach-O members found while recompiling {}",
                src.display()
            );
        }

        let bc_errors: Vec<String> = work_items
            .par_iter()
            .filter(|(_, _, _, is_bc)| *is_bc)
            .filter_map(|(idx, in_path, out_path, _)| {
                let mut cmd = Command::new("xcrun");
                clear_xcode_phase_env(&mut cmd);
                let status = cmd
                    .args([
                        "--sdk",
                        "iphonesimulator",
                        "clang",
                        "-x",
                        "ir",
                        "-target",
                        &target_triple,
                        "-O2",
                        "-Wno-override-module",
                        "-c",
                    ])
                    .arg(in_path)
                    .arg("-o")
                    .arg(out_path)
                    .output();
                match status {
                    Ok(out) if out.status.success() => None,
                    Ok(out) => Some(format!(
                        "member #{idx}: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    )),
                    Err(e) => Some(format!("member #{idx}: failed to spawn xcrun clang: {e}")),
                }
            })
            .collect();
        if !bc_errors.is_empty() {
            bail!(
                "failed to recompile LLVM bitcode archive {} for iOS Simulator: {}",
                src.display(),
                bc_errors.join("; ")
            );
        }

        let mut cmd = Command::new("xcrun");
        clear_xcode_phase_env(&mut cmd);
        cmd.args(["libtool", "-static", "-o"]).arg(dest);
        for (_, _, out_path, _) in &work_items {
            cmd.arg(out_path);
        }
        let out = cmd
            .output()
            .with_context(|| format!("running xcrun libtool for {}", dest.display()))?;
        if !out.status.success() {
            bail!(
                "xcrun libtool failed for {}: {}",
                dest.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(work_items.len())
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    result
}
