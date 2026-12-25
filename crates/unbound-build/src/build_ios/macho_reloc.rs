use super::macho::*;
#[cfg(target_os = "macos")]
use anyhow::bail;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::Command;

/// Re-anchors 32-bit `ARM64_RELOC_SUBTRACTOR` relocations inside a 64-bit Mach-O relocatable
/// object when they subtract a section's base entry at offset `0`. Rewriting each subtrahend to
/// the nearest existing defined entry at or before `r_address` in the same section preserves the
/// exact relative target offset while reducing unique large addends well below Xcode's `ld_prime`
/// 20-bit large-addend index limit.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) fn reanchor_macho_arm64_subtractor_relocs(data: &mut [u8]) -> Result<usize> {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_SYMTAB: u32 = 0x02;
    const LC_SEGMENT_64: u32 = 0x19;
    const ARM64_RELOC_UNSIGNED: u32 = 0;
    const ARM64_RELOC_SUBTRACTOR: u32 = 1;
    const N_STAB: u8 = 0xe0;
    const N_TYPE: u8 = 0x0e;
    const N_SECT: u8 = 0x0e;
    const N_WEAK_DEF: u16 = 0x0080;

    if data.len() < 32 {
        return Ok(0);
    }
    let read_u16 = |buf: &[u8], o: usize| -> Result<u16> {
        let slice: [u8; 2] = buf
            .get(o..o + 2)
            .ok_or_else(|| anyhow::anyhow!("Mach-O truncated at {o}"))?
            .try_into()?;
        Ok(u16::from_le_bytes(slice))
    };
    let read_u32 = |buf: &[u8], o: usize| -> Result<u32> {
        let slice: [u8; 4] = buf
            .get(o..o + 4)
            .ok_or_else(|| anyhow::anyhow!("Mach-O truncated at {o}"))?
            .try_into()?;
        Ok(u32::from_le_bytes(slice))
    };
    let read_i32 = |buf: &[u8], o: usize| -> Result<i32> {
        let slice: [u8; 4] = buf
            .get(o..o + 4)
            .ok_or_else(|| anyhow::anyhow!("Mach-O truncated at {o}"))?
            .try_into()?;
        Ok(i32::from_le_bytes(slice))
    };
    let read_u64 = |buf: &[u8], o: usize| -> Result<u64> {
        let slice: [u8; 8] = buf
            .get(o..o + 8)
            .ok_or_else(|| anyhow::anyhow!("Mach-O truncated at {o}"))?
            .try_into()?;
        Ok(u64::from_le_bytes(slice))
    };

    if read_u32(data, 0)? != MH_MAGIC_64 {
        return Ok(0);
    }
    let ncmds = read_u32(data, 16)? as usize;

    struct SecInfo {
        addr: u64,
        size: u64,
        fileoff: usize,
        reloff: usize,
        nreloc: usize,
    }

    let mut sections: Vec<SecInfo> = Vec::new();
    let mut symoff: usize = 0;
    let mut nsyms: usize = 0;
    let mut off = 32usize;
    for _ in 0..ncmds {
        if off.checked_add(8).is_none_or(|end| end > data.len()) {
            break;
        }
        let cmd = read_u32(data, off)?;
        let cmdsize = read_u32(data, off + 4)? as usize;
        if cmdsize < 8 || off.checked_add(cmdsize).is_none_or(|end| end > data.len()) {
            break;
        }
        if cmd == LC_SEGMENT_64 && cmdsize >= 72 {
            let nsects = read_u32(data, off + 64)? as usize;
            let mut soff = off + 72;
            for _ in 0..nsects {
                if soff + 80 > off + cmdsize {
                    break;
                }
                let addr = read_u64(data, soff + 32)?;
                let size = read_u64(data, soff + 40)?;
                let fileoff = read_u32(data, soff + 48)? as usize;
                let reloff = read_u32(data, soff + 56)? as usize;
                let nreloc = read_u32(data, soff + 60)? as usize;
                sections.push(SecInfo {
                    addr,
                    size,
                    fileoff,
                    reloff,
                    nreloc,
                });
                soff += 80;
            }
        } else if cmd == LC_SYMTAB && cmdsize >= 24 {
            symoff = read_u32(data, off + 8)? as usize;
            nsyms = read_u32(data, off + 12)? as usize;
        }
        off += cmdsize;
    }

    let Some(symtab_end) = nsyms.checked_mul(16).and_then(|sz| symoff.checked_add(sz)) else {
        return Ok(0);
    };
    if nsyms == 0 || sections.is_empty() || symtab_end > data.len() {
        return Ok(0);
    }

    let mut sec_anchors: Vec<Vec<(u64, u32)>> = vec![Vec::new(); sections.len() + 1];
    let mut nlist_meta: Vec<(u8, u64)> = Vec::with_capacity(nsyms);
    for idx in 0..nsyms {
        let base = symoff + idx * 16;
        let n_type = data[base + 4];
        let n_sect = data[base + 5];
        let n_desc = read_u16(data, base + 6)?;
        let n_value = read_u64(data, base + 8)?;
        nlist_meta.push((n_sect, n_value));
        if (n_type & N_STAB) == 0
            && (n_type & N_TYPE) == N_SECT
            && (n_desc & N_WEAK_DEF) == 0
            && n_sect > 0
            && (n_sect as usize) <= sections.len()
        {
            let sec_addr = sections[n_sect as usize - 1].addr;
            if n_value >= sec_addr {
                sec_anchors[n_sect as usize].push((n_value - sec_addr, idx as u32));
            }
        }
    }
    for anchors in &mut sec_anchors {
        anchors.sort_unstable();
    }

    let mut reanchored = 0usize;
    for (sidx_zero, sec) in sections.iter().enumerate() {
        let sidx = sidx_zero + 1;
        let anchors = &sec_anchors[sidx];
        if anchors.len() < 2 || sec.nreloc < 2 {
            continue;
        }
        let Some(reltab_end) = sec
            .nreloc
            .checked_mul(8)
            .and_then(|sz| sec.reloff.checked_add(sz))
        else {
            continue;
        };
        if reltab_end > data.len() {
            continue;
        }
        for r_i in 0..sec.nreloc {
            let entry_off = sec.reloff + r_i * 8;
            let r_addr = read_i32(data, entry_off)?;
            let r_info = read_u32(data, entry_off + 4)?;
            let r_type = (r_info >> 28) & 0x0f;
            let r_extern = (r_info >> 27) & 0x01;
            let r_len = (r_info >> 25) & 0x03;
            if r_type != ARM64_RELOC_SUBTRACTOR || r_extern != 1 || r_len != 2 || r_addr < 0 {
                continue;
            }
            if r_i + 1 >= sec.nreloc {
                continue;
            }
            let next_off = entry_off + 8;
            let next_addr = read_i32(data, next_off)?;
            let next_info = read_u32(data, next_off + 4)?;
            let next_type = (next_info >> 28) & 0x0f;
            let next_len = (next_info >> 25) & 0x03;
            if next_addr != r_addr || next_type != ARM64_RELOC_UNSIGNED || next_len != 2 {
                continue;
            }
            let r_addr_u = r_addr as u64;
            if r_addr_u.checked_add(4).is_none_or(|end| end > sec.size) {
                continue;
            }
            let old_idx = (r_info & 0x00ff_ffff) as usize;
            let Some(&(old_sect, old_val)) = nlist_meta.get(old_idx) else {
                continue;
            };
            if old_sect as usize != sidx || old_val < sec.addr {
                continue;
            }
            let old_off = old_val - sec.addr;
            // Only rewrite subtractors anchored at the section base (offset 0) so independent
            // subsection atoms at non-zero offsets are never re-anchored across atom boundaries.
            if old_off != 0 {
                continue;
            }
            let pos = anchors.partition_point(|&(off_in_sec, _)| off_in_sec <= r_addr_u);
            if pos == 0 {
                continue;
            }
            let (new_off, new_idx) = anchors[pos - 1];
            if new_idx as usize == old_idx || new_off == 0 {
                continue;
            }
            let Some(patch_off) = sec.fileoff.checked_add(r_addr as usize) else {
                continue;
            };
            if patch_off.checked_add(4).is_none_or(|end| end > data.len()) {
                continue;
            }
            let old_addend = read_i32(data, patch_off)? as i64;
            let delta = new_off as i64;
            let new_addend = old_addend + delta;
            if new_addend < i32::MIN as i64 || new_addend > i32::MAX as i64 {
                continue;
            }
            data[patch_off..patch_off + 4].copy_from_slice(&(new_addend as i32).to_le_bytes());
            let new_info = (r_info & !0x00ff_ffff) | (new_idx & 0x00ff_ffff);
            data[entry_off + 4..entry_off + 8].copy_from_slice(&new_info.to_le_bytes());
            reanchored += 1;
        }
    }
    Ok(reanchored)
}

