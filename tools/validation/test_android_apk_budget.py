"""Unit tests for Android APK size/structure budget checker and fairness guard."""

from __future__ import annotations

import contextlib
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_android_apk_budget as guard  # noqa: E402

KIB = guard.KIB
MIB = guard.MIB


def _make_png_header(width: int, height: int, extra_bytes: int = 0) -> bytes:
    """Create a minimal PNG byte sequence with a valid IHDR chunk."""
    ihdr_data = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    header = guard.PNG_SIGNATURE + struct.pack(">I", 13) + b"IHDR" + ihdr_data + b"\x00\x00\x00\x00"
    return header + (b"\x00" * extra_bytes)


def _make_minimal_elf64_dyn(*, with_debug: bool = False, with_symtab: bool = False) -> bytes:
    """Build a minimal valid little-endian ELF64 ET_DYN shared library for tests."""
    buf = bytearray(64)
    buf[0:4] = b"\x7fELF"
    buf[4] = 2  # ELFCLASS64
    buf[5] = 1  # ELFDATA2LSB
    buf[6] = 1  # EV_CURRENT
    struct.pack_into("<HHI", buf, 16, 3, 183, 1)  # ET_DYN, EM_AARCH64, EV_CURRENT
    struct.pack_into("<H", buf, 52, 64)  # e_ehsize
    struct.pack_into("<H", buf, 58, 64)  # e_shentsize

    shstr = bytearray(b"\x00")

    def add_name(name: str) -> int:
        off = len(shstr)
        shstr.extend(name.encode("ascii") + b"\x00")
        return off

    # (sh_name, sh_type, sh_flags, sh_offset, sh_size)
    sections: list[tuple[int, int, int, int, int]] = [(0, 0, 0, 0, 0)]
    text_off = len(buf)
    buf.extend(b"\xd6" * 64)
    sections.append((add_name(".text"), 1, 0x6, text_off, 64))
    if with_debug:
        dbg_off = len(buf)
        buf.extend(b"\xaa" * 256)
        sections.append((add_name(".debug_info"), 1, 0, dbg_off, 256))
    if with_symtab:
        sym_off = len(buf)
        buf.extend(b"\x55" * 128)
        sections.append((add_name(".symtab"), 2, 0, sym_off, 128))

    shstr_name = add_name(".shstrtab")
    shstr_off = len(buf)
    buf.extend(shstr)
    shstr_idx = len(sections)
    sections.append((shstr_name, 3, 0, shstr_off, len(shstr)))

    while len(buf) % 8:
        buf.append(0)
    shoff = len(buf)
    for sh_name, sh_type, sh_flags, sh_offset, sh_size in sections:
        buf.extend(
            struct.pack("<IIQQQQIIQQ", sh_name, sh_type, sh_flags, 0, sh_offset, sh_size, 0, 0, 1, 0)
        )
    struct.pack_into("<Q", buf, 40, shoff)
    struct.pack_into("<HH", buf, 60, len(sections), shstr_idx)
    return bytes(buf)


def _make_minimal_elf32_dyn(*, with_debug: bool, with_symtab: bool) -> bytes:
    """Build a minimal little-endian ELF32 ET_DYN shared library for budget tests."""
    buf = bytearray(52)
    buf[0:4] = b"\x7fELF"
    buf[4] = 1  # ELFCLASS32
    buf[5] = 1  # ELFDATA2LSB
    buf[6] = 1  # EV_CURRENT
    struct.pack_into("<HHI", buf, 16, 3, 40, 1)  # ET_DYN, EM_ARM
    struct.pack_into("<HH", buf, 40, 52, 0)  # e_ehsize, e_phentsize
    struct.pack_into("<H", buf, 46, 40)  # e_shentsize

    shstr = bytearray(b"\x00")

    def add_name(name: str) -> int:
        off = len(shstr)
        shstr.extend(name.encode("ascii") + b"\x00")
        return off

    sections: list[tuple[int, int, int, int, int]] = [(0, 0, 0, 0, 0)]
    text_off = len(buf)
    buf.extend(b"\x00" * 64)
    sections.append((add_name(".text"), 1, 0x6, text_off, 64))
    if with_debug:
        dbg_off = len(buf)
        buf.extend(b"\xaa" * 256)
        sections.append((add_name(".debug_line"), 1, 0, dbg_off, 256))
    if with_symtab:
        sym_off = len(buf)
        buf.extend(b"\x55" * 128)
        sections.append((add_name(".symtab"), 2, 0, sym_off, 128))

    shstr_name = add_name(".shstrtab")
    shstr_off = len(buf)
    buf.extend(shstr)
    shstr_idx = len(sections)
    sections.append((shstr_name, 3, 0, shstr_off, len(shstr)))

    while len(buf) % 4:
        buf.append(0)
    shoff = len(buf)
    for sh_name, sh_type, sh_flags, sh_offset, sh_size in sections:
        buf.extend(
            struct.pack("<IIIIIIIIII", sh_name, sh_type, sh_flags, 0, sh_offset, sh_size, 0, 0, 1, 0)
        )
    struct.pack_into("<I", buf, 32, shoff)
    struct.pack_into("<HH", buf, 48, len(sections), shstr_idx)
    return bytes(buf)


def _write_apk(path: Path, entries: list[tuple[str, bytes, int]]) -> Path:
    """Write a synthetic APK zip archive from `(arcname, data, compress_type)` tuples."""
    with zipfile.ZipFile(path, "w") as zf:
        for arcname, data, compress_type in entries:
            info = zipfile.ZipInfo(arcname)
            info.compress_type = compress_type
            zf.writestr(info, data, compress_type=compress_type)
    return path


