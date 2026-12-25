use super::*;

#[test]
fn reanchors_macho_arm64_subtractor_relocs_to_nearest_section_anchor() {
    // Build a minimal 64-bit Mach-O relocatable object with 1 section (__TEXT,__const),
    // 4 defined nlist entries:
    //   #0 at offset 0 (strong base)
    //   #1 at offset 0x20000 (strong anchor)
    //   #2 at offset 0x20008 (N_WEAK_DEF - must be skipped as an anchor)
    //   #3 at offset 0x10000 (strong non-zero base)
    // And 5 relocation entries:
    //   [0..1] paired SUBTRACTOR(idx=0) + UNSIGNED at r_addr=0x20010 -> re-anchored to #1
    //   [2..3] paired SUBTRACTOR(idx=3, non-zero base) + UNSIGNED at r_addr=0x20014 -> untouched
    //   [4]    unpaired SUBTRACTOR(idx=0) at r_addr=0x20018 -> untouched
    let header_size = 32usize;
    let seg_cmd_size = 72 + 80; // LC_SEGMENT_64 + 1 section_64
    let symtab_cmd_size = 24; // LC_SYMTAB
    let sec_fileoff = header_size + seg_cmd_size + symtab_cmd_size;
    let sec_size = 0x20020usize;
    let nreloc = 5usize;
    let nsyms = 4usize;
    let reloff = sec_fileoff + sec_size;
    let symoff = reloff + nreloc * 8;
    let stroff = symoff + nsyms * 16;
    let mut buf = vec![0u8; stroff + 16];

    // mach_header_64
    buf[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
    buf[16..20].copy_from_slice(&2u32.to_le_bytes()); // ncmds = 2
    buf[20..24].copy_from_slice(&((seg_cmd_size + symtab_cmd_size) as u32).to_le_bytes());

    // LC_SEGMENT_64
    let seg = header_size;
    buf[seg..seg + 4].copy_from_slice(&0x19u32.to_le_bytes());
    buf[seg + 4..seg + 8].copy_from_slice(&(seg_cmd_size as u32).to_le_bytes());
    buf[seg + 64..seg + 68].copy_from_slice(&1u32.to_le_bytes()); // nsects = 1

    // section_64
    let s = seg + 72;
    buf[s..s + 7].copy_from_slice(b"__const");
    buf[s + 16..s + 22].copy_from_slice(b"__TEXT");
    buf[s + 32..s + 40].copy_from_slice(&0x1000u64.to_le_bytes()); // addr
    buf[s + 40..s + 48].copy_from_slice(&(sec_size as u64).to_le_bytes()); // size
    buf[s + 48..s + 52].copy_from_slice(&(sec_fileoff as u32).to_le_bytes()); // fileoff
    buf[s + 56..s + 60].copy_from_slice(&(reloff as u32).to_le_bytes()); // reloff
    buf[s + 60..s + 64].copy_from_slice(&(nreloc as u32).to_le_bytes()); // nreloc = 5

    // LC_SYMTAB
    let st = seg + seg_cmd_size;
    buf[st..st + 4].copy_from_slice(&0x02u32.to_le_bytes());
    buf[st + 4..st + 8].copy_from_slice(&(symtab_cmd_size as u32).to_le_bytes());
    buf[st + 8..st + 12].copy_from_slice(&(symoff as u32).to_le_bytes());
    buf[st + 12..st + 16].copy_from_slice(&(nsyms as u32).to_le_bytes());
    buf[st + 16..st + 20].copy_from_slice(&(stroff as u32).to_le_bytes());
    buf[st + 20..st + 24].copy_from_slice(&16u32.to_le_bytes());

    // Initial in-section addends
    let r_addr0 = 0x20010i32;
    let r_addr1 = 0x20014i32;
    let r_addr2 = 0x20018i32;
    buf[sec_fileoff + r_addr0 as usize..sec_fileoff + r_addr0 as usize + 4]
        .copy_from_slice(&(-r_addr0).to_le_bytes());
    buf[sec_fileoff + r_addr1 as usize..sec_fileoff + r_addr1 as usize + 4]
        .copy_from_slice(&(-0x10014i32).to_le_bytes());
    buf[sec_fileoff + r_addr2 as usize..sec_fileoff + r_addr2 as usize + 4]
        .copy_from_slice(&(-r_addr2).to_le_bytes());

    // Reloc [0..1]: paired SUBTRACTOR(idx=0) + UNSIGNED(idx=1) at r_addr0
    let sub0: u32 = (1 << 28) | (1 << 27) | (2 << 25) | 0;
    let uns0: u32 = (0 << 28) | (1 << 27) | (2 << 25) | 1;
    buf[reloff..reloff + 4].copy_from_slice(&r_addr0.to_le_bytes());
    buf[reloff + 4..reloff + 8].copy_from_slice(&sub0.to_le_bytes());
    buf[reloff + 8..reloff + 12].copy_from_slice(&r_addr0.to_le_bytes());
    buf[reloff + 12..reloff + 16].copy_from_slice(&uns0.to_le_bytes());

    // Reloc [2..3]: paired SUBTRACTOR(idx=3, non-zero base) + UNSIGNED(idx=1) at r_addr1
    let sub1: u32 = (1 << 28) | (1 << 27) | (2 << 25) | 3;
    buf[reloff + 16..reloff + 20].copy_from_slice(&r_addr1.to_le_bytes());
    buf[reloff + 20..reloff + 24].copy_from_slice(&sub1.to_le_bytes());
    buf[reloff + 24..reloff + 28].copy_from_slice(&r_addr1.to_le_bytes());
    buf[reloff + 28..reloff + 32].copy_from_slice(&uns0.to_le_bytes());

    // Reloc [4]: unpaired SUBTRACTOR(idx=0) at r_addr2
    buf[reloff + 32..reloff + 36].copy_from_slice(&r_addr2.to_le_bytes());
    buf[reloff + 36..reloff + 40].copy_from_slice(&sub0.to_le_bytes());

    // nlist_64 entries
    let write_nlist = |b: &mut [u8], i: usize, n_desc: u16, addr: u64| {
        let o = symoff + i * 16;
        b[o + 4] = 0x0e; // N_SECT
        b[o + 5] = 1; // n_sect = 1
        b[o + 6..o + 8].copy_from_slice(&n_desc.to_le_bytes());
        b[o + 8..o + 16].copy_from_slice(&addr.to_le_bytes());
    };
    write_nlist(&mut buf, 0, 0, 0x1000);
    write_nlist(&mut buf, 1, 0, 0x21000);
    write_nlist(&mut buf, 2, 0x0080, 0x21008); // N_WEAK_DEF
    write_nlist(&mut buf, 3, 0, 0x11000);

    let count = reanchor_macho_arm64_subtractor_relocs(&mut buf).unwrap();
    assert_eq!(count, 1);

    // Reloc 0 re-anchored to #1 (skipping closer weak #2)
    let patched_info = u32::from_le_bytes(buf[reloff + 4..reloff + 8].try_into().unwrap());
    assert_eq!(patched_info & 0x00ff_ffff, 1);
    let patched_addend = i32::from_le_bytes(
        buf[sec_fileoff + r_addr0 as usize..sec_fileoff + r_addr0 as usize + 4]
            .try_into()
            .unwrap(),
    );
    assert_eq!(patched_addend, -0x10);

    // Reloc 2 (non-zero base) and Reloc 4 (unpaired) remained untouched
    let untouched1 = u32::from_le_bytes(buf[reloff + 20..reloff + 24].try_into().unwrap());
    assert_eq!(untouched1 & 0x00ff_ffff, 3);
    let untouched2 = u32::from_le_bytes(buf[reloff + 36..reloff + 40].try_into().unwrap());
    assert_eq!(untouched2 & 0x00ff_ffff, 0);
}

#[test]
fn is_macho_dylib_detects_thin_and_fat_dylibs_without_external_tools() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-macho-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Thin 64-bit LE Mach-O MH_DYLIB (filetype = 6).
    let mut thin_dylib = vec![0u8; 32];
    thin_dylib[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
    thin_dylib[12..16].copy_from_slice(&6u32.to_le_bytes());
    let p_dylib = dir.join("libdyn");
    fs::write(&p_dylib, &thin_dylib).unwrap();
    assert!(is_macho_dylib(&p_dylib));

    // Thin 64-bit LE Mach-O MH_OBJECT (filetype = 1).
    let mut thin_obj = thin_dylib.clone();
    thin_obj[12..16].copy_from_slice(&1u32.to_le_bytes());
    let p_obj = dir.join("libobj");
    fs::write(&p_obj, &thin_obj).unwrap();
    assert!(!is_macho_dylib(&p_obj));

    // Fat binary wrapping one thin 64-bit LE MH_DYLIB at offset 64.
    let mut fat = vec![0u8; 96];
    fat[0..4].copy_from_slice(&0xcafe_babeu32.to_be_bytes());
    fat[4..8].copy_from_slice(&1u32.to_be_bytes());
    fat[16..20].copy_from_slice(&64u32.to_be_bytes());
    fat[64..96].copy_from_slice(&thin_dylib);
    let p_fat = dir.join("libfat");
    fs::write(&p_fat, &fat).unwrap();
    assert!(is_macho_dylib(&p_fat));

    // Static archive (`!<arch>\n`) must return false.
    let p_static = dir.join("libstatic.a");
    fs::write(&p_static, b"!<arch>\n0123456789abcdef").unwrap();
    assert!(!is_macho_dylib(&p_static));

    // Big-endian 32-bit MH_MAGIC MH_DYLIB.
    let mut be_dylib = vec![0u8; 32];
    be_dylib[0..4].copy_from_slice(&0xfeed_faceu32.to_be_bytes());
    be_dylib[12..16].copy_from_slice(&6u32.to_be_bytes());
    let p_be = dir.join("libbe");
    fs::write(&p_be, &be_dylib).unwrap();
    assert!(is_macho_dylib(&p_be));

    // 64-bit FAT_MAGIC_64 wrapping thin 64-bit LE MH_DYLIB at offset 64.
    let mut fat64 = vec![0u8; 96];
    fat64[0..4].copy_from_slice(&0xcafe_babfu32.to_be_bytes());
    fat64[4..8].copy_from_slice(&1u32.to_be_bytes());
    fat64[16..24].copy_from_slice(&64u64.to_be_bytes());
    fat64[64..96].copy_from_slice(&thin_dylib);
    let p_fat64 = dir.join("libfat64");
    fs::write(&p_fat64, &fat64).unwrap();
    assert!(is_macho_dylib(&p_fat64));

    // Truncated files (< 8 bytes and truncated fat header) must return false cleanly.
    let p_short = dir.join("short");
    fs::write(&p_short, b"\xcf\xfa\xed").unwrap();
    assert!(!is_macho_dylib(&p_short));

    let mut trunc_fat = vec![0u8; 16];
    trunc_fat[0..4].copy_from_slice(&0xcafe_babeu32.to_be_bytes());
    trunc_fat[4..8].copy_from_slice(&2u32.to_be_bytes());
    let p_trunc_fat = dir.join("trunc_fat");
    fs::write(&p_trunc_fat, &trunc_fat).unwrap();
    assert!(!is_macho_dylib(&p_trunc_fat));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pure_rust_macho_simulator_pruning_and_export_stubs_round_trip() {
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;
    const N_UNDF_EXT: u8 = MACHO_N_UNDF | MACHO_N_EXT;

    let dir = std::env::temp_dir().join(format!("unbound-ios-sim-prune-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let plugins_dir = dir.join("Assets/Plugins/iOS");
    fs::create_dir_all(&plugins_dir).unwrap();

    let dev_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOS),
        false,
        &[
            ("_plugin_init", N_SECT_EXT),
            ("_plugin_DefaultName_get", N_SECT_EXT),
            ("__ZN3Foo3barEv", N_SECT_EXT),
            ("_OBJC_CLASS_$_Plugin", N_SECT_EXT),
            ("_extern_dep", N_UNDF_EXT),
        ],
    );
    let sim_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_sim_ok", N_SECT_EXT)],
    );
    let x86_obj = make_synthetic_macho64_object(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_x86_only_sym", N_SECT_EXT)],
    );
    let legacy_dev_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        None,
        true,
        &[("_legacy_sym", N_SECT_EXT)],
    );

    let dev_ar = make_synthetic_ar_archive(&[("dev.o", &dev_obj)]);
    let sim_ar = make_synthetic_ar_archive(&[("sim.o", &sim_obj)]);
    let x86_ar = make_synthetic_ar_archive(&[("x86.o", &x86_obj)]);
    let mixed_sim_first_ar = make_synthetic_ar_archive(&[("sim.o", &sim_obj), ("dev.o", &dev_obj)]);
    let mixed_dev_first_ar = make_synthetic_ar_archive(&[("dev.o", &dev_obj), ("sim.o", &sim_obj)]);
    let fat_dev_ar = make_synthetic_fat_binary(&[
        (CPU_TYPE_X86_64, &x86_ar),
        (
            MACHO_CPU_TYPE_ARM64,
            &make_synthetic_ar_archive(&[("leg.o", &legacy_dev_obj)]),
        ),
    ]);

    let dev_path = plugins_dir.join("libDeviceOnly.a");
    let sim_path = plugins_dir.join("libSimArm64.a");
    let x86_path = plugins_dir.join("libX86Only.a");
    let fat_path = plugins_dir.join("libLegacyFat.a");
    let mixed_a_path = dir.join("libMixedSimFirst.a");
    let mixed_b_path = dir.join("libMixedDevFirst.a");
    fs::write(&dev_path, &dev_ar).unwrap();
    fs::write(&sim_path, &sim_ar).unwrap();
    fs::write(&x86_path, &x86_ar).unwrap();
    fs::write(&fat_path, &fat_dev_ar).unwrap();
    fs::write(&mixed_a_path, &mixed_sim_first_ar).unwrap();
    fs::write(&mixed_b_path, &mixed_dev_first_ar).unwrap();

    // Mixed archives with any device-only arm64 member must be rejected regardless of order.
    assert!(!binary_supports_ios_simulator_arm64(
        &mixed_a_path,
        IosPluginKind::StaticLib
    ));
    assert!(!binary_supports_ios_simulator_arm64(
        &mixed_b_path,
        IosPluginKind::StaticLib
    ));

    // Simulator scan keeps arm64-simulator directly, retags complete arm64 device archives
    // (both LC_BUILD_VERSION and legacy LC_VERSION_MIN_IPHONEOS), and skips x86_64-only.
    let (kept_sim, skipped_sim) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Simulator, true, false, &[]).unwrap();
    assert_eq!(kept_sim.len(), 3);
    let sim_entry = kept_sim
        .iter()
        .find(|e| e.rel_path.ends_with("libSimArm64.a"))
        .expect("libSimArm64.a kept");
    assert!(!sim_entry.retag_arm64_for_sim);
    let dev_entry = kept_sim
        .iter()
        .find(|e| e.rel_path.ends_with("libDeviceOnly.a"))
        .expect("libDeviceOnly.a retagged");
    assert!(dev_entry.retag_arm64_for_sim);
    let fat_entry = kept_sim
        .iter()
        .find(|e| e.rel_path.ends_with("libLegacyFat.a"))
        .expect("libLegacyFat.a retagged");
    assert!(fat_entry.retag_arm64_for_sim);
    assert_eq!(skipped_sim, vec![x86_path.clone()]);

    // Staging retagged device archives produces Simulator-compatible arm64 slices without
    // modifying the source archives.
    let staged_xcode = dir.join("StagedRetagXcode");
    let mut staged_skipped = Vec::new();
    let staged_libs =
        stage_ios_plugins(&staged_xcode, &kept_sim, "15.0", false, &mut staged_skipped).unwrap();
    for lib in &staged_libs {
        assert!(binary_supports_ios_simulator_arm64(
            &staged_xcode.join(&lib.xcode_rel_path),
            IosPluginKind::StaticLib
        ));
    }
    assert!(!binary_supports_ios_simulator_arm64(
        &dev_path,
        IosPluginKind::StaticLib
    ));
    assert!(!binary_supports_ios_simulator_arm64(
        &fat_path,
        IosPluginKind::StaticLib
    ));

    // Device builds keep all archives untouched (no simulator pruning or retagging).
    let (kept_dev, skipped_dev) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Device, true, false, &[]).unwrap();
    assert_eq!(kept_dev.len(), 4);
    assert!(kept_dev.iter().all(|e| !e.retag_arm64_for_sim));
    assert!(skipped_dev.is_empty());

    // Export stub staging records candidate C exports and registers placeholder C file.
    let stub_inputs = vec![dev_path.clone(), x86_path.clone(), fat_path.clone()];
    let xcode_dir = dir.join("ExportedXcode");
    let staged = stage_sim_skipped_stubs_for_export(&xcode_dir, &stub_inputs)
        .unwrap()
        .expect("should stage simulator stubs placeholder");
    assert_eq!(staged.xcode_rel_path, SIM_SKIPPED_STUBS_REL_PATH);
    let syms_txt = fs::read_to_string(xcode_dir.join(SIM_SKIPPED_EXPORTS_REL_PATH)).unwrap();
    assert!(syms_txt.lines().any(|l| l == "plugin_init"));
    assert!(syms_txt.lines().any(|l| l == "plugin_DefaultName_get"));
    assert!(syms_txt.lines().any(|l| l == "x86_only_sym"));
    assert!(syms_txt.lines().any(|l| l == "legacy_sym"));
    assert!(!syms_txt.contains("ZN3Foo3barEv"));
    assert!(!syms_txt.contains("OBJC_CLASS"));
    assert!(!syms_txt.contains("extern_dep"));

    // Materializing stubs populates weak C functions only for managed-referenced exports.
    let needed: BTreeSet<String> = ["plugin_init", "plugin_DefaultName_get", "unrelated_sym"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let count = materialize_sim_skipped_stubs_from_needed(&xcode_dir, &needed).unwrap();
    assert_eq!(count, 2);
    let stub_c = fs::read_to_string(xcode_dir.join(SIM_SKIPPED_STUBS_REL_PATH)).unwrap();
    assert!(stub_c.contains("__attribute__((weak)) intptr_t plugin_init(void)"));
    assert!(stub_c.contains("strdup(\"[DEFAULT]\")"));
    assert!(!stub_c.contains("unrelated_sym"));
    assert!(!stub_c.contains("legacy_sym"));

    // xcframework plist check distinguishes device-arm64 + sim-x86_64 and tvos-sim-arm64
    // from ios-sim-arm64.
    let xcfw_no_arm64_sim = "<dict><key>SupportedPlatform</key><string>ios</string><key>SupportedArchitectures</key><array><string>arm64</string></array></dict>\
            <dict><key>SupportedPlatform</key><string>ios</string><key>SupportedPlatformVariant</key><string>simulator</string><key>SupportedArchitectures</key><array><string>x86_64</string></array></dict>";
    assert!(!xcframework_plist_supports_ios_simulator_arm64(
        xcfw_no_arm64_sim
    ));
    let xcfw_tvos_sim_only = "<dict><key>SupportedPlatform</key><string>ios</string><key>SupportedArchitectures</key><array><string>arm64</string></array></dict>\
            <dict><key>SupportedPlatform</key><string>tvos</string><key>SupportedPlatformVariant</key><string>simulator</string><key>SupportedArchitectures</key><array><string>arm64</string></array></dict>";
    assert!(!xcframework_plist_supports_ios_simulator_arm64(
        xcfw_tvos_sim_only
    ));
    let xcfw_with_arm64_sim = "<dict><key>SupportedPlatform</key><string>ios</string><key>SupportedPlatformVariant</key><string>simulator</string><key>SupportedArchitectures</key><array><string>arm64</string><string>x86_64</string></array></dict>";
    assert!(xcframework_plist_supports_ios_simulator_arm64(
        xcfw_with_arm64_sim
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn incomplete_universal_simulator_archive_is_pruned_and_exports_all_slices() {
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;
    const N_UNDF_EXT: u8 = MACHO_N_UNDF | MACHO_N_EXT;

    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-sim-incomplete-fat-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Incomplete universal simulator archive: arm64 wrapper references an internal core export
    //    that is omitted from arm64 but strongly defined in x86_64.
    let arm64_wrapper = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[
            ("_CSharp_AudioInit", N_SECT_EXT),
            ("__ZN4Core4InitEv", N_UNDF_EXT),
        ],
    );
    let x64_wrapper = make_synthetic_macho64_object(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[
            ("_CSharp_AudioInit", N_SECT_EXT),
            ("_x64_extra_c_export", N_SECT_EXT),
            ("__ZN4Core4InitEv", N_UNDF_EXT),
        ],
    );
    let x64_core = make_synthetic_macho64_object(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("__ZN4Core4InitEv", N_SECT_EXT)],
    );
    let incomplete_fat = make_synthetic_fat_binary(&[
        (
            CPU_TYPE_X86_64,
            &make_synthetic_ar_archive(&[("wrap.o", &x64_wrapper), ("core.o", &x64_core)]),
        ),
        (
            MACHO_CPU_TYPE_ARM64,
            &make_synthetic_ar_archive(&[("wrap.o", &arm64_wrapper)]),
        ),
    ]);
    let incomplete_path = dir.join("libIncompleteSim.a");
    fs::write(&incomplete_path, &incomplete_fat).unwrap();
    assert!(!binary_supports_ios_simulator_arm64(
        &incomplete_path,
        IosPluginKind::StaticLib
    ));

    // Export extraction on a skipped universal archive visits both arm64 and peer slices.
    let mut exports = BTreeSet::new();
    extract_defined_c_exports_from_archive(&incomplete_path, &mut exports);
    assert!(exports.contains("CSharp_AudioInit"));
    assert!(exports.contains("x64_extra_c_export"));

    // 2. Control: complete universal simulator archive where arm64 defines the core export.
    let arm64_core = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("__ZN4Core4InitEv", N_SECT_EXT)],
    );
    let complete_fat = make_synthetic_fat_binary(&[
        (
            CPU_TYPE_X86_64,
            &make_synthetic_ar_archive(&[("wrap.o", &x64_wrapper), ("core.o", &x64_core)]),
        ),
        (
            MACHO_CPU_TYPE_ARM64,
            &make_synthetic_ar_archive(&[("wrap.o", &arm64_wrapper), ("core.o", &arm64_core)]),
        ),
    ]);
    let complete_path = dir.join("libCompleteSim.a");
    fs::write(&complete_path, &complete_fat).unwrap();
    assert!(binary_supports_ios_simulator_arm64(
        &complete_path,
        IosPluginKind::StaticLib
    ));

    // 3. Control: weak/linkonce export in x86_64 referenced by arm64 does not reject the slice.
    let arm64_weak_ref = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[
            ("_CSharp_AudioInit", N_SECT_EXT),
            ("__ZN3Std6HelperEv", N_UNDF_EXT),
        ],
    );
    let x64_weak_def = make_synthetic_macho64_object_with_desc(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[
            ("_CSharp_AudioInit", N_SECT_EXT, 0),
            ("__ZN3Std6HelperEv", N_SECT_EXT, MACHO_N_WEAK_DEF),
        ],
    );
    let weak_peer_fat = make_synthetic_fat_binary(&[
        (
            CPU_TYPE_X86_64,
            &make_synthetic_ar_archive(&[("weak.o", &x64_weak_def)]),
        ),
        (
            MACHO_CPU_TYPE_ARM64,
            &make_synthetic_ar_archive(&[("ref.o", &arm64_weak_ref)]),
        ),
    ]);
    let weak_peer_path = dir.join("libWeakPeerSim.a");
    fs::write(&weak_peer_path, &weak_peer_fat).unwrap();
    assert!(binary_supports_ios_simulator_arm64(
        &weak_peer_path,
        IosPluginKind::StaticLib
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sibling_iphoneos_arm64_archive_is_retagged_for_ios_simulator() {
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;

    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-sim-retag-sibling-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);

    let sim_dir = dir.join("Assets/Plugins/iOS/iphonesimulator/Profile");
    let dev_dir = dir.join("Assets/Plugins/iOS/iphoneos/Profile");
    fs::create_dir_all(&sim_dir).unwrap();
    fs::create_dir_all(&dev_dir).unwrap();

    // Simulator plugin ships x86_64-only archive; sibling iphoneos archive ships arm64 LC_BUILD_VERSION.
    let x64_obj = make_synthetic_macho64_object(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_audio_init", N_SECT_EXT)],
    );
    let dev_arm64_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOS),
        false,
        &[("_audio_init", N_SECT_EXT)],
    );
    let sim_archive = sim_dir.join("libAudioEngine.a");
    let dev_archive = dev_dir.join("libAudioEngine.a");
    fs::write(
        &sim_archive,
        make_synthetic_ar_archive(&[("x64.o", &x64_obj)]),
    )
    .unwrap();
    let dev_bytes = make_synthetic_ar_archive(&[("arm64.o", &dev_arm64_obj)]);
    fs::write(&dev_archive, &dev_bytes).unwrap();
    // Enable only the iphonesimulator archive for SimulatorSDK via PluginImporter .meta.
    fs::write(
            sim_dir.join("libAudioEngine.a.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nPluginImporter:\n  platformData:\n    iOS:\n      enabled: 1\n      settings:\n        SDK: SimulatorSDK\n",
        )
        .unwrap();
    fs::write(
            dev_dir.join("libAudioEngine.a.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nPluginImporter:\n  platformData:\n    iOS:\n      enabled: 1\n      settings:\n        SDK: DeviceSDK\n",
        )
        .unwrap();

    // Legacy LC_VERSION_MIN_IPHONEOS sibling is also retaggable (0x25 -> 0x2a).
    let legacy_arm64_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        None,
        true,
        &[("_legacy_init", N_SECT_EXT)],
    );
    let legacy_sim_archive = sim_dir.join("libLegacyOnly.a");
    let legacy_dev_archive = dev_dir.join("libLegacyOnly.a");
    fs::write(
        &legacy_sim_archive,
        make_synthetic_ar_archive(&[("x64.o", &x64_obj)]),
    )
    .unwrap();
    let legacy_dev_bytes = make_synthetic_ar_archive(&[("legacy.o", &legacy_arm64_obj)]);
    fs::write(&legacy_dev_archive, &legacy_dev_bytes).unwrap();
    fs::write(
            sim_dir.join("libLegacyOnly.a.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nPluginImporter:\n  platformData:\n    iOS:\n      enabled: 1\n      settings:\n        SDK: SimulatorSDK\n",
        )
        .unwrap();
    fs::write(
            dev_dir.join("libLegacyOnly.a.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\nPluginImporter:\n  platformData:\n    iOS:\n      enabled: 1\n      settings:\n        SDK: DeviceSDK\n",
        )
        .unwrap();

    // Control: x86_64-only simulator archive with no iphoneos sibling is skipped cleanly.
    let orphan_sim_archive = sim_dir.join("libX86Orphan.a");
    fs::write(
        &orphan_sim_archive,
        make_synthetic_ar_archive(&[("x64.o", &x64_obj)]),
    )
    .unwrap();
    fs::write(
            sim_dir.join("libX86Orphan.a.meta"),
            "fileFormatVersion: 2\nguid: 55555555555555555555555555555555\nPluginImporter:\n  platformData:\n    iOS:\n      enabled: 1\n      settings:\n        SDK: SimulatorSDK\n",
        )
        .unwrap();

    assert_eq!(
        find_sibling_iphoneos_arm64_archive(&sim_archive, false).as_deref(),
        Some(dev_archive.as_path())
    );
    assert_eq!(
        find_sibling_iphoneos_arm64_archive(&legacy_sim_archive, false).as_deref(),
        Some(legacy_dev_archive.as_path())
    );
    assert!(find_sibling_iphoneos_arm64_archive(&orphan_sim_archive, false).is_none());

    let (kept, skipped) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Simulator, true, false, &[]).unwrap();
    assert_eq!(kept.len(), 2);
    let audio = kept
        .iter()
        .find(|e| {
            e.rel_path
                .ends_with("iphonesimulator/Profile/libAudioEngine.a")
        })
        .expect("libAudioEngine.a retagged");
    assert_eq!(audio.source_path, dev_archive);
    assert!(audio.retag_arm64_for_sim);
    let legacy = kept
        .iter()
        .find(|e| {
            e.rel_path
                .ends_with("iphonesimulator/Profile/libLegacyOnly.a")
        })
        .expect("libLegacyOnly.a retagged");
    assert_eq!(legacy.source_path, legacy_dev_archive);
    assert!(legacy.retag_arm64_for_sim);
    assert_eq!(skipped, vec![orphan_sim_archive]);

    let xcode_dir = dir.join("XcodeOut");
    let mut staged_skipped = Vec::new();
    let staged = stage_ios_plugins(&xcode_dir, &kept, "15.0", false, &mut staged_skipped).unwrap();
    assert_eq!(staged.len(), 2);
    for lib in &staged {
        let staged_path = xcode_dir.join(&lib.xcode_rel_path);
        assert!(binary_supports_ios_simulator_arm64(
            &staged_path,
            IosPluginKind::StaticLib
        ));
    }
    // Source iphoneos archives remain completely untouched.
    assert_eq!(fs::read(&dev_archive).unwrap(), dev_bytes);
    assert_eq!(fs::read(&legacy_dev_archive).unwrap(), legacy_dev_bytes);
    assert!(!binary_supports_ios_simulator_arm64(
        &dev_archive,
        IosPluginKind::StaticLib
    ));
    assert!(!binary_supports_ios_simulator_arm64(
        &legacy_dev_archive,
        IosPluginKind::StaticLib
    ));

    // Control: device-only Mach-O dylib with BOTH LC_VERSION_MIN_IPHONEOS and
    // LC_SOURCE_VERSION (0x2A) must NOT be misclassified as simulator.
    let mut fw_cmds = Vec::new();
    fw_cmds.extend_from_slice(&MACHO_LC_VERSION_MIN_IPHONEOS.to_le_bytes());
    fw_cmds.extend_from_slice(&16u32.to_le_bytes());
    fw_cmds.extend_from_slice(&0x000c_0000u32.to_le_bytes());
    fw_cmds.extend_from_slice(&0x000c_0000u32.to_le_bytes());
    fw_cmds.extend_from_slice(&MACHO_LC_SOURCE_VERSION.to_le_bytes());
    fw_cmds.extend_from_slice(&16u32.to_le_bytes());
    fw_cmds.extend_from_slice(&0u64.to_le_bytes());
    let mut device_with_srcver = Vec::new();
    device_with_srcver.extend_from_slice(&MACHO_MH_MAGIC_64.to_le_bytes());
    device_with_srcver.extend_from_slice(&MACHO_CPU_TYPE_ARM64.to_le_bytes());
    device_with_srcver.extend_from_slice(&0u32.to_le_bytes());
    device_with_srcver.extend_from_slice(&6u32.to_le_bytes()); // MH_DYLIB
    device_with_srcver.extend_from_slice(&2u32.to_le_bytes()); // ncmds
    device_with_srcver.extend_from_slice(&(fw_cmds.len() as u32).to_le_bytes());
    device_with_srcver.extend_from_slice(&0u32.to_le_bytes());
    device_with_srcver.extend_from_slice(&0u32.to_le_bytes());
    device_with_srcver.extend_from_slice(&fw_cmds);
    let dev_fw_dir = dir.join("Assets/Plugins/iOS/DeviceOnly.framework");
    fs::create_dir_all(&dev_fw_dir).unwrap();
    fs::write(dev_fw_dir.join("DeviceOnly"), &device_with_srcver).unwrap();
    assert!(!binary_supports_ios_simulator_arm64(
        &dev_fw_dir,
        IosPluginKind::Framework
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sanitize_pbxproj_prunes_device_only_and_missing_force_load_for_simulator() {
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-sim-sanitize-pbxproj-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let xcode_dir = dir.join("XcodeProject");
    fs::create_dir_all(xcode_dir.join("Unity-iPhone.xcodeproj")).unwrap();
    fs::create_dir_all(xcode_dir.join("Vendor/DeviceOnly.framework")).unwrap();
    fs::create_dir_all(xcode_dir.join("Vendor/SimReady.framework")).unwrap();

    let dev_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOS),
        false,
        &[("_dev_api_call", N_SECT_EXT)],
    );
    let sim_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_sim_api_call", N_SECT_EXT)],
    );
    fs::write(
        xcode_dir.join("Vendor/DeviceOnly.framework/DeviceOnly"),
        &dev_obj,
    )
    .unwrap();
    fs::write(
        xcode_dir.join("Vendor/SimReady.framework/SimReady"),
        &sim_obj,
    )
    .unwrap();
    // Existing local device-only static archive referenced only via -force_load.
    fs::create_dir_all(xcode_dir.join("Libraries/DeviceForceLoad")).unwrap();
    let dev_ar = make_synthetic_ar_archive(&[("dev_fl.o", &dev_obj)]);
    fs::write(
        xcode_dir.join("Libraries/DeviceForceLoad/libDeviceOnlyForce.a"),
        &dev_ar,
    )
    .unwrap();

    // Mix multi-line PBXProject.WriteToFile entries and single-line Xcode entries.
    let pbxproj = r#"// !$*UTF8*$!
{
	objects = {
/* Begin PBXBuildFile section */
		AAAA1111AAAA1111AAAA1111 /* DeviceOnly.framework in Frameworks */ = {
			isa = PBXBuildFile;
			fileRef = BBBB1111BBBB1111BBBB1111;
		};
		AAAA2222AAAA2222AAAA2222 /* SimReady.framework in Frameworks */ = {isa = PBXBuildFile; fileRef = BBBB2222BBBB2222BBBB2222; };
/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		BBBB1111BBBB1111BBBB1111 /* DeviceOnly.framework */ = {
			isa = PBXFileReference;
			lastKnownFileType = wrapper.framework;
			name = DeviceOnly.framework;
			path = Vendor/DeviceOnly.framework;
			sourceTree = SOURCE_ROOT;
		};
		BBBB2222BBBB2222BBBB2222 /* SimReady.framework */ = {isa = PBXFileReference; lastKnownFileType = wrapper.framework; name = SimReady.framework; path = Vendor/SimReady.framework; sourceTree = SOURCE_ROOT; };
/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		CCCC1111CCCC1111CCCC1111 /* Frameworks */ = {
			isa = PBXFrameworksBuildPhase;
			files = (
				AAAA1111AAAA1111AAAA1111 /* DeviceOnly.framework in Frameworks */,
				AAAA2222AAAA2222AAAA2222 /* SimReady.framework in Frameworks */,
			);
		};
/* End PBXFrameworksBuildPhase section */

/* Begin XCBuildConfiguration section */
		DDDD1111DDDD1111DDDD1111 /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				OTHER_LDFLAGS = (
					"$(inherited)",
					"-ObjC",
					"-force_load",
					"$(PROJECT_DIR)/Libraries/MissingPlugin/libMissing.a",
					"-force_load",
					"$(PROJECT_DIR)/Libraries/DeviceForceLoad/libDeviceOnlyForce.a",
					"-force_load",
					"$(PODS_ROOT)/SamplePod/libSamplePod.a",
					"-force_load",
					"$(BUILT_PRODUCTS_DIR)/libBuilt.a",
					"-force_load",
					"$(PROJECT_DIR)/Pods/SamplePod/libDeferredPod.a",
				);
			};
			name = Release;
		};
/* End XCBuildConfiguration section */
	};
}
"#;
    let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    fs::write(&pbxproj_path, pbxproj).unwrap();

    let skipped = sanitize_pbxproj_for_ios_simulator(&xcode_dir).unwrap();
    assert_eq!(skipped.len(), 2);
    assert!(
        skipped
            .iter()
            .any(|p| p.ends_with("Vendor/DeviceOnly.framework/DeviceOnly"))
    );
    assert!(
        skipped
            .iter()
            .any(|p| p.ends_with("Libraries/DeviceForceLoad/libDeviceOnlyForce.a"))
    );

    let updated = fs::read_to_string(&pbxproj_path).unwrap();
    // Device-only framework unlinked from Frameworks build phase, but PBXFileReference stays for headers.
    let frameworks_phase = updated
        .split("/* Begin PBXFrameworksBuildPhase section */")
        .nth(1)
        .and_then(|s| s.split("/* End PBXFrameworksBuildPhase section */").next())
        .expect("PBXFrameworksBuildPhase section present");
    assert!(!frameworks_phase.contains("AAAA1111AAAA1111AAAA1111"));
    assert!(updated.contains("BBBB1111BBBB1111BBBB1111"));
    // Control: simulator-compatible framework remains linked.
    assert!(frameworks_phase.contains("AAAA2222AAAA2222AAAA2222"));
    // Missing & device-only -force_load pairs pruned while Xcode build-var & Pods/ flags remain.
    assert!(!updated.contains("libMissing.a"));
    assert!(!updated.contains("libDeviceOnlyForce.a"));
    assert!(updated.contains("$(PODS_ROOT)/SamplePod/libSamplePod.a"));
    assert!(updated.contains("$(BUILT_PRODUCTS_DIR)/libBuilt.a"));
    assert!(updated.contains("$(PROJECT_DIR)/Pods/SamplePod/libDeferredPod.a"));
    assert!(updated.contains("\"-ObjC\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parse_ld_undefined_and_write_sim_postprocess_stubs() {
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;
    let ld_stderr = "\
Undefined entries for architecture arm64:
  \"_sample_c_init\", referenced from:
      _bridge_start in Bridge.o
  \"_kSampleDataKey\", referenced from:
      _bridge_start in Bridge.o
  \"_OBJC_CLASS_$_SampleVendorSdk\", referenced from:
      __OBJC_CLASSLIST_REFERENCES_$_ in Bridge.o
  \"_OBJC_METACLASS_$_SampleVendorSdk\", referenced from:
      __OBJC_METACLASS_RO_$_SubVendorSdk in Bridge.o
ld: unresolved entries not found for architecture arm64
";
    let undefs = parse_ld_undefined_symbols(ld_stderr);
    assert!(undefs.contains("_sample_c_init"));
    assert!(undefs.contains("_kSampleDataKey"));
    assert!(undefs.contains("_OBJC_CLASS_$_SampleVendorSdk"));
    assert!(undefs.contains("_OBJC_METACLASS_$_SampleVendorSdk"));
    assert_eq!(undefs.len(), 4);

    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-sim-postprocess-stubs-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Verify Mach-O extraction registers both _OBJC_CLASS_$_ and _OBJC_METACLASS_$_.
    let objc_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOS),
        false,
        &[("_OBJC_CLASS_$_SampleVendorSdk", N_SECT_EXT)],
    );
    let objc_path = dir.join("SampleVendor.o");
    fs::write(&objc_path, &objc_obj).unwrap();
    let mut extracted = BTreeMap::new();
    extract_defined_sim_exports_from_binary(&objc_path, &mut extracted);
    assert_eq!(
        extracted.get("_OBJC_CLASS_$_SampleVendorSdk"),
        Some(&SimExportKind::ObjcClass)
    );
    assert_eq!(
        extracted.get("_OBJC_METACLASS_$_SampleVendorSdk"),
        Some(&SimExportKind::ObjcClass)
    );

    let xcode_dir = dir.join("XcodeProject");
    let mut syms = BTreeMap::new();
    syms.insert("_sample_c_init".to_string(), SimExportKind::CFunc);
    syms.insert("_kSampleDataKey".to_string(), SimExportKind::CData);
    syms.insert(
        "_OBJC_CLASS_$_SampleVendorSdk".to_string(),
        SimExportKind::ObjcClass,
    );
    syms.insert(
        "_OBJC_METACLASS_$_SampleVendorSdk".to_string(),
        SimExportKind::ObjcClass,
    );

    let staged = write_sim_postprocess_stubs_mm(&xcode_dir, &syms).unwrap();
    assert_eq!(staged.xcode_rel_path, SIM_POSTPROCESS_STUBS_REL_PATH);
    let mm = fs::read_to_string(xcode_dir.join(SIM_POSTPROCESS_STUBS_REL_PATH)).unwrap();
    assert!(mm.contains("__attribute__((weak)) intptr_t sample_c_init(void)"));
    assert!(mm.contains("__attribute__((weak)) void* kSampleDataKey = NULL;"));
    // Class + metaclass entries coalesce into a single @interface/@implementation pair.
    assert_eq!(
        mm.matches("@implementation SampleVendorSdk\n@end").count(),
        1
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deduplicate_archive_members_drops_overlapping_duplicate_objects() {
    let dir =
        std::env::temp_dir().join(format!("unbound-ios-dedup-archive-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dup_a = make_ranlib_valid_macho64_object(&["_rng_next", "_rng_init"]);
    let dup_b = make_ranlib_valid_macho64_object(&["_rng_next", "_rng_init"]);
    // Control: same basename with a unique extra C++ export must NOT be dropped.
    let partial_distinct = make_ranlib_valid_macho64_object(&["_rng_next", "__ZN6Custom3runEv"]);
    // Exact duplicate C++-only object SHOULD be dropped.
    let cpp_dup_a = make_ranlib_valid_macho64_object(&["__ZN4Math3addEii"]);
    let cpp_dup_b = make_ranlib_valid_macho64_object(&["__ZN4Math3addEii"]);
    let unique = make_ranlib_valid_macho64_object(&["_unique_helper"]);
    // Include a 64-bit BSD archive index table to ensure it is stripped cleanly.
    let fake_symdef64 = [0u8; 16];
    let archive_bytes = make_synthetic_ar_archive(&[
        ("__.SYMDEF_64 SORTED", &fake_symdef64),
        ("rng.c.o", &dup_a),
        ("unique.c.o", &unique),
        ("rng.c.o", &dup_b),
        ("rng.c.o", &partial_distinct),
        ("math.cpp.o", &cpp_dup_a),
        ("math.cpp.o", &cpp_dup_b),
    ]);
    let archive_path = dir.join("libMerged.a");
    fs::write(&archive_path, &archive_bytes).unwrap();

    let removed = deduplicate_archive_members(&archive_path).unwrap();
    assert_eq!(removed, 2);
    // Verify unique C++ export from partial_distinct survived while exact duplicates were removed.
    let mut surviving = BTreeSet::new();
    visit_defined_binary_exports(&archive_path, &mut |sym, _| {
        surviving.insert(sym.to_string());
    });
    assert!(surviving.contains("_rng_next"));
    assert!(surviving.contains("__ZN6Custom3runEv"));
    assert!(surviving.contains("__ZN4Math3addEii"));
    assert!(surviving.contains("_unique_helper"));
    // Running a second time is a no-op (control).
    assert_eq!(deduplicate_archive_members(&archive_path).unwrap(), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sanitize_postprocess_pbxproj_remaps_force_load_to_plugins_on_device_and_prunes_missing() {
    const N_SECT_EXT: u8 = 0x0e | MACHO_N_EXT;

    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-device-force-load-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    // Nest xcode_dir under a parent directory named "Libraries" to prove prefix remapping
    // never rewrites ancestor path segments above xcode_dir.
    let xcode_dir = dir.join("Libraries/XcodeProject");
    fs::create_dir_all(xcode_dir.join("Unity-iPhone.xcodeproj")).unwrap();
    fs::create_dir_all(xcode_dir.join("Libraries/Plugins/SampleKit/Plugins/iOS")).unwrap();
    fs::create_dir_all(xcode_dir.join("Libraries/Plugins/Vendor v4.12/iOS")).unwrap();

    let dev_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOS),
        false,
        &[("_sample_kit_entry", N_SECT_EXT)],
    );
    let dev_ar = make_synthetic_ar_archive(&[("sample.o", &dev_obj)]);
    fs::write(
        xcode_dir.join("Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a"),
        &dev_ar,
    )
    .unwrap();
    fs::write(
        xcode_dir.join("Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a"),
        &dev_ar,
    )
    .unwrap();

    let abs_unmapped = xcode_dir
        .join("Libraries/SampleKit/Plugins/iOS/libSample.a")
        .to_string_lossy()
        .into_owned();
    let abs_expected = xcode_dir
        .join("Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a")
        .to_string_lossy()
        .into_owned();

    let pbxproj = format!(
        r#"// !$*UTF8*$!
{{
	objects = {{
		CCCC1111CCCC1111CCCC1111 /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				OTHER_LDFLAGS = (
					"$(inherited)",
					"-force_load $(PROJECT_DIR)/Libraries/SampleKit/Plugins/iOS/libSample.a",
					"-Wl,-force_load,$(SRCROOT)/Libraries/SampleKit/Plugins/iOS/libSample.a",
					"-force_load",
					"$(PROJECT_DIR)/Libraries/SampleKit/Plugins/iOS/libSample.a",
					"-force_load \"{abs_unmapped}\"",
					"-force_load \"$(SRCROOT)/Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a\"",
					"-force_load \"$(PROJECT_DIR)/Libraries/Vendor v4.12/iOS/libSpaced.a\"",
					"-force_load",
					"\"$(PROJECT_DIR)/Libraries/Vendor v4.12/iOS/libSpaced.a\"",
					"-force_load $(PROJECT_DIR)/Libraries/MissingKit/libMissing.a",
					"-force_load $(PODS_ROOT)/SamplePod/libPod.a",
				);
			}};
			name = Release;
		}};
	}};
}}
"#
    );
    let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    fs::write(&pbxproj_path, &pbxproj).unwrap();

    // Device build remaps Unity's Libraries/<subpath> to Libraries/Plugins/<subpath>, preserves
    // escaped-quoted existing spaced paths, preserves inner quotes on remapped spaced paths,
    // never corrupts ancestor `/Libraries/` segments, and prunes truly missing flags.
    let skipped_dev = sanitize_postprocess_pbxproj(&xcode_dir, IosSdk::Device).unwrap();
    assert!(skipped_dev.is_empty());
    let updated_dev = fs::read_to_string(&pbxproj_path).unwrap();
    assert!(updated_dev.contains(
        "\"-force_load $(PROJECT_DIR)/Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a\""
    ));
    assert!(updated_dev.contains(
        "\"-Wl,-force_load,$(SRCROOT)/Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a\""
    ));
    assert!(
        updated_dev
            .contains("\"$(PROJECT_DIR)/Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a\"")
    );
    assert!(updated_dev.contains(&format!("\"-force_load \\\"{abs_expected}\\\"\"")));
    assert!(updated_dev.contains(
        "\"-force_load \\\"$(SRCROOT)/Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a\\\"\""
    ));
    assert!(updated_dev.contains(
        "\"-force_load \\\"$(PROJECT_DIR)/Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a\\\"\""
    ));
    assert!(
        updated_dev
            .contains("\"\\\"$(PROJECT_DIR)/Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a\\\"\"")
    );
    assert!(!updated_dev.contains("libMissing.a"));
    assert!(updated_dev.contains("$(PODS_ROOT)/SamplePod/libPod.a"));

    // Control: Simulator build prunes the remapped and spaced device-only archives and returns
    // them for weak-stub extraction.
    fs::write(&pbxproj_path, &pbxproj).unwrap();
    let skipped_sim = sanitize_postprocess_pbxproj(&xcode_dir, IosSdk::Simulator).unwrap();
    assert!(!skipped_sim.is_empty());
    assert!(
        skipped_sim
            .iter()
            .any(|p| p.ends_with("Libraries/Plugins/SampleKit/Plugins/iOS/libSample.a"))
    );
    assert!(
        skipped_sim
            .iter()
            .any(|p| p.ends_with("Libraries/Plugins/Vendor v4.12/iOS/libSpaced.a"))
    );
    let updated_sim = fs::read_to_string(&pbxproj_path).unwrap();
    assert!(!updated_sim.contains("libSample.a"));
    assert!(!updated_sim.contains("libSpaced.a"));
    assert!(!updated_sim.contains("libMissing.a"));
    assert!(updated_sim.contains("$(PODS_ROOT)/SamplePod/libPod.a"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sanitize_postprocess_pbxproj_handles_modulemaps_swift_bridge_and_unity_framework() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-modulemap-sanitize-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let xcode_dir = dir.join("XcodeProject");
    fs::create_dir_all(xcode_dir.join("Unity-iPhone.xcodeproj")).unwrap();
    write_unity_ios_runtime_sources(&xcode_dir).unwrap();
    assert!(xcode_dir.join("Classes/UnityInterface.h").is_file());
    assert!(xcode_dir.join("Classes/Unity/UnityInterface.h").is_file());

    // Simulate a postprocessor placing module.modulemap under Unity's Libraries/<subpath>/
    // while Unbound staged the plugin header under Libraries/Plugins/<subpath>/, and also
    // adding a bogus SDKROOT UnityFramework.framework + modulemap resource entry.
    let post_dir = xcode_dir.join("Libraries/HapticsKit/Plugins/iOS/Swift");
    let staged_dir = xcode_dir.join("Libraries/Plugins/HapticsKit/Plugins/iOS/Swift");
    fs::create_dir_all(&post_dir).unwrap();
    fs::create_dir_all(&staged_dir).unwrap();
    fs::write(
        post_dir.join("module.modulemap"),
        "module HapticsPrivate {\n    header \"HapticsBridge.h\"\n    export *\n}\n",
    )
    .unwrap();
    fs::write(
        staged_dir.join("HapticsBridge.h"),
        "typedef void (*HapticCb)(void);\n",
    )
    .unwrap();

    let pbxproj = r#"// !$*UTF8*$!
{
	objects = {
		111111111111111111111111 /* module.modulemap in Resources */ = {isa = PBXBuildFile; fileRef = 222222222222222222222222 /* module.modulemap */; };
		333333333333333333333333 /* UnityFramework.framework in Frameworks */ = {isa = PBXBuildFile; fileRef = 444444444444444444444444 /* UnityFramework.framework */; };
		222222222222222222222222 /* module.modulemap */ = {isa = PBXFileReference; lastKnownFileType = file; name = module.modulemap; path = Libraries/HapticsKit/Plugins/iOS/Swift/module.modulemap; sourceTree = SOURCE_ROOT; };
		444444444444444444444444 /* UnityFramework.framework */ = {isa = PBXFileReference; lastKnownFileType = wrapper.framework; name = UnityFramework.framework; path = System/Library/Frameworks/UnityFramework.framework; sourceTree = SDKROOT; };
		555555555555555555555555 /* Frameworks */ = {
			isa = PBXFrameworksBuildPhase;
			files = (
				333333333333333333333333 /* UnityFramework.framework in Frameworks */,
			);
		};
		666666666666666666666666 /* Resources */ = {
			isa = PBXResourcesBuildPhase;
			files = (
				111111111111111111111111 /* module.modulemap in Resources */,
			);
		};
		777777777777777777777777 /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				SWIFT_INCLUDE_PATHS = Libraries/HapticsKit/Plugins/iOS/Swift/;
			};
			name = Release;
		};
	};
}
"#;
    let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    fs::write(&pbxproj_path, pbxproj).unwrap();

    let skipped = sanitize_postprocess_pbxproj(&xcode_dir, IosSdk::Device).unwrap();
    assert!(skipped.is_empty());
    assert!(!post_dir.join("module.modulemap").exists());
    assert!(staged_dir.join("module.modulemap").is_file());

    let updated = fs::read_to_string(&pbxproj_path).unwrap();
    assert!(
        updated.contains("SWIFT_INCLUDE_PATHS = Libraries/Plugins/HapticsKit/Plugins/iOS/Swift/;")
    );
    assert!(!updated.contains("111111111111111111111111 /* module.modulemap in Resources */,"));
    assert!(
        !updated.contains("333333333333333333333333 /* UnityFramework.framework in Frameworks */,")
    );

    let swift_bridge =
        fs::read_to_string(xcode_dir.join("Classes/UnityFramework/UnityFramework-Swift.h"))
            .unwrap();
    assert!(swift_bridge.contains("#if !__has_feature(objc_modules)"));
    assert!(swift_bridge.contains("#import \"HapticsBridge.h\""));

    // Control: path prefix replacement must respect path boundaries (never corrupt sibling dir).
    let mut pbx_sibling =
        "SWIFT_INCLUDE_PATHS = (Libraries/Foo, Libraries/Foo/Sub, Libraries/FooBar/Sub);"
            .to_string();
    assert!(replace_pbx_path_prefix(
        &mut pbx_sibling,
        "Libraries/Foo",
        "Libraries/Plugins/Foo"
    ));
    assert_eq!(
        pbx_sibling,
        "SWIFT_INCLUDE_PATHS = (Libraries/Plugins/Foo, Libraries/Plugins/Foo/Sub, Libraries/FooBar/Sub);"
    );

    // Control: when a separate UnityFramework PBXNativeTarget exists, UnityFramework.framework
    // must NOT be pruned from PBXFrameworksBuildPhase.
    let pbx_with_uf = format!(
        "{}\n\t\t888888888888888888888888 /* UnityFramework */ = {{\n\t\t\tisa = PBXNativeTarget;\n\t\t\tname = UnityFramework;\n\t\t}};\n",
        pbxproj.trim_end_matches("}\n")
    );
    let pbx_with_uf = format!("{pbx_with_uf}\t}};\n}}\n");
    fs::write(&pbxproj_path, pbx_with_uf).unwrap();
    sanitize_postprocess_pbxproj(&xcode_dir, IosSdk::Device).unwrap();
    let kept_uf = fs::read_to_string(&pbxproj_path).unwrap();
    assert!(
        kept_uf.contains("333333333333333333333333 /* UnityFramework.framework in Frameworks */,"),
        "UnityFramework.framework must stay linked when a UnityFramework target exists"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deduplicate_staged_plugin_archives_handles_fat_archives_and_all_load_detection() {
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;

    assert!(pbxproj_has_all_load(
        "OTHER_LDFLAGS = (\n\t\"$(inherited)\",\n\t\"-all_load\",\n);\n"
    ));
    assert!(pbxproj_has_all_load(
        "OTHER_LDFLAGS = \"-ObjC -all_load\";\n"
    ));
    assert!(!pbxproj_has_all_load(
        "OTHER_LDFLAGS = (\n\t\"$(inherited)\",\n\t\"-ObjC\",\n);\n"
    ));

    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-fat-dedup-archive-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let plugin_dir = dir.join("Libraries/Plugins/SampleRpc");
    fs::create_dir_all(&plugin_dir).unwrap();

    let dup_a = make_ranlib_valid_macho64_object(&["_proto_desc_init", "_proto_status_init"]);
    let dup_b = make_ranlib_valid_macho64_object(&["_proto_desc_init", "_proto_status_init"]);
    let unique = make_ranlib_valid_macho64_object(&["_rpc_channel_open"]);
    let arm64_ar = make_synthetic_ar_archive(&[
        ("dup_member.o", &dup_a),
        ("dup_member.o", &dup_b),
        ("channel.o", &unique),
    ]);
    let x86_obj = make_synthetic_macho64_object(
        CPU_TYPE_X86_64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_x86_sim_only", 0x0e | MACHO_N_EXT)],
    );
    let x86_ar = make_synthetic_ar_archive(&[("x86.o", &x86_obj)]);
    let fat_bytes = make_synthetic_fat_binary(&[
        (CPU_TYPE_X86_64, &x86_ar),
        (MACHO_CPU_TYPE_ARM64, &arm64_ar),
    ]);
    let fat_path = plugin_dir.join("libSampleFat.a");
    fs::write(&fat_path, &fat_bytes).unwrap();

    let removed = deduplicate_staged_plugin_archives_for_all_load(&dir).unwrap();
    assert_eq!(removed, 1);
    let mut surviving = BTreeSet::new();
    visit_defined_binary_exports(&fat_path, &mut |sym, _| {
        surviving.insert(sym.to_string());
    });
    assert!(surviving.contains("_proto_desc_init"));
    assert!(surviving.contains("_proto_status_init"));
    assert!(surviving.contains("_rpc_channel_open"));
    // Control: second pass is a no-op.
    assert_eq!(
        deduplicate_staged_plugin_archives_for_all_load(&dir).unwrap(),
        0
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detects_llvm_bitcode_arm64_static_archive_for_simulator_recompilation() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_ios_bitcode_detect_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Synthetic LLVM bitcode wrapper header (`0x0B17C0DE` LE + `"BC\xC0\xDE"` payload).
    let bc_wrapper = [
        0xDE, 0xC0, 0x17, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00,
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, b'B', b'C', 0xC0, 0xDE, 0x35, 0x14, 0x00, 0x00,
    ];
    let bc_ar = make_synthetic_ar_archive(&[("bitcode_unit.o", &bc_wrapper)]);
    let bc_path = dir.join("libBitcodePlugin.a");
    fs::write(&bc_path, &bc_ar).unwrap();

    // Bitcode archive must NOT be accepted directly for arm64 iOS Simulator.
    assert!(!binary_supports_ios_simulator_arm64(
        &bc_path,
        IosPluginKind::StaticLib
    ));
    // Recognized as retaggable/recompilable only when `allow_bitcode_recompile` is enabled
    // (full macOS builds), and rejected during portable `--export-xcode` (`false`).
    assert!(archive_has_retaggable_iphoneos_arm64(&bc_path, true));
    assert!(!archive_has_retaggable_iphoneos_arm64(&bc_path, false));

    // Control: regular arm64 iOS Simulator Mach-O archive is still accepted directly.
    let sim_obj = make_synthetic_macho64_object(
        MACHO_CPU_TYPE_ARM64,
        Some(MACHO_PLATFORM_IOSSIMULATOR),
        false,
        &[("_sim_entry", 0x0E | 0x01)],
    );
    let sim_ar = make_synthetic_ar_archive(&[("sim_unit.o", &sim_obj)]);
    let sim_path = dir.join("libSimPlugin.a");
    fs::write(&sim_path, &sim_ar).unwrap();
    assert!(binary_supports_ios_simulator_arm64(
        &sim_path,
        IosPluginKind::StaticLib
    ));

    let _ = fs::remove_dir_all(&dir);
}
