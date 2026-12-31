//! End-to-end Android APK & RAM regression guards.
//!
//! Verifies the four core Android size/RAM invariants across the real `unbound-build` pipeline:
//! 1. `build_android_gradle` and direct APK ZIP packing NEVER disable compression on `.ushader`
//!    (`noCompress += ['ushader']` is forbidden and `assets/unbound/shaders.ushader` is DEFLATEd).
//! 2. `managed_trim` release defaults (`DEFAULT_ANDROID_MANAGED_TRIM_MODE`) prune unreachable BCL
//!    assemblies AND strip ReadyToRun native headers, keeping minimal Android BCL raw size strictly
//!    under a tight regression ceiling.
//! 3. `.udoc` (`UYB2`) and `.umesh` (`UMB3` + `CHUNK_CODEC_RAW`) Android packaging formats emit raw
//!    inner payloads (never double-compressed inner LZ4) so outer ZIP DEFLATE achieves real
//!    compression ratios.
//! 4. Texture and audio Android packaging policies enforce zero raw WAV/AIFF clips (for default
//!    Vorbis imports) and zero oversized uncompressed PNGs outside `StreamingAssets/`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use unbound_build::build_android::android_incremental::package_apk_incremental;
use unbound_build::build_android::{
    AndroidAbi, AndroidTextureCompression, AndroidToolchain, PackedAssetEntry, PackedScene,
    bake_android_models_incremental, bake_android_yaml_documents_incremental,
    compress_android_audio_incremental, compress_android_textures_incremental,
    parse_packed_texture_meta, plan_android_il_dotnet_cache_entries,
};
use unbound_build::build_android_gradle::{
    AndroidDisplayManifestConfig, AndroidLibModule, AndroidSdkPlugins, GradleProjectConfig,
    generate_gradle_project,
};
use unbound_build::build_ios::UnityLinkRules;
use unbound_build::incremental::unique_tmp_suffix;
use unbound_build::managed_trim::{
    AndroidManagedTrimMode, DEFAULT_ANDROID_MANAGED_TRIM_MODE, ResolvedManagedTrim,
    compute_reachable_managed_assemblies, file_has_ready_to_run,
};
use unbound_project::Project;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}_{}", unique_tmp_suffix()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn zip_deflate_len(name: &str, payload: &[u8]) -> usize {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file(name, opts).unwrap();
        zw.write_all(payload).unwrap();
        zw.finish().unwrap();
    }
    cursor.into_inner().len()
}

/// Builds a minimal valid PE32+ ECMA-335 `.dll` referencing `asm_refs` (used as a minimal game
/// root when pruning the real installed .NET BCL).
fn build_minimal_game_pe(asm_refs: &[&str]) -> Vec<u8> {
    let mut strings = vec![0u8];
    let mut intern = |s: &str| -> u16 {
        if s.is_empty() {
            return 0;
        }
        let off = strings.len() as u16;
        strings.extend_from_slice(s.as_bytes());
        strings.push(0);
        off
    };

    let mod_name = intern("Assembly-CSharp.dll");
    let td_mod = intern("<Module>");
    let td_game = intern("Bootstrap");
    let td_ns = intern("Game");
    let asm_ref_offs: Vec<u16> = asm_refs.iter().map(|s| intern(s)).collect();
    while !strings.len().is_multiple_of(4) {
        strings.push(0);
    }

    let mut valid: u64 = (1u64 << 0x00) | (1u64 << 0x02);
    let mut row_counts: Vec<u32> = vec![1, 2];
    if !asm_ref_offs.is_empty() {
        valid |= 1u64 << 0x23;
        row_counts.push(asm_ref_offs.len() as u32);
    }

    let mut tables = Vec::new();
    tables.extend_from_slice(&0u32.to_le_bytes()); // Reserved
    tables.extend_from_slice(&[2, 0, 0, 1]); // Major=2, Minor=0, HeapSizes=0 (2-byte indices), Reserved=1
    tables.extend_from_slice(&valid.to_le_bytes());
    tables.extend_from_slice(&0u64.to_le_bytes()); // Sorted
    for rc in &row_counts {
        tables.extend_from_slice(&rc.to_le_bytes());
    }
    // 0x00 Module: Generation(2) + Name(2) + Mvid(2) + EncId(2) + EncBaseId(2)
    tables.extend_from_slice(&0u16.to_le_bytes());
    tables.extend_from_slice(&mod_name.to_le_bytes());
    tables.extend_from_slice(&[0u8; 6]);
    // 0x02 TypeDef (2 rows): Flags(4) + Name(2) + Namespace(2) + Extends(2) + FieldList(2) + MethodList(2)
    for (nm, ns) in [(td_mod, 0u16), (td_game, td_ns)] {
        tables.extend_from_slice(&0u32.to_le_bytes());
        tables.extend_from_slice(&nm.to_le_bytes());
        tables.extend_from_slice(&ns.to_le_bytes());
        tables.extend_from_slice(&0u16.to_le_bytes());
        tables.extend_from_slice(&1u16.to_le_bytes());
        tables.extend_from_slice(&1u16.to_le_bytes());
    }
    // 0x23 AssemblyRef: Ver(8) + Flags(4) + PubKey(2) + Name(2) + Culture(2) + Hash(2) = 20 bytes
    for nm_off in asm_ref_offs {
        tables.extend_from_slice(&[0u8; 14]);
        tables.extend_from_slice(&nm_off.to_le_bytes());
        tables.extend_from_slice(&[0u8; 4]);
    }
    while !tables.len().is_multiple_of(4) {
        tables.push(0);
    }

    let ver = b"v4.0.30319\0\0";
    let mut meta = Vec::new();
    meta.extend_from_slice(b"BSJB");
    meta.extend_from_slice(&1u16.to_le_bytes());
    meta.extend_from_slice(&1u16.to_le_bytes());
    meta.extend_from_slice(&0u32.to_le_bytes());
    meta.extend_from_slice(&(ver.len() as u32).to_le_bytes());
    meta.extend_from_slice(ver);
    meta.extend_from_slice(&0u16.to_le_bytes());
    meta.extend_from_slice(&2u16.to_le_bytes()); // #~ and #Strings

    let header_end = meta.len() + (8 + 4) + (8 + 12);
    let tables_off = header_end as u32;
    let strings_off = tables_off + tables.len() as u32;
    meta.extend_from_slice(&tables_off.to_le_bytes());
    meta.extend_from_slice(&(tables.len() as u32).to_le_bytes());
    meta.extend_from_slice(b"#~\0\0");
    meta.extend_from_slice(&strings_off.to_le_bytes());
    meta.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    meta.extend_from_slice(b"#Strings\0\0\0\0");
    meta.extend_from_slice(&tables);
    meta.extend_from_slice(&strings);

    let mut pe = vec![0u8; 0x200];
    pe[0..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    pe[0x94..0x96].copy_from_slice(&240u16.to_le_bytes()); // SizeOfOptionalHeader (PE32+)
    let opt = 0x98;
    pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
    let cli_rva: u32 = 0x2000;
    let dirs = opt + 112;
    pe[dirs - 4..dirs].copy_from_slice(&16u32.to_le_bytes());
    pe[dirs + 14 * 8..dirs + 14 * 8 + 4].copy_from_slice(&cli_rva.to_le_bytes());
    pe[dirs + 14 * 8 + 4..dirs + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());

    let sec = opt + 240;
    let sec_size = (72 + meta.len()) as u32;
    pe[sec..sec + 5].copy_from_slice(b".text");
    pe[sec + 8..sec + 12].copy_from_slice(&sec_size.to_le_bytes());
    pe[sec + 12..sec + 16].copy_from_slice(&cli_rva.to_le_bytes());
    pe[sec + 16..sec + 20].copy_from_slice(&sec_size.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());

    let mut cli = [0u8; 72];
    cli[0..4].copy_from_slice(&72u32.to_le_bytes());
    cli[8..12].copy_from_slice(&(cli_rva + 72).to_le_bytes());
    cli[12..16].copy_from_slice(&(meta.len() as u32).to_le_bytes());
    pe.extend_from_slice(&cli);
    pe.extend_from_slice(&meta);
    pe
}

fn build_pcm_wav_1s_mono_44k() -> Vec<u8> {
    let sample_rate: u32 = 44_100;
    let num_samples: usize = 44_100;
    let data_bytes = (num_samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..num_samples {
        let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (sample_rate as f32)).sin();
        wav.extend_from_slice(&((s * 16000.0) as i16).to_le_bytes());
    }
    wav
}

fn build_pcm_aiff_1s_mono_44k() -> Vec<u8> {
    let num_samples: u32 = 44_100;
    let pcm_bytes = num_samples * 2;
    let ssnd_chunk_size = 8 + pcm_bytes; // offset(4) + blockSize(4) + samples
    let form_size = 4 + (8 + 18) + (8 + ssnd_chunk_size);
    let mut aiff = Vec::with_capacity((8 + form_size) as usize);
    aiff.extend_from_slice(b"FORM");
    aiff.extend_from_slice(&form_size.to_be_bytes());
    aiff.extend_from_slice(b"AIFF");
    // COMM chunk: 18 bytes
    aiff.extend_from_slice(b"COMM");
    aiff.extend_from_slice(&18u32.to_be_bytes());
    aiff.extend_from_slice(&1u16.to_be_bytes()); // channels = 1
    aiff.extend_from_slice(&num_samples.to_be_bytes());
    aiff.extend_from_slice(&16u16.to_be_bytes()); // sampleSize = 16 bits
    // 44100.0 in 80-bit IEEE 754 extended float: exponent=0x400E, mantissa=0xAC44000000000000
    aiff.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    // SSND chunk
    aiff.extend_from_slice(b"SSND");
    aiff.extend_from_slice(&ssnd_chunk_size.to_be_bytes());
    aiff.extend_from_slice(&0u32.to_be_bytes()); // offset
    aiff.extend_from_slice(&0u32.to_be_bytes()); // blockSize
    for i in 0..num_samples {
        let s = (2.0 * std::f32::consts::PI * 523.25 * (i as f32) / 44_100.0).sin();
        aiff.extend_from_slice(&((s * 16000.0) as i16).to_be_bytes());
    }
    aiff
}

fn write_png(path: &Path, w: u32, h: u32, mut f: impl FnMut(u32, u32) -> [u8; 4]) {
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.put_pixel(x, y, image::Rgba(f(x, y)));
        }
    }
    img.save(path).unwrap();
}

