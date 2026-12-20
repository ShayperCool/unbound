//! Release-packaging helper that cross-compiles precompiled `libunbound_physx.so` (Android) or
//! `libunbound_physx.a` (iOS) using the exact same compiler flags as `unbound-build`.
//!
//! Usage:
//!   build-mobile-physx android --abi arm64-v8a --out <dir> [--min-sdk 24]
//!   build-mobile-physx ios --sdk iphoneos --out <dir> [--deployment-target 15.0]

use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::path::{Path, PathBuf};
use unbound_build::build_android::{AndroidAbi, AndroidToolchain, stage_android_physx};
use unbound_build::build_ios::{IosSdk, IosToolchain, stage_ios_physx};

fn workspace_root() -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("UNBOUND_WORKSPACE_ROOT") {
        let p = PathBuf::from(explicit);
        if p.join("Cargo.toml").is_file() {
            return Ok(p);
        }
    }
    let cwd = std::env::current_dir()?;
    if cwd.join("native/physx").is_dir() {
        return Ok(cwd);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent().and_then(Path::parent)
        && root.join("native/physx").is_dir()
    {
        return Ok(root.to_path_buf());
    }
    bail!("could not locate Unbound workspace root containing native/physx")
}

fn find_ndk_for_ci() -> Result<(PathBuf, PathBuf)> {
    let mut candidates = Vec::new();
    for var in [
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
        "ANDROID_NDK_LATEST_HOME",
        "NDK_HOME",
    ] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(val));
        }
    }
    if let Some(sdk) = std::env::var_os("ANDROID_HOME")
        .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
        .filter(|v| !v.is_empty())
    {
        let ndk_dir = PathBuf::from(sdk).join("ndk");
        if let Ok(entries) = fs::read_dir(&ndk_dir) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("toolchains/llvm/prebuilt").is_dir())
                .collect();
            dirs.sort();
            dirs.reverse();
            candidates.extend(dirs);
        }
    }
    for ndk in candidates {
        let prebuilt = ndk.join("toolchains/llvm/prebuilt");
        if !prebuilt.is_dir() {
            continue;
        }
        let hosts: &[&str] = if cfg!(target_os = "macos") {
            &["darwin-arm64", "darwin-x86_64"]
        } else if cfg!(target_os = "linux") {
            &["linux-x86_64", "linux-aarch64"]
        } else {
            &["windows-x86_64"]
        };
        for host in hosts {
            let bin = prebuilt.join(host).join("bin");
            if bin.is_dir() {
                return Ok((ndk, bin));
            }
        }
    }
    bail!("Android NDK not found (set ANDROID_NDK_HOME or ANDROID_NDK_LATEST_HOME)")
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        bail!("usage: build-mobile-physx <android|ios> ...");
    };
    let root = workspace_root()?;

    let mut out_dir: Option<PathBuf> = None;
    let mut abi_str: Option<String> = None;
    let mut sdk_str: Option<String> = None;
    let mut min_sdk: u32 = 24;
    let mut deployment_target = "15.0".to_string();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(
                    args.get(i)
                        .ok_or_else(|| anyhow!("missing value for --out"))?,
                ));
            }
            "--abi" => {
                i += 1;
                abi_str = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow!("missing value for --abi"))?
                        .clone(),
                );
            }
            "--sdk" => {
                i += 1;
                sdk_str = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow!("missing value for --sdk"))?
                        .clone(),
                );
            }
            "--min-sdk" => {
                i += 1;
                min_sdk = args
                    .get(i)
                    .ok_or_else(|| anyhow!("missing value for --min-sdk"))?
                    .parse()
                    .context("parsing --min-sdk")?;
            }
            "--deployment-target" => {
                i += 1;
                deployment_target = args
                    .get(i)
                    .ok_or_else(|| anyhow!("missing value for --deployment-target"))?
                    .clone();
            }
            other => bail!("unknown argument '{other}'"),
        }
        i += 1;
    }

    let out = out_dir.ok_or_else(|| anyhow!("missing required --out <dir>"))?;
    fs::create_dir_all(&out)?;

    match mode {
        "android" => {
            let abi = AndroidAbi::parse(
                abi_str
                    .as_deref()
                    .ok_or_else(|| anyhow!("missing required --abi <arm64-v8a|x86_64>"))?,
            )?;
            let (ndk_root, ndk_llvm_bin) = find_ndk_for_ci()?;
            let toolchain = AndroidToolchain {
                sdk_root: PathBuf::new(),
                ndk_root: Some(ndk_root),
                ndk_llvm_bin: Some(ndk_llvm_bin.clone()),
                build_tools: PathBuf::new(),
                aapt2: PathBuf::new(),
                d8: PathBuf::new(),
                zipalign: PathBuf::new(),
                apksigner: PathBuf::new(),
                android_jar: PathBuf::new(),
                target_sdk: min_sdk,
                javac: PathBuf::new(),
                java: PathBuf::new(),
                keytool: PathBuf::new(),
                java_home: None,
                bundletool_jar: None,
                gradle: None,
            };
            stage_android_physx(&root, &toolchain, abi, min_sdk, &out)?;
            // Also copy libc++_shared.so for the ABI when present so native C++ plugins work
            // without requiring a full NDK install on end-user machines.
            if let Some(prebuilt_dir) = ndk_llvm_bin.parent() {
                let cpp_shared = prebuilt_dir
                    .join("sysroot/usr/lib")
                    .join(abi.ndk_sysroot_triple())
                    .join("libc++_shared.so");
                if cpp_shared.is_file() {
                    fs::copy(&cpp_shared, out.join("libc++_shared.so"))?;
                }
            }
            Ok(())
        }
        "ios" => {
            let sdk = match sdk_str
                .as_deref()
                .ok_or_else(|| anyhow!("missing required --sdk <iphoneos|iphonesimulator>"))?
            {
                "iphoneos" | "device" => IosSdk::Device,
                "iphonesimulator" | "simulator" => IosSdk::Simulator,
                other => bail!("unsupported iOS SDK '{other}'"),
            };
            let toolchain = IosToolchain::discover(sdk)?;
            stage_ios_physx(&root, &toolchain, sdk, &deployment_target, &out)?;
            Ok(())
        }
        other => bail!("unsupported platform '{other}': expected 'android' or 'ios'"),
    }
}