pub(super) fn reanchor_nativeaot_archive_relocs(archive_path: &Path) -> Result<usize> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = archive_path;
        Ok(0)
    }
    #[cfg(target_os = "macos")]
    {
        let member = "Unbound.IosHost.o";
        let list = Command::new("/usr/bin/ar")
            .arg("t")
            .arg(archive_path)
            .output()
            .with_context(|| format!("listing members of {}", archive_path.display()))?;
        if !list.status.success()
            || !String::from_utf8_lossy(&list.stdout)
                .lines()
                .any(|l| l.trim() == member)
        {
            return Ok(0);
        }

        let work_dir = std::env::temp_dir().join(format!(
            "unbound-reanchor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&work_dir)?;
        let res = (|| -> Result<usize> {
            let extract = Command::new("/usr/bin/ar")
                .arg("x")
                .arg(archive_path)
                .arg(member)
                .current_dir(&work_dir)
                .output()
                .context("extracting NativeAOT object from archive")?;
            if !extract.status.success() {
                bail!(
                    "ar x failed: {}",
                    String::from_utf8_lossy(&extract.stderr).trim()
                );
            }
            let obj_path = work_dir.join(member);
            let mut bytes = fs::read(&obj_path)?;
            let count = reanchor_macho_arm64_subtractor_relocs(&mut bytes)?;
            if count > 0 {
                fs::write(&obj_path, &bytes)?;
                let replace = Command::new("/usr/bin/ar")
                    .args(["rs"])
                    .arg(archive_path)
                    .arg(&obj_path)
                    .output()
                    .context("updating NativeAOT archive after relocation re-anchoring")?;
                if !replace.status.success() {
                    bail!(
                        "ar rs failed: {}",
                        String::from_utf8_lossy(&replace.stderr).trim()
                    );
                }
            }
            Ok(count)
        })();
        let _ = fs::remove_dir_all(&work_dir);
        res
    }
}

/// Scans a single BSD `ar` slice (located at `base_offset` inside `file_for_macho`) and drops
/// duplicate object members sharing a basename whose defined external Mach-O exports are all
/// already provided by an earlier member. Returns `(dropped_count, deduplicated_bytes)` — when
/// `dropped_count == 0`, returns `(0, None)` without allocating an output buffer.
pub(super) fn deduplicate_ar_slice_bytes(
    file_for_macho: &mut fs::File,
    raw: &[u8],
    base_offset: u64,
) -> (usize, Option<Vec<u8>>) {
    const AR_MAGIC: &[u8; 8] = b"!<arch>\n";
    if raw.len() < AR_MAGIC.len() || &raw[..8] != AR_MAGIC {
        return (0, None);
    }

    let mut seen_member_symbols: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut kept_ranges: Vec<(usize, usize)> = Vec::new();
    let mut dropped = 0usize;

    let mut pos = 8usize;
    while pos + 60 <= raw.len() {
        let hdr = &raw[pos..pos + 60];
        if hdr[58] != b'`' || hdr[59] != b'\n' {
            return (0, None);
        }
        let size_str = std::str::from_utf8(&hdr[48..58]).unwrap_or("").trim();
        let Ok(member_size) = size_str.parse::<usize>() else {
            return (0, None);
        };
        let payload_start = pos + 60;
        let Some(payload_end) = payload_start.checked_add(member_size) else {
            return (0, None);
        };
        if payload_end > raw.len() {
            return (0, None);
        }
        let next_pos = payload_end + (payload_end & 1);
        let raw_name = std::str::from_utf8(&hdr[0..16]).unwrap_or("").trim();
        // SysV/GNU extended filename table (`//`) is referenced by `/<offset>` members; bail out
        // cleanly without modifying the archive (iOS static libraries use BSD `ar`).
        if raw_name == "//" {
            return (0, None);
        }
        let is_sysv_symdef = raw_name == "/";
        let (member_name, obj_offset, obj_size) = if let Some(ext_len_str) =
            raw_name.strip_prefix("#1/")
            && let Ok(ext_len) = ext_len_str.parse::<usize>()
            && ext_len <= member_size
        {
            let name_bytes = &raw[payload_start..payload_start + ext_len];
            let trimmed_len = name_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_bytes.len());
            let name = std::str::from_utf8(&name_bytes[..trimmed_len])
                .unwrap_or("")
                .to_string();
            (name, payload_start + ext_len, member_size - ext_len)
        } else {
            (
                raw_name.trim_end_matches('/').to_string(),
                payload_start,
                member_size,
            )
        };

        // Strip BSD 32/64-bit (`__.SYMDEF`, `__.SYMDEF SORTED`, `__.SYMDEF_64`, `__.SYMDEF_64 SORTED`)
        // and SysV (`/`) archive index tables; `ranlib` rebuilds a fresh index after rewriting.
        let is_symdef = is_sysv_symdef || member_name.starts_with("__.SYMDEF");

        let mut drop_this = false;
        if !is_symdef && !member_name.is_empty() && obj_size >= 28 {
            let mut exports: BTreeSet<String> = BTreeSet::new();
            visit_defined_macho_exports(
                file_for_macho,
                base_offset + obj_offset as u64,
                obj_size as u64,
                &mut |sym_str, _| {
                    exports.insert(sym_str.to_string());
                },
            );
            if !exports.is_empty() {
                let entry = seen_member_symbols.entry(member_name.clone()).or_default();
                // Drop a same-basename member only when every defined external export (including
                // C++ `_Z...` mangled exports) is already provided by an earlier member.
                if exports.iter().all(|sym| entry.contains(sym)) {
                    drop_this = true;
                } else {
                    entry.extend(exports);
                }
            }
        }

        if drop_this {
            dropped += 1;
        } else if !is_symdef {
            kept_ranges.push((pos, payload_end));
        }
        pos = next_pos;
    }

    if dropped == 0 {
        return (0, None);
    }

    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(AR_MAGIC);
    for (start, end) in kept_ranges {
        out.extend_from_slice(&raw[start..end]);
        if (end - start) & 1 == 1 {
            out.push(b'\n');
        }
    }
    (dropped, Some(out))
}