def _minimal_clean_entries() -> list[tuple[str, bytes, int]]:
    return [
        ("classes.dex", b"D" * (32 * KIB), zipfile.ZIP_STORED),
        ("lib/arm64-v8a/libunbound.so", b"U" * (2 * MIB), zipfile.ZIP_STORED),
        ("lib/arm64-v8a/libunbound_physx.so", b"P" * (1 * MIB), zipfile.ZIP_STORED),
        ("lib/arm64-v8a/libcoreclr.so", b"C" * (1 * MIB), zipfile.ZIP_STORED),
        ("lib/arm64-v8a/libclrjit.so", b"J" * (512 * KIB), zipfile.ZIP_STORED),
        ("lib/arm64-v8a/libSystem.Native.so", b"S" * (128 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (2 * MIB), zipfile.ZIP_STORED),
        ("assets/unbound/managed/System.Linq.dll", b"L" * (256 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/managed/UnityEngine.CoreModule.dll", b"E" * (1 * MIB), zipfile.ZIP_STORED),
        ("assets/unbound/managed/Unbound.AndroidHost.dll", b"H" * (128 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/facades/UnityEngine.AudioModule.dll", b"F" * (16 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/facades/netstandard.dll", b"N" * (32 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/game/Assembly-CSharp.dll", b"G" * (64 * KIB), zipfile.ZIP_STORED),
        (
            "assets/unbound/shaders.ushader",
            b"shader_variant_payload_0123456789\n" * 40000,
            zipfile.ZIP_DEFLATED,
        ),
        ("assets/unbound/assets/Assets/Textures/icon.png", _make_png_header(256, 256, 4096), zipfile.ZIP_STORED),
        ("assets/unbound/assets/Assets/Audio/sfx.ogg", b"O" * (16 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/assets/Assets/StreamingAssets/voice.wav", b"W" * (64 * KIB), zipfile.ZIP_STORED),
        ("assets/unbound/assets/Assets/StreamingAssets/aa/group_0.bundle", b"A" * (64 * KIB), zipfile.ZIP_STORED),
        ("res/drawable/ic_launcher.png", _make_png_header(192, 192, 1024), zipfile.ZIP_STORED),
        ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n", zipfile.ZIP_DEFLATED),
    ]


class ApkInspectionAndBudgetTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_minimal_clean_apk_passes_and_breaks_down_all_buckets(self) -> None:
        apk = _write_apk(self.root / "minimal_ok.apk", _minimal_clean_entries())
        inspection = guard.inspect_apk(apk)
        evaluation = guard.evaluate_apk_budget(inspection, profile="minimal")

        self.assertTrue(evaluation["passed"], evaluation["violations"])
        self.assertEqual(evaluation["violations"], [])
        self.assertEqual(evaluation["bloat_buckets"], [])

        # Verify bucket counts & classifications.
        self.assertEqual(inspection["bcl_dlls"]["count"], 3)  # CoreLib, Linq, netstandard
        self.assertEqual(
            inspection["bcl_dlls"]["compressed_bytes"],
            2 * MIB + 256 * KIB + 32 * KIB,
        )
        self.assertEqual(inspection["unity_engine_dlls"]["count"], 2)  # CoreModule + AudioModule facade
        self.assertEqual(inspection["android_host_dlls"]["count"], 1)
        self.assertEqual(inspection["game_dlls"]["count"], 1)
        self.assertEqual(inspection["native_libs"]["abis"], ["arm64-v8a"])
        abi = inspection["native_libs"]["by_abi"]["arm64-v8a"]
        self.assertEqual(abi["libunbound_so"]["compressed_bytes"], 2 * MIB)
        self.assertEqual(abi["libunbound_physx_so"]["compressed_bytes"], 1 * MIB)
        self.assertEqual(abi["coreclr_so"]["count"], 3)
        self.assertEqual(inspection["dex"]["count"], 1)
        self.assertEqual(inspection["dex"]["compressed_bytes"], 32 * KIB)
        self.assertFalse(inspection["shaders_ushader"]["is_stored"])
        self.assertLess(inspection["shaders_ushader"]["compression_ratio"], 0.1)
        # .wav inside StreamingAssets is permitted and not counted as raw audio outside SA.
        self.assertEqual(inspection["raw_audio_outside_streaming_assets"]["count"], 0)
        self.assertEqual(inspection["oversized_pngs"]["count"], 0)
        self.assertEqual(inspection["streaming_assets"]["count"], 2)
        self.assertEqual(inspection["addressables"]["count"], 1)
        self.assertEqual(inspection["addressables"]["bundle_count"], 1)

    def test_minimal_boundary_exact_limits_pass_and_plus_one_fails(self) -> None:
        # Exact boundary values for BCL (7.0 MB), libunbound.so (5.5 MB), and classes.dex (256 KB).
        exact_entries = [
            ("classes.dex", b"D" * (256 * KIB), zipfile.ZIP_STORED),
            ("lib/arm64-v8a/libunbound.so", b"U" * int(5.5 * MIB), zipfile.ZIP_STORED),
            ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * int(7.0 * MIB), zipfile.ZIP_STORED),
        ]
        apk_exact = _write_apk(self.root / "exact.apk", exact_entries)
        res_exact = guard.evaluate_apk_budget(guard.inspect_apk(apk_exact), profile="minimal")
        self.assertTrue(res_exact["passed"], res_exact["violations"])

        # +1 byte over each limit must trigger all three specific violation codes.
        over_entries = [
            ("classes.dex", b"D" * (256 * KIB + 1), zipfile.ZIP_STORED),
            ("lib/arm64-v8a/libunbound.so", b"U" * (int(5.5 * MIB) + 1), zipfile.ZIP_STORED),
            ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (int(7.0 * MIB) + 1), zipfile.ZIP_STORED),
        ]
        apk_over = _write_apk(self.root / "over.apk", over_entries)
        res_over = guard.evaluate_apk_budget(guard.inspect_apk(apk_over), profile="minimal")
        self.assertFalse(res_over["passed"])
        codes = {v["code"] for v in res_over["violations"]}
        self.assertEqual(
            codes,
            {"DEX_SIZE_EXCEEDED", "LIBUNBOUND_SIZE_EXCEEDED", "BCL_SIZE_EXCEEDED"},
        )

    def test_minimal_rejects_total_apk_size_over_16mb(self) -> None:
        entries = _minimal_clean_entries() + [
            ("assets/unbound/assets/Assets/Data/blob.bin", b"X" * (12 * MIB), zipfile.ZIP_STORED),
        ]
        apk = _write_apk(self.root / "too_big.apk", entries)
        res = guard.evaluate_apk_budget(guard.inspect_apk(apk), profile="minimal")
        self.assertFalse(res["passed"])
        self.assertIn("APK_TOTAL_SIZE_EXCEEDED", {v["code"] for v in res["violations"]})

    def test_raw_wav_and_aif_outside_streaming_assets_fail_while_inside_pass(self) -> None:
        entries = _minimal_clean_entries() + [
            ("assets/unbound/assets/Assets/Audio/music.wav", b"R" * 4096, zipfile.ZIP_STORED),
            ("assets/unbound/assets/Assets/Audio/clip.AIFF", b"R" * 2048, zipfile.ZIP_STORED),
            ("assets/unbound/assets/Assets/StreamingAssets/nested/ok.aif", b"R" * 4096, zipfile.ZIP_STORED),
        ]
        apk = _write_apk(self.root / "raw_audio.apk", entries)
        insp = guard.inspect_apk(apk)
        self.assertEqual(insp["raw_audio_outside_streaming_assets"]["count"], 2)
        paths = {e["path"] for e in insp["raw_audio_outside_streaming_assets"]["entries"]}
        self.assertEqual(
            paths,
            {
                "assets/unbound/assets/Assets/Audio/music.wav",
                "assets/unbound/assets/Assets/Audio/clip.AIFF",
            },
        )
        res = guard.evaluate_apk_budget(insp, profile="minimal")
        self.assertFalse(res["passed"])
        self.assertIn("RAW_AUDIO_OUTSIDE_STREAMING_ASSETS", {v["code"] for v in res["violations"]})

    def test_stored_ushader_fails_while_deflated_passes(self) -> None:
        payload = b"ushader_entry_data_" * 60000  # ~1.14 MB raw
        apk_stored = _write_apk(
            self.root / "stored_shader.apk",
            [("assets/unbound/shaders.ushader", payload, zipfile.ZIP_STORED)],
        )
        insp_stored = guard.inspect_apk(apk_stored)
        self.assertTrue(insp_stored["shaders_ushader"]["is_stored"])
        self.assertEqual(insp_stored["shaders_ushader"]["compression_ratio"], 1.0)
        res_stored = guard.evaluate_apk_budget(insp_stored, profile="minimal")
        self.assertFalse(res_stored["passed"])
        self.assertIn("STORED_USHADER_BLOAT", {v["code"] for v in res_stored["violations"]})

        apk_deflated = _write_apk(
            self.root / "deflated_shader.apk",
            [("assets/unbound/shaders.ushader", payload, zipfile.ZIP_DEFLATED)],
        )
        insp_deflated = guard.inspect_apk(apk_deflated)
        self.assertFalse(insp_deflated["shaders_ushader"]["is_stored"])
        self.assertLess(insp_deflated["shaders_ushader"]["compression_ratio"], 0.05)
        res_deflated = guard.evaluate_apk_budget(insp_deflated, profile="minimal")
        self.assertTrue(res_deflated["passed"], res_deflated["violations"])

    def test_oversized_png_detected_by_bytes_and_dimensions(self) -> None:
        entries = [
            # Large byte size PNG outside StreamingAssets
            ("assets/unbound/assets/Assets/Sprites/huge.png", _make_png_header(512, 512, 2 * MIB), zipfile.ZIP_STORED),
            # Small byte size PNG with huge IHDR dimensions
            ("assets/unbound/assets/Assets/Sprites/wide.png", _make_png_header(4096, 4096, 64), zipfile.ZIP_STORED),
            # Huge PNG inside StreamingAssets must not trigger non-SA oversized check
            ("assets/unbound/assets/Assets/StreamingAssets/banner.png", _make_png_header(4096, 4096, 2 * MIB), zipfile.ZIP_STORED),
        ]
        apk = _write_apk(self.root / "pngs.apk", entries)

        insp_bytes = guard.inspect_apk(apk, oversized_png_bytes=1 * MIB)
        self.assertEqual(insp_bytes["oversized_pngs"]["count"], 1)
        self.assertEqual(
            insp_bytes["oversized_pngs"]["entries"][0]["path"],
            "assets/unbound/assets/Assets/Sprites/huge.png",
        )
        self.assertEqual(insp_bytes["oversized_pngs"]["entries"][0]["width"], 512)

        insp_dim = guard.inspect_apk(apk, oversized_png_bytes=1 * MIB, max_png_dim=2048)
        self.assertEqual(insp_dim["oversized_pngs"]["count"], 2)
        res = guard.evaluate_apk_budget(insp_dim, profile="minimal")
        self.assertFalse(res["passed"])
        self.assertIn("OVERSIZED_PNG_DETECTED", {v["code"] for v in res["violations"]})

    def test_multi_abi_and_aab_base_prefix_normalization(self) -> None:
        entries = [
            ("base/dex/classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
            ("base/dex/classes2.dex", b"D" * (32 * KIB), zipfile.ZIP_STORED),
            ("base/lib/arm64-v8a/libunbound.so", b"A" * (3 * MIB), zipfile.ZIP_STORED),
            ("base/lib/x86_64/libunbound.so", b"X" * int(6.5 * MIB), zipfile.ZIP_STORED),
            ("base/lib/x86_64/libplugin.so", b"O" * (100 * KIB), zipfile.ZIP_STORED),
        ]
        aab = _write_apk(self.root / "app.aab", entries)
        insp = guard.inspect_apk(aab)
        self.assertEqual(insp["native_libs"]["abis"], ["arm64-v8a", "x86_64"])
        self.assertEqual(insp["native_libs"]["max_libunbound_so_compressed_bytes"], int(6.5 * MIB))
        self.assertEqual(insp["dex"]["count"], 2)
        self.assertEqual(insp["dex"]["compressed_bytes"], 48 * KIB)

        res = guard.evaluate_apk_budget(insp, profile="minimal")
        self.assertFalse(res["passed"])
        self.assertIn("LIBUNBOUND_SIZE_EXCEEDED", {v["code"] for v in res["violations"]})

    def test_x86_64_libunbound_per_abi_budget_and_mixed_abis(self) -> None:
        # x86_64 defaults to 6.0 MiB in both minimal and commercial profiles while preserving
        # backwards-compatible max_libunbound_compressed_bytes (5.5 MiB) for other ABIs.
        for profile in ("minimal", "commercial"):
            apk_556 = _write_apk(
                self.root / f"x86_64_556_{profile}.apk",
                [
                    ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                    ("lib/x86_64/libunbound.so", b"X" * int(5.56 * MIB), zipfile.ZIP_STORED),
                ],
            )
            res_556 = guard.evaluate_apk_budget(guard.inspect_apk(apk_556), profile=profile)
            self.assertTrue(res_556["passed"], res_556["violations"])
            self.assertEqual(res_556["bloat_buckets"], [])
            self.assertEqual(res_556["limits"]["max_libunbound_compressed_bytes"], int(5.5 * MIB))
            self.assertEqual(
                res_556["limits"]["max_libunbound_compressed_bytes_by_abi"],
                {"x86_64": int(6.0 * MIB)},
            )

            apk_exact = _write_apk(
                self.root / f"x86_64_exact_{profile}.apk",
                [
                    ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                    ("lib/x86_64/libunbound.so", b"X" * int(6.0 * MIB), zipfile.ZIP_STORED),
                ],
            )
            res_exact = guard.evaluate_apk_budget(guard.inspect_apk(apk_exact), profile=profile)
            self.assertTrue(res_exact["passed"], res_exact["violations"])
            self.assertEqual(res_exact["bloat_buckets"], [])

            apk_over = _write_apk(
                self.root / f"x86_64_over_{profile}.apk",
                [
                    ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                    ("lib/x86_64/libunbound.so", b"X" * (int(6.0 * MIB) + 1), zipfile.ZIP_STORED),
                ],
            )
            res_over = guard.evaluate_apk_budget(guard.inspect_apk(apk_over), profile=profile)
            self.assertFalse(res_over["passed"])
            self.assertEqual(len(res_over["violations"]), 1)
            self.assertEqual(res_over["violations"][0]["code"], "LIBUNBOUND_SIZE_EXCEEDED")
            self.assertEqual(res_over["violations"][0]["bucket"], "lib/x86_64/libunbound.so")
            self.assertEqual(res_over["violations"][0]["limit"], int(6.0 * MIB))
            self.assertEqual([b["bucket"] for b in res_over["bloat_buckets"]], ["libunbound_so"])

        # Other non-x86_64 ABIs (e.g. armeabi-v7a) keep the 5.5 MiB default limit.
        apk_v7_over = _write_apk(
            self.root / "v7_over.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/armeabi-v7a/libunbound.so", b"V" * (int(5.5 * MIB) + 1), zipfile.ZIP_STORED),
            ],
        )
        res_v7 = guard.evaluate_apk_budget(guard.inspect_apk(apk_v7_over), profile="minimal")
        self.assertFalse(res_v7["passed"])
        self.assertEqual(res_v7["violations"][0]["limit"], int(5.5 * MIB))

        # Mixed arm64-v8a (5.5 MiB) + x86_64 (6.0 MiB) passes with no bloat bucket.
        apk_mixed_ok = _write_apk(
            self.root / "mixed_ok.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"A" * int(5.5 * MIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(6.0 * MIB), zipfile.ZIP_STORED),
            ],
        )
        res_mixed_ok = guard.evaluate_apk_budget(guard.inspect_apk(apk_mixed_ok), profile="minimal")
        self.assertTrue(res_mixed_ok["passed"], res_mixed_ok["violations"])
        self.assertEqual(res_mixed_ok["bloat_buckets"], [])

        # Mixed arm64-v8a (5.6 MiB) + x86_64 (5.9 MiB): arm64-v8a still fails and triggers
        # the bloat bucket even though x86_64 is larger in bytes and within its 6.0 MiB limit.
        apk_mixed_arm_fail = _write_apk(
            self.root / "mixed_arm_fail.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"A" * int(5.6 * MIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(5.9 * MIB), zipfile.ZIP_STORED),
            ],
        )
        res_arm_fail = guard.evaluate_apk_budget(
            guard.inspect_apk(apk_mixed_arm_fail), profile="minimal"
        )
        self.assertFalse(res_arm_fail["passed"])
        self.assertEqual(len(res_arm_fail["violations"]), 1)
        self.assertEqual(res_arm_fail["violations"][0]["code"], "LIBUNBOUND_SIZE_EXCEEDED")
        self.assertEqual(res_arm_fail["violations"][0]["bucket"], "lib/arm64-v8a/libunbound.so")
        self.assertEqual(res_arm_fail["violations"][0]["limit"], int(5.5 * MIB))
        self.assertEqual([b["bucket"] for b in res_arm_fail["bloat_buckets"]], ["libunbound_so"])
        self.assertIn("arm64-v8a", res_arm_fail["bloat_buckets"][0]["reason"])

        # Mixed where both ABIs exceed their distinct per-ABI budgets.
        apk_mixed_both_fail = _write_apk(
            self.root / "mixed_both_fail.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"A" * int(5.6 * MIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(6.2 * MIB), zipfile.ZIP_STORED),
            ],
        )
        res_both_fail = guard.evaluate_apk_budget(
            guard.inspect_apk(apk_mixed_both_fail), profile="commercial"
        )
        self.assertFalse(res_both_fail["passed"])
        viol_limits = {v["bucket"]: v["limit"] for v in res_both_fail["violations"]}
        self.assertEqual(
            viol_limits,
            {
                "lib/arm64-v8a/libunbound.so": int(5.5 * MIB),
                "lib/x86_64/libunbound.so": int(6.0 * MIB),
            },
        )
        self.assertEqual([b["bucket"] for b in res_both_fail["bloat_buckets"]], ["libunbound_so"])
        self.assertIn("arm64-v8a", res_both_fail["bloat_buckets"][0]["reason"])
        self.assertIn("x86_64", res_both_fail["bloat_buckets"][0]["reason"])

        # Report-only profile ("none") also uses the per-ABI budget in bloat_buckets.
        none_ok = guard.evaluate_apk_budget(guard.inspect_apk(apk_mixed_ok), profile="none")
        self.assertTrue(none_ok["passed"])
        self.assertEqual(none_ok["bloat_buckets"], [])
        none_arm = guard.evaluate_apk_budget(guard.inspect_apk(apk_mixed_arm_fail), profile="none")
        self.assertTrue(none_arm["passed"])
        self.assertEqual([b["bucket"] for b in none_arm["bloat_buckets"]], ["libunbound_so"])

    def test_explicit_max_libunbound_override_applies_uniformly_to_x86_64(self) -> None:
        apk_52 = _write_apk(
            self.root / "x86_64_52.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(5.2 * MIB), zipfile.ZIP_STORED),
            ],
        )
        res = guard.evaluate_apk_budget(
            guard.inspect_apk(apk_52),
            profile="minimal",
            overrides={"max_libunbound_compressed_bytes": int(5.0 * MIB)},
        )
        self.assertFalse(res["passed"])
        self.assertEqual(res["limits"]["max_libunbound_compressed_bytes"], int(5.0 * MIB))
        self.assertEqual(res["limits"]["max_libunbound_compressed_bytes_by_abi"], {})
        self.assertEqual(res["violations"][0]["code"], "LIBUNBOUND_SIZE_EXCEEDED")
        self.assertEqual(res["violations"][0]["limit"], int(5.0 * MIB))
        self.assertEqual([b["bucket"] for b in res["bloat_buckets"]], ["libunbound_so"])

        # Loosening override also applies uniformly to x86_64 (not capped at 6.0 MiB).
        apk_65 = _write_apk(
            self.root / "x86_64_65.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(6.5 * MIB), zipfile.ZIP_STORED),
            ],
        )
        res_loose = guard.evaluate_apk_budget(
            guard.inspect_apk(apk_65),
            profile="minimal",
            overrides={"max_libunbound_compressed_bytes": int(7.0 * MIB)},
        )
        self.assertTrue(res_loose["passed"], res_loose["violations"])
        self.assertEqual(res_loose["bloat_buckets"], [])

    def test_commercial_profile_with_unity_apk_path_and_bytes_and_bloat_buckets(self) -> None:
        unity_apk = _write_apk(
            self.root / "unity_ref.apk",
            [
                ("classes.dex", b"D" * (1 * MIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunity.so", b"U" * (8 * MIB), zipfile.ZIP_STORED),
                ("assets/StreamingAssets/aa/data.bundle", b"A" * (4 * MIB), zipfile.ZIP_STORED),
            ],
        )
        # Passing Unbound APK (~10 MB vs ~13 MB Unity APK).
        good_apk = _write_apk(
            self.root / "unbound_good.apk",
            [
                ("classes.dex", b"D" * (1 * MIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"U" * (4 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (3 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/aa/data.bundle", b"A" * (2 * MIB), zipfile.ZIP_STORED),
            ],
        )
        good_eval = guard.evaluate_apk_budget(
            guard.inspect_apk(good_apk),
            profile="commercial",
            unity_apk=unity_apk,
        )
        self.assertTrue(good_eval["passed"], good_eval["violations"])
        self.assertIsNotNone(good_eval["unity_comparison"])
        self.assertIn("bucket_deltas_compressed_bytes", good_eval["unity_comparison"])
        self.assertLess(good_eval["unity_comparison"]["ratio"], 1.0)

        # Bloated Unbound APK (~25 MB vs ~13 MB Unity APK) with bloated BCL, stored ushader, huge DEX.
        bloated_apk = _write_apk(
            self.root / "unbound_bloated.apk",
            [
                ("classes.dex", b"D" * (11 * MIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"U" * (4 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (8 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/shaders.ushader", b"S" * (2 * MIB), zipfile.ZIP_STORED),
            ],
        )
        bloated_eval = guard.evaluate_apk_budget(
            guard.inspect_apk(bloated_apk),
            profile="commercial",
            unity_apk=str(unity_apk.stat().st_size),
        )
        self.assertFalse(bloated_eval["passed"])
        codes = {v["code"] for v in bloated_eval["violations"]}
        self.assertIn("UNITY_APK_RATIO_EXCEEDED", codes)
        self.assertIn("BCL_SIZE_EXCEEDED", codes)
        self.assertIn("STORED_USHADER_BLOAT", codes)
        self.assertIn("DEX_BLOAT_DETECTED", {w["code"] for w in bloated_eval["warnings"]})
        bloat_names = {b["bucket"] for b in bloated_eval["bloat_buckets"]}
        self.assertTrue({"bcl_dlls", "shaders_ushader_stored", "dex"}.issubset(bloat_names))

        # Human size string parsing for --unity-apk.
        parsed_bytes, parsed_insp = guard.parse_unity_apk_reference("10.5MB")
        self.assertEqual(parsed_bytes, int(round(10.5 * MIB)))
        self.assertIsNone(parsed_insp)

        # Profile 'none' is report-only and passes even on bloated APK.
        none_eval = guard.evaluate_apk_budget(guard.inspect_apk(bloated_apk), profile="none")
        self.assertTrue(none_eval["passed"])

    def test_unstripped_elf_so_fails_while_stripped_elf_passes(self) -> None:
        bloated_so = _make_minimal_elf64_dyn(with_debug=True, with_symtab=True)
        stripped_so = _make_minimal_elf64_dyn(with_debug=False, with_symtab=False)

        apk_bad = _write_apk(
            self.root / "unstripped_so.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libplugin.so", bloated_so, zipfile.ZIP_DEFLATED),
            ],
        )
        insp_bad = guard.inspect_apk(apk_bad)
        self.assertEqual(insp_bad["unstripped_native_libs"]["count"], 1)
        self.assertEqual(
            insp_bad["unstripped_native_libs"]["entries"][0]["sections"],
            [".debug_info", ".symtab"],
        )
        res_bad = guard.evaluate_apk_budget(insp_bad, profile="commercial")
        self.assertFalse(res_bad["passed"])
        self.assertIn("UNSTRIPPED_NATIVE_SO", {v["code"] for v in res_bad["violations"]})

        apk_ok = _write_apk(
            self.root / "stripped_so.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libplugin.so", stripped_so, zipfile.ZIP_DEFLATED),
            ],
        )
        insp_ok = guard.inspect_apk(apk_ok)
        self.assertEqual(insp_ok["unstripped_native_libs"]["count"], 0)
        res_ok = guard.evaluate_apk_budget(insp_ok, profile="commercial")
        self.assertTrue(res_ok["passed"], res_ok["violations"])

        # ELF32 (armeabi-v7a) path coverage: unstripped fails, stripped passes.
        elf32_bad = _make_minimal_elf32_dyn(with_debug=True, with_symtab=True)
        elf32_ok = _make_minimal_elf32_dyn(with_debug=False, with_symtab=False)
        self.assertEqual(guard._elf_find_strippable_sections(elf32_bad), [".debug_line", ".symtab"])
        self.assertEqual(guard._elf_find_strippable_sections(elf32_ok), [])

    def test_orphan_addressables_bundles_fail_while_catalog_referenced_pass(self) -> None:
        catalog_bytes = b'{"m_InternalIds":["{RuntimePath}/Android/group_active (1).bundle"]}'
        apk_orphan = _write_apk(
            self.root / "orphan_aa.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("assets/aa/catalog.json", catalog_bytes, zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_active (1).bundle", b"A" * 4096, zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_stale_9999.bundle", b"S" * 8192, zipfile.ZIP_DEFLATED),
            ],
        )
        insp_orphan = guard.inspect_apk(apk_orphan)
        self.assertEqual(insp_orphan["addressables_orphan_bundles"]["count"], 1)
        self.assertEqual(
            insp_orphan["addressables_orphan_bundles"]["entries"][0]["path"],
            "assets/aa/Android/group_stale_9999.bundle",
        )
        res_orphan = guard.evaluate_apk_budget(insp_orphan, profile="commercial")
        self.assertFalse(res_orphan["passed"])
        self.assertIn("ORPHAN_ADDRESSABLES_BUNDLES", {v["code"] for v in res_orphan["violations"]})

        # Active catalog selected via settings.json must NOT be masked by a stale second catalog,
        # and binary catalogs with spaces/parentheses in bundle names must extract cleanly.
        settings_bytes = json.dumps({
            "m_CatalogLocations": [
                {"m_InternalId": "{RuntimePath}/catalog_new.bin"}
            ]
        }).encode("utf-8")
        fresh_bin_catalog = b"\x00\x01/Android/group_active (1).bundle\x00\x02"
        stale_json_catalog = b'{"m_InternalIds":["{RuntimePath}/Android/group_stale_9999.bundle"]}'
        apk_dual_cat = _write_apk(
            self.root / "dual_catalog_aa.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("assets/aa/settings.json", settings_bytes, zipfile.ZIP_DEFLATED),
                ("assets/aa/catalog_new.bin", fresh_bin_catalog, zipfile.ZIP_DEFLATED),
                ("assets/aa/catalog_old.json", stale_json_catalog, zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_active (1).bundle", b"A" * 4096, zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_stale_9999.bundle", b"S" * 8192, zipfile.ZIP_DEFLATED),
            ],
        )
        insp_dual = guard.inspect_apk(apk_dual_cat)
        self.assertEqual(insp_dual["addressables_orphan_bundles"]["count"], 1)
        self.assertEqual(
            insp_dual["addressables_orphan_bundles"]["entries"][0]["path"],
            "assets/aa/Android/group_stale_9999.bundle",
        )
        res_dual = guard.evaluate_apk_budget(insp_dual, profile="commercial")
        self.assertFalse(res_dual["passed"])
        self.assertIn("ORPHAN_ADDRESSABLES_BUNDLES", {v["code"] for v in res_dual["violations"]})

        apk_clean = _write_apk(
            self.root / "clean_aa.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("assets/aa/settings.json", settings_bytes, zipfile.ZIP_DEFLATED),
                ("assets/aa/catalog_new.bin", fresh_bin_catalog, zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_active (1).bundle", b"A" * 4096, zipfile.ZIP_DEFLATED),
            ],
        )
        insp_clean = guard.inspect_apk(apk_clean)
        self.assertEqual(insp_clean["addressables_orphan_bundles"]["count"], 0)
        res_clean = guard.evaluate_apk_budget(insp_clean, profile="commercial")
        self.assertTrue(res_clean["passed"], res_clean["violations"])

    def test_commercial_exact_ratio_boundary_avoids_float_truncation(self) -> None:
        # 100_000_000 * 1.15 in IEEE-754 float is 114_999_999.99999999; exact Decimal must allow 115_000_000.
        apk = _write_apk(
            self.root / "small_ref.apk",
            [("classes.dex", b"D" * 1024, zipfile.ZIP_STORED)],
        )
        insp = guard.inspect_apk(apk)
        insp_exact = {**insp, "total_apk_bytes": 115_000_000}
        res_exact = guard.evaluate_apk_budget(
            insp_exact,
            profile="commercial",
            unity_apk=100_000_000,
            overrides={"max_unity_ratio": 1.15},
        )
        self.assertTrue(res_exact["passed"], res_exact["violations"])

        insp_over = {**insp, "total_apk_bytes": 115_000_001}
        res_over = guard.evaluate_apk_budget(
            insp_over,
            profile="commercial",
            unity_apk=100_000_000,
            overrides={"max_unity_ratio": 1.15},
        )
        self.assertFalse(res_over["passed"])
        self.assertIn("UNITY_APK_RATIO_EXCEEDED", {v["code"] for v in res_over["violations"]})

    def test_unity_apk_streaming_assets_and_addressables_classification_and_delta(self) -> None:
        # Direct helper checks for Unity vs Unbound StreamingAssets / Addressables paths.
        self.assertTrue(guard._is_in_streaming_assets("assets/aa/Android/group_0.bundle"))
        self.assertTrue(guard._is_addressables_entry("assets/aa/Android/group_0.bundle"))
        self.assertTrue(guard._is_in_streaming_assets("assets/aa/catalog.json"))
        self.assertTrue(guard._is_addressables_entry("assets/aa/catalog.json"))
        self.assertTrue(guard._is_in_streaming_assets("assets/custom.bundle"))
        self.assertTrue(guard._is_addressables_entry("assets/custom.bundle"))
        self.assertFalse(guard._is_in_streaming_assets("assets/bin/Data/globalgamemanagers", is_unity_apk=True))
        self.assertFalse(guard._is_in_streaming_assets("assets/bin/Data/fake.bundle", is_unity_apk=True))
        self.assertFalse(guard._is_addressables_entry("assets/bin/Data/fake.bundle", is_unity_apk=True))
        self.assertFalse(guard._is_in_streaming_assets("assets/dexopt/baseline.prof", is_unity_apk=True))
        self.assertTrue(guard._is_in_streaming_assets("assets/config/game.json", is_unity_apk=True))
        self.assertFalse(guard._is_addressables_entry("assets/config/game.json", is_unity_apk=True))
        self.assertFalse(guard._is_in_streaming_assets("assets/unbound/assets/Assets/Data/extra.bundle"))
        self.assertFalse(guard._is_addressables_entry("assets/unbound/assets/Assets/Data/extra.bundle"))

        bundle_a = b"A" * (10 * MIB)
        catalog = b"C" * (128 * KIB)
        settings = b"S" * (4 * KIB)
        bundle_b = b"B" * (2 * MIB)
        config = b"G" * (64 * KIB)
        voice = b"V" * (32 * KIB)

        unity_apk = _write_apk(
            self.root / "unity_aa.apk",
            [
                ("classes.dex", b"D" * (1 * MIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunity.so", b"U" * (8 * MIB), zipfile.ZIP_STORED),
                # Unity engine data under assets/bin/Data/ MUST NOT be counted as StreamingAssets.
                ("assets/bin/Data/globalgamemanagers", b"E" * (2 * MIB), zipfile.ZIP_STORED),
                ("assets/bin/Data/sharedassets0.assets", b"E" * (3 * MIB), zipfile.ZIP_STORED),
                ("assets/bin/Data/Managed/Assembly-CSharp.dll", b"M" * (256 * KIB), zipfile.ZIP_STORED),
                ("assets/dexopt/baseline.prof", b"P" * (16 * KIB), zipfile.ZIP_STORED),
                # Unity copies Assets/StreamingAssets/* directly under assets/ (no "StreamingAssets" dir).
                ("assets/aa/Android/group_0.bundle", bundle_a, zipfile.ZIP_STORED),
                ("assets/aa/catalog.json", catalog, zipfile.ZIP_STORED),
                ("assets/aa/settings.json", settings, zipfile.ZIP_STORED),
                ("assets/custom_dlc.bundle", bundle_b, zipfile.ZIP_STORED),
                ("assets/config/game.json", config, zipfile.ZIP_STORED),
                ("assets/voice.wav", voice, zipfile.ZIP_STORED),
            ],
        )

        unbound_apk = _write_apk(
            self.root / "unbound_aa.apk",
            [
                ("classes.dex", b"D" * (1 * MIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"U" * (4 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (3 * MIB), zipfile.ZIP_STORED),
                # Non-StreamingAssets Unbound files MUST NOT be counted in streaming_assets/addressables.
                ("assets/unbound/assets/Assets/Textures/ui.png", _make_png_header(128, 128, 1024), zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/Data/extra.bundle", b"X" * (16 * KIB), zipfile.ZIP_STORED),
                # Identical StreamingAssets / Addressables payload packaged under Unbound's path.
                ("assets/unbound/assets/Assets/StreamingAssets/aa/Android/group_0.bundle", bundle_a, zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/aa/catalog.json", catalog, zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/aa/settings.json", settings, zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/custom_dlc.bundle", bundle_b, zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/config/game.json", config, zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/StreamingAssets/voice.wav", voice, zipfile.ZIP_STORED),
            ],
        )

        expected_aa_bytes = len(bundle_a) + len(catalog) + len(settings) + len(bundle_b)
        expected_sa_bytes = expected_aa_bytes + len(config) + len(voice)

        unity_insp = guard.inspect_apk(unity_apk)
        self.assertEqual(unity_insp["streaming_assets"]["count"], 6)
        self.assertEqual(unity_insp["streaming_assets"]["compressed_bytes"], expected_sa_bytes)
        self.assertEqual(unity_insp["addressables"]["count"], 4)
        self.assertEqual(unity_insp["addressables"]["bundle_count"], 2)
        self.assertEqual(unity_insp["addressables"]["compressed_bytes"], expected_aa_bytes)
        self.assertEqual(unity_insp["raw_audio_outside_streaming_assets"]["count"], 0)
        self.assertEqual(unity_insp["game_dlls"]["count"], 1)

        unbound_insp = guard.inspect_apk(unbound_apk)
        self.assertEqual(unbound_insp["streaming_assets"]["count"], 6)
        self.assertEqual(unbound_insp["streaming_assets"]["compressed_bytes"], expected_sa_bytes)
        self.assertEqual(unbound_insp["addressables"]["count"], 4)
        self.assertEqual(unbound_insp["addressables"]["bundle_count"], 2)
        self.assertEqual(unbound_insp["addressables"]["compressed_bytes"], expected_aa_bytes)

        evaluation = guard.evaluate_apk_budget(
            unbound_insp,
            profile="commercial",
            unity_apk=unity_apk,
        )
        self.assertTrue(evaluation["passed"], evaluation["violations"])
        deltas = evaluation["unity_comparison"]["bucket_deltas_compressed_bytes"]
        self.assertEqual(deltas["streaming_assets"], 0)
        self.assertEqual(deltas["addressables"], 0)
        self.assertNotIn("streaming_assets", {b["bucket"] for b in evaluation["bloat_buckets"]})

    def test_unbound_apk_root_streaming_assets_recognized_without_false_positives(self) -> None:
        # Unbound Unity-faithful APK root StreamingAssets layout (`assets/<rel>`), plus a
        # collision-guarded `assets/unbound/assets/Assets/StreamingAssets/unbound/...` entry.
        self.assertTrue(guard._is_in_streaming_assets("assets/Audio/GeneratedSoundBanks/Android/Init.bnk"))
        self.assertTrue(guard._is_in_streaming_assets("assets/voice.wav"))
        self.assertTrue(guard._is_in_streaming_assets("assets/config/game.json"))
        self.assertTrue(guard._is_in_streaming_assets("assets/bin/custom_user_data.bin"))
        self.assertTrue(guard._is_in_streaming_assets("assets/unbound/assets/Assets/StreamingAssets/unbound/foo.bin"))
        self.assertFalse(guard._is_in_streaming_assets("assets/unbound/manifest.json"))
        self.assertFalse(guard._is_in_streaming_assets("assets/unbound/assets/Assets/Audio/music.wav"))
        self.assertFalse(guard._is_in_streaming_assets("assets/bin/Data/globalgamemanagers"))
        self.assertFalse(guard._is_in_streaming_assets("assets/dexopt/baseline.prof"))

        root_sa_apk = _write_apk(
            self.root / "unbound_root_sa.apk",
            [
                ("classes.dex", b"D" * (32 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"U" * (2 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/managed/System.Private.CoreLib.dll", b"B" * (2 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/manifest.json", b"{}", zipfile.ZIP_DEFLATED),
                # Unity-faithful APK root StreamingAssets (audio banks, raw wav, oversized png, Addressables).
                ("assets/Audio/GeneratedSoundBanks/Android/Init.bnk", b"I" * (8 * KIB), zipfile.ZIP_DEFLATED),
                ("assets/Audio/GeneratedSoundBanks/Android/MAIN.bnk", b"M" * (64 * KIB), zipfile.ZIP_DEFLATED),
                ("assets/voice.wav", b"W" * (32 * KIB), zipfile.ZIP_STORED),
                ("assets/banner.png", _make_png_header(4096, 4096, 2 * MIB), zipfile.ZIP_STORED),
                ("assets/aa/settings.json", b"{}", zipfile.ZIP_DEFLATED),
                ("assets/aa/Android/group_0.bundle", b"A" * (64 * KIB), zipfile.ZIP_STORED),
                # Collision-guarded StreamingAssets/unbound/ entry stays under assets/unbound/.
                ("assets/unbound/assets/Assets/StreamingAssets/unbound/foo.bin", b"F" * 1024, zipfile.ZIP_DEFLATED),
            ],
        )
        insp = guard.inspect_apk(root_sa_apk)
        self.assertEqual(insp["streaming_assets"]["count"], 7)
        self.assertEqual(insp["addressables"]["count"], 2)
        self.assertEqual(insp["addressables"]["bundle_count"], 1)
        self.assertEqual(insp["raw_audio_outside_streaming_assets"]["count"], 0)
        self.assertEqual(insp["oversized_pngs"]["count"], 0)
        res = guard.evaluate_apk_budget(insp, profile="minimal")
        self.assertTrue(res["passed"], res["violations"])

        # Control: raw .wav inside `assets/unbound/assets/Assets/Audio/` still fails.
        bad_apk = _write_apk(
            self.root / "unbound_bad_raw_wav.apk",
            [
                ("classes.dex", b"D" * (32 * KIB), zipfile.ZIP_STORED),
                ("lib/arm64-v8a/libunbound.so", b"U" * (2 * MIB), zipfile.ZIP_STORED),
                ("assets/unbound/assets/Assets/Audio/raw_sfx.wav", b"R" * 4096, zipfile.ZIP_STORED),
            ],
        )
        bad_insp = guard.inspect_apk(bad_apk)
        self.assertEqual(bad_insp["raw_audio_outside_streaming_assets"]["count"], 1)
        bad_res = guard.evaluate_apk_budget(bad_insp, profile="minimal")
        self.assertFalse(bad_res["passed"])
        self.assertIn("RAW_AUDIO_OUTSIDE_STREAMING_ASSETS", {v["code"] for v in bad_res["violations"]})


class HeadToHeadFairnessTests(unittest.TestCase):
    def _base_native_arm64(self) -> dict[str, object]:
        return {
            "host_arch": "arm64",
            "app_abi": "arm64-v8a",
            "android_api_level": 34,
            "offline_mode": True,
            "translated": False,
            "gpu_renderer": "Android Emulator OpenGL ES Translator (Apple M3 Max)",
        }

    def test_valid_native_parity_and_alias_normalization(self) -> None:
        side_a = self._base_native_arm64()
        side_u = {
            "host_arch": "aarch64",
            "app_abi": "arm64-v8a (EM_AARCH64)",
            "android_api_level": "API 34",
            "offline_mode": "true",
            "translated": False,
            "gpu_renderer": "Android Emulator OpenGL ES Translator (Apple M3 Max)",
        }
        res = guard.check_head_to_head_fairness(side_a, side_u)
        self.assertEqual(res["verdict"], "VALID")
        self.assertTrue(res["valid"])
        self.assertEqual(res["reasons"], [])

    def test_host_arch_mismatch_returns_invalid_cross_env(self) -> None:
        side_a = {
            "host_arch": "x86_64",
            "app_abi": "x86_64",
            "android_api_level": 35,
            "offline_mode": True,
            "gpu_renderer": "NVIDIA RTX",
        }
        side_u = {
            "host_arch": "arm64",
            "app_abi": "x86_64",
            "android_api_level": 35,
            "offline_mode": True,
            "gpu_renderer": "Apple GPU",
        }
        res = guard.check_head_to_head_fairness(side_a, side_u)
        self.assertEqual(res["verdict"], "INVALID_CROSS_ENV")
        self.assertFalse(res["valid"])
        self.assertIn("HOST_ARCH_MISMATCH", res["violation_codes"])
        # Also catches cross-ISA translation on side_u (arm64 host running x86_64 ABI).
        self.assertIn("BINARY_TRANSLATION_DETECTED", res["violation_codes"])

    def test_app_abi_api_level_and_offline_mode_mismatches(self) -> None:
        side_a = {
            "host_arch": "x86_64",
            "app_abi": "x86_64",
            "android_api_level": 35,
            "offline_mode": True,
            "gpu_renderer": "NVIDIA GeForce",
        }
        side_u = {
            "host_arch": "x86_64",
            "app_abi": "arm64-v8a",
            "android_api_level": 34,
            "offline_mode": False,
            "gpu_renderer": "NVIDIA GeForce",
        }
        res = guard.check_head_to_head_fairness(side_a, side_u)
        self.assertEqual(res["verdict"], "INVALID_CROSS_ENV")
        self.assertIn("APP_ABI_MISMATCH", res["violation_codes"])
        self.assertIn("ANDROID_API_LEVEL_MISMATCH", res["violation_codes"])
        self.assertIn("OFFLINE_MODE_MISMATCH", res["violation_codes"])
        self.assertIn("BINARY_TRANSLATION_DETECTED", res["violation_codes"])

    def test_binary_translation_flags_and_libraries_detected(self) -> None:
        for extra in (
            {"translated": True},
            {"translator": "libndk_translation"},
            {"translator": "houdini"},
            {"loaded_libs": ["/system/lib64/libndk_translation.so"]},
            {"loaded_libs": ["/system/lib64/libndk_translation_proxy_libGLESv2.so"]},
            {"loaded_libs": ["/system/lib64/libhoudini_arm64.so"]},
            {"logcat_excerpt": "Loaded libhoudini translation bridge"},
        ):
            side_a = {**self._base_native_arm64(), **extra}
            side_u = self._base_native_arm64()
            res = guard.check_head_to_head_fairness(side_a, side_u)
            self.assertEqual(res["verdict"], "INVALID_CROSS_ENV", extra)
            self.assertIn("BINARY_TRANSLATION_DETECTED", res["violation_codes"], extra)

    def test_software_vs_hardware_gpu_mismatch_detected_symmetrically(self) -> None:
        for sw_meta in (
            {"gpu_renderer": "SwiftShader Device (LLVM 10.0.0)"},
            {"gpu_renderer": "llvmpipe (LLVM 15.0.7, 256 bits)"},
            {"gpu_renderer": "Android Software Rasterizer"},
            {"gpu_device_type": "cpu"},
            {"hardware_gpu": False},
        ):
            hw = self._base_native_arm64()
            sw = {**self._base_native_arm64(), **sw_meta}
            res_a = guard.check_head_to_head_fairness(sw, hw)
            self.assertEqual(res_a["verdict"], "INVALID_CROSS_ENV", sw_meta)
            self.assertIn("GPU_SOFTWARE_VS_HARDWARE_MISMATCH", res_a["violation_codes"], sw_meta)

            res_u = guard.check_head_to_head_fairness(hw, sw)
            self.assertEqual(res_u["verdict"], "INVALID_CROSS_ENV", sw_meta)
            self.assertIn("GPU_SOFTWARE_VS_HARDWARE_MISMATCH", res_u["violation_codes"], sw_meta)

        # Both sides on SwiftShader does not trigger hardware-vs-software mismatch, emits warning.
        sw_both = {**self._base_native_arm64(), "gpu_renderer": "SwiftShader Device (LLVM 10.0.0)"}
        res_both = guard.check_head_to_head_fairness(sw_both, dict(sw_both))
        self.assertEqual(res_both["verdict"], "VALID")
        self.assertTrue(res_both["warnings"])

    def test_missing_required_fields_fail_closed(self) -> None:
        res = guard.check_head_to_head_fairness({"host_arch": "arm64"}, {"host_arch": "arm64"})
        self.assertEqual(res["verdict"], "INVALID_CROSS_ENV")
        self.assertIn("MISSING_REQUIRED_FIELD", res["violation_codes"])

    def test_detector_report_schema_extraction_catches_cross_abi(self) -> None:
        detector_report = {
            "engine_proof": {
                "side_a_libunbound_elf": "arm64-v8a (EM_AARCH64)",
                "side_u_libunity_elf": "x86_64",
            },
            "runtime_a": {
                "host_arch": "x86_64",
                "android_api_level": 35,
                "offline_mode": True,
                "gpu_renderer": "NVIDIA RTX",
            },
            "runtime_u": {
                "host_arch": "x86_64",
                "android_api_level": 35,
                "offline_mode": True,
                "gpu_renderer": "NVIDIA RTX",
            },
        }
        side_a, side_u = guard.extract_fairness_sides(detector_report)
        res = guard.check_head_to_head_fairness(side_a, side_u)
        self.assertEqual(res["verdict"], "INVALID_CROSS_ENV")
        self.assertIn("APP_ABI_MISMATCH", res["violation_codes"])
        self.assertIn("BINARY_TRANSLATION_DETECTED", res["violation_codes"])

    def test_detector_report_preserves_loaded_libs_and_logcat_translation_signals(self) -> None:
        detector_report = {
            "engine_proof": {
                "side_a_libunbound_elf": "arm64-v8a (EM_AARCH64)",
                "side_u_libunity_elf": "arm64-v8a",
            },
            "runtime_a": {
                "host_arch": "arm64",
                "android_api_level": 34,
                "offline_mode": True,
                "gpu_device": "Apple GPU",
                "loaded_libs": ["/system/lib64/libndk_translation_proxy_libGLESv2.so"],
            },
            "runtime_u": {
                "host_arch": "arm64",
                "android_api_level": 34,
                "offline_mode": True,
                "gpu_device": "Apple GPU",
            },
        }
        side_a, side_u = guard.extract_fairness_sides(detector_report)
        res = guard.check_head_to_head_fairness(side_a, side_u)
        self.assertEqual(res["verdict"], "INVALID_CROSS_ENV")
        self.assertIn("BINARY_TRANSLATION_DETECTED", res["violation_codes"])


class CliEndToEndTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def _run_cli(self, argv: list[str]) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = guard.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def test_cli_apk_json_and_text_exit_codes(self) -> None:
        apk = _write_apk(self.root / "ok.apk", _minimal_clean_entries())
        json_out = self.root / "report.json"
        rc, stdout, stderr = self._run_cli([str(apk), "--profile", "minimal", "--json-out", str(json_out)])
        self.assertEqual(rc, 0, stderr)
        self.assertIn("Android APK Budget [minimal]: PASS", stdout)
        saved = json.loads(json_out.read_text(encoding="utf-8"))
        self.assertTrue(saved["passed"])

        # Tight override must exit 1 and emit valid JSON with --json.
        rc2, stdout2, _ = self._run_cli([str(apk), "--profile", "minimal", "--max-apk-mb", "1.0", "--json"])
        self.assertEqual(rc2, 1)
        data = json.loads(stdout2)
        self.assertFalse(data["passed"])
        self.assertEqual(data["violations"][0]["code"], "APK_TOTAL_SIZE_EXCEEDED")

    def test_cli_max_libunbound_mb_override_applies_to_x86_64(self) -> None:
        apk = _write_apk(
            self.root / "x86_64_cli.apk",
            [
                ("classes.dex", b"D" * (16 * KIB), zipfile.ZIP_STORED),
                ("lib/x86_64/libunbound.so", b"X" * int(5.2 * MIB), zipfile.ZIP_STORED),
            ],
        )
        # Default x86_64 budget (6.0 MiB) passes 5.2 MiB.
        rc_ok, stdout_ok, stderr_ok = self._run_cli([str(apk), "--profile", "minimal", "--json"])
        self.assertEqual(rc_ok, 0, stderr_ok)
        self.assertTrue(json.loads(stdout_ok)["passed"])

        # Explicit --max-libunbound-mb 5.0 must fail the 5.2 MiB x86_64 library.
        rc_fail, stdout_fail, _ = self._run_cli([
            str(apk),
            "--profile",
            "minimal",
            "--max-libunbound-mb",
            "5.0",
            "--json",
        ])
        self.assertEqual(rc_fail, 1)
        payload = json.loads(stdout_fail)
        self.assertFalse(payload["passed"])
        self.assertEqual(payload["violations"][0]["code"], "LIBUNBOUND_SIZE_EXCEEDED")
        self.assertEqual(payload["violations"][0]["limit"], int(5.0 * MIB))
        self.assertEqual([b["bucket"] for b in payload["bloat_buckets"]], ["libunbound_so"])

    def test_cli_fairness_check_pass_and_fail(self) -> None:
        valid_report = self.root / "fair_ok.json"
        valid_report.write_text(
            json.dumps({
                "side_a": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "Apple GPU",
                },
                "side_u": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "Apple GPU",
                },
            }),
            encoding="utf-8",
        )
        rc, stdout, _ = self._run_cli(["--check-fairness", str(valid_report), "--json"])
        self.assertEqual(rc, 0)
        self.assertEqual(json.loads(stdout)["verdict"], "VALID")

        bad_report = self.root / "fair_bad.json"
        bad_report.write_text(
            json.dumps({
                "side_a": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "SwiftShader Device (LLVM 10.0.0)",
                },
                "side_u": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "Android Emulator OpenGL ES Translator",
                },
            }),
            encoding="utf-8",
        )
        rc2, stdout2, _ = self._run_cli(["--check-fairness", str(bad_report)])
        self.assertEqual(rc2, 1)
        self.assertIn("INVALID_CROSS_ENV", stdout2)

    def test_cli_missing_file_returns_usage_error_code_2(self) -> None:
        rc, _, stderr = self._run_cli([str(self.root / "nonexistent.apk")])
        self.assertEqual(rc, 2)
        self.assertIn("not found", stderr)

    def test_cli_combined_apk_and_fairness_and_zero_stored_ushader_limit(self) -> None:
        apk = _write_apk(
            self.root / "tiny_stored.apk",
            [("assets/unbound/shaders.ushader", b"abc", zipfile.ZIP_STORED)],
        )
        valid_report = self.root / "fair.json"
        valid_report.write_text(
            json.dumps({
                "side_a": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "Apple GPU",
                },
                "side_u": {
                    "host_arch": "arm64",
                    "app_abi": "arm64-v8a",
                    "android_api_level": 34,
                    "offline_mode": True,
                    "gpu_renderer": "Apple GPU",
                },
            }),
            encoding="utf-8",
        )
        # With --max-stored-ushader-bytes 0, even a 3-byte stored ushader must fail combined mode.
        rc, stdout, _ = self._run_cli([
            str(apk),
            "--profile",
            "minimal",
            "--max-stored-ushader-bytes",
            "0",
            "--check-fairness",
            str(valid_report),
            "--json",
        ])
        self.assertEqual(rc, 1)
        payload = json.loads(stdout)
        self.assertFalse(payload["passed"])
        self.assertFalse(payload["apk_budget"]["passed"])
        self.assertTrue(payload["fairness"]["valid"])
        self.assertEqual(payload["apk_budget"]["violations"][0]["code"], "STORED_USHADER_BLOAT")


class AndroidProfileLtoGuardTests(unittest.TestCase):
    """Guard against Cargo settings that silently disable LTO or bloat Android libunbound.so."""

    REPO_ROOT = Path(__file__).resolve().parents[2]

    def test_unbound_android_crate_type_does_not_suppress_lto(self) -> None:
        manifest = (self.REPO_ROOT / "crates" / "unbound-android" / "Cargo.toml").read_text(
            encoding="utf-8"
        )
        lib_table = manifest.split("[lib]", 1)[1].split("\n[", 1)[0]
        self.assertIn('"cdylib"', lib_table)
        # Listing "rlib" alongside "cdylib" causes Cargo to omit `-C lto` from the rustc
        # invocation, bloating libunbound.so by ~0.5 MiB compressed.
        self.assertNotIn('"rlib"', lib_table)

    def test_android_release_profile_enables_full_lto_and_size_opts_cold_crates(self) -> None:
        cargo_toml = (self.REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
        profile_table = cargo_toml.split("[profile.android-release]", 1)[1].split("\n[", 1)[0]
        self.assertIn("lto = true", profile_table)
        self.assertIn('opt-level = "z"', profile_table)
        self.assertIn("codegen-units = 1", profile_table)
        self.assertIn('panic = "abort"', profile_table)
        self.assertIn("strip = true", profile_table)
        # Keep hot per-frame and boot decompression crates (`unbound-bundle`, `liblzma`,
        # `liblzma-sys`, `lz4_flex`, `flate2`, `zlib-rs`, `wgpu*`, `unbound-render`, etc.) at
        # `opt-level = 3`, while keeping cold/size-sensitive crates on the profile default
        # `opt-level = "z"` so stripped compressed `libunbound.so` stays within per-ABI budget
        # (<= 5.50 MiB for arm64-v8a, <= 6.00 MiB for x86_64).
        for hot_crate in (
            "unbound-bundle",
            "liblzma",
            "liblzma-sys",
            "lz4_flex",
            "unbound-render",
            "unbound-world",
            "unbound-audio",
        ):
            self.assertIn(f"[profile.android-release.package.{hot_crate}]", cargo_toml)
        for cold_crate in (
            "unbound-assets",
            "unbound-compat",
            "unbound-yaml",
            "unbound-project",
            "unbound-build",
            "unbound-editor-ui",
            "unbound-scene",
            "unbound-shaders",
            "unbound-android",
            "unbound-graphics",
            "naga",
            "naga-types",
            "wgpu-naga-bridge",
            "ash",
            "png",
            "fdeflate",
        ):
            self.assertNotIn(f"[profile.android-release.package.{cold_crate}]", cargo_toml)

    def test_unbound_android_enables_native_lzma_decoder(self) -> None:
        manifest = (self.REPO_ROOT / "crates" / "unbound-android" / "Cargo.toml").read_text(
            encoding="utf-8"
        )
        self.assertRegex(
            manifest,
            r'unbound-bundle\s*=\s*\{[^\n]*features\s*=\s*\[[^\]]*"native-lzma"',
        )


if __name__ == "__main__":
    unittest.main()
