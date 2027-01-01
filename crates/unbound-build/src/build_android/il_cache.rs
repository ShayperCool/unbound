//! Per-assembly ReadyToRun cache planning and publication for the Android .NET runtime.
use super::{android_incremental, host_managed_fingerprint};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Cache format version for per-DLL R2R-stripped IL-only Android `.NET` BCL assemblies.
/// Bumped from 1 -> 2 when switching from a monolithic directory cache to per-DLL content-addressed
/// caching (`v2-{rid}-{host_fp}/{blake3}.dll` + `.keep`) that only strips kept R2R assemblies.
const ANDROID_DOTNET_IL_CACHE_VERSION: u32 = 2;

fn android_il_dotnet_per_dll_cache_dir(cache_root: &Path, rid: &str, host_fp: &str) -> PathBuf {
    let fp_short = &host_fp[..host_fp.len().min(16)];
    cache_root.join("android-dotnet-il-cache").join(format!(
        "v{ANDROID_DOTNET_IL_CACHE_VERSION}-{rid}-{fp_short}"
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AndroidStripReadyToRunReport {
    #[serde(default)]
    stripped: usize,
    #[serde(default)]
    failed: usize,
    #[serde(default)]
    bytes_before: u64,
    #[serde(default)]
    bytes_after: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct AndroidIlDotnetCachePlan {
    /// `(index_in_kept_dlls, cached_stripped_path)` for assemblies already cached on disk.
    pub hits: Vec<(usize, PathBuf)>,
    /// Assemblies that are already pure-IL (no R2R native header), excluded, or marked `.keep`.
    pub skipped_pure_or_excluded: usize,
    /// `(index_in_kept_dlls, file_name, blake3_hex, orig_len)` for R2R assemblies needing stripping.
    pub misses: Vec<(usize, String, String, u64)>,
}

pub fn plan_android_il_dotnet_cache_entries(
    per_dll_cache_dir: &Path,
    kept_dlls: &[(String, PathBuf)],
    precomputed_hashes: &std::collections::HashMap<String, String>,
    keep_r2r_corelib: bool,
) -> Result<AndroidIlDotnetCachePlan> {
    use rayon::prelude::*;

    enum EntryStatus {
        Hit(usize, PathBuf),
        Skip,
        Miss(usize, String, String, u64),
    }

    let statuses: Vec<Result<EntryStatus>> = kept_dlls
        .par_iter()
        .enumerate()
        .map(|(idx, (name, path))| {
            if keep_r2r_corelib && name.eq_ignore_ascii_case("System.Private.CoreLib.dll") {
                return Ok(EntryStatus::Skip);
            }
            let hash = match precomputed_hashes.get(name) {
                Some(h) => h.clone(),
                None => android_incremental::hash_file_blake3(path)?,
            };
            let cached_dll = per_dll_cache_dir.join(format!("{hash}.dll"));
            if let Ok(meta) = fs::metadata(&cached_dll)
                && meta.is_file()
                && meta.len() > 0
            {
                return Ok(EntryStatus::Hit(idx, cached_dll));
            }
            let keep_marker = per_dll_cache_dir.join(format!("{hash}.keep"));
            if keep_marker.is_file() {
                return Ok(EntryStatus::Skip);
            }
            if !crate::managed_trim::file_has_ready_to_run(path)
                .with_context(|| format!("checking ReadyToRun header of {}", path.display()))?
            {
                return Ok(EntryStatus::Skip);
            }
            let orig_len = fs::metadata(path)
                .with_context(|| format!("stat {} for ReadyToRun strip", path.display()))?
                .len();
            Ok(EntryStatus::Miss(idx, name.clone(), hash, orig_len))
        })
        .collect();

    let mut plan = AndroidIlDotnetCachePlan::default();
    for status in statuses {
        match status? {
            EntryStatus::Hit(idx, p) => plan.hits.push((idx, p)),
            EntryStatus::Skip => plan.skipped_pure_or_excluded += 1,
            EntryStatus::Miss(idx, name, hash, orig_len) => {
                plan.misses.push((idx, name, hash, orig_len))
            }
        }
    }
    Ok(plan)
}

fn install_stripped_android_il_dotnet_outputs(
    per_dll_cache_dir: &Path,
    tmp_dir: &Path,
    misses: Vec<(usize, String, String, u64)>,
    report_failed: usize,
    kept_dlls: &mut [(String, PathBuf)],
) -> Result<(usize, u64, u64)> {
    let mut installed_stripped = 0usize;
    let mut bytes_before = 0u64;
    let mut bytes_after = 0u64;
    for (idx, name, hash, orig_len) in misses {
        let out_file = tmp_dir.join(&name);
        let new_len = fs::metadata(&out_file).map(|m| m.len()).unwrap_or(0);
        if new_len > 0 && new_len < orig_len {
            let dst = per_dll_cache_dir.join(format!("{hash}.dll"));
            crate::incremental::publish_cache_file_atomic(&out_file, &dst)?;
            kept_dlls[idx].1 = dst;
            installed_stripped += 1;
            bytes_before = bytes_before.saturating_add(orig_len);
            bytes_after = bytes_after.saturating_add(new_len);
        } else if report_failed == 0 && new_len >= orig_len {
            // Only record `.keep` when the stripper succeeded cleanly (`failed == 0`) and
            // confirmed the assembly did not shrink — never poison the global cache on transient
            // failures or missing outputs.
            let keep_marker = per_dll_cache_dir.join(format!("{hash}.keep"));
            let _ = crate::incremental::write_cache_bytes_atomic(&keep_marker, b"keep");
        }
    }
    Ok((installed_stripped, bytes_before, bytes_after))
}

pub(super) fn ensure_cached_android_il_dotnet_dlls(
    source_dir: &Path,
    rid: &str,
    kept_dlls: &mut [(String, PathBuf)],
    precomputed_hashes: &std::collections::HashMap<String, String>,
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<()> {
    struct TmpDirGuard(PathBuf);
    impl Drop for TmpDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let keep_r2r_corelib = std::env::var("UNBOUND_ANDROID_KEEP_R2R_CORELIB")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"));

    let host_fp = host_managed_fingerprint();
    let per_dll_cache_dir =
        android_il_dotnet_per_dll_cache_dir(&unbound_project::cache_root(), rid, &host_fp);

    let plan = plan_android_il_dotnet_cache_entries(
        &per_dll_cache_dir,
        kept_dlls,
        precomputed_hashes,
        keep_r2r_corelib,
    )?;

    for (idx, cached_path) in plan.hits {
        kept_dlls[idx].1 = cached_path;
    }

    if plan.misses.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(&per_dll_cache_dir)?;

    // Pass `excludeNames` containing every `.dll` in `source_dir` that is NOT in `plan.misses`
    // so Cecil only parses/strips the kept R2R cache misses while still having full `source_dir`
    // assembly resolution available.
    let miss_names_lower: BTreeSet<String> = plan
        .misses
        .iter()
        .map(|(_, name, _, _)| name.to_ascii_lowercase())
        .collect();
    let mut exclude_names: Vec<String> = fs::read_dir(source_dir)
        .with_context(|| format!("reading Android .NET directory {}", source_dir.display()))?
        .filter_map(|e| {
            let p = e.ok()?.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            if !name.to_ascii_lowercase().ends_with(".dll") {
                return None;
            }
            (!miss_names_lower.contains(&name.to_ascii_lowercase())).then_some(name)
        })
        .collect();
    exclude_names.sort();

    let tmp_dir = per_dll_cache_dir.join(format!(
        ".tmp-r2r-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    fs::create_dir_all(&tmp_dir)?;
    let _tmp_guard = TmpDirGuard(tmp_dir.clone());

    let runtime = managed_runtime
        .get_or_init()
        .context("starting CoreCLR to strip ReadyToRun native code from Android .NET BCL")?;
    let report: AndroidStripReadyToRunReport = runtime
        .call(
            "strip-r2r-dotnet",
            &json!({
                "sourceDir": source_dir.to_string_lossy(),
                "outputDir": tmp_dir.to_string_lossy(),
                "excludeNames": exclude_names,
                "skipExcludedCopies": true,
            }),
        )
        .context("stripping ReadyToRun native images from Android .NET BCL assemblies")?;
    if report.failed > 0 {
        tracing::warn!(
            "R2R stripper fell back to verbatim copy for {} Android .NET BCL assembly(ies)",
            report.failed
        );
    }

    let (installed_stripped, bytes_before, bytes_after) =
        install_stripped_android_il_dotnet_outputs(
            &per_dll_cache_dir,
            &tmp_dir,
            plan.misses,
            report.failed,
            kept_dlls,
        )?;

    if installed_stripped > 0 {
        let saved_mb = bytes_before.saturating_sub(bytes_after) as f64 / (1024.0 * 1024.0);
        println!(
            "Slimmed {installed_stripped} Android .NET BCL assembly(ies) to IL-only ({:.1} MB -> {:.1} MB, saved {saved_mb:.1} MB raw)",
            bytes_before as f64 / (1024.0 * 1024.0),
            bytes_after as f64 / (1024.0 * 1024.0),
        );
    } else if report.stripped > 0 {
        let saved_mb =
            report.bytes_before.saturating_sub(report.bytes_after) as f64 / (1024.0 * 1024.0);
        println!(
            "Slimmed {} Android .NET BCL assembly(ies) to IL-only (saved {saved_mb:.1} MB raw)",
            report.stripped
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Build minimal PE32 images: pure IL (ManagedNativeHeader size=0) or R2R (size=16).
    fn make_pe(has_r2r: bool, tag: u8) -> Vec<u8> {
        let mut img = vec![0u8; 0x300];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80usize;
        img[pe..pe + 4].copy_from_slice(b"PE\0\0");
        img[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        img[pe + 20..pe + 22].copy_from_slice(&224u16.to_le_bytes()); // PE32 optional header
        let opt = pe + 24;
        img[opt..opt + 2].copy_from_slice(&0x10bu16.to_le_bytes()); // PE32 magic
        img[opt + 92..opt + 96].copy_from_slice(&16u32.to_le_bytes()); // NumRvaAndSizes
        // CLI header data dir (index 14) -> RVA 0x2000, size 72
        let dd = opt + 96;
        img[dd + 14 * 8..dd + 14 * 8 + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        img[dd + 14 * 8 + 4..dd + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());
        // Section header at opt + 224: VA 0x2000, RawPtr 0x200, RawSize 0x100
        let sec = opt + 224;
        img[sec + 8..sec + 12].copy_from_slice(&0x100u32.to_le_bytes());
        img[sec + 12..sec + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec + 16..sec + 20].copy_from_slice(&0x100u32.to_le_bytes());
        img[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
        // CLI header at file offset 0x200
        let cli = 0x200usize;
        img[cli..cli + 4].copy_from_slice(&72u32.to_le_bytes());
        if has_r2r {
            // ManagedNativeHeader at CLI + 64: RVA 0x2080, size 16
            img[cli + 64..cli + 68].copy_from_slice(&0x2080u32.to_le_bytes());
            img[cli + 68..cli + 72].copy_from_slice(&16u32.to_le_bytes());
        }
        img[0x2ff] = tag;
        img
    }

    #[test]
    fn il_plan_is_deterministic_and_invalidates_only_the_changed_dll() {
        let root = std::env::temp_dir().join(format!(
            "unbound-il-plan-{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let cache = root.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let kept: Vec<_> = ["First.dll", "Changed.dll", "Last.dll"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let path = root.join(name);
                fs::write(&path, make_pe(true, index as u8)).unwrap();
                if index < 2 {
                    let hash = android_incremental::hash_file_blake3(&path).unwrap();
                    fs::write(cache.join(format!("{hash}.dll")), b"stripped").unwrap();
                }
                (name.to_owned(), path)
            })
            .collect();
        let plan = || {
            plan_android_il_dotnet_cache_entries(&cache, &kept, &Default::default(), false).unwrap()
        };
        let before = plan();
        assert_eq!(before, plan());
        assert_eq!(before.hits.len(), 2);
        assert_eq!(before.misses.len(), 1);
        assert_eq!(before.misses[0].0, 2);

        fs::write(&kept[1].1, make_pe(true, 3)).unwrap();
        let after = plan();
        assert_eq!(after, plan());
        assert_eq!(after.hits, before.hits[..1]);
        assert_eq!(after.misses[1..], before.misses);
        assert_eq!(after.skipped_pure_or_excluded, 0);
        let changed = &after.misses[0];
        assert_eq!((changed.0, &changed.1), (1, &kept[1].0));
        assert_eq!(
            changed.2,
            android_incremental::hash_file_blake3(&kept[1].1).unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plan_android_il_dotnet_cache_skips_pure_il_and_reuses_per_dll_cache_entries() {
        let root =
            std::env::temp_dir().join(format!("unbound-android-r2r-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        let cache_dir = root.join("cache");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        let pure_path = src_dir.join("PureIl.dll");
        let r2r_cached_path = src_dir.join("CachedR2r.dll");
        let r2r_miss_path = src_dir.join("MissR2r.dll");
        let corelib_path = src_dir.join("System.Private.CoreLib.dll");
        fs::write(&pure_path, make_pe(false, 1)).unwrap();
        fs::write(&r2r_cached_path, make_pe(true, 2)).unwrap();
        fs::write(&r2r_miss_path, make_pe(true, 3)).unwrap();
        fs::write(&corelib_path, make_pe(true, 4)).unwrap();

        let cached_hash = android_incremental::hash_file_blake3(&r2r_cached_path).unwrap();
        let cached_out = cache_dir.join(format!("{cached_hash}.dll"));
        fs::write(&cached_out, b"STRIPPED-IL").unwrap();

        let kept = vec![
            ("PureIl.dll".to_string(), pure_path),
            ("CachedR2r.dll".to_string(), r2r_cached_path),
            ("MissR2r.dll".to_string(), r2r_miss_path),
            ("System.Private.CoreLib.dll".to_string(), corelib_path),
        ];
        let mut precomputed = std::collections::HashMap::new();
        precomputed.insert("CachedR2r.dll".to_string(), cached_hash);

        let plan =
            plan_android_il_dotnet_cache_entries(&cache_dir, &kept, &precomputed, true).unwrap();
        assert_eq!(plan.hits, vec![(1, cached_out)]);
        assert_eq!(plan.skipped_pure_or_excluded, 2); // PureIl.dll + System.Private.CoreLib.dll
        assert_eq!(plan.misses.len(), 1);
        assert_eq!(plan.misses[0].0, 2);
        assert_eq!(plan.misses[0].1, "MissR2r.dll");

        // Verify install_stripped_android_il_dotnet_outputs never writes `.keep` on failure or
        // missing output, and DOES write `.keep` when report_failed == 0 and output didn't shrink.
        let tmp_out = root.join("tmp_out");
        fs::create_dir_all(&tmp_out).unwrap();
        let mut kept_fail = kept.clone();
        // Missing output + report_failed == 0 -> must NOT poison cache with `.keep`.
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_missing".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert!(!cache_dir.join("hash_missing.keep").exists());

        // Verbatim output + report_failed == 1 -> must NOT poison cache with `.keep`.
        fs::write(tmp_out.join("MissR2r.dll"), vec![0u8; 1000]).unwrap();
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_transient_fail".into(), 1000)],
            1,
            &mut kept_fail,
        )
        .unwrap();
        assert!(!cache_dir.join("hash_transient_fail.keep").exists());

        // Control: verbatim output + report_failed == 0 -> legitimately writes `.keep`.
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_clean_no_shrink".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert!(cache_dir.join("hash_clean_no_shrink.keep").is_file());

        // Control: smaller output -> installs cached `{hash}.dll` and updates `kept_dlls[idx]`.
        fs::write(tmp_out.join("MissR2r.dll"), vec![0u8; 400]).unwrap();
        let (installed, before, after) = install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_shrunk".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert_eq!((installed, before, after), (1, 1000, 400));
        assert_eq!(kept_fail[2].1, cache_dir.join("hash_shrunk.dll"));

        // Verify distinct host managed fingerprints isolate per-DLL R2R cache directories.
        let dir_a = android_il_dotnet_per_dll_cache_dir(
            &root,
            "linux-bionic-arm64",
            "0123456789abcdef0000000000000000",
        );
        let dir_b = android_il_dotnet_per_dll_cache_dir(
            &root,
            "linux-bionic-arm64",
            "fedcba98765432100000000000000000",
        );
        assert_ne!(dir_a, dir_b);
        assert!(
            dir_a
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("0123456789abcdef")
        );

        let _ = fs::remove_dir_all(&root);
    }
}