/// Removes duplicate object members inside a thin or fat/universal static archive when two members
/// share the same basename and define overlapping external Mach-O exports (e.g. duplicate minipal
/// objects in `libunbound_managed.a` or duplicate proto objects in third-party `.a` archives).
/// This keeps the archive safe when an Xcode postprocessor adds `-all_load` to `OTHER_LDFLAGS`.
pub(super) fn deduplicate_archive_members(archive_path: &Path) -> Result<usize> {
    const AR_MAGIC: &[u8; 8] = b"!<arch>\n";
    let raw = fs::read(archive_path)
        .with_context(|| format!("reading static archive {}", archive_path.display()))?;
    let mut file_for_macho = fs::File::open(archive_path)?;

    if raw.len() >= AR_MAGIC.len() && &raw[..8] == AR_MAGIC {
        let (dropped, Some(out)) = deduplicate_ar_slice_bytes(&mut file_for_macho, &raw, 0) else {
            return Ok(0);
        };
        let tmp_path = archive_path.with_extension(format!("dedup.{}.tmp", std::process::id()));
        let replace_result = (|| -> Result<()> {
            fs::write(&tmp_path, &out)?;
            #[cfg(target_os = "macos")]
            {
                let ranlib = Command::new("/usr/bin/ranlib")
                    .arg(&tmp_path)
                    .output()
                    .context("running ranlib after archive member deduplication")?;
                if !ranlib.status.success() {
                    bail!(
                        "ranlib failed on {}: {}",
                        archive_path.display(),
                        String::from_utf8_lossy(&ranlib.stderr).trim()
                    );
                }
            }
            fs::rename(&tmp_path, archive_path)?;
            Ok(())
        })();
        if replace_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        replace_result?;
        return Ok(dropped);
    }

    // Handle Mach-O universal/fat static archives by deduplicating the arm64 `ar` slice in-place.
    if let Some(slices) = read_fat_slices(&mut file_for_macho, raw.len() as u64)
        && let Some(&(_, slice_off, slice_size)) = slices
            .iter()
            .find(|(cputype, _, _)| *cputype == MACHO_CPU_TYPE_ARM64)
        && let (Ok(off), Ok(sz)) = (usize::try_from(slice_off), usize::try_from(slice_size))
        && off.checked_add(sz).is_some_and(|end| end <= raw.len())
    {
        let (dropped, Some(out)) =
            deduplicate_ar_slice_bytes(&mut file_for_macho, &raw[off..off + sz], slice_off)
        else {
            return Ok(0);
        };
        let tmp_slice =
            archive_path.with_extension(format!("arm64.dedup.{}.a", std::process::id()));
        let tmp_fat = archive_path.with_extension(format!("fat.dedup.{}.a", std::process::id()));
        let replace_result = (|| -> Result<()> {
            fs::write(&tmp_slice, &out)?;

            #[cfg(target_os = "macos")]
            {
                let ranlib = Command::new("/usr/bin/ranlib")
                    .arg(&tmp_slice)
                    .output()
                    .context("running ranlib on deduplicated arm64 fat archive slice")?;
                if !ranlib.status.success() {
                    bail!(
                        "ranlib failed on {}: {}",
                        tmp_slice.display(),
                        String::from_utf8_lossy(&ranlib.stderr).trim()
                    );
                }
                let lipo = Command::new("/usr/bin/lipo")
                    .arg(archive_path)
                    .args(["-replace", "arm64"])
                    .arg(&tmp_slice)
                    .arg("-output")
                    .arg(&tmp_fat)
                    .output()
                    .context("running lipo -replace arm64 after archive member deduplication")?;
                if !lipo.status.success() {
                    bail!(
                        "lipo -replace arm64 failed on {}: {}",
                        archive_path.display(),
                        String::from_utf8_lossy(&lipo.stderr).trim()
                    );
                }
                fs::rename(&tmp_fat, archive_path)?;
                Ok(())
            }

            #[cfg(not(target_os = "macos"))]
            {
                fs::rename(&tmp_slice, archive_path)?;
                Ok(())
            }
        })();
        let _ = fs::remove_file(&tmp_slice);
        if replace_result.is_err() {
            let _ = fs::remove_file(&tmp_fat);
        }
        replace_result?;
        return Ok(dropped);
    }

    Ok(0)
}