#[test]
fn gradle_and_apk_zip_never_store_ushader_uncompressed() {
    let tmp = TempDirGuard::new("unbound_apk_budget_gradle_ushader");
    let root = tmp.path();

    let gradle_out = root.join("gradle-out");
    let stage_res = root.join("res");
    let stage_java = root.join("java");
    let stage_libs = root.join("libs");
    let stage_assets = root.join("assets");
    fs::create_dir_all(stage_assets.join("unbound")).unwrap();
    fs::create_dir_all(&stage_res).unwrap();
    fs::create_dir_all(&stage_java).unwrap();
    fs::create_dir_all(&stage_libs).unwrap();

    let ushader_payload = b"USHADER-COMPRESSIBLE-SHADER-BUNDLE-DATA-BLOCK-0123456789".repeat(512);
    fs::write(
        stage_assets.join("unbound/shaders.ushader"),
        &ushader_payload,
    )
    .unwrap();

    let mut plugins = AndroidSdkPlugins::default();
    plugins.androidlibs.push(AndroidLibModule {
        module_name: "androidlib_0_BudgetTestLib".to_string(),
        namespace: "com.example.budgetlib".to_string(),
        manifest: None,
        res_dir: None,
        assets_dir: None,
        jars: Vec::new(),
        aars: Vec::new(),
        java_sources: Vec::new(),
        kotlin_sources: Vec::new(),
        native_libs: BTreeMap::new(),
    });

    let toolchain = AndroidToolchain {
        sdk_root: root.join("sdk"),
        ndk_root: None,
        ndk_llvm_bin: None,
        build_tools: root.join("sdk/build-tools/35.0.0"),
        aapt2: root.join("sdk/build-tools/35.0.0/aapt2"),
        d8: root.join("sdk/build-tools/35.0.0/d8"),
        zipalign: root.join("sdk/build-tools/35.0.0/zipalign"),
        apksigner: root.join("sdk/build-tools/35.0.0/apksigner"),
        android_jar: root.join("sdk/platforms/android-35/android.jar"),
        target_sdk: 35,
        javac: PathBuf::from("javac"),
        java: PathBuf::from("java"),
        keytool: PathBuf::from("keytool"),
        java_home: None,
        bundletool_jar: None,
        gradle: None,
    };

    generate_gradle_project(&GradleProjectConfig {
        out_dir: &gradle_out,
        package_name: "com.example.budgetguard",
        product_name: "BudgetGuard",
        version_name: "1.0",
        version_code: 1,
        unity_version: "6000.0.71f1",
        min_sdk: 24,
        target_sdk: 35,
        screen_orientation: "portrait",
        is_game: true,
        display: AndroidDisplayManifestConfig::default(),
        has_app_icon: false,
        abis: &[AndroidAbi::Arm64V8a],
        toolchain: &toolchain,
        res_stage: &stage_res,
        java_stage: &stage_java,
        lib_stage: &stage_libs,
        assets_stage: &stage_assets,
        plugins: &plugins,
        minify_release: true,
        minify_debug: false,
        use_custom_proguard_file: false,
        signing: None,
    })
    .unwrap();

    let app_gradle = fs::read_to_string(gradle_out.join("app/build.gradle")).unwrap();
    let androidlib_gradle =
        fs::read_to_string(gradle_out.join("androidlib_0_BudgetTestLib/build.gradle")).unwrap();

    for (label, content) in [
        ("app/build.gradle", &app_gradle),
        (".androidlib/build.gradle", &androidlib_gradle),
    ] {
        let lower_all = content.to_ascii_lowercase();
        assert!(
            !lower_all.contains("ushader"),
            "{label} must never reference ushader (including single- or multi-line noCompress rules)"
        );
        assert!(
            content.contains("noCompress += ['udocpack']"),
            "{label} must keep docs.udocpack Stored (noCompress += ['udocpack']) for zero-copy pread"
        );
        assert!(
            content.contains("noCompress += ['.bundle']"),
            "{label} must keep UnityFS .bundle archives Stored (noCompress += ['.bundle']) for zero-copy APK fd pread"
        );
    }

    // Stage a small UDP1 docs.udocpack and an internally LZ4-compressed `.bundle` alongside
    // shaders.ushader to verify direct APK ZIP packaging stores `.udocpack` and `.bundle`
    // uncompressed (`Stored`) while DEFLATE-compressing `shaders.ushader`.
    {
        let mut pb = unbound_bundle::udocpack::UdocPackBuilder::new(
            unbound_bundle::udocpack::UdocPackConfig::default(),
        );
        let doc = unbound_yaml::parse_documents(
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: BudgetCheck\n",
        )
        .unwrap();
        pb.add_entry("scenes/0.unity.udoc", unbound_scene::encode_documents(&doc))
            .unwrap();
        pb.write_to_file(&stage_assets.join("unbound/docs.udocpack"))
            .unwrap();
        let sample_bundle_dir = stage_assets.join("aa/Android");
        fs::create_dir_all(&sample_bundle_dir).unwrap();
        fs::write(
            sample_bundle_dir.join("sample.bundle"),
            b"UnityFS\0sample-compressed-bundle-payload",
        )
        .unwrap();
    }

    // Verify direct APK ZIP packaging also DEFLATE-compresses `assets/unbound/shaders.ushader`.
    let base_apk = root.join("base.apk");
    {
        let f = fs::File::create(&base_apk).unwrap();
        let mut zw = ZipWriter::new(f);
        zw.start_file(
            "AndroidManifest.xml",
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
        zw.write_all(b"stub-manifest").unwrap();
        zw.finish().unwrap();
    }
    let out_apk = root.join("out.apk");
    let prev_apk = root.join("prev.apk");
    let prev_manifest = root.join("prev-zip-manifest.json");
    let dex_dir = root.join("dex");
    fs::create_dir_all(&dex_dir).unwrap();
    package_apk_incremental(
        &base_apk,
        &dex_dir,
        &stage_libs,
        &stage_assets,
        &out_apk,
        &prev_apk,
        &prev_manifest,
        &BTreeMap::new(),
    )
    .unwrap();

    let mut archive = ZipArchive::new(fs::File::open(&out_apk).unwrap()).unwrap();
    {
        let entry = archive
            .by_name("assets/unbound/shaders.ushader")
            .expect("shaders.ushader must be present in APK");
        assert_eq!(
            entry.compression(),
            CompressionMethod::Deflated,
            "assets/unbound/shaders.ushader must be DEFLATE-compressed in APK, never Stored"
        );
        assert!(
            entry.compressed_size() < entry.size() / 2,
            "expected shaders.ushader to compress >50% under APK DEFLATE (compressed={}, raw={})",
            entry.compressed_size(),
            entry.size()
        );
    }
    {
        let pack_entry = archive
            .by_name("assets/unbound/docs.udocpack")
            .expect("docs.udocpack must be present in APK");
        assert_eq!(
            pack_entry.compression(),
            CompressionMethod::Stored,
            "assets/unbound/docs.udocpack must be Stored in APK for zero-copy pread"
        );
    }
    {
        let bundle_entry = archive
            .by_name("assets/aa/Android/sample.bundle")
            .expect("sample.bundle must be present in APK");
        assert_eq!(
            bundle_entry.compression(),
            CompressionMethod::Stored,
            "assets/aa/Android/sample.bundle must be Stored in APK for zero-copy fd pread"
        );
    }
}

#[test]
fn managed_trim_default_release_prunes_bcl_and_strips_r2r_within_budget() {
    // 1. Default release trim mode must enable BOTH assembly pruning and ReadyToRun stripping.
    let mode = AndroidManagedTrimMode::parse(DEFAULT_ANDROID_MANAGED_TRIM_MODE).unwrap();
    assert_eq!(
        mode.resolve(true),
        ResolvedManagedTrim {
            prune_assemblies: true,
            strip_r2r: true,
        },
        "DEFAULT_ANDROID_MANAGED_TRIM_MODE in release must enable both pruning and R2R stripping"
    );
    assert_eq!(
        mode.resolve(false),
        ResolvedManagedTrim {
            prune_assemblies: false,
            strip_r2r: false,
        },
        "DEFAULT_ANDROID_MANAGED_TRIM_MODE in debug must leave BCL untrimmed"
    );

    // 2. Discover the real installed .NET 10 BCL (`shared/Microsoft.NETCore.App/10.*`).
    let dotnet_root = unbound_host::dotnet_root().expect("installed .NET 10 runtime");
    let shared_root = dotnet_root.join("shared/Microsoft.NETCore.App");
    let mut versions: Vec<PathBuf> = fs::read_dir(&shared_root)
        .expect("read shared/Microsoft.NETCore.App")
        .filter_map(|e| {
            let p = e.ok()?.path();
            let name = p.file_name()?.to_str()?;
            (p.is_dir() && name.starts_with(&format!("{}.", unbound_host::DOTNET_MAJOR)))
                .then_some(p)
        })
        .collect();
    versions.sort();
    let bcl_dir = versions
        .pop()
        .expect("at least one .NET 10 shared framework directory");

    let mut bcl_dlls: Vec<(String, PathBuf)> = fs::read_dir(&bcl_dir)
        .unwrap()
        .filter_map(|e| {
            let p = e.ok()?.path();
            let name = p.file_name()?.to_str()?.to_string();
            if !p.is_file() || !name.to_ascii_lowercase().ends_with(".dll") {
                return None;
            }
            // Filter out native runtime DLLs (e.g. coreclr.dll / clrjit.dll on Windows) so
            // pruning metrics measure managed BCL assemblies consistently across OSes.
            let bytes = fs::read(&p).ok()?;
            unbound_build::managed_trim::parse_assembly_metadata(&bytes)
                .is_some()
                .then_some((name, p))
        })
        .collect();
    bcl_dlls.sort_by(|a, b| a.0.cmp(&b.0));
    let total_unpruned_bytes: u64 = bcl_dlls
        .iter()
        .map(|(_, p)| fs::metadata(p).unwrap().len())
        .sum();
    assert!(
        total_unpruned_bytes > 50 * 1024 * 1024,
        "expected full unpruned .NET BCL > 50 MiB, got {} B",
        total_unpruned_bytes
    );

    let tmp = TempDirGuard::new("unbound_apk_budget_managed_trim");
    let game_dll = tmp.path().join("Assembly-CSharp.dll");
    fs::write(
        &game_dll,
        build_minimal_game_pe(&["System.Runtime", "UnityEngine.CoreModule"]),
    )
    .unwrap();

    let sel = compute_reachable_managed_assemblies(
        &[game_dll],
        &bcl_dlls,
        &[],
        &UnityLinkRules::default(),
    );
    assert!(
        sel.fallback_reason.is_none(),
        "unexpected trim fallback: {:?}",
        sel.fallback_reason
    );

    let pruned_names: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
    for must_prune in [
        "System.Private.Xml.dll",
        "System.Data.Common.dll",
        "System.Net.Http.dll",
        "System.Linq.Expressions.dll",
        "System.Private.DataContractSerialization.dll",
        "Microsoft.VisualBasic.Core.dll",
        "Microsoft.CSharp.dll",
    ] {
        assert!(
            pruned_names.contains(must_prune),
            "minimal Android release build must prune unreferenced heavy BCL assembly {must_prune}"
        );
    }

    let kept_unstripped_bytes: u64 = sel
        .kept_managed
        .iter()
        .map(|(_, p)| fs::metadata(p).unwrap().len())
        .sum();
    let pruned_bytes: u64 = sel
        .pruned_managed
        .iter()
        .map(|(_, p)| fs::metadata(p).unwrap().len())
        .sum();

    // Tight regression ceiling on pruned minimal .NET 10 BCL BEFORE R2R stripping:
    // Full .NET 10 BCL is ~58+ MiB; minimal pruned set (~26.7 MiB across ~56 DLLs) must stay
    // strictly below 30 MiB raw and prune at least 25 MiB (and >= 90 unreachable BCL DLLs).
    const MAX_MINIMAL_PRUNED_R2R_BCL_BYTES: u64 = 30 * 1024 * 1024;
    const MIN_PRUNED_BCL_SAVINGS_BYTES: u64 = 25 * 1024 * 1024;
    assert!(
        kept_unstripped_bytes < MAX_MINIMAL_PRUNED_R2R_BCL_BYTES,
        "pruned minimal BCL raw size regressed: {:.2} MiB ({} DLLs) >= {:.2} MiB ceiling",
        kept_unstripped_bytes as f64 / (1024.0 * 1024.0),
        sel.kept_managed.len(),
        MAX_MINIMAL_PRUNED_R2R_BCL_BYTES as f64 / (1024.0 * 1024.0),
    );
    assert!(
        pruned_bytes >= MIN_PRUNED_BCL_SAVINGS_BYTES && sel.pruned_managed.len() >= 90,
        "expected >= 25 MiB and >= 90 DLLs pruned from minimal .NET BCL, got {:.2} MiB ({} pruned DLLs)",
        pruned_bytes as f64 / (1024.0 * 1024.0),
        sel.pruned_managed.len(),
    );

    // 3. Verify R2R strip planner schedules every R2R-flagged kept BCL DLL (including CoreLib
    //    under default `keep_r2r_corelib = false`).
    let empty_r2r_cache = tmp.path().join("r2r-cache");
    fs::create_dir_all(&empty_r2r_cache).unwrap();
    let r2r_plan = plan_android_il_dotnet_cache_entries(
        &empty_r2r_cache,
        &sel.kept_managed,
        &HashMap::new(),
        false,
    )
    .unwrap();
    let actual_r2r_count = sel
        .kept_managed
        .iter()
        .filter(|(_, p)| file_has_ready_to_run(p).unwrap_or(false))
        .count();
    assert!(
        actual_r2r_count > 0,
        "expected host .NET BCL to contain ReadyToRun-compiled assemblies"
    );
    assert_eq!(
        r2r_plan.misses.len(),
        actual_r2r_count,
        "every kept R2R BCL DLL must be scheduled for ReadyToRun stripping"
    );

    // 4. When Unbound.Host.dll is built (always true in CI and `land.py`), invoke the real
    //    `strip-r2r-dotnet` pass on the kept minimal BCL and enforce the tight IL-only ceiling!
    if unbound_host::managed_dir().is_ok() {
        let stripped_out = tmp.path().join("stripped-bcl");
        fs::create_dir_all(&stripped_out).unwrap();
        let kept_lower: BTreeSet<String> = sel
            .kept_managed
            .iter()
            .map(|(n, _)| n.to_ascii_lowercase())
            .collect();
        let mut exclude_names: Vec<String> = bcl_dlls
            .iter()
            .filter(|(n, _)| !kept_lower.contains(&n.to_ascii_lowercase()))
            .map(|(n, _)| n.clone())
            .collect();
        exclude_names.sort();

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct StripReport {
            #[serde(default)]
            stripped: usize,
            #[serde(default)]
            failed: usize,
        }

        let runtime = unbound_host::ManagedRuntime::start()
            .expect("start CoreCLR for strip-r2r-dotnet regression guard");
        let report: StripReport = runtime
            .call(
                "strip-r2r-dotnet",
                &serde_json::json!({
                    "sourceDir": bcl_dir.to_string_lossy(),
                    "outputDir": stripped_out.to_string_lossy(),
                    "excludeNames": exclude_names,
                    "skipExcludedCopies": true,
                }),
            )
            .expect("strip-r2r-dotnet invocation");
        assert_eq!(
            report.failed, 0,
            "strip-r2r-dotnet must succeed with 0 failures on kept minimal BCL"
        );
        assert!(
            report.stripped > 0,
            "strip-r2r-dotnet must strip at least one R2R BCL assembly"
        );

        let mut final_raw_bytes: u64 = 0;
        let mut remaining_r2r: Vec<String> = Vec::new();
        for (name, orig_path) in &sel.kept_managed {
            let candidate = stripped_out.join(name);
            let effective = if candidate.is_file() {
                candidate
            } else {
                orig_path.clone()
            };
            if file_has_ready_to_run(&effective).unwrap() {
                remaining_r2r.push(name.clone());
            }
            final_raw_bytes += fs::metadata(&effective).unwrap().len();
        }
        assert!(
            remaining_r2r.is_empty(),
            "ReadyToRun native headers must be stripped from all kept minimal Android BCL DLLs, remaining: {remaining_r2r:?}"
        );

        // Tight regression ceiling on final pruned + R2R-stripped minimal Android BCL raw size:
        // Pure-IL pruned minimal .NET 10 BCL is ~9.8 MiB raw (vs ~58.8 MiB unpruned R2R).
        const MAX_MINIMAL_STRIPPED_IL_BCL_BYTES: u64 = 13 * 1024 * 1024;
        assert!(
            final_raw_bytes < MAX_MINIMAL_STRIPPED_IL_BCL_BYTES,
            "minimal pruned + R2R-stripped Android BCL raw size regressed: {:.2} MiB >= {:.2} MiB ceiling",
            final_raw_bytes as f64 / (1024.0 * 1024.0),
            MAX_MINIMAL_STRIPPED_IL_BCL_BYTES as f64 / (1024.0 * 1024.0),
        );
        assert!(
            final_raw_bytes * 100 < kept_unstripped_bytes * 65,
            "R2R stripping must cut minimal BCL raw size by >35% ({:.2} MiB -> {:.2} MiB)",
            kept_unstripped_bytes as f64 / (1024.0 * 1024.0),
            final_raw_bytes as f64 / (1024.0 * 1024.0),
        );
    }
}

#[test]
fn android_udoc_uyb2_and_umesh_umb3_emit_raw_payloads_for_zip_deflate() {
    let tmp = TempDirGuard::new("unbound_apk_budget_udoc_umesh");
    let root = tmp.path();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
    fs::create_dir_all(root.join("Assets/Data")).unwrap();
    fs::create_dir_all(root.join("Assets/Models")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        "{\"dependencies\": {}}\n",
    )
    .unwrap();

    let mut scene_yaml = String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
    for i in 0..48 {
        let go_id = 1000 + i * 2;
        let tr_id = 1001 + i * 2;
        scene_yaml.push_str(&format!(
            "--- !u!1 &{go_id}\n\
GameObject:\n\
  m_Component:\n\
  - component: {{fileID: {tr_id}}}\n\
  m_Layer: 0\n\
  m_Name: GuardProp_{i:02}\n\
  m_TagString: Untagged\n\
  m_IsActive: 1\n\
--- !u!4 &{tr_id}\n\
Transform:\n\
  m_GameObject: {{fileID: {go_id}}}\n\
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n\
  m_LocalPosition: {{x: {x:.2}, y: 0, z: {z:.2}}}\n\
  m_LocalScale: {{x: 1, y: 1, z: 1}}\n\
  m_Children: []\n\
  m_Father: {{fileID: 0}}\n",
            x = (i % 8) as f32 * 2.5,
            z = (i / 8) as f32 * 2.5,
        ));
    }
    let scene_path = root.join("Assets/Scenes/GuardScene.unity");
    fs::write(&scene_path, &scene_yaml).unwrap();
    fs::write(
        root.join("Assets/Scenes/GuardScene.unity.meta"),
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n",
    )
    .unwrap();

    let mut asset_yaml = String::from(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: ItemTable\n  m_Entries:\n",
    );
    let categories = [
        "Weapon",
        "Armor",
        "Consumable",
        "Material",
        "Quest",
        "Relic",
    ];
    let rarities = ["Common", "Uncommon", "Rare", "Epic", "Legendary"];
    for i in 0..96 {
        let cat = categories[i % categories.len()];
        let rar = rarities[(i * 3) % rarities.len()];
        asset_yaml.push_str(&format!(
            "  - id: entry_{cat}_{i:03}\n    displayName: \"{rar} {cat} #{i} of the Northern Citadel\"\n    prefab: {{fileID: {}, guid: {:08x}a1b2c3d4e5f60718293a4b5c, type: 3}}\n    stats: {{power: {:.2}, armor: {:.2}, weight: {:.3}, tier: {}}}\n    cost: {}\n",
            100000 + i * 17,
            0x1000_0000u32 + (i as u32 * 2654435761u32.wrapping_rem(997)),
            12.5 + (i as f32) * 1.37,
            4.25 + ((i * 7) % 23) as f32 * 0.85,
            0.75 + ((i * 5) % 19) as f32 * 0.125,
            1 + (i % 5),
            100 + i * 35,
        ));
    }
    let asset_path = root.join("Assets/Data/ItemTable.asset");
    fs::write(&asset_path, &asset_yaml).unwrap();
    fs::write(
        root.join("Assets/Data/ItemTable.asset.meta"),
        "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n",
    )
    .unwrap();

    // Smooth 16x16 OBJ mesh with normals and UVs.
    let mut obj = String::new();
    let grid = 16usize;
    for z in 0..grid {
        for x in 0..grid {
            let fx = x as f32 * 0.25;
            let fz = z as f32 * 0.25;
            let fy = ((fx * 0.7).sin() * (fz * 0.7).cos()) * 0.5;
            obj.push_str(&format!("v {fx:.5} {fy:.5} {fz:.5}\n"));
        }
    }
    for z in 0..grid {
        for x in 0..grid {
            obj.push_str(&format!(
                "vt {:.5} {:.5}\n",
                x as f32 / (grid - 1) as f32,
                z as f32 / (grid - 1) as f32
            ));
        }
    }
    for _ in 0..(grid * grid) {
        obj.push_str("vn 0.00000 1.00000 0.00000\n");
    }
    for z in 0..(grid - 1) {
        for x in 0..(grid - 1) {
            let v00 = z * grid + x + 1;
            let v10 = v00 + 1;
            let v01 = v00 + grid;
            let v11 = v01 + 1;
            obj.push_str(&format!(
                "f {v00}/{v00}/{v00} {v01}/{v01}/{v01} {v10}/{v10}/{v10}\n\
                 f {v10}/{v10}/{v10} {v01}/{v01}/{v01} {v11}/{v11}/{v11}\n"
            ));
        }
    }
    let obj_path = root.join("Assets/Models/Surface.obj");
    fs::write(&obj_path, &obj).unwrap();
    fs::write(
        root.join("Assets/Models/Surface.obj.meta"),
        "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let db = project.asset_db();

    let mut packed_scenes = vec![PackedScene {
        build_index: 0,
        unity_path: "Assets/Scenes/GuardScene.unity".into(),
        pack_path: "scenes/0.unity".into(),
    }];
    let mut packed_assets = vec![
        "assets/Assets/Data/ItemTable.asset".to_string(),
        "assets/Assets/Models/Surface.obj".to_string(),
    ];
    let mut asset_index = vec![
        PackedAssetEntry {
            guid: "22222222222222222222222222222222".into(),
            unity_path: "Assets/Data/ItemTable.asset".into(),
            pack_path: "assets/Assets/Data/ItemTable.asset".into(),
            kind: "yaml".into(),
            main_file_id: 11400000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "33333333333333333333333333333333".into(),
            unity_path: "Assets/Models/Surface.obj".into(),
            pack_path: "assets/Assets/Models/Surface.obj".into(),
            kind: "model".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
    ];
    let mut staged_sources = BTreeMap::new();
    staged_sources.insert("scenes/0.unity".into(), scene_path.clone());
    staged_sources.insert(
        "assets/Assets/Data/ItemTable.asset".into(),
        asset_path.clone(),
    );
    staged_sources.insert("assets/Assets/Models/Surface.obj".into(), obj_path.clone());

    bake_android_models_incremental(
        &project,
        &db,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_sources,
    )
    .unwrap();
    let cache_dir = project.unbound_dir().join("android-build/cache");
    bake_android_yaml_documents_incremental(
        &db,
        &cache_dir,
        &mut packed_scenes,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_sources,
    )
    .unwrap();

    // 1. `.udoc` must emit raw UYB3 (never UDZ1 LZ4), shrink dramatically vs legacy UYB2, and
    //    pack even smaller into `docs.udocpack`.
    for (label, pack_key) in [
        ("scene", "scenes/0.unity.udoc"),
        ("asset", "assets/Assets/Data/ItemTable.asset.udoc"),
    ] {
        let udoc_bytes = fs::read(
            staged_sources
                .get(pack_key)
                .unwrap_or_else(|| panic!("expected baked {label} .udoc at {pack_key}")),
        )
        .unwrap();
        assert_eq!(
            &udoc_bytes[..4],
            unbound_bundle::udoc::UDOC_RAW_MAGIC,
            "Android {label} .udoc must emit raw UYB3 (not UDZ1 double-compression)"
        );
        assert_ne!(&udoc_bytes[..4], unbound_bundle::udoc::UDOC_LZ4_MAGIC);

        let double_compressed = unbound_bundle::udoc::encode(&udoc_bytes).unwrap();
        assert_eq!(
            &double_compressed[..4],
            unbound_bundle::udoc::UDOC_LZ4_MAGIC
        );

        let raw_zip_len = zip_deflate_len(pack_key, &udoc_bytes);
        let double_zip_len = zip_deflate_len(pack_key, &double_compressed);
        let legacy_uyb2 = unbound_scene::encode_documents_v2(
            &unbound_scene::decode_documents(&udoc_bytes).unwrap(),
        );
        let legacy_uyb2_zip_len = zip_deflate_len(pack_key, &legacy_uyb2);
        assert!(
            udoc_bytes.len() * 100 < legacy_uyb2.len() * 55,
            "raw UYB3 {label} .udoc must shrink raw payload by >45% vs UYB2 ({} vs {})",
            udoc_bytes.len(),
            legacy_uyb2.len()
        );
        assert!(
            raw_zip_len < legacy_uyb2_zip_len,
            "raw UYB3 {label} .udoc inside ZIP DEFLATE must beat legacy UYB2 ZIP DEFLATE ({raw_zip_len} vs {legacy_uyb2_zip_len})"
        );
        assert!(
            raw_zip_len < double_zip_len,
            "raw UYB3 {label} .udoc inside ZIP DEFLATE must beat double-compressed DEFLATE(UDZ1): {raw_zip_len} vs {double_zip_len}"
        );
    }

    // 2. `.umesh` must emit UMSH v6 + CHUNK_CODEC_RAW + UMB3 (never inner LZ4) and beat
    //    double-compressed inner-LZ4 `.umesh` inside outer ZIP DEFLATE.
    let umesh_key = "assets/Assets/Models/Surface.obj.umesh";
    let android_umesh = fs::read(
        staged_sources
            .get(umesh_key)
            .expect("expected baked Surface.obj.umesh"),
    )
    .unwrap();
    assert_eq!(&android_umesh[..4], unbound_bundle::umesh::UMESH_MAGIC);
    assert_eq!(
        u16::from_le_bytes([android_umesh[4], android_umesh[5]]),
        unbound_bundle::umesh::UMESH_FORMAT_VERSION
    );
    assert_ne!(
        u16::from_le_bytes([android_umesh[6], android_umesh[7]])
            & unbound_bundle::umesh::HEADER_FLAG_CODEC_TAGGED,
        0
    );
    let docs_len = u32::from_le_bytes(android_umesh[16..20].try_into().unwrap()) as usize;
    let mesh_count = u32::from_le_bytes(android_umesh[20..24].try_into().unwrap()) as usize;
    assert!(
        mesh_count >= 1,
        "expected at least one mesh in Surface.obj.umesh"
    );
    assert_eq!(
        android_umesh[24 + 4],
        unbound_bundle::umesh::CHUNK_CODEC_RAW,
        "Android .umesh docs chunk must use CHUNK_CODEC_RAW"
    );
    let dir_offset = 24 + docs_len;
    let mut raw_mesh_payloads = Vec::with_capacity(mesh_count);
    for i in 0..mesh_count {
        let entry = &android_umesh[dir_offset + i * 8..dir_offset + (i + 1) * 8];
        let off = u32::from_le_bytes(entry[0..4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(entry[4..8].try_into().unwrap()) as usize;
        let chunk = &android_umesh[off..off + len];
        assert_eq!(
            chunk[4],
            unbound_bundle::umesh::CHUNK_CODEC_RAW,
            "Android .umesh mesh[{i}] chunk must use CHUNK_CODEC_RAW"
        );
        assert_eq!(
            &chunk[5..9],
            unbound_bundle::umesh::UMB3_MAGIC,
            "Android .umesh mesh[{i}] must use UMB3 binary payload"
        );
        raw_mesh_payloads
            .push(unbound_bundle::umesh::read_mesh_payload(&android_umesh, i).unwrap());
    }

    let main_file_id = unbound_bundle::umesh::read_main_file_id(&android_umesh).unwrap();
    let docs_blob = unbound_bundle::umesh::read_docs_blob(&android_umesh).unwrap();
    let inner_lz4_umesh =
        unbound_bundle::umesh::encode(main_file_id, &docs_blob, &raw_mesh_payloads).unwrap();
    let raw_umesh_zip_len = zip_deflate_len(umesh_key, &android_umesh);
    let lz4_umesh_zip_len = zip_deflate_len(umesh_key, &inner_lz4_umesh);
    assert!(
        raw_umesh_zip_len < android_umesh.len(),
        "raw UMB3 .umesh must compress under outer ZIP DEFLATE ({raw_umesh_zip_len} vs {})",
        android_umesh.len()
    );
    assert!(
        raw_umesh_zip_len < lz4_umesh_zip_len,
        "raw UMB3 .umesh inside ZIP DEFLATE must beat double-compressed inner-LZ4 .umesh: {raw_umesh_zip_len} vs {lz4_umesh_zip_len}"
    );
}

#[test]
fn android_audio_and_texture_policies_block_raw_wav_aiff_and_oversized_png_outside_streaming_assets()
 {
    let tmp = TempDirGuard::new("unbound_apk_budget_audio_tex");
    let root = tmp.path();
    fs::create_dir_all(root.join("Assets/Audio")).unwrap();
    fs::create_dir_all(root.join("Assets/Textures")).unwrap();
    fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();

    // Audio fixtures: default Vorbis WAV + AIFF, PCM WAV, and ADPCM WAV outside StreamingAssets,
    // plus raw WAV inside StreamingAssets.
    let wav_bytes = build_pcm_wav_1s_mono_44k();
    let aiff_bytes = build_pcm_aiff_1s_mono_44k();
    let wav_path = root.join("Assets/Audio/sfx_default.wav");
    let aiff_path = root.join("Assets/Audio/sfx_default.aiff");
    let pcm_wav_path = root.join("Assets/Audio/sfx_pcm.wav");
    let adpcm_wav_path = root.join("Assets/Audio/sfx_adpcm.wav");
    let sa_wav_path = root.join("Assets/StreamingAssets/raw_clip.wav");
    fs::write(&wav_path, &wav_bytes).unwrap();
    fs::write(&aiff_path, &aiff_bytes).unwrap();
    fs::write(&pcm_wav_path, &wav_bytes).unwrap();
    fs::write(&adpcm_wav_path, &wav_bytes).unwrap();
    fs::write(&sa_wav_path, &wav_bytes).unwrap();
    fs::write(
        root.join("Assets/Audio/sfx_default.wav.meta"),
        "fileFormatVersion: 2\nguid: a0000000000000000000000000000001\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides: {}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Audio/sfx_default.aiff.meta"),
        "fileFormatVersion: 2\nguid: a0000000000000000000000000000002\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides: {}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Audio/sfx_pcm.wav.meta"),
        "fileFormatVersion: 2\nguid: a0000000000000000000000000000004\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 0\n    quality: 1\n  platformSettingOverrides: {}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Audio/sfx_adpcm.wav.meta"),
        "fileFormatVersion: 2\nguid: a0000000000000000000000000000005\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 2\n    quality: 1\n  platformSettingOverrides: {}\n",
    )
    .unwrap();

    // Texture fixtures:
    // 1. Default compressed PNG -> Etc2 .utex
    // 2. Uncompressed normal map PNG -> lossless Rgba8 .utex (never raw .png)
    // 3. Oversized (>= 1 MiB) uncompressed isReadable PNG -> lossless Rgba8 .utex (never raw .png)
    // 4. Oversized (>= 1 MiB) PNG inside StreamingAssets -> untouched raw .png
    let albedo_png = root.join("Assets/Textures/albedo.png");
    write_png(&albedo_png, 128, 128, |x, y| {
        [(x * 2) as u8, (y * 2) as u8, 128, 255]
    });
    fs::write(
        root.join("Assets/Textures/albedo.png.meta"),
        "fileFormatVersion: 2\nguid: b0000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    let normal_png = root.join("Assets/Textures/normal_uncomp.png");
    write_png(&normal_png, 64, 64, |_, _| [128, 128, 255, 255]);
    fs::write(
        root.join("Assets/Textures/normal_uncomp.png.meta"),
        "fileFormatVersion: 2\nguid: b0000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    let noisy_pixel = |x: u32, y: u32| -> [u8; 4] {
        let mut h = x
            .wrapping_mul(0x9e37_79b1)
            .wrapping_add(y.wrapping_mul(0x85eb_ca77));
        h ^= h >> 15;
        h = h.wrapping_mul(0x2c1b_3c6d);
        h ^= h >> 12;
        [
            (h & 0xff) as u8,
            ((h >> 8) & 0xff) as u8,
            ((h >> 16) & 0xff) as u8,
            ((h >> 24) & 0xff) as u8,
        ]
    };
    let oversized_png = root.join("Assets/Textures/oversized_uncomp.png");
    write_png(&oversized_png, 1024, 1024, noisy_pixel);
    let oversized_len = fs::metadata(&oversized_png).unwrap().len();
    assert!(
        oversized_len >= 1024 * 1024,
        "test fixture oversized_uncomp.png must be >= 1 MiB, got {oversized_len} B"
    );
    fs::write(
        root.join("Assets/Textures/oversized_uncomp.png.meta"),
        "fileFormatVersion: 2\nguid: b0000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    let sa_png = root.join("Assets/StreamingAssets/raw_image.png");
    fs::copy(&oversized_png, &sa_png).unwrap();

    let project = Project::open_with_options(
        root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let lighting = project.settings.lighting_encodings("Android");

    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut sources = BTreeMap::new();

    for (guid, upath, kind, src) in [
        (
            "a0000000000000000000000000000001",
            "Assets/Audio/sfx_default.wav",
            "audio",
            &wav_path,
        ),
        (
            "a0000000000000000000000000000002",
            "Assets/Audio/sfx_default.aiff",
            "audio",
            &aiff_path,
        ),
        (
            "a0000000000000000000000000000004",
            "Assets/Audio/sfx_pcm.wav",
            "audio",
            &pcm_wav_path,
        ),
        (
            "a0000000000000000000000000000005",
            "Assets/Audio/sfx_adpcm.wav",
            "audio",
            &adpcm_wav_path,
        ),
        (
            "a0000000000000000000000000000003",
            "Assets/StreamingAssets/raw_clip.wav",
            "audio",
            &sa_wav_path,
        ),
        (
            "b0000000000000000000000000000001",
            "Assets/Textures/albedo.png",
            "texture",
            &albedo_png,
        ),
        (
            "b0000000000000000000000000000002",
            "Assets/Textures/normal_uncomp.png",
            "texture",
            &normal_png,
        ),
        (
            "b0000000000000000000000000000003",
            "Assets/Textures/oversized_uncomp.png",
            "texture",
            &oversized_png,
        ),
        (
            "b0000000000000000000000000000004",
            "Assets/StreamingAssets/raw_image.png",
            "texture",
            &sa_png,
        ),
    ] {
        let ppath = format!("assets/{upath}");
        packed_assets.push(ppath.clone());
        sources.insert(ppath.clone(), src.clone());
        asset_index.push(PackedAssetEntry {
            guid: guid.into(),
            unity_path: upath.into(),
            pack_path: ppath,
            kind: kind.into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: if kind == "texture" {
                parse_packed_texture_meta(src, lighting)
            } else {
                None
            },
            audio: None,
        });
    }

    compress_android_audio_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
    )
    .unwrap();
    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    // Enforce global post-packaging policy invariants across all non-StreamingAssets outputs.
    for entry in &asset_index {
        let lower_pack = entry.pack_path.to_ascii_lowercase();
        let staged_file = sources
            .get(&entry.pack_path)
            .unwrap_or_else(|| panic!("missing staged source for {}", entry.pack_path));
        if entry.unity_path.starts_with("Assets/StreamingAssets/") {
            continue;
        }
        assert!(
            !lower_pack.ends_with(".wav")
                && !lower_pack.ends_with(".aif")
                && !lower_pack.ends_with(".aiff"),
            "raw WAV/AIFF must not ship outside StreamingAssets: {}",
            entry.pack_path
        );
        if lower_pack.ends_with(".png") {
            let len = fs::metadata(staged_file).unwrap().len();
            assert!(
                len < 512 * 1024,
                "oversized (>= 512 KiB) raw PNG must not ship outside StreamingAssets: {} ({len} B)",
                entry.pack_path
            );
        }
    }

    // Verify both WAV and AIFF outside StreamingAssets became Ogg Vorbis with >50% compression.
    for (pack_key, raw_len) in [
        ("assets/Assets/Audio/sfx_default.wav.ogg", wav_bytes.len()),
        ("assets/Assets/Audio/sfx_default.aiff.ogg", aiff_bytes.len()),
    ] {
        let ogg_bytes = fs::read(
            sources
                .get(pack_key)
                .unwrap_or_else(|| panic!("expected transcoded {pack_key}")),
        )
        .unwrap();
        assert!(
            ogg_bytes.starts_with(b"OggS"),
            "{pack_key} must be valid OggS"
        );
        assert!(
            ogg_bytes.len() < raw_len / 2,
            "{pack_key} must achieve >50% Vorbis compression ({} vs {raw_len})",
            ogg_bytes.len()
        );
    }

    // Verify PCM and ADPCM WAVs outside StreamingAssets became valid FSB5 (never raw .wav).
    for pack_key in [
        "assets/Assets/Audio/sfx_pcm.wav.fsb",
        "assets/Assets/Audio/sfx_adpcm.wav.fsb",
    ] {
        let fsb_bytes = fs::read(
            sources
                .get(pack_key)
                .unwrap_or_else(|| panic!("expected FSB5 {pack_key}")),
        )
        .unwrap();
        assert!(
            fsb_bytes.starts_with(b"FSB5"),
            "{pack_key} must be valid FSB5"
        );
        let decoded = unbound_bundle::fsb5::decode(&fsb_bytes, 0).unwrap();
        assert!(
            decoded.samples.len() >= 44_100 && decoded.samples.len() < 44_100 + 64,
            "{pack_key} decoded sample count {} out of expected range",
            decoded.samples.len()
        );
    }

    // Verify all 3 non-StreamingAssets textures baked to valid `.utex` (UTZ1 or raw UTEX when
    // high-entropy RGBA8 does not shrink under LZ4) and decode cleanly.
    for pack_key in [
        "assets/Assets/Textures/albedo.png.utex",
        "assets/Assets/Textures/normal_uncomp.png.utex",
        "assets/Assets/Textures/oversized_uncomp.png.utex",
    ] {
        let utex_bytes = fs::read(
            sources
                .get(pack_key)
                .unwrap_or_else(|| panic!("expected baked {pack_key}")),
        )
        .unwrap();
        assert!(
            &utex_bytes[..4] == unbound_bundle::utex::UTEX_LZ4_MAGIC
                || &utex_bytes[..4] == unbound_bundle::utex::UTEX_MAGIC,
            "{pack_key} must carry a valid UTZ1 or UTEX header, got {:?}",
            &utex_bytes[..4]
        );
        let decoded = unbound_bundle::utex::decode(&utex_bytes).unwrap();
        assert!(decoded.width > 0 && decoded.height > 0);
    }

    // Control: StreamingAssets raw WAV and oversized raw PNG remain completely untouched.
    assert_eq!(
        sources.get("assets/Assets/StreamingAssets/raw_clip.wav"),
        Some(&sa_wav_path)
    );
    assert_eq!(
        sources.get("assets/Assets/StreamingAssets/raw_image.png"),
        Some(&sa_png)
    );
}

#[test]
fn android_npot_sprites_and_splash_compress_to_utex_with_exact_sprite_meta_and_512k_png_budget() {
    let tmp = TempDirGuard::new("unbound_apk_budget_npot_sprites");
    let root = tmp.path();
    fs::create_dir_all(root.join("Assets/UI")).unwrap();
    fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();

    let detailed_px = |x: u32, y: u32, alpha: u8| -> [u8; 4] {
        let mut h = x
            .wrapping_mul(0x9e37_79b1)
            .wrapping_add(y.wrapping_mul(0x85eb_ca77));
        h ^= h >> 15;
        h = h.wrapping_mul(0x2c1b_3c6d);
        h ^= h >> 12;
        [
            ((x.wrapping_mul(3) + (h & 0x3f)) & 0xff) as u8,
            ((y.wrapping_mul(5) + ((h >> 8) & 0x3f)) & 0xff) as u8,
            (((x ^ y) + ((h >> 16) & 0x3f)) & 0xff) as u8,
            alpha,
        ]
    };

    // Commercial-style NPOT Sprite fixtures (`textureType: 8`, `nPOTScale: 0`,
    // `textureCompression: 1`, `isReadable: 0`):
    // 1. Oversized opaque SplashScreen (`1337x1789`-class -> `901x1103` > 1 MiB PNG)
    // 2. Medium/large NPOT alpha UI sprites (`301x151`, `419x257`, `253x189`)
    // 3. Oversized (> 512 KiB) uncompressed preview PNG (`620x410`, `textureCompression: 0`)
    let specs: &[(&str, &str, u32, u32, u8, i32, [f32; 4])] = &[
        (
            "c1000000000000000000000000000001",
            "Assets/UI/SplashScreen.png",
            901,
            1103,
            255,
            1,
            [0.0, 0.0, 0.0, 0.0],
        ),
        (
            "c1000000000000000000000000000002",
            "Assets/UI/HeroCard.png",
            301,
            151,
            220,
            1,
            [10.0, 12.0, 14.0, 16.0],
        ),
        (
            "c1000000000000000000000000000003",
            "Assets/UI/PopupFrame.png",
            419,
            257,
            200,
            1,
            [20.0, 20.0, 20.0, 20.0],
        ),
        (
            "c1000000000000000000000000000004",
            "Assets/UI/InventorySlot.png",
            253,
            189,
            190,
            1,
            [6.0, 6.0, 6.0, 6.0],
        ),
        (
            "c1000000000000000000000000000005",
            "Assets/UI/PreviewWindow.png",
            620,
            410,
            255,
            0,
            [0.0, 0.0, 0.0, 0.0],
        ),
    ];

    let mut total_src_png_bytes = 0usize;
    let mut paths = Vec::new();
    for &(guid, upath, w, h, alpha, comp, border) in specs {
        let p = root.join(upath);
        write_png(&p, w, h, |x, y| {
            let a = if alpha == 255 {
                255
            } else if (x + y) % 5 == 0 {
                alpha
            } else {
                255
            };
            detailed_px(x, y, a)
        });
        total_src_png_bytes += fs::metadata(&p).unwrap().len() as usize;
        let meta = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  spriteBorder: {{x: {}, y: {}, z: {}, w: {}}}\n  nPOTScale: 0\n  alphaIsTransparency: 1\n  isReadable: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: {comp}\n",
            border[0], border[1], border[2], border[3]
        );
        fs::write(format!("{}.meta", p.display()), meta).unwrap();
        paths.push((guid, upath, w, h, comp, border, p));
    }

    let project = Project::open_with_options(
        root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let lighting = project.settings.lighting_encodings("Android");

    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut sources = BTreeMap::new();
    for (guid, upath, _, _, _, _, src) in &paths {
        let ppath = format!("assets/{upath}");
        packed_assets.push(ppath.clone());
        sources.insert(ppath.clone(), src.clone());
        asset_index.push(PackedAssetEntry {
            guid: (*guid).into(),
            unity_path: (*upath).into(),
            pack_path: ppath,
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: parse_packed_texture_meta(src, lighting),
            audio: None,
        });
    }

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    let mut total_packed_zip_bytes = 0usize;
    let mut compressed_npot_src_bytes = 0usize;
    let mut compressed_npot_zip_bytes = 0usize;
    for (idx, &(_, upath, w, h, comp, border, ref src_path)) in paths.iter().enumerate() {
        let entry = &asset_index[idx];
        let staged = sources
            .get(&entry.pack_path)
            .unwrap_or_else(|| panic!("missing staged file for {}", entry.pack_path));
        let staged_bytes = fs::read(staged).unwrap();
        let zip_len = zip_deflate_len(&entry.pack_path, &staged_bytes);
        total_packed_zip_bytes += zip_len;

        // Every Sprite's metadata must preserve exact NPOT dimensions, PPU, and 9-slice borders.
        let sprite = &entry.texture.as_ref().unwrap().sprites[0];
        assert_eq!(sprite.rect, [0.0, 0.0, w as f32, h as f32]);
        assert_eq!(sprite.border, border);
        assert!((sprite.pixels_per_unit - 100.0).abs() < 1e-3);

        if comp == 1 {
            // Every eligible detailed NPOT Sprite must become a valid `.utex` ETC2 asset,
            // never left as raw `.png`!
            assert!(
                entry.pack_path.ends_with(".utex"),
                "eligible NPOT Sprite {upath} ({w}x{h}) must compress to .utex, got {}",
                entry.pack_path
            );
            let dec = unbound_bundle::utex::decode(&staged_bytes).unwrap();
            assert_eq!((dec.width, dec.height), (w, h));
            assert!(
                matches!(
                    dec.format,
                    unbound_bundle::utex::UtexFormat::Etc2Rgb8
                        | unbound_bundle::utex::UtexFormat::Etc2Rgba8
                ),
                "expected ETC2 format for {upath}, got {:?}",
                dec.format
            );
            // Verify CPU decode round-trip succeeds cleanly for NPOT dimensions.
            let rgba = unbound_bundle::utex::decode_to_rgba8(
                dec.format,
                dec.width,
                dec.height,
                dec.blocks(),
            )
            .unwrap();
            assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
            compressed_npot_src_bytes += fs::metadata(src_path).unwrap().len() as usize;
            compressed_npot_zip_bytes += zip_len;
        } else if entry.pack_path.ends_with(".png") {
            assert!(
                staged_bytes.len() < 512 * 1024,
                "uncompressed PNG {upath} must not exceed 512 KiB budget ({} B)",
                staged_bytes.len()
            );
        }
    }

    assert!(
        compressed_npot_zip_bytes * 100 < compressed_npot_src_bytes * 50,
        "NPOT Sprite + Splash ETC2 packing must cut ZIP payload by >50%: {compressed_npot_zip_bytes} vs {compressed_npot_src_bytes} (total {total_packed_zip_bytes} vs {total_src_png_bytes})"
    );
}

#[test]
fn readable_android_textures_compress_when_enabled_and_respect_uncompressed_control() {
    let tmp = TempDirGuard::new("unbound_apk_budget_readable_tex");
    let root = tmp.path();
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        "{\"dependencies\":{}}\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();

    let comp_png = root.join("Assets/CharacterBodyReadable.png");
    let uncomp_png = root.join("Assets/CharacterBodyUncompressed.png");
    let pixel_fn = |x: u32, y: u32| -> [u8; 4] {
        let h = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(2246822519)).wrapping_mul(0x9e3779b1);
        [
            (((x / 2) + (h & 0x1f)) & 0xff) as u8,
            (((y / 2) + ((h >> 8) & 0x1f)) & 0xff) as u8,
            ((((x + y) / 4) + ((h >> 16) & 0x1f)) & 0xff) as u8,
            255,
        ]
    };
    write_png(&comp_png, 512, 512, pixel_fn);
    write_png(&uncomp_png, 512, 512, pixel_fn);

    fs::write(
        root.join("Assets/CharacterBodyReadable.png.meta"),
        "fileFormatVersion: 2\nguid: c1000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/CharacterBodyUncompressed.png.meta"),
        "fileFormatVersion: 2\nguid: c1000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let lighting = project.settings.lighting_encodings("Android");

    let mut packed_assets = vec![
        "assets/Assets/CharacterBodyReadable.png".to_string(),
        "assets/Assets/CharacterBodyUncompressed.png".to_string(),
    ];
    let mut sources = BTreeMap::new();
    sources.insert(
        "assets/Assets/CharacterBodyReadable.png".into(),
        comp_png.clone(),
    );
    sources.insert(
        "assets/Assets/CharacterBodyUncompressed.png".into(),
        uncomp_png.clone(),
    );
    let mut asset_index = vec![
        PackedAssetEntry {
            guid: "c1000000000000000000000000000001".into(),
            unity_path: "Assets/CharacterBodyReadable.png".into(),
            pack_path: "assets/Assets/CharacterBodyReadable.png".into(),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: parse_packed_texture_meta(&comp_png, lighting),
            audio: None,
        },
        PackedAssetEntry {
            guid: "c1000000000000000000000000000002".into(),
            unity_path: "Assets/CharacterBodyUncompressed.png".into(),
            pack_path: "assets/Assets/CharacterBodyUncompressed.png".into(),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: parse_packed_texture_meta(&uncomp_png, lighting),
            audio: None,
        },
    ];

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    // 1) isReadable: 1 + textureCompression: 2 -> compressed Etc2Rgb8 .utex with CPU readback decode.
    assert_eq!(
        asset_index[0].pack_path,
        "assets/Assets/CharacterBodyReadable.png.utex"
    );
    let comp_bytes = fs::read(&sources[&asset_index[0].pack_path]).unwrap();
    let comp_dec = unbound_bundle::utex::decode(&comp_bytes).unwrap();
    assert_eq!(comp_dec.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);
    let decoded_rgba = unbound_bundle::utex::decode_to_rgba8(
        comp_dec.format,
        comp_dec.width,
        comp_dec.height,
        comp_dec.blocks(),
    )
    .unwrap();
    assert_eq!(decoded_rgba.len(), 512 * 512 * 4);
    assert!(
        zip_deflate_len(&asset_index[0].pack_path, &comp_bytes) < 200 * 1024,
        "compressed 512x512 readable ETC2 texture should stay compact in APK"
    );

    // 2) Control: isReadable: 1 + textureCompression: 0 stays uncompressed (never block-compressed).
    if asset_index[1].pack_path.ends_with(".utex") {
        let dec =
            unbound_bundle::utex::decode(&fs::read(&sources[&asset_index[1].pack_path]).unwrap())
                .unwrap();
        assert_eq!(dec.format, unbound_bundle::utex::UtexFormat::Rgba8);
    }
}

#[test]
fn android_release_elf_strip_shrinks_bloated_so_in_stage_sync_and_apk_zip() {
    use unbound_build::build_android::android_incremental::SurgicalSync;
    use unbound_build::elf_strip::{elf_has_strippable_sections, strip_unstripped_so_in_apk_zip};

    fn make_bloated_elf64() -> Vec<u8> {
        let mut buf = vec![0u8; 64 + 56];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 2; // ELFCLASS64
        buf[5] = 1; // ELFDATA2LSB
        buf[6] = 1;
        buf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
        buf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&56u16.to_le_bytes());
        buf[56..58].copy_from_slice(&1u16.to_le_bytes());
        buf[58..60].copy_from_slice(&64u16.to_le_bytes());

        let text_off = buf.len() as u64;
        buf.extend_from_slice(&[0xd6u8; 256]);
        let pt_end = buf.len() as u64;
        buf[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        buf[68..72].copy_from_slice(&5u32.to_le_bytes());
        buf[64 + 32..64 + 40].copy_from_slice(&pt_end.to_le_bytes());
        buf[64 + 40..64 + 48].copy_from_slice(&pt_end.to_le_bytes());
        buf[64 + 48..64 + 56].copy_from_slice(&0x1000u64.to_le_bytes());

        let dbg_off = buf.len() as u64;
        buf.extend_from_slice(&vec![0xabu8; 64 * 1024]);
        let sym_off = buf.len() as u64;
        buf.extend_from_slice(&vec![0x55u8; 16 * 1024]);
        let shstr = b"\0.text\0.debug_info\0.symtab\0.shstrtab\0";
        let shstr_off = buf.len() as u64;
        buf.extend_from_slice(shstr);
        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let shoff = buf.len() as u64;
        let emit_sh = |out: &mut Vec<u8>, name: u32, ty: u32, flags: u64, off: u64, sz: u64| {
            let mut e = [0u8; 64];
            e[0..4].copy_from_slice(&name.to_le_bytes());
            e[4..8].copy_from_slice(&ty.to_le_bytes());
            e[8..16].copy_from_slice(&flags.to_le_bytes());
            e[24..32].copy_from_slice(&off.to_le_bytes());
            e[32..40].copy_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&e);
        };
        emit_sh(&mut buf, 0, 0, 0, 0, 0);
        emit_sh(&mut buf, 1, 1, 6, text_off, 256);
        emit_sh(&mut buf, 7, 1, 0, dbg_off, 64 * 1024);
        emit_sh(&mut buf, 19, 2, 0, sym_off, 16 * 1024);
        emit_sh(&mut buf, 27, 3, 0, shstr_off, shstr.len() as u64);

        buf[40..48].copy_from_slice(&shoff.to_le_bytes());
        buf[60..62].copy_from_slice(&5u16.to_le_bytes());
        buf[62..64].copy_from_slice(&4u16.to_le_bytes());
        buf
    }

    let tmp = TempDirGuard::new("unbound_apk_budget_elf_strip");
    let root = tmp.path();
    let bloated = make_bloated_elf64();
    assert!(elf_has_strippable_sections(&bloated));

    let src_so = root.join("libplugin.so");
    fs::write(&src_so, &bloated).unwrap();

    // 1) Direct stage_sync path strips staged plugin .so libraries.
    let stage = root.join("stage");
    let cache = root.join("so-cache");
    let mut sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
    sync.add_file("lib/arm64-v8a/libplugin.so", &src_so)
        .unwrap();
    let (count, before, after) = sync.strip_planned_release_elfs(&cache).unwrap();
    assert_eq!(count, 1);
    assert_eq!(before, bloated.len() as u64);
    assert!(after < 4096, "expected stripped .so < 4 KiB, got {after}");
    sync.commit(&[]).unwrap();
    let staged_bytes = fs::read(stage.join("lib/arm64-v8a/libplugin.so")).unwrap();
    assert!(!elf_has_strippable_sections(&staged_bytes));

    // 2) Post-Gradle APK zip path strips AAR-merged .so libraries cleanly.
    let in_apk = root.join("in.apk");
    let out_apk = root.join("out.apk");
    {
        let mut zw = ZipWriter::new(fs::File::create(&in_apk).unwrap());
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file("lib/arm64-v8a/libaar.so", opts).unwrap();
        zw.write_all(&bloated).unwrap();
        zw.finish().unwrap();
    }
    let stats = strip_unstripped_so_in_apk_zip(&in_apk, &out_apk).unwrap();
    assert_eq!(stats.stripped_count, 1);
    assert!(stats.bytes_after < 4096);
    let mut za = ZipArchive::new(fs::File::open(&out_apk).unwrap()).unwrap();
    let mut out_so = Vec::new();
    std::io::Read::read_to_end(
        &mut za.by_name("lib/arm64-v8a/libaar.so").unwrap(),
        &mut out_so,
    )
    .unwrap();
    assert!(!elf_has_strippable_sections(&out_so));
}
