use super::*;
use crate::ios_incremental::copy_file_if_changed;
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

// =============================================================================
// Native iOS PhysX 4.1 + NvCloth 1.1 + libtess2 + Mbed TLS Static Library Builder
// =============================================================================

pub(super) const IOS_PHYSX_CACHE_VERSION: u32 = 4;

pub(super) fn collect_dirs_recursive_ios(dir: &Path, into: &mut Vec<PathBuf>) -> Result<()> {
    into.push(dir.to_path_buf());
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    for entry in entries {
        collect_dirs_recursive_ios(&entry, into)?;
    }
    Ok(())
}

pub(super) fn collect_ext_recursive_ios(
    dir: &Path,
    ext: &str,
    into: &mut Vec<PathBuf>,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for entry in entries {
        if entry.is_dir() {
            collect_ext_recursive_ios(&entry, ext, into)?;
        } else if entry.extension().is_some_and(|e| e == ext) {
            into.push(entry);
        }
    }
    Ok(())
}

pub(super) fn prepare_mbedtls_source_ios(native: &Path) -> Result<PathBuf> {
    let script = native.join("mbedtls/source.py");
    let py = std::env::var_os("PYTHON").unwrap_or_else(|| "python3".into());
    let out = Command::new(&py)
        .arg(&script)
        .output()
        .with_context(|| format!("running {}", script.display()))?;
    if !out.status.success() {
        bail!(
            "preparing Mbed TLS sources failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

pub(super) struct IosPhysxSources {
    pub(super) physx_includes: Vec<PathBuf>,
    pub(super) physx_sources: Vec<PathBuf>,
    pub(super) nvcloth_includes: Vec<PathBuf>,
    pub(super) nvcloth_sources: Vec<PathBuf>,
    pub(super) mbedtls_root: PathBuf,
    pub(super) mbedtls_includes: Vec<PathBuf>,
    pub(super) mbedtls_sources: Vec<PathBuf>,
    pub(super) tess_includes: Vec<PathBuf>,
    pub(super) tess_sources: Vec<PathBuf>,
    pub(super) headers: Vec<PathBuf>,
    pub(super) physx_shim: PathBuf,
    pub(super) cloth_shim: PathBuf,
    pub(super) tls_shim: PathBuf,
    pub(super) tess_shim: PathBuf,
}

pub(super) fn gather_ios_physx_sources(workspace_root: &Path) -> Result<IosPhysxSources> {
    let native = workspace_root.join("native");
    let physx = native.join("physx");
    let nvcloth = native.join("nvcloth");
    let tess = native.join("libtess2");
    let mbedtls = prepare_mbedtls_source_ios(&native)?;

    let mut physx_includes = Vec::new();
    collect_dirs_recursive_ios(&physx.join("source"), &mut physx_includes)?;
    physx_includes.push(physx.join("include"));
    physx_includes.push(physx.join("pxshared/include"));

    let mut physx_sources = Vec::new();
    collect_ext_recursive_ios(&physx.join("source"), "cpp", &mut physx_sources)?;
    physx_sources.retain(|path| {
        let rel = path.strip_prefix(&physx).unwrap_or(path);
        !rel.components().any(|c| c.as_os_str() == "windows")
    });

    let nvcloth_includes = vec![
        nvcloth.join("include"),
        nvcloth.join("extensions/include"),
        nvcloth.join("src"),
        nvcloth.join("extensions/src"),
        physx.join("pxshared/include"),
    ];
    let mut nvcloth_sources = Vec::new();
    for dir in ["src", "extensions/src"] {
        for entry in fs::read_dir(nvcloth.join(dir))
            .with_context(|| format!("reading {}", nvcloth.join(dir).display()))?
        {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "cpp") {
                nvcloth_sources.push(path);
            }
        }
    }
    nvcloth_sources.push(nvcloth.join("include/NvCloth/ps/PsAllocator.cpp"));
    nvcloth_sources.push(nvcloth.join("src/ps/unix/PsUnixAtomic.cpp"));
    nvcloth_sources.sort();

    let mbedtls_includes = vec![mbedtls.join("include"), mbedtls.join("library")];
    let mut mbedtls_sources = Vec::new();
    collect_ext_recursive_ios(&mbedtls.join("library"), "c", &mut mbedtls_sources)?;

    let tess_includes = vec![tess.join("Include"), tess.join("Source")];
    let mut tess_sources = Vec::new();
    collect_ext_recursive_ios(&tess.join("Source"), "c", &mut tess_sources)?;

    let mut headers = Vec::new();
    for dir in ["source", "include", "pxshared"] {
        collect_ext_recursive_ios(&physx.join(dir), "h", &mut headers)?;
        collect_ext_recursive_ios(&physx.join(dir), "inl", &mut headers)?;
    }
    collect_ext_recursive_ios(&nvcloth, "h", &mut headers)?;
    collect_ext_recursive_ios(&nvcloth, "inl", &mut headers)?;
    collect_ext_recursive_ios(&mbedtls.join("include"), "h", &mut headers)?;
    collect_ext_recursive_ios(&mbedtls.join("library"), "h", &mut headers)?;
    collect_ext_recursive_ios(&tess, "h", &mut headers)?;
    headers.sort();

    Ok(IosPhysxSources {
        physx_includes,
        physx_sources,
        nvcloth_includes,
        nvcloth_sources,
        mbedtls_root: mbedtls,
        mbedtls_includes,
        mbedtls_sources,
        tess_includes,
        tess_sources,
        headers,
        physx_shim: native.join("unbound_physx.cpp"),
        cloth_shim: native.join("unbound_cloth.cpp"),
        tls_shim: native.join("unbound_tls.c"),
        tess_shim: native.join("unbound_tess.c"),
    })
}

pub(super) fn compute_ios_physx_fingerprint(
    repo_root: &Path,
    sources: &IosPhysxSources,
    sdk: IosSdk,
    deployment_target: &str,
    clang_version: &str,
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-ios-physx\0");
    hasher.update(&IOS_PHYSX_CACHE_VERSION.to_le_bytes());
    hasher.update(sdk.rust_target().as_bytes());
    hasher.update(b"\0");
    hasher.update(deployment_target.as_bytes());
    hasher.update(b"\0");
    hasher.update(clang_version.as_bytes());
    hasher.update(b"\0");

    let mut entries: Vec<(String, &PathBuf)> = sources
        .physx_sources
        .iter()
        .chain(sources.nvcloth_sources.iter())
        .chain(sources.mbedtls_sources.iter())
        .chain(sources.tess_sources.iter())
        .chain(sources.headers.iter())
        .chain([
            &sources.physx_shim,
            &sources.cloth_shim,
            &sources.tls_shim,
            &sources.tess_shim,
        ])
        .map(|path| {
            let rel = crate::asset_discovery::relative_source_hash_key(
                repo_root,
                &sources.mbedtls_root,
                path,
            );
            (rel, path)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, path) in entries {
        let meta = fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
        let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(&meta.len().to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hasher.finalize().to_hex()[..24].to_string())
}

pub(super) fn ios_clang_target_triple(sdk: IosSdk, deployment_target: &str) -> String {
    let min_os = deployment_target.trim();
    let ver = if min_os.is_empty() { "15.0" } else { min_os };
    match sdk {
        IosSdk::Device => format!("arm64-apple-ios{ver}"),
        IosSdk::Simulator => format!("arm64-apple-ios{ver}-simulator"),
    }
}

pub(super) fn resolve_xcode_tool(sdk: IosSdk, tool: &str) -> Result<PathBuf> {
    let out = Command::new("xcrun")
        .args(["--sdk", sdk.xcode_sdk_name(), "--find", tool])
        .output()
        .with_context(|| format!("locating Xcode `{tool}` via xcrun"))?;
    if !out.status.success() {
        bail!(
            "xcrun --sdk {} --find {tool} failed: {}",
            sdk.xcode_sdk_name(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

pub(super) struct IosNativeCompileFlags {
    pub(super) physx: Vec<String>,
    pub(super) nvcloth: Vec<String>,
    pub(super) mbedtls: Vec<String>,
    pub(super) tess: Vec<String>,
    pub(super) physx_shim: Vec<String>,
    pub(super) cloth_shim: Vec<String>,
    pub(super) tls_shim: Vec<String>,
    pub(super) tess_shim: Vec<String>,
}

pub(super) fn build_ios_native_compile_flags(
    target_triple: &str,
    sysroot: &str,
    sources: &IosPhysxSources,
) -> IosNativeCompileFlags {
    let base_common = vec![
        "-target".to_string(),
        target_triple.to_string(),
        "-arch".to_string(),
        "arm64".to_string(),
        "-isysroot".to_string(),
        sysroot.to_string(),
        "-O2".to_string(),
        "-DNDEBUG".to_string(),
        "-fvisibility=hidden".to_string(),
    ];

    let append_includes = |flags: &mut Vec<String>, includes: &[PathBuf], as_system: bool| {
        for inc in includes {
            if as_system {
                flags.push("-isystem".to_string());
                flags.push(inc.display().to_string());
            } else {
                flags.push(format!("-I{}", inc.display()));
            }
        }
    };

    let make_physx = |is_shim: bool| {
        let mut f = base_common.clone();
        if is_shim {
            f.extend(["-Wall".to_string(), "-Wextra".to_string()]);
        } else {
            f.push("-w".to_string());
        }
        f.extend([
            "-std=c++17".to_string(),
            "-fvisibility-inlines-hidden".to_string(),
            "-fno-rtti".to_string(),
            "-fno-exceptions".to_string(),
            "-fno-strict-aliasing".to_string(),
            "-ffp-contract=off".to_string(),
            "-DPX_SUPPORT_PVD=0".to_string(),
            "-DPX_PHYSX_STATIC_LIB".to_string(),
            "-DDISABLE_CUDA_PHYSX".to_string(),
            "-DPX_NVTX=0".to_string(),
            "-DPX_COOKING".to_string(),
        ]);
        append_includes(&mut f, &sources.physx_includes, is_shim);
        f
    };

    let make_nvcloth = |is_shim: bool| {
        let mut f = base_common.clone();
        if is_shim {
            f.extend(["-Wall".to_string(), "-Wextra".to_string()]);
        } else {
            f.push("-w".to_string());
        }
        f.extend([
            "-std=c++17".to_string(),
            "-fvisibility-inlines-hidden".to_string(),
            "-fno-rtti".to_string(),
            "-fno-exceptions".to_string(),
            "-fno-strict-aliasing".to_string(),
            "-ffp-contract=off".to_string(),
            "-DNV_CLOTH_ENABLE_CUDA=0".to_string(),
            "-DNV_CLOTH_ENABLE_DX11=0".to_string(),
            "-U__ARM_NEON".to_string(),
            "-U__ARM_NEON__".to_string(),
        ]);
        append_includes(&mut f, &sources.nvcloth_includes, is_shim);
        f
    };

    let make_mbedtls = |is_shim: bool| {
        let mut f = base_common.clone();
        if is_shim {
            f.extend(["-Wall".to_string(), "-Wextra".to_string()]);
        } else {
            f.push("-w".to_string());
        }
        f.extend([
            "-std=c11".to_string(),
            "-fno-strict-aliasing".to_string(),
            "-DMBEDTLS_THREADING_C".to_string(),
            "-DMBEDTLS_THREADING_PTHREAD".to_string(),
        ]);
        append_includes(&mut f, &sources.mbedtls_includes, is_shim);
        f
    };

    let make_tess = |is_shim: bool| {
        let mut f = base_common.clone();
        if is_shim {
            f.extend(["-Wall".to_string(), "-Wextra".to_string()]);
        } else {
            f.push("-w".to_string());
        }
        f.extend(["-std=c11".to_string(), "-ffp-contract=off".to_string()]);
        append_includes(&mut f, &sources.tess_includes, is_shim);
        f
    };

    IosNativeCompileFlags {
        physx: make_physx(false),
        nvcloth: make_nvcloth(false),
        mbedtls: make_mbedtls(false),
        tess: make_tess(false),
        physx_shim: make_physx(true),
        cloth_shim: make_nvcloth(true),
        tls_shim: make_mbedtls(true),
        tess_shim: make_tess(true),
    }
}

/// Cross-compiles and content-hash caches static `libunbound_physx.a` (PhysX 4.1, NvCloth 1.1,
/// libtess2, Mbed TLS 3.6 + flat C shims) for `aarch64-apple-ios` or `aarch64-apple-ios-sim`,
/// then copies it into `Libraries/libunbound_physx.a`.
pub fn stage_ios_physx(
    workspace_root: &Path,
    toolchain: &IosToolchain,
    sdk: IosSdk,
    deployment_target: &str,
    libs_dir: &Path,
) -> Result<()> {
    let clang = resolve_xcode_tool(sdk, "clang")?;
    let clangxx = resolve_xcode_tool(sdk, "clang++")?;
    let libtool = resolve_xcode_tool(sdk, "libtool")?;

    let ver_out = Command::new(&clangxx).arg("--version").output()?;
    let clang_version = String::from_utf8_lossy(&ver_out.stdout)
        .lines()
        .next()
        .unwrap_or("apple-clang")
        .trim()
        .to_string();

    let sources = gather_ios_physx_sources(workspace_root)?;
    let fingerprint = compute_ios_physx_fingerprint(
        workspace_root,
        &sources,
        sdk,
        deployment_target,
        &clang_version,
    )?;

    let cache_dir = unbound_project::cache_root()
        .join("ios-physx")
        .join(format!("{}-{fingerprint}", sdk.rust_target()));
    let cached_a = cache_dir.join("libunbound_physx.a");

    if !cached_a.is_file() {
        let started = Instant::now();
        let target_triple = ios_clang_target_triple(sdk, deployment_target);
        println!(
            "Cross-compiling PhysX 4.1 static library for iOS ({}, {})...",
            sdk.rust_target(),
            target_triple
        );
        let work = std::env::temp_dir().join(format!(
            "unbound-ios-physx-{}-{}-{}",
            sdk.rust_target(),
            std::process::id(),
            &fingerprint[..8]
        ));
        if work.exists() {
            let _ = fs::remove_dir_all(&work);
        }
        fs::create_dir_all(&work)?;

        let build_result: Result<()> = (|| {
            let sysroot = toolchain.sdk_path.to_string_lossy().into_owned();
            let flags = build_ios_native_compile_flags(&target_triple, &sysroot, &sources);

            let jobs = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(1, 16);

            let compile_group = |tag: &str,
                                 compiler: &Path,
                                 flags: &[String],
                                 files: &[PathBuf]|
             -> Result<Vec<PathBuf>> {
                use std::sync::atomic::{AtomicUsize, Ordering};
                let obj_dir = work.join(format!("obj_{tag}"));
                fs::create_dir_all(&obj_dir)?;
                let pairs: Vec<(PathBuf, PathBuf)> = files
                    .iter()
                    .enumerate()
                    .map(|(i, src)| {
                        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("unit");
                        (src.clone(), obj_dir.join(format!("{i:04}_{stem}.o")))
                    })
                    .collect();

                let next_idx = AtomicUsize::new(0);
                let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
                let worker_count = jobs.min(pairs.len().max(1));

                std::thread::scope(|s| {
                    for _ in 0..worker_count {
                        s.spawn(|| {
                            loop {
                                if first_err.lock().unwrap().is_some() {
                                    break;
                                }
                                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                                if idx >= pairs.len() {
                                    break;
                                }
                                let (src, obj) = &pairs[idx];
                                let out = Command::new(compiler)
                                    .args(flags)
                                    .arg("-c")
                                    .arg(src)
                                    .arg("-o")
                                    .arg(obj)
                                    .output();
                                match out {
                                    Ok(o) if o.status.success() => {
                                        if !o.stderr.is_empty() {
                                            eprint!("{}", String::from_utf8_lossy(&o.stderr));
                                        }
                                    }
                                    Ok(o) => {
                                        let mut guard = first_err.lock().unwrap();
                                        if guard.is_none() {
                                            *guard = Some(format!(
                                                "compiling {} failed:\n{}",
                                                src.display(),
                                                String::from_utf8_lossy(&o.stderr)
                                            ));
                                        }
                                        break;
                                    }
                                    Err(err) => {
                                        let mut guard = first_err.lock().unwrap();
                                        if guard.is_none() {
                                            *guard = Some(format!(
                                                "spawning compiler for {}: {err}",
                                                src.display()
                                            ));
                                        }
                                        break;
                                    }
                                }
                            }
                        });
                    }
                });
                if let Some(err) = first_err.into_inner().unwrap() {
                    bail!("{err}");
                }
                Ok(pairs.into_iter().map(|(_, obj)| obj).collect())
            };

            let mut all_objs = Vec::new();
            all_objs.extend(compile_group(
                "physx",
                &clangxx,
                &flags.physx,
                &sources.physx_sources,
            )?);
            all_objs.extend(compile_group(
                "nvcloth",
                &clangxx,
                &flags.nvcloth,
                &sources.nvcloth_sources,
            )?);
            all_objs.extend(compile_group(
                "mbedtls",
                &clang,
                &flags.mbedtls,
                &sources.mbedtls_sources,
            )?);
            all_objs.extend(compile_group(
                "tess",
                &clang,
                &flags.tess,
                &sources.tess_sources,
            )?);
            all_objs.extend(compile_group(
                "shim_physx",
                &clangxx,
                &flags.physx_shim,
                std::slice::from_ref(&sources.physx_shim),
            )?);
            all_objs.extend(compile_group(
                "shim_cloth",
                &clangxx,
                &flags.cloth_shim,
                std::slice::from_ref(&sources.cloth_shim),
            )?);
            all_objs.extend(compile_group(
                "shim_tls",
                &clang,
                &flags.tls_shim,
                std::slice::from_ref(&sources.tls_shim),
            )?);
            all_objs.extend(compile_group(
                "shim_tess",
                &clang,
                &flags.tess_shim,
                std::slice::from_ref(&sources.tess_shim),
            )?);

            let filelist_path = work.join("physx_objs.txt");
            let mut filelist = String::new();
            for obj in &all_objs {
                filelist.push_str(&obj.to_string_lossy());
                filelist.push('\n');
            }
            fs::write(&filelist_path, &filelist)?;

            let built_a = work.join("libunbound_physx.a");
            let lt_out = Command::new(&libtool)
                .args(["-static", "-no_warning_for_no_symbols", "-o"])
                .arg(&built_a)
                .arg("-filelist")
                .arg(&filelist_path)
                .output()
                .context("running Apple libtool for libunbound_physx.a")?;
            if !lt_out.status.success() {
                bail!(
                    "libtool failed archiving libunbound_physx.a: {}",
                    String::from_utf8_lossy(&lt_out.stderr).trim()
                );
            }

            fs::create_dir_all(&cache_dir)?;
            let tmp_cache = cache_dir.join(format!("libunbound_physx.{}.tmp", std::process::id()));
            fs::copy(&built_a, &tmp_cache)?;
            fs::rename(&tmp_cache, &cached_a)?;
            println!(
                "Built libunbound_physx.a ({}, {:.2} MiB) in {:.1}s",
                sdk.rust_target(),
                fs::metadata(&cached_a).map(|m| m.len()).unwrap_or(0) as f64 / (1024.0 * 1024.0),
                started.elapsed().as_secs_f64()
            );
            Ok(())
        })();

        let _ = fs::remove_dir_all(&work);
        build_result?;
    } else {
        println!(
            "Reused cached libunbound_physx.a ({}, {:.2} MiB)",
            sdk.rust_target(),
            fs::metadata(&cached_a).map(|m| m.len()).unwrap_or(0) as f64 / (1024.0 * 1024.0),
        );
    }

    fs::create_dir_all(libs_dir)?;
    copy_file_if_changed(&cached_a, &libs_dir.join("libunbound_physx.a"))?;
    Ok(())
}
