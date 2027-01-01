#!/usr/bin/env python3
"""Android APK size/structure budget checker and head-to-head fairness guard.

Inspects a built Android `.apk` (or `.aab`) zip archive, produces a structured
JSON and human-readable byte breakdown, enforces configurable size/structure
budget profiles (`minimal`, `commercial`, `none`), and validates head-to-head
benchmark environment parity (`--check-fairness <report.json>`).

Usage:
    python3 tools/validation/check_android_apk_budget.py path/to/app.apk --profile minimal
    python3 tools/validation/check_android_apk_budget.py path/to/app.apk --profile commercial --unity-apk path/to/unity.apk
    python3 tools/validation/check_android_apk_budget.py path/to/app.apk --profile commercial --unity-apk 80397551 --json
    python3 tools/validation/check_android_apk_budget.py --check-fairness path/to/report.json
"""

from __future__ import annotations

import argparse
from decimal import Decimal
import json
import os
from pathlib import Path
import re
import struct
import sys
import zipfile
from typing import Any

KIB = 1024
MIB = 1024 * 1024

# Default strict thresholds for minimal Android release APKs (single-ABI, no large asset packs).
MINIMAL_DEFAULT_MAX_APK_BYTES = 16 * MIB
MINIMAL_DEFAULT_MAX_BCL_COMPRESSED_BYTES = int(7.0 * MIB)
MINIMAL_DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES = int(5.5 * MIB)
MINIMAL_DEFAULT_MAX_DEX_COMPRESSED_BYTES = 256 * KIB
MINIMAL_DEFAULT_OVERSIZED_PNG_BYTES = 1 * MIB
MINIMAL_DEFAULT_MAX_STORED_USHADER_BYTES = 512 * KIB

# Default thresholds for commercial APK comparisons.
COMMERCIAL_DEFAULT_MAX_UNITY_RATIO = 1.15
COMMERCIAL_DEFAULT_MAX_BCL_COMPRESSED_BYTES = int(7.0 * MIB)
COMMERCIAL_DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES = int(5.5 * MIB)
COMMERCIAL_DEFAULT_OVERSIZED_PNG_BYTES = 2 * MIB
COMMERCIAL_DEFAULT_MAX_STORED_USHADER_BYTES = 1 * MIB
COMMERCIAL_DEFAULT_DEX_BLOAT_WARN_BYTES = 10 * MIB

# Per-ABI compressed libunbound.so default overrides applied to both minimal and commercial
# profiles unless the caller supplies an explicit --max-libunbound-mb / uniform override.
DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES_BY_ABI: dict[str, int] = {
    "x86_64": int(6.0 * MIB),
}

RAW_AUDIO_EXTENSIONS = (".wav", ".aif", ".aiff")
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"

ANDROID_HOST_DLLS = frozenset({
    "unbound.androidhost.dll",
    "unbound.standalonehost.dll",
})

CORECLR_SO_NAMES = frozenset({
    "libcoreclr.so",
    "libclrjit.so",
    "libclrgc.so",
    "libmscordaccore.so",
    "libmscordbi.so",
})

FACADE_BCL_NAMES = frozenset({
    "netstandard.dll",
    "mscorlib.dll",
})

# Regex patterns for fairness guard detection.
_TRANSLATOR_RE = re.compile(
    r"(?:(?:lib)?ndk_translation|(?:lib)?houdini)",
    re.IGNORECASE,
)

# Canonical side-metadata keys recognized across standalone and detector reports.
_FAIRNESS_SIDE_KEYS = (
    "host_arch",
    "host_cpu_arch",
    "app_abi",
    "abi",
    "apk_abi",
    "android_api_level",
    "api_level",
    "sdk_int",
    "offline_mode",
    "offline",
    "translated",
    "is_translated",
    "binary_translation",
    "translator",
    "binary_translator",
    "abi_translator",
    "loaded_libs",
    "native_libs",
    "runtime_notes",
    "logcat_excerpt",
    "execution_mode",
    "gpu",
    "gpu_renderer",
    "gpu_name",
    "gpu_adapter",
    "gpu_device",
    "gpu_device_type",
    "hardware_gpu",
    "is_software_gpu",
)
_SOFTWARE_GPU_RE = re.compile(
    r"(?:swiftshader|llvmpipe|softpipe|lavapipe|\bsoftware\b|microsoft\s+basic\s+render|\bwarp\b)",
    re.IGNORECASE,
)
_SIZE_STR_RE = re.compile(r"^\s*([0-9]+(?:\.[0-9]+)?)\s*([a-zA-Z]*)\s*$")
_DEX_NAME_RE = re.compile(r"^(?:dex/)?classes\d*\.dex$", re.IGNORECASE)
_BUNDLE_STOP_BYTES = frozenset(b'/\\"\'\x00\r\n\t<>|?*')
_DEBUG_SECTION_PREFIXES = (".debug_", ".zdebug_", ".gnu.debuglto_")


def _elf_find_strippable_sections(data: bytes) -> list[str]:
    """Return sorted strippable debug/symtab section names for a little-endian ET_DYN ELF."""
    if len(data) < 52 or data[:4] != b"\x7fELF" or data[5] != 1:
        return []
    elf_class = data[4]
    e_type = struct.unpack_from("<H", data, 16)[0]
    if e_type != 3:  # ET_DYN
        return []
    if elf_class == 2:
        if len(data) < 64:
            return []
        e_shoff = struct.unpack_from("<Q", data, 40)[0]
        e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 58)
        if e_shentsize != 64:
            return []
    elif elf_class == 1:
        e_shoff = struct.unpack_from("<I", data, 32)[0]
        e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 46)
        if e_shentsize != 40:
            return []
    else:
        return []

    if (
        e_shoff == 0
        or e_shnum == 0
        or e_shnum >= 0xFF00
        or e_shstrndx >= e_shnum
        or e_shoff + e_shnum * e_shentsize > len(data)
    ):
        return []

    def read_shdr(idx: int) -> tuple[int, int, int, int, int]:
        off = e_shoff + idx * e_shentsize
        if elf_class == 2:
            sh_name, sh_type, sh_flags, _addr, sh_offset, sh_size = struct.unpack_from(
                "<IIQQQQ", data, off
            )
        else:
            sh_name, sh_type, sh_flags, _addr, sh_offset, sh_size = struct.unpack_from(
                "<IIIIII", data, off
            )
        return sh_name, sh_type, sh_flags, sh_offset, sh_size

    _, str_type, _, str_off, str_size = read_shdr(e_shstrndx)
    if str_type != 3 or str_off + str_size > len(data):
        return []
    shstr = data[str_off : str_off + str_size]

    found: set[str] = set()
    for idx in range(1, e_shnum):
        if idx == e_shstrndx:
            continue
        sh_name, sh_type, sh_flags, _, _ = read_shdr(idx)
        if (sh_flags & 0x2) != 0:  # SHF_ALLOC
            continue
        nul = shstr.find(b"\x00", sh_name)
        if nul < 0:
            continue
        name = shstr[sh_name:nul].decode("utf-8", errors="ignore")
        if sh_type in (2, 18) or name.startswith(_DEBUG_SECTION_PREFIXES):
            found.add(name or f"type_{sh_type}")
    return sorted(found)


def _extract_settings_active_catalog_names(data: bytes) -> set[str]:
    """Return lowercase catalog basenames listed in Addressables `settings.json`."""
    try:
        parsed = json.loads(data.decode("utf-8", errors="replace"))
    except (ValueError, TypeError):
        return set()
    if not isinstance(parsed, dict):
        return set()
    locations = parsed.get("m_CatalogLocations")
    if not isinstance(locations, list):
        return set()
    out: set[str] = set()
    for loc in locations:
        if not isinstance(loc, dict):
            continue
        internal_id = loc.get("m_InternalId")
        if not isinstance(internal_id, str) or not internal_id:
            continue
        base = internal_id.replace("\\", "/").rsplit("/", 1)[-1].strip().lower()
        if base.endswith((".bin", ".json")):
            out.add(base)
    return out


def _extract_catalog_bundle_names(data: bytes, *, is_json: bool = False) -> set[str]:
    """Extract lowercase `.bundle` basenames referenced by an Addressables catalog in strict O(N)."""
    if is_json:
        try:
            parsed = json.loads(data.decode("utf-8", errors="replace"))
        except (ValueError, TypeError):
            parsed = None
        if isinstance(parsed, dict) and isinstance(parsed.get("m_InternalIds"), list):
            out_json: set[str] = set()
            for item in parsed["m_InternalIds"]:
                if not isinstance(item, str):
                    continue
                base = item.replace("\\", "/").rsplit("/", 1)[-1].strip().lower()
                if base.endswith(".bundle") and len(base) > len(".bundle"):
                    out_json.add(base)
            return out_json

    out: set[str] = set()
    needle = b".bundle"
    nlen = len(needle)
    pos = 0
    while True:
        idx = data.find(needle, pos)
        if idx < 0:
            break
        start = idx
        # Bound backward scan by `pos` so every byte is visited at most once (strict O(N)).
        while start > pos:
            b = data[start - 1]
            if b < 0x20 or b >= 0x7F or b in _BUNDLE_STOP_BYTES:
                break
            start -= 1
        if start < idx:
            candidate = data[start : idx + nlen].decode("ascii", errors="ignore").strip().lower()
            if candidate.endswith(".bundle") and len(candidate) > nlen:
                out.add(candidate)
        pos = idx + nlen
    return out


def _mb(num_bytes: int) -> float:
    return round(num_bytes / MIB, 3)


def _kb(num_bytes: int) -> float:
    return round(num_bytes / KIB, 2)


def _normalize_zip_path(name: str) -> str:
    norm = name.replace("\\", "/").lstrip("/")
    if norm.startswith("base/"):
        norm = norm[len("base/"):]
    return norm


def _is_unity_apk_entries(infos: list[zipfile.ZipInfo]) -> bool:
    """Return True if the archive matches Unity's Android APK layout (not Unbound)."""
    has_unity_marker = False
    for info in infos:
        if info.is_dir():
            continue
        norm_lower = _normalize_zip_path(info.filename).lower()
        if norm_lower.startswith("assets/unbound/") or norm_lower.endswith("/libunbound.so"):
            return False
        if norm_lower.startswith("assets/bin/data/") or norm_lower.endswith("/libunity.so"):
            has_unity_marker = True
    return has_unity_marker


def _is_engine_reserved_apk_assets_path(parts: list[str]) -> bool:
    """Return True for engine- or Android-owned namespaces under APK `assets/`."""
    if len(parts) < 2 or parts[0] != "assets":
        return False
    top = parts[1]
    if top in ("unbound", "dexopt"):
        return True
    # Unity Android APKs store engine data & managed DLLs under `assets/bin/Data/...`.
    if top == "bin" and len(parts) >= 3 and parts[2] == "data":
        return True
    return False


def _is_in_streaming_assets(norm_path: str, *, is_unity_apk: bool = False) -> bool:
    del is_unity_apk  # Both Unity and Unbound place StreamingAssets at APK root `assets/<rel>`.
    parts = [p.lower() for p in norm_path.split("/")]
    # Legacy Unbound layout (`assets/unbound/assets/Assets/StreamingAssets/...`), collision-guarded
    # `StreamingAssets/unbound/...`, or explicit `.../StreamingAssets/...`.
    if "streamingassets" in parts[:-1]:
        return True
    # Unity-faithful Android APK root `StreamingAssets` layout (`assets/<rel>` outside engine-owned
    # `assets/unbound/`, `assets/bin/Data/`, and `assets/dexopt/`).
    if len(parts) >= 2 and parts[0] == "assets":
        return not _is_engine_reserved_apk_assets_path(parts)
    return False


def _is_addressables_entry(norm_path: str, *, is_unity_apk: bool = False) -> bool:
    del is_unity_apk  # Addressables paths under assets/aa/ and assets/*.bundle are unambiguous.
    parts = [p.lower() for p in norm_path.split("/")]
    for idx, part in enumerate(parts[:-1]):
        if part == "streamingassets":
            rest = parts[idx + 1:]
            if rest and rest[0] == "aa":
                return True
            if norm_path.lower().endswith(".bundle"):
                return True
    if len(parts) >= 2 and parts[0] == "assets" and not _is_engine_reserved_apk_assets_path(parts):
        top_dir = parts[1] if len(parts) >= 3 else None
        if top_dir == "aa":
            return True
        if norm_path.lower().endswith(".bundle"):
            return True
    return False


def _is_coreclr_so(filename_lower: str) -> bool:
    return filename_lower in CORECLR_SO_NAMES or filename_lower.startswith("libsystem.")


def _read_png_dimensions(zf: zipfile.ZipFile, info: zipfile.ZipInfo) -> tuple[int | None, int | None]:
    """Read PNG IHDR width/height from the first 24 bytes without decoding the image."""
    try:
        with zf.open(info, "r") as handle:
            header = handle.read(24)
    except (OSError, zipfile.BadZipFile, RuntimeError):
        return None, None
    if len(header) >= 24 and header[:8] == PNG_SIGNATURE and header[12:16] == b"IHDR":
        width, height = struct.unpack(">II", header[16:24])
        return int(width), int(height)
    return None, None


def _new_bucket() -> dict[str, Any]:
    return {"compressed_bytes": 0, "raw_bytes": 0, "count": 0}


def _add_to_bucket(bucket: dict[str, Any], compressed: int, raw: int) -> None:
    bucket["compressed_bytes"] += compressed
    bucket["raw_bytes"] += raw
    bucket["count"] += 1


def inspect_apk(
    apk_path: str | os.PathLike[str],
    *,
    oversized_png_bytes: int = MINIMAL_DEFAULT_OVERSIZED_PNG_BYTES,
    max_png_dim: int | None = None,
) -> dict[str, Any]:
    """Inspect an Android APK (or AAB) zip archive and return a structured breakdown."""
    path = Path(apk_path)
    if not path.is_file():
        raise FileNotFoundError(f"APK file not found: {path}")

    total_apk_bytes = path.stat().st_size
    zip_compressed_bytes = 0
    zip_raw_bytes = 0
    entry_count = 0

    bcl_dlls = _new_bucket()
    bcl_entries: list[dict[str, Any]] = []

    unity_engine_dlls = _new_bucket()
    unity_core_module = _new_bucket()
    unity_facades = _new_bucket()
    android_host_dlls = _new_bucket()
    game_dlls = _new_bucket()

    native_by_abi: dict[str, dict[str, Any]] = {}
    libunbound_total = _new_bucket()
    libunbound_physx_total = _new_bucket()
    coreclr_so_total = _new_bucket()
    other_so_total = _new_bucket()

    dex = _new_bucket()
    dex_files: list[dict[str, Any]] = []

    ushader = _new_bucket()
    ushader_stored_count = 0
    ushader_stored_bytes = 0
    ushader_entries: list[dict[str, Any]] = []

    raw_audio_outside_sa = _new_bucket()
    raw_audio_entries: list[dict[str, Any]] = []

    png_outside_sa = _new_bucket()
    oversized_pngs = _new_bucket()
    oversized_png_entries: list[dict[str, Any]] = []

    streaming_assets = _new_bucket()
    addressables = _new_bucket()
    addressables_bundle_count = 0
    addressables_bundle_entries: list[dict[str, Any]] = []
    addressables_catalog_files: dict[str, set[str]] = {}
    addressables_settings_catalogs: set[str] = set()
    unstripped_native_libs = _new_bucket()
    unstripped_native_entries: list[dict[str, Any]] = []

    utex_assets = _new_bucket()
    umesh_assets = _new_bucket()
    ogg_audio_assets = _new_bucket()
    res_bucket = _new_bucket()
    meta_inf_bucket = _new_bucket()
    other_assets = _new_bucket()

    with zipfile.ZipFile(path, "r") as zf:
        infos = zf.infolist()
        is_unity_apk = _is_unity_apk_entries(infos)
        for info in infos:
            if info.is_dir():
                continue
            entry_count += 1
            comp = int(info.compress_size)
            raw = int(info.file_size)
            zip_compressed_bytes += comp
            zip_raw_bytes += raw

            norm = _normalize_zip_path(info.filename)
            norm_lower = norm.lower()
            basename = norm.rsplit("/", 1)[-1]
            basename_lower = basename.lower()
            in_sa = _is_in_streaming_assets(norm, is_unity_apk=is_unity_apk)

            # StreamingAssets & Addressables tracking (orthogonal to file extension checks).
            if in_sa:
                _add_to_bucket(streaming_assets, comp, raw)
                if _is_addressables_entry(norm, is_unity_apk=is_unity_apk):
                    _add_to_bucket(addressables, comp, raw)
                    if basename_lower.endswith(".bundle"):
                        addressables_bundle_count += 1
                        addressables_bundle_entries.append({
                            "path": norm,
                            "name_lower": basename_lower,
                            "compressed_bytes": comp,
                            "raw_bytes": raw,
                        })
                    elif basename_lower == "settings.json":
                        try:
                            addressables_settings_catalogs.update(
                                _extract_settings_active_catalog_names(zf.read(info))
                            )
                        except (OSError, zipfile.BadZipFile, RuntimeError):
                            pass
                    elif basename_lower.startswith("catalog") and basename_lower.endswith(
                        (".bin", ".json")
                    ):
                        try:
                            refs = _extract_catalog_bundle_names(
                                zf.read(info), is_json=basename_lower.endswith(".json")
                            )
                            addressables_catalog_files.setdefault(basename_lower, set()).update(
                                refs
                            )
                        except (OSError, zipfile.BadZipFile, RuntimeError):
                            pass

            # DEX files.
            if _DEX_NAME_RE.match(norm) or (norm_lower.endswith(".dex") and "/" not in norm):
                _add_to_bucket(dex, comp, raw)
                dex_files.append({
                    "path": norm,
                    "compressed_bytes": comp,
                    "raw_bytes": raw,
                    "is_stored": info.compress_type == zipfile.ZIP_STORED,
                })
                continue

            # Native libraries per ABI (`lib/<abi>/*.so`).
            if norm.startswith("lib/"):
                parts = norm.split("/")
                abi = parts[1] if len(parts) >= 3 else "unknown"
                abi_entry = native_by_abi.setdefault(
                    abi,
                    {
                        "libunbound_so": _new_bucket(),
                        "libunbound_physx_so": _new_bucket(),
                        "coreclr_so": {**_new_bucket(), "files": []},
                        "other_so": {**_new_bucket(), "files": []},
                        "total_so": _new_bucket(),
                    },
                )
                _add_to_bucket(abi_entry["total_so"], comp, raw)
                if basename_lower == "libunbound.so":
                    _add_to_bucket(abi_entry["libunbound_so"], comp, raw)
                    _add_to_bucket(libunbound_total, comp, raw)
                elif basename_lower == "libunbound_physx.so":
                    _add_to_bucket(abi_entry["libunbound_physx_so"], comp, raw)
                    _add_to_bucket(libunbound_physx_total, comp, raw)
                elif _is_coreclr_so(basename_lower):
                    _add_to_bucket(abi_entry["coreclr_so"], comp, raw)
                    abi_entry["coreclr_so"]["files"].append(basename)
                    _add_to_bucket(coreclr_so_total, comp, raw)
                else:
                    _add_to_bucket(abi_entry["other_so"], comp, raw)
                    abi_entry["other_so"]["files"].append(basename)
                    _add_to_bucket(other_so_total, comp, raw)
                if basename_lower.endswith(".so"):
                    try:
                        strippable = _elf_find_strippable_sections(zf.read(info))
                    except (OSError, zipfile.BadZipFile, RuntimeError):
                        strippable = []
                    if strippable:
                        _add_to_bucket(unstripped_native_libs, comp, raw)
                        unstripped_native_entries.append({
                            "path": norm,
                            "compressed_bytes": comp,
                            "raw_bytes": raw,
                            "sections": strippable,
                        })
                continue

            # Managed DLLs (Unbound layout + Unity Mono layout).
            if norm_lower.startswith("assets/unbound/managed/") and basename_lower.endswith(".dll"):
                if basename_lower in ANDROID_HOST_DLLS:
                    _add_to_bucket(android_host_dlls, comp, raw)
                elif basename_lower.startswith("unityengine"):
                    _add_to_bucket(unity_engine_dlls, comp, raw)
                    if basename_lower == "unityengine.coremodule.dll":
                        _add_to_bucket(unity_core_module, comp, raw)
                else:
                    _add_to_bucket(bcl_dlls, comp, raw)
                    bcl_entries.append({
                        "path": norm,
                        "name": basename,
                        "compressed_bytes": comp,
                        "raw_bytes": raw,
                    })
                continue

            if norm_lower.startswith("assets/unbound/facades/") and basename_lower.endswith(".dll"):
                if basename_lower in FACADE_BCL_NAMES:
                    _add_to_bucket(bcl_dlls, comp, raw)
                    bcl_entries.append({
                        "path": norm,
                        "name": basename,
                        "compressed_bytes": comp,
                        "raw_bytes": raw,
                    })
                else:
                    _add_to_bucket(unity_engine_dlls, comp, raw)
                    _add_to_bucket(unity_facades, comp, raw)
                continue

            if norm_lower.startswith("assets/unbound/game/") and basename_lower.endswith(".dll"):
                _add_to_bucket(game_dlls, comp, raw)
                continue

            if norm_lower.startswith("assets/bin/data/managed/") and basename_lower.endswith(".dll"):
                if basename_lower.startswith("unityengine"):
                    _add_to_bucket(unity_engine_dlls, comp, raw)
                    if basename_lower == "unityengine.coremodule.dll":
                        _add_to_bucket(unity_core_module, comp, raw)
                elif basename_lower.startswith("assembly-csharp") or basename_lower.startswith("unity."):
                    _add_to_bucket(game_dlls, comp, raw)
                else:
                    _add_to_bucket(bcl_dlls, comp, raw)
                    bcl_entries.append({
                        "path": norm,
                        "name": basename,
                        "compressed_bytes": comp,
                        "raw_bytes": raw,
                    })
                continue

            # Precompiled shader bundles (`shaders.ushader` / `*.ushader`).
            if basename_lower == "shaders.ushader" or basename_lower.endswith(".ushader"):
                is_stored = info.compress_type == zipfile.ZIP_STORED
                ratio = round(comp / raw, 4) if raw > 0 else 1.0
                _add_to_bucket(ushader, comp, raw)
                if is_stored:
                    ushader_stored_count += 1
                    ushader_stored_bytes += raw
                ushader_entries.append({
                    "path": norm,
                    "compressed_bytes": comp,
                    "raw_bytes": raw,
                    "is_stored": is_stored,
                    "compression_ratio": ratio,
                })
                continue

            # Raw uncompressed audio outside StreamingAssets/.
            if not in_sa and basename_lower.endswith(RAW_AUDIO_EXTENSIONS):
                _add_to_bucket(raw_audio_outside_sa, comp, raw)
                raw_audio_entries.append({
                    "path": norm,
                    "compressed_bytes": comp,
                    "raw_bytes": raw,
                })
                continue

            # PNG entries outside StreamingAssets/ (and oversized PNG detection).
            if not in_sa and basename_lower.endswith(".png"):
                _add_to_bucket(png_outside_sa, comp, raw)
                width, height = _read_png_dimensions(zf, info)
                too_big_bytes = raw > oversized_png_bytes
                too_big_dim = (
                    max_png_dim is not None
                    and width is not None
                    and height is not None
                    and (width > max_png_dim or height > max_png_dim)
                )
                if too_big_bytes or too_big_dim:
                    _add_to_bucket(oversized_pngs, comp, raw)
                    oversized_png_entries.append({
                        "path": norm,
                        "compressed_bytes": comp,
                        "raw_bytes": raw,
                        "width": width,
                        "height": height,
                    })
                continue

            # Secondary asset buckets for bloat diagnosis.
            if basename_lower.endswith(".utex"):
                _add_to_bucket(utex_assets, comp, raw)
            elif basename_lower.endswith(".umesh"):
                _add_to_bucket(umesh_assets, comp, raw)
            elif basename_lower.endswith(".ogg"):
                _add_to_bucket(ogg_audio_assets, comp, raw)
            elif norm.startswith("res/") or norm == "resources.arsc":
                _add_to_bucket(res_bucket, comp, raw)
            elif norm.startswith("META-INF/"):
                _add_to_bucket(meta_inf_bucket, comp, raw)
            else:
                _add_to_bucket(other_assets, comp, raw)

    # Sort detail lists deterministically (largest first, then path).
    bcl_entries.sort(key=lambda e: (-e["compressed_bytes"], e["path"]))
    dex_files.sort(key=lambda e: e["path"])
    raw_audio_entries.sort(key=lambda e: (-e["raw_bytes"], e["path"]))
    oversized_png_entries.sort(key=lambda e: (-e["raw_bytes"], e["path"]))
    unstripped_native_entries.sort(key=lambda e: (-e["compressed_bytes"], e["path"]))

    addressables_catalog_refs: set[str] = set()
    if addressables_settings_catalogs:
        matched_active = False
        for cat_name in addressables_settings_catalogs:
            if cat_name in addressables_catalog_files:
                addressables_catalog_refs.update(addressables_catalog_files[cat_name])
                matched_active = True
        if not matched_active:
            for refs in addressables_catalog_files.values():
                addressables_catalog_refs.update(refs)
    else:
        for refs in addressables_catalog_files.values():
            addressables_catalog_refs.update(refs)

    addressables_orphan_bundles = _new_bucket()
    addressables_orphan_entries: list[dict[str, Any]] = []
    if addressables_catalog_refs:
        for b in addressables_bundle_entries:
            if b["name_lower"] not in addressables_catalog_refs:
                _add_to_bucket(
                    addressables_orphan_bundles,
                    b["compressed_bytes"],
                    b["raw_bytes"],
                )
                addressables_orphan_entries.append({
                    "path": b["path"],
                    "compressed_bytes": b["compressed_bytes"],
                    "raw_bytes": b["raw_bytes"],
                })
        addressables_orphan_entries.sort(key=lambda e: (-e["compressed_bytes"], e["path"]))
    for abi_data in native_by_abi.values():
        abi_data["coreclr_so"]["files"].sort()
        abi_data["other_so"]["files"].sort()

    abis = sorted(native_by_abi.keys())
    max_libunbound_per_abi = max(
        (native_by_abi[abi]["libunbound_so"]["compressed_bytes"] for abi in abis),
        default=0,
    )
    ushader_ratio = (
        round(ushader["compressed_bytes"] / ushader["raw_bytes"], 4)
        if ushader["raw_bytes"] > 0
        else 1.0
    )

    return {
        "apk_path": str(path),
        "total_apk_bytes": total_apk_bytes,
        "total_apk_mb": _mb(total_apk_bytes),
        "zip_compressed_bytes": zip_compressed_bytes,
        "zip_raw_bytes": zip_raw_bytes,
        "entry_count": entry_count,
        "bcl_dlls": {
            **bcl_dlls,
            "compressed_mb": _mb(bcl_dlls["compressed_bytes"]),
            "raw_mb": _mb(bcl_dlls["raw_bytes"]),
            "top_entries": bcl_entries[:10],
        },
        "unity_engine_dlls": {
            **unity_engine_dlls,
            "compressed_mb": _mb(unity_engine_dlls["compressed_bytes"]),
            "raw_mb": _mb(unity_engine_dlls["raw_bytes"]),
            "core_module": unity_core_module,
            "facades": unity_facades,
        },
        "android_host_dlls": {
            **android_host_dlls,
            "compressed_mb": _mb(android_host_dlls["compressed_bytes"]),
            "raw_mb": _mb(android_host_dlls["raw_bytes"]),
        },
        "game_dlls": {
            **game_dlls,
            "compressed_mb": _mb(game_dlls["compressed_bytes"]),
            "raw_mb": _mb(game_dlls["raw_bytes"]),
        },
        "native_libs": {
            "abis": abis,
            "max_libunbound_so_compressed_bytes": max_libunbound_per_abi,
            "libunbound_so": {
                **libunbound_total,
                "compressed_mb": _mb(libunbound_total["compressed_bytes"]),
                "raw_mb": _mb(libunbound_total["raw_bytes"]),
            },
            "libunbound_physx_so": {
                **libunbound_physx_total,
                "compressed_mb": _mb(libunbound_physx_total["compressed_bytes"]),
                "raw_mb": _mb(libunbound_physx_total["raw_bytes"]),
            },
            "coreclr_so": {
                **coreclr_so_total,
                "compressed_mb": _mb(coreclr_so_total["compressed_bytes"]),
                "raw_mb": _mb(coreclr_so_total["raw_bytes"]),
            },
            "other_so": {
                **other_so_total,
                "compressed_mb": _mb(other_so_total["compressed_bytes"]),
                "raw_mb": _mb(other_so_total["raw_bytes"]),
            },
            "by_abi": {abi: native_by_abi[abi] for abi in abis},
        },
        "dex": {
            **dex,
            "compressed_kb": _kb(dex["compressed_bytes"]),
            "compressed_mb": _mb(dex["compressed_bytes"]),
            "raw_mb": _mb(dex["raw_bytes"]),
            "files": dex_files,
        },
        "shaders_ushader": {
            **ushader,
            "compressed_mb": _mb(ushader["compressed_bytes"]),
            "raw_mb": _mb(ushader["raw_bytes"]),
            "is_stored": ushader_stored_count > 0,
            "stored_count": ushader_stored_count,
            "stored_bytes": ushader_stored_bytes,
            "compression_ratio": ushader_ratio,
            "entries": ushader_entries,
        },
        "raw_audio_outside_streaming_assets": {
            **raw_audio_outside_sa,
            "entries": raw_audio_entries,
        },
        "png_outside_streaming_assets": {
            **png_outside_sa,
            "compressed_mb": _mb(png_outside_sa["compressed_bytes"]),
            "raw_mb": _mb(png_outside_sa["raw_bytes"]),
        },
        "oversized_pngs": {
            **oversized_pngs,
            "threshold_bytes": oversized_png_bytes,
            "max_png_dim": max_png_dim,
            "entries": oversized_png_entries,
        },
        "streaming_assets": {
            **streaming_assets,
            "compressed_mb": _mb(streaming_assets["compressed_bytes"]),
            "raw_mb": _mb(streaming_assets["raw_bytes"]),
        },
        "addressables": {
            **addressables,
            "compressed_mb": _mb(addressables["compressed_bytes"]),
            "raw_mb": _mb(addressables["raw_bytes"]),
            "bundle_count": addressables_bundle_count,
        },
        "addressables_orphan_bundles": {
            **addressables_orphan_bundles,
            "compressed_mb": _mb(addressables_orphan_bundles["compressed_bytes"]),
            "raw_mb": _mb(addressables_orphan_bundles["raw_bytes"]),
            "entries": addressables_orphan_entries,
        },
        "unstripped_native_libs": {
            **unstripped_native_libs,
            "compressed_mb": _mb(unstripped_native_libs["compressed_bytes"]),
            "raw_mb": _mb(unstripped_native_libs["raw_bytes"]),
            "entries": unstripped_native_entries,
        },
        "other_buckets": {
            "utex": utex_assets,
            "umesh": umesh_assets,
            "ogg_audio": ogg_audio_assets,
            "res": res_bucket,
            "meta_inf": meta_inf_bucket,
            "other": other_assets,
        },
    }


def parse_unity_apk_reference(
    unity_apk: str | int | os.PathLike[str],
) -> tuple[int, dict[str, Any] | None]:
    """Parse `--unity-apk` as either an APK file path or an explicit byte/size value."""
    if isinstance(unity_apk, int) and not isinstance(unity_apk, bool):
        if unity_apk <= 0:
            raise ValueError(f"unity APK byte size must be positive, got {unity_apk}")
        return unity_apk, None

    raw_str = os.fspath(unity_apk)
    candidate = Path(raw_str)
    if candidate.is_file():
        inspected = inspect_apk(candidate)
        return int(inspected["total_apk_bytes"]), inspected

    match = _SIZE_STR_RE.match(raw_str)
    if match:
        value = float(match.group(1))
        unit = match.group(2).lower()
        multipliers = {
            "": 1,
            "b": 1,
            "k": KIB,
            "kb": KIB,
            "kib": KIB,
            "m": MIB,
            "mb": MIB,
            "mib": MIB,
            "g": 1024 * MIB,
            "gb": 1024 * MIB,
            "gib": 1024 * MIB,
        }
        if unit in multipliers:
            byte_size = int(round(value * multipliers[unit]))
            if byte_size <= 0:
                raise ValueError(f"unity APK byte size must be positive, got {raw_str!r}")
            return byte_size, None

    raise ValueError(
        f"--unity-apk must be an existing APK file path or a positive byte/size value (got {raw_str!r})"
    )


def _max_libunbound_bytes_for_abi(abi: str, limits: dict[str, Any]) -> int | None:
    """Return the compressed libunbound.so byte budget for a given ABI."""
    by_abi = limits.get("max_libunbound_compressed_bytes_by_abi")
    if isinstance(by_abi, dict) and abi in by_abi and by_abi[abi] is not None:
        return int(by_abi[abi])
    default_limit = limits.get("max_libunbound_compressed_bytes")
    return int(default_limit) if default_limit is not None else None


def _compute_bloat_buckets(
    inspection: dict[str, Any],
    *,
    limits: dict[str, Any],
    unity_inspection: dict[str, Any] | None = None,
) -> list[dict[str, Any]]:
    total = max(1, int(inspection["total_apk_bytes"]))
    bloat: list[dict[str, Any]] = []

    def add_bloat(bucket: str, comp: int, raw: int, reason: str) -> None:
        bloat.append({
            "bucket": bucket,
            "compressed_bytes": comp,
            "raw_bytes": raw,
            "compressed_mb": _mb(comp),
            "share_of_apk_pct": round(100.0 * comp / total, 2),
            "reason": reason,
        })

    bcl = inspection["bcl_dlls"]
    if bcl["compressed_bytes"] > limits["max_bcl_compressed_bytes"]:
        add_bloat(
            "bcl_dlls",
            bcl["compressed_bytes"],
            bcl["raw_bytes"],
            f".NET BCL exceeds budget ({_mb(bcl['compressed_bytes']):.2f} MB > {_mb(limits['max_bcl_compressed_bytes']):.2f} MB comp); check --managed-trim / R2R stripping",
        )

    offending_libs: list[tuple[str, int, int, int]] = []
    for abi, abi_data in inspection["native_libs"]["by_abi"].items():
        lu = abi_data["libunbound_so"]
        abi_limit = _max_libunbound_bytes_for_abi(abi, limits)
        if abi_limit is not None and lu["compressed_bytes"] > abi_limit:
            offending_libs.append((abi, lu["compressed_bytes"], lu["raw_bytes"], abi_limit))
    if offending_libs:
        worst_abi, worst_comp, worst_raw, worst_limit = max(
            offending_libs,
            key=lambda item: (item[1] - item[3], item[1], item[0]),
        )
        if len(offending_libs) == 1:
            reason = (
                f"lib/{worst_abi}/libunbound.so exceeds per-ABI budget "
                f"({_mb(worst_comp):.2f} MB > {_mb(worst_limit):.2f} MB comp)"
            )
        else:
            details = "; ".join(
                f"{abi}: {_mb(comp):.2f} MB > {_mb(lim):.2f} MB comp"
                for abi, comp, _, lim in offending_libs
            )
            reason = f"libunbound.so exceeds per-ABI budget ({details})"
        add_bloat("libunbound_so", worst_comp, worst_raw, reason)

    ushader = inspection["shaders_ushader"]
    if ushader["is_stored"] and ushader["stored_bytes"] > limits["max_stored_ushader_bytes"]:
        add_bloat(
            "shaders_ushader_stored",
            ushader["compressed_bytes"],
            ushader["raw_bytes"],
            f"shaders.ushader is ZIP_STORED ({_mb(ushader['stored_bytes']):.2f} MB uncompressed; check Gradle noCompress)",
        )

    raw_audio = inspection["raw_audio_outside_streaming_assets"]
    if raw_audio["count"] > 0:
        add_bloat(
            "raw_audio_outside_streaming_assets",
            raw_audio["compressed_bytes"],
            raw_audio["raw_bytes"],
            f"{raw_audio['count']} raw .wav/.aif audio file(s) packed outside StreamingAssets/",
        )

    oversized_pngs = inspection["oversized_pngs"]
    if oversized_pngs["count"] > 0:
        add_bloat(
            "oversized_pngs",
            oversized_pngs["compressed_bytes"],
            oversized_pngs["raw_bytes"],
            f"{oversized_pngs['count']} oversized .png entry(ies) outside StreamingAssets/ (> {_mb(oversized_pngs['threshold_bytes']):.2f} MB raw)",
        )

    unstripped_sos = inspection.get("unstripped_native_libs", {"count": 0})
    if unstripped_sos["count"] > 0:
        add_bloat(
            "unstripped_native_libs",
            unstripped_sos["compressed_bytes"],
            unstripped_sos["raw_bytes"],
            f"{unstripped_sos['count']} native .so library/libraries retain debug or static symtab sections",
        )

    orphan_aa = inspection.get("addressables_orphan_bundles", {"count": 0})
    if orphan_aa["count"] > 0:
        add_bloat(
            "addressables_orphan_bundles",
            orphan_aa["compressed_bytes"],
            orphan_aa["raw_bytes"],
            f"{orphan_aa['count']} unreferenced Addressables .bundle file(s) not listed in catalog",
        )

    dex = inspection["dex"]
    dex_warn = limits.get("dex_bloat_warn_bytes")
    if dex_warn is not None and dex["compressed_bytes"] > dex_warn:
        add_bloat(
            "dex",
            dex["compressed_bytes"],
            dex["raw_bytes"],
            f"classes*.dex is {_mb(dex['compressed_bytes']):.2f} MB comp ({dex['count']} file(s)); check R8/ProGuard minification",
        )

    sa = inspection["streaming_assets"]
    if unity_inspection is not None:
        unity_sa = unity_inspection["streaming_assets"]["compressed_bytes"]
        if sa["compressed_bytes"] > unity_sa + 5 * MIB:
            add_bloat(
                "streaming_assets",
                sa["compressed_bytes"],
                sa["raw_bytes"],
                f"StreamingAssets/Addressables exceeds Unity APK by {_mb(sa['compressed_bytes'] - unity_sa):.2f} MB comp",
            )

    bloat.sort(key=lambda item: (-item["compressed_bytes"], item["bucket"]))
    return bloat


def evaluate_apk_budget(
    inspection: dict[str, Any],
    *,
    profile: str = "minimal",
    unity_apk: str | int | os.PathLike[str] | None = None,
    overrides: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Evaluate an inspected APK against a named budget profile."""
    if profile not in ("minimal", "commercial", "none"):
        raise ValueError(f"unsupported profile {profile!r} (expected minimal, commercial, or none)")

    overrides = dict(overrides or {})
    violations: list[dict[str, Any]] = []
    warnings: list[dict[str, Any]] = []

    if profile == "minimal":
        limits: dict[str, Any] = {
            "max_apk_bytes": MINIMAL_DEFAULT_MAX_APK_BYTES,
            "max_bcl_compressed_bytes": MINIMAL_DEFAULT_MAX_BCL_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes": MINIMAL_DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes_by_abi": dict(
                DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES_BY_ABI
            ),
            "max_dex_compressed_bytes": MINIMAL_DEFAULT_MAX_DEX_COMPRESSED_BYTES,
            "max_raw_audio_count": 0,
            "max_oversized_png_count": 0,
            "max_unstripped_so_count": 0,
            "max_orphan_addressables_bundles": 0,
            "max_stored_ushader_bytes": MINIMAL_DEFAULT_MAX_STORED_USHADER_BYTES,
            "max_unity_ratio": None,
            "dex_bloat_warn_bytes": MINIMAL_DEFAULT_MAX_DEX_COMPRESSED_BYTES,
        }
    elif profile == "commercial":
        limits = {
            "max_apk_bytes": None,
            "max_bcl_compressed_bytes": COMMERCIAL_DEFAULT_MAX_BCL_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes": COMMERCIAL_DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes_by_abi": dict(
                DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES_BY_ABI
            ),
            "max_dex_compressed_bytes": None,
            "max_raw_audio_count": 0,
            "max_oversized_png_count": 0,
            "max_unstripped_so_count": 0,
            "max_orphan_addressables_bundles": 0,
            "max_stored_ushader_bytes": COMMERCIAL_DEFAULT_MAX_STORED_USHADER_BYTES,
            "max_unity_ratio": COMMERCIAL_DEFAULT_MAX_UNITY_RATIO,
            "dex_bloat_warn_bytes": COMMERCIAL_DEFAULT_DEX_BLOAT_WARN_BYTES,
        }
    else:
        limits = {
            "max_apk_bytes": None,
            "max_bcl_compressed_bytes": MINIMAL_DEFAULT_MAX_BCL_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes": MINIMAL_DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES,
            "max_libunbound_compressed_bytes_by_abi": dict(
                DEFAULT_MAX_LIBUNBOUND_COMPRESSED_BYTES_BY_ABI
            ),
            "max_dex_compressed_bytes": None,
            "max_raw_audio_count": None,
            "max_oversized_png_count": None,
            "max_unstripped_so_count": None,
            "max_orphan_addressables_bundles": None,
            "max_stored_ushader_bytes": COMMERCIAL_DEFAULT_MAX_STORED_USHADER_BYTES,
            "max_unity_ratio": None,
            "dex_bloat_warn_bytes": COMMERCIAL_DEFAULT_DEX_BLOAT_WARN_BYTES,
        }

    for key, value in overrides.items():
        if value is not None:
            if key == "max_libunbound_compressed_bytes_by_abi" and isinstance(value, dict):
                limits[key] = dict(value)
            else:
                limits[key] = value

    if (
        overrides.get("max_libunbound_compressed_bytes") is not None
        and overrides.get("max_libunbound_compressed_bytes_by_abi") is None
    ):
        limits["max_libunbound_compressed_bytes_by_abi"] = {}

    unity_comparison: dict[str, Any] | None = None
    unity_inspection: dict[str, Any] | None = None
    if unity_apk is not None:
        unity_bytes, unity_inspection = parse_unity_apk_reference(unity_apk)
        unbound_bytes = int(inspection["total_apk_bytes"])
        ratio = round(unbound_bytes / unity_bytes, 4)
        unity_comparison = {
            "unity_apk_bytes": unity_bytes,
            "unity_apk_mb": _mb(unity_bytes),
            "unbound_apk_bytes": unbound_bytes,
            "unbound_apk_mb": _mb(unbound_bytes),
            "delta_bytes": unbound_bytes - unity_bytes,
            "delta_mb": _mb(unbound_bytes - unity_bytes),
            "ratio": ratio,
            "max_ratio": limits.get("max_unity_ratio"),
        }
        if unity_inspection is not None:
            unity_comparison["bucket_deltas_compressed_bytes"] = {
                "bcl_dlls": inspection["bcl_dlls"]["compressed_bytes"]
                - unity_inspection["bcl_dlls"]["compressed_bytes"],
                "dex": inspection["dex"]["compressed_bytes"]
                - unity_inspection["dex"]["compressed_bytes"],
                "streaming_assets": inspection["streaming_assets"]["compressed_bytes"]
                - unity_inspection["streaming_assets"]["compressed_bytes"],
                "addressables": inspection["addressables"]["compressed_bytes"]
                - unity_inspection["addressables"]["compressed_bytes"],
                "shaders_ushader": inspection["shaders_ushader"]["compressed_bytes"]
                - unity_inspection["shaders_ushader"]["compressed_bytes"],
            }

    def add_violation(code: str, bucket: str, message: str, actual: Any, limit: Any) -> None:
        violations.append({
            "code": code,
            "bucket": bucket,
            "message": message,
            "actual": actual,
            "limit": limit,
        })

    def add_warning(code: str, bucket: str, message: str, actual: Any, limit: Any) -> None:
        warnings.append({
            "code": code,
            "bucket": bucket,
            "message": message,
            "actual": actual,
            "limit": limit,
        })

    if profile != "none":
        max_apk = limits.get("max_apk_bytes")
        if max_apk is not None and inspection["total_apk_bytes"] > max_apk:
            add_violation(
                "APK_TOTAL_SIZE_EXCEEDED",
                "total_apk",
                f"Total APK size {_mb(inspection['total_apk_bytes']):.2f} MB exceeds limit {_mb(max_apk):.2f} MB",
                inspection["total_apk_bytes"],
                max_apk,
            )

        max_bcl = limits.get("max_bcl_compressed_bytes")
        bcl_comp = inspection["bcl_dlls"]["compressed_bytes"]
        if max_bcl is not None and bcl_comp > max_bcl:
            add_violation(
                "BCL_SIZE_EXCEEDED",
                "bcl_dlls",
                f".NET BCL compressed size {_mb(bcl_comp):.2f} MB exceeds limit {_mb(max_bcl):.2f} MB",
                bcl_comp,
                max_bcl,
            )

        for abi, abi_data in inspection["native_libs"]["by_abi"].items():
            max_lib = _max_libunbound_bytes_for_abi(abi, limits)
            lib_comp = abi_data["libunbound_so"]["compressed_bytes"]
            if max_lib is not None and lib_comp > max_lib:
                add_violation(
                    "LIBUNBOUND_SIZE_EXCEEDED",
                    f"lib/{abi}/libunbound.so",
                    f"lib/{abi}/libunbound.so compressed size {_mb(lib_comp):.2f} MB exceeds limit {_mb(max_lib):.2f} MB",
                    lib_comp,
                    max_lib,
                )

        max_dex = limits.get("max_dex_compressed_bytes")
        dex_comp = inspection["dex"]["compressed_bytes"]
        if max_dex is not None and dex_comp > max_dex:
            add_violation(
                "DEX_SIZE_EXCEEDED",
                "dex",
                f"classes*.dex compressed size {_kb(dex_comp):.1f} KB exceeds limit {_kb(max_dex):.1f} KB",
                dex_comp,
                max_dex,
            )
        elif (
            profile == "commercial"
            and limits.get("dex_bloat_warn_bytes") is not None
            and dex_comp > limits["dex_bloat_warn_bytes"]
        ):
            add_warning(
                "DEX_BLOAT_DETECTED",
                "dex",
                f"classes*.dex compressed size {_mb(dex_comp):.2f} MB exceeds commercial warning threshold {_mb(limits['dex_bloat_warn_bytes']):.2f} MB",
                dex_comp,
                limits["dex_bloat_warn_bytes"],
            )

        max_raw_audio = limits.get("max_raw_audio_count")
        raw_audio_count = inspection["raw_audio_outside_streaming_assets"]["count"]
        if max_raw_audio is not None and raw_audio_count > max_raw_audio:
            sample = [e["path"] for e in inspection["raw_audio_outside_streaming_assets"]["entries"][:5]]
            add_violation(
                "RAW_AUDIO_OUTSIDE_STREAMING_ASSETS",
                "raw_audio_outside_streaming_assets",
                f"Found {raw_audio_count} raw .wav/.aif file(s) outside StreamingAssets/ (limit {max_raw_audio}): {', '.join(sample)}",
                raw_audio_count,
                max_raw_audio,
            )

        max_oversized_png = limits.get("max_oversized_png_count")
        oversized_png_count = inspection["oversized_pngs"]["count"]
        if max_oversized_png is not None and oversized_png_count > max_oversized_png:
            sample = [e["path"] for e in inspection["oversized_pngs"]["entries"][:5]]
            add_violation(
                "OVERSIZED_PNG_DETECTED",
                "oversized_pngs",
                f"Found {oversized_png_count} oversized .png entry(ies) outside StreamingAssets/ (limit {max_oversized_png}): {', '.join(sample)}",
                oversized_png_count,
                max_oversized_png,
            )

        max_unstripped_so = limits.get("max_unstripped_so_count")
        unstripped_so = inspection.get("unstripped_native_libs", {"count": 0, "entries": []})
        if max_unstripped_so is not None and unstripped_so["count"] > max_unstripped_so:
            sample = [e["path"] for e in unstripped_so["entries"][:5]]
            add_violation(
                "UNSTRIPPED_NATIVE_SO",
                "unstripped_native_libs",
                f"Found {unstripped_so['count']} unstripped native .so library/libraries with debug/symtab sections (limit {max_unstripped_so}): {', '.join(sample)}",
                unstripped_so["count"],
                max_unstripped_so,
            )

        max_orphan_aa = limits.get("max_orphan_addressables_bundles")
        orphan_aa = inspection.get("addressables_orphan_bundles", {"count": 0, "entries": []})
        if max_orphan_aa is not None and orphan_aa["count"] > max_orphan_aa:
            sample = [e["path"] for e in orphan_aa["entries"][:5]]
            add_violation(
                "ORPHAN_ADDRESSABLES_BUNDLES",
                "addressables_orphan_bundles",
                f"Found {orphan_aa['count']} unreferenced Addressables .bundle file(s) not listed in catalog (limit {max_orphan_aa}): {', '.join(sample)}",
                orphan_aa["count"],
                max_orphan_aa,
            )

        max_stored_ushader = limits.get("max_stored_ushader_bytes")
        ushader = inspection["shaders_ushader"]
        if (
            max_stored_ushader is not None
            and ushader["is_stored"]
            and ushader["stored_bytes"] > max_stored_ushader
        ):
            add_violation(
                "STORED_USHADER_BLOAT",
                "shaders_ushader",
                f"shaders.ushader is ZIP_STORED uncompressed ({_mb(ushader['stored_bytes']):.2f} MB > limit {_mb(max_stored_ushader):.2f} MB)",
                ushader["stored_bytes"],
                max_stored_ushader,
            )

        if unity_comparison is not None and limits.get("max_unity_ratio") is not None:
            max_ratio = float(limits["max_unity_ratio"])
            allowed_bytes = int(Decimal(unity_comparison["unity_apk_bytes"]) * Decimal(str(max_ratio)))
            if inspection["total_apk_bytes"] > allowed_bytes:
                add_violation(
                    "UNITY_APK_RATIO_EXCEEDED",
                    "total_apk",
                    f"Unbound APK ({_mb(inspection['total_apk_bytes']):.2f} MB) is {unity_comparison['ratio']:.2f}x Unity APK ({unity_comparison['unity_apk_mb']:.2f} MB), exceeding {max_ratio:.2f}x budget",
                    unity_comparison["ratio"],
                    max_ratio,
                )

    bloat_buckets = _compute_bloat_buckets(
        inspection,
        limits=limits,
        unity_inspection=unity_inspection,
    )

    return {
        "passed": len(violations) == 0,
        "profile": profile,
        "limits": limits,
        "violations": violations,
        "warnings": warnings,
        "bloat_buckets": bloat_buckets,
        "unity_comparison": unity_comparison,
        "inspection": inspection,
    }


# ---------------------------------------------------------------------------
# Head-to-Head Environment Parity / Fairness Guard
# ---------------------------------------------------------------------------


def _normalize_host_arch(value: Any) -> str | None:
    if value is None:
        return None
    s = str(value).strip().lower()
    if not s:
        return None
    if any(tok in s for tok in ("aarch64", "arm64", "apple silicon")):
        return "arm64"
    if any(tok in s for tok in ("x86_64", "amd64", "x64")):
        return "x86_64"
    if s in ("x86", "i386", "i686"):
        return "x86"
    if s.startswith("armv7") or s == "arm":
        return "arm"
    return s


def _normalize_app_abi(value: Any) -> str | None:
    if value is None:
        return None
    s = str(value).strip().lower()
    if not s:
        return None
    if any(tok in s for tok in ("arm64-v8a", "aarch64", "arm64", "em_aarch64")):
        return "arm64-v8a"
    if any(tok in s for tok in ("x86_64", "x64", "amd64", "em_x86_64")):
        return "x86_64"
    if any(tok in s for tok in ("armeabi-v7a", "armv7")):
        return "armeabi-v7a"
    if re.search(r"\bx86\b", s):
        return "x86"
    return s


def _normalize_api_level(value: Any) -> int | None:
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    s = str(value).strip()
    if not s:
        return None
    match = re.search(r"(\d+)", s)
    return int(match.group(1)) if match else None


def _normalize_bool(value: Any) -> bool | None:
    if value is None:
        return None
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return bool(value)
    s = str(value).strip().lower()
    if s in ("true", "1", "yes", "on"):
        return True
    if s in ("false", "0", "no", "off"):
        return False
    return None


def _is_cross_isa_translation(host_arch: str | None, app_abi: str | None) -> bool:
    if not host_arch or not app_abi:
        return False
    if host_arch in ("x86_64", "x86") and app_abi in ("arm64-v8a", "armeabi-v7a"):
        return True
    if host_arch in ("arm64", "arm") and app_abi in ("x86_64", "x86"):
        return True
    return False


def _detect_side_translation(
    meta: dict[str, Any],
    host_arch: str | None,
    app_abi: str | None,
) -> tuple[bool, list[str]]:
    reasons: list[str] = []
    explicit = _normalize_bool(
        meta.get("translated")
        if "translated" in meta
        else meta.get("is_translated", meta.get("binary_translation"))
    )
    if explicit is True:
        reasons.append("translated=true")

    text_fields = (
        "translator",
        "binary_translator",
        "abi_translator",
        "runtime_notes",
        "logcat_excerpt",
        "execution_mode",
    )
    for field in text_fields:
        val = meta.get(field)
        if val is not None:
            match = _TRANSLATOR_RE.search(str(val))
            if match:
                reasons.append(f"{field} mentions {match.group(0)}")

    loaded_libs = meta.get("loaded_libs") or meta.get("native_libs")
    if isinstance(loaded_libs, (list, tuple, set)):
        for lib in loaded_libs:
            match = _TRANSLATOR_RE.search(str(lib))
            if match:
                reasons.append(f"loaded library mentions {match.group(0)}")

    if _is_cross_isa_translation(host_arch, app_abi):
        reasons.append(f"cross-ISA execution (host_arch={host_arch}, app_abi={app_abi})")

    return (len(reasons) > 0), reasons


def _classify_gpu(meta: dict[str, Any]) -> tuple[str | None, str | None]:
    """Classify a side's GPU as 'software', 'hardware', or None (unspecified).

    Returns `(classification, detail)`.
    """
    is_sw_explicit = _normalize_bool(meta.get("is_software_gpu"))
    is_hw_explicit = _normalize_bool(meta.get("hardware_gpu"))
    device_type = str(meta.get("gpu_device_type") or "").strip().lower()
    gpu_strings = [
        str(meta[k]).strip()
        for k in ("gpu", "gpu_renderer", "gpu_name", "gpu_adapter", "gpu_device")
        if meta.get(k) not in (None, "")
    ]
    joined = "; ".join(gpu_strings)

    if is_sw_explicit is True or is_hw_explicit is False:
        return "software", joined or "explicit software GPU flag"

    if device_type in ("cpu", "software", "virtual_cpu"):
        return "software", f"gpu_device_type={device_type}" + (f" ({joined})" if joined else "")

    for text in gpu_strings:
        match = _SOFTWARE_GPU_RE.search(text)
        if match:
            return "software", text

    if is_hw_explicit is True or is_sw_explicit is False:
        return "hardware", joined or "explicit hardware GPU flag"

    if device_type in ("discrete", "integrated", "hardware", "gpu", "virtual_gpu", "discretegpu", "integratedgpu"):
        return "hardware", f"gpu_device_type={device_type}" + (f" ({joined})" if joined else "")

    if joined:
        return "hardware", joined

    return None, None


def _normalize_side_meta(meta: dict[str, Any]) -> dict[str, Any]:
    host_arch = _normalize_host_arch(meta.get("host_arch") or meta.get("host_cpu_arch"))
    app_abi = _normalize_app_abi(meta.get("app_abi") or meta.get("abi") or meta.get("apk_abi"))
    api_level = _normalize_api_level(
        meta.get("android_api_level")
        if "android_api_level" in meta
        else meta.get("api_level", meta.get("sdk_int"))
    )
    offline_mode = _normalize_bool(
        meta.get("offline_mode") if "offline_mode" in meta else meta.get("offline")
    )
    translated, translation_reasons = _detect_side_translation(meta, host_arch, app_abi)
    gpu_class, gpu_detail = _classify_gpu(meta)
    return {
        "host_arch": host_arch,
        "app_abi": app_abi,
        "android_api_level": api_level,
        "offline_mode": offline_mode,
        "translated": translated,
        "translation_reasons": translation_reasons,
        "gpu_class": gpu_class,
        "gpu_detail": gpu_detail,
    }


def check_head_to_head_fairness(
    side_a_meta: dict[str, Any],
    side_u_meta: dict[str, Any],
    *,
    require_all_fields: bool = True,
) -> dict[str, Any]:
    """Validate that two compared benchmark runs share an apples-to-apples environment.

    Returns a structured verdict with `verdict == "INVALID_CROSS_ENV"` (`valid == False`)
    if the two sides differ on `host_arch`, `app_abi`, `android_api_level`, or
    `offline_mode`, if either side ran under binary translation (`translated == true` /
    `libndk_translation` / `houdini` / cross-ISA host+ABI), or if one side used a CPU
    software GPU (`SwiftShader` / `llvmpipe` / `Software`) while the other used a
    hardware GPU.
    """
    a = _normalize_side_meta(side_a_meta or {})
    u = _normalize_side_meta(side_u_meta or {})

    reasons: list[str] = []
    violation_codes: list[str] = []
    warnings: list[str] = []

    def fail(code: str, message: str) -> None:
        if code not in violation_codes:
            violation_codes.append(code)
        reasons.append(message)

    parity_fields = (
        ("host_arch", "HOST_ARCH_MISMATCH"),
        ("app_abi", "APP_ABI_MISMATCH"),
        ("android_api_level", "ANDROID_API_LEVEL_MISMATCH"),
        ("offline_mode", "OFFLINE_MODE_MISMATCH"),
    )
    for field, mismatch_code in parity_fields:
        av = a[field]
        uv = u[field]
        if av is None or uv is None:
            if require_all_fields:
                fail(
                    "MISSING_REQUIRED_FIELD",
                    f"Missing required environment field '{field}' (side_a={av!r}, side_u={uv!r})",
                )
            elif av != uv:
                fail(
                    mismatch_code,
                    f"Environment mismatch on '{field}': side_a={av!r} vs side_u={uv!r}",
                )
        elif av != uv:
            fail(
                mismatch_code,
                f"Environment mismatch on '{field}': side_a={av!r} vs side_u={uv!r}",
            )

    if a["translated"]:
        fail(
            "BINARY_TRANSLATION_DETECTED",
            f"side_a ran under binary translation: {', '.join(a['translation_reasons'])}",
        )
    if u["translated"]:
        fail(
            "BINARY_TRANSLATION_DETECTED",
            f"side_u ran under binary translation: {', '.join(u['translation_reasons'])}",
        )

    a_gpu = a["gpu_class"]
    u_gpu = u["gpu_class"]
    if (a_gpu == "software" and u_gpu != "software") or (u_gpu == "software" and a_gpu != "software"):
        fail(
            "GPU_SOFTWARE_VS_HARDWARE_MISMATCH",
            f"GPU backend parity violation: side_a={a_gpu} ({a['gpu_detail'] or 'unspecified'}) "
            f"vs side_u={u_gpu} ({u['gpu_detail'] or 'unspecified'})",
        )
    elif a_gpu == "software" and u_gpu == "software":
        warnings.append(
            f"Both sides used CPU software GPU (side_a={a['gpu_detail']}, side_u={u['gpu_detail']})"
        )

    valid = len(reasons) == 0
    verdict = "VALID" if valid else "INVALID_CROSS_ENV"
    return {
        "verdict": verdict,
        "valid": valid,
        "code": "OK" if valid else "INVALID_CROSS_ENV",
        "reasons": reasons,
        "violation_codes": violation_codes,
        "warnings": warnings,
        "side_a": a,
        "side_u": u,
    }


def extract_fairness_sides(report: dict[str, Any]) -> tuple[dict[str, Any], dict[str, Any]]:
    """Extract `(side_a_meta, side_u_meta)` from a standalone fairness JSON or detector report."""
    if not isinstance(report, dict):
        raise ValueError("fairness report JSON must be an object")

    for a_key, u_key in (
        ("side_a", "side_u"),
        ("side_a_meta", "side_u_meta"),
        ("env_a", "env_u"),
        ("environment_a", "environment_u"),
        ("a", "u"),
    ):
        if isinstance(report.get(a_key), dict) and isinstance(report.get(u_key), dict):
            return dict(report[a_key]), dict(report[u_key])

    # Fallback: synthesize metadata from benchmark detector_report.json fields.
    side_a: dict[str, Any] = {}
    side_u: dict[str, Any] = {}
    engine_proof = report.get("engine_proof") if isinstance(report.get("engine_proof"), dict) else {}
    build_a = report.get("build_a") if isinstance(report.get("build_a"), dict) else {}
    build_u = report.get("build_u") if isinstance(report.get("build_u"), dict) else {}
    runtime_a = report.get("runtime_a") if isinstance(report.get("runtime_a"), dict) else {}
    runtime_u = report.get("runtime_u") if isinstance(report.get("runtime_u"), dict) else {}

    for target, src_list in ((side_a, (runtime_a, build_a)), (side_u, (runtime_u, build_u))):
        for src in src_list:
            for key in _FAIRNESS_SIDE_KEYS:
                if key in src and key not in target:
                    target[key] = src[key]

    if "app_abi" not in side_a:
        elf_a = engine_proof.get("side_a_libunbound_elf") or (
            build_a.get("apk_audit", {}).get("libunbound_elf")
            if isinstance(build_a.get("apk_audit"), dict)
            else None
        )
        if elf_a:
            side_a["app_abi"] = elf_a

    if "app_abi" not in side_u:
        elf_u = (
            engine_proof.get("side_u_libunity_elf")
            or engine_proof.get("side_u_libil2cpp_elf")
            or build_u.get("arch")
        )
        if elf_u:
            side_u["app_abi"] = elf_u

    if side_a or side_u:
        return side_a, side_u

    raise ValueError(
        "could not locate side_a/side_u environment metadata in report JSON "
        "(expected keys side_a & side_u, side_a_meta & side_u_meta, env_a & env_u, or detector report sections)"
    )


def check_fairness_report(
    report_path: str | os.PathLike[str],
    *,
    require_all_fields: bool = True,
) -> dict[str, Any]:
    """Load a JSON report file and run `check_head_to_head_fairness`."""
    path = Path(report_path)
    if not path.is_file():
        raise FileNotFoundError(f"Fairness report file not found: {path}")
    data = json.loads(path.read_text(encoding="utf-8"))
    side_a, side_u = extract_fairness_sides(data)
    result = check_head_to_head_fairness(
        side_a,
        side_u,
        require_all_fields=require_all_fields,
    )
    result["report_path"] = str(path)
    return result


# ---------------------------------------------------------------------------
# Human-Readable Formatting & CLI
# ---------------------------------------------------------------------------


def format_apk_report_text(evaluation: dict[str, Any]) -> str:
    insp = evaluation["inspection"]
    lines: list[str] = []
    status = "PASS" if evaluation["passed"] else "FAIL"
    lines.append(
        f"Android APK Budget [{evaluation['profile']}]: {status} — "
        f"{insp['apk_path']} ({insp['total_apk_mb']:.2f} MB / {insp['total_apk_bytes']:,} bytes)"
    )

    if evaluation.get("unity_comparison"):
        uc = evaluation["unity_comparison"]
        lines.append(
            f"  Unity baseline:           {uc['unity_apk_mb']:.2f} MB "
            f"(delta {uc['delta_mb']:+.2f} MB, ratio {uc['ratio']:.2f}x"
            + (f", max {uc['max_ratio']:.2f}x)" if uc.get("max_ratio") is not None else ")")
        )

    bcl = insp["bcl_dlls"]
    ue = insp["unity_engine_dlls"]
    host = insp["android_host_dlls"]
    game = insp["game_dlls"]
    dex = insp["dex"]
    ushader = insp["shaders_ushader"]
    raw_audio = insp["raw_audio_outside_streaming_assets"]
    oversized_pngs = insp["oversized_pngs"]
    sa = insp["streaming_assets"]
    aa = insp["addressables"]

    lines.append(
        f"  .NET BCL DLLs:            {bcl['compressed_mb']:.2f} MB comp / "
        f"{bcl['raw_mb']:.2f} MB raw ({bcl['count']} files)"
    )
    lines.append(
        f"  UnityEngine* DLLs:        {ue['compressed_mb']:.2f} MB comp / "
        f"{ue['raw_mb']:.2f} MB raw ({ue['count']} files)"
    )
    if host["count"]:
        lines.append(
            f"  Unbound AndroidHost DLLs: {host['compressed_mb']:.2f} MB comp / "
            f"{host['raw_mb']:.2f} MB raw ({host['count']} files)"
        )
    if game["count"]:
        lines.append(
            f"  Game managed DLLs:        {game['compressed_mb']:.2f} MB comp / "
            f"{game['raw_mb']:.2f} MB raw ({game['count']} files)"
        )

    for abi, abi_data in insp["native_libs"]["by_abi"].items():
        lu = abi_data["libunbound_so"]
        px = abi_data["libunbound_physx_so"]
        clr = abi_data["coreclr_so"]
        oth = abi_data["other_so"]
        lines.append(
            f"  Native [{abi}]: "
            f"libunbound.so={_mb(lu['compressed_bytes']):.2f} MB comp ({_mb(lu['raw_bytes']):.2f} MB raw), "
            f"physx={_mb(px['compressed_bytes']):.2f} MB comp, "
            f"coreclr={_mb(clr['compressed_bytes']):.2f} MB comp ({clr['count']} .so), "
            f"other={_mb(oth['compressed_bytes']):.2f} MB comp ({oth['count']} .so)"
        )

    lines.append(
        f"  classes*.dex:             {dex['compressed_kb']:.1f} KB comp / "
        f"{dex['raw_mb']:.2f} MB raw ({dex['count']} files)"
    )
    if ushader["count"]:
        storage = "STORED" if ushader["is_stored"] else "DEFLATED"
        lines.append(
            f"  shaders.ushader:          {ushader['compressed_mb']:.2f} MB comp / "
            f"{ushader['raw_mb']:.2f} MB raw ({storage}, ratio {ushader['compression_ratio']:.3f})"
        )
    lines.append(
        f"  Raw .wav/.aif (non-SA):   {raw_audio['count']} files "
        f"({_mb(raw_audio['raw_bytes']):.2f} MB raw)"
    )
    lines.append(
        f"  Oversized .png (non-SA):  {oversized_pngs['count']} files "
        f"(> {_mb(oversized_pngs['threshold_bytes']):.2f} MB raw)"
    )
    lines.append(
        f"  StreamingAssets / AA:     {sa['compressed_mb']:.2f} MB comp ({sa['count']} files) / "
        f"Addressables {aa['compressed_mb']:.2f} MB comp ({aa['bundle_count']} bundles)"
    )

    if evaluation["bloat_buckets"]:
        lines.append("  Flagged bloat buckets:")
        for item in evaluation["bloat_buckets"]:
            lines.append(
                f"    - {item['bucket']}: {item['compressed_mb']:.2f} MB comp "
                f"({item['share_of_apk_pct']:.1f}% of APK) — {item['reason']}"
            )

    if evaluation["warnings"]:
        lines.append("  Warnings:")
        for warn in evaluation["warnings"]:
            lines.append(f"    - [{warn['code']}] {warn['message']}")

    if evaluation["violations"]:
        lines.append("  Violations:")
        for viol in evaluation["violations"]:
            lines.append(f"    - [{viol['code']}] {viol['message']}")

    return "\n".join(lines)


def format_fairness_report_text(result: dict[str, Any]) -> str:
    lines = [f"Head-to-Head Fairness Guard: {result['verdict']}"]
    for label in ("side_a", "side_u"):
        side = result[label]
        lines.append(
            f"  {label}: host_arch={side['host_arch']} app_abi={side['app_abi']} "
            f"api={side['android_api_level']} offline={side['offline_mode']} "
            f"translated={side['translated']} gpu={side['gpu_class']} ({side['gpu_detail'] or 'unspecified'})"
        )
    for warn in result.get("warnings", []):
        lines.append(f"  Warning: {warn}")
    for reason in result.get("reasons", []):
        lines.append(f"  Violation: {reason}")
    return "\n".join(lines)


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Inspect Android APK size/structure budgets and head-to-head fairness parity.",
    )
    parser.add_argument(
        "apk",
        nargs="?",
        help="Path to the Android .apk (or .aab) archive to inspect.",
    )
    parser.add_argument(
        "--profile",
        choices=("minimal", "commercial", "none"),
        default="minimal",
        help="Budget profile to enforce (default: minimal).",
    )
    parser.add_argument(
        "--unity-apk",
        help="Unity reference APK path or byte/size value (e.g. 80397551 or 76.67MB) for commercial profile.",
    )
    parser.add_argument("--max-apk-mb", type=float, help="Override maximum total APK size in MiB.")
    parser.add_argument("--max-bcl-mb", type=float, help="Override maximum compressed .NET BCL size in MiB.")
    parser.add_argument(
        "--max-libunbound-mb",
        type=float,
        help="Override maximum compressed libunbound.so size uniformly across all ABIs in MiB (defaults: 5.5 MiB, 6.0 MiB for x86_64).",
    )
    parser.add_argument("--max-dex-kb", type=float, help="Override maximum compressed classes*.dex size in KiB.")
    parser.add_argument(
        "--max-png-bytes",
        type=int,
        help="Override raw byte threshold for flagging oversized .png entries outside StreamingAssets/.",
    )
    parser.add_argument(
        "--max-png-dim",
        type=int,
        help="Optional maximum PNG width/height pixel dimension outside StreamingAssets/.",
    )
    parser.add_argument(
        "--max-stored-ushader-bytes",
        type=int,
        help="Override maximum allowed ZIP_STORED shaders.ushader size in bytes.",
    )
    parser.add_argument(
        "--max-unity-ratio",
        type=float,
        help="Override maximum Unbound/Unity APK size ratio in commercial profile (default: 1.15).",
    )
    parser.add_argument(
        "--check-fairness",
        metavar="REPORT_JSON",
        help="Validate head-to-head environment parity from a benchmark JSON report.",
    )
    parser.add_argument(
        "--allow-missing-fairness-fields",
        action="store_true",
        help="Do not fail solely for omitted optional metadata keys in --check-fairness.",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Print structured JSON output to stdout instead of human-readable text.",
    )
    parser.add_argument(
        "--json-out",
        metavar="PATH",
        help="Also write structured JSON output to this file path.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if not args.apk and not args.check_fairness:
        parser.error("provide an APK path, --check-fairness <report.json>, or both")

    output: dict[str, Any] = {}
    text_sections: list[str] = []
    ok = True

    try:
        if args.apk:
            default_png_threshold = (
                COMMERCIAL_DEFAULT_OVERSIZED_PNG_BYTES
                if args.profile == "commercial"
                else MINIMAL_DEFAULT_OVERSIZED_PNG_BYTES
            )
            png_threshold = (
                args.max_png_bytes if args.max_png_bytes is not None else default_png_threshold
            )
            inspection = inspect_apk(
                args.apk,
                oversized_png_bytes=png_threshold,
                max_png_dim=args.max_png_dim,
            )
            overrides = {
                "max_apk_bytes": int(round(args.max_apk_mb * MIB)) if args.max_apk_mb is not None else None,
                "max_bcl_compressed_bytes": (
                    int(round(args.max_bcl_mb * MIB)) if args.max_bcl_mb is not None else None
                ),
                "max_libunbound_compressed_bytes": (
                    int(round(args.max_libunbound_mb * MIB))
                    if args.max_libunbound_mb is not None
                    else None
                ),
                "max_dex_compressed_bytes": (
                    int(round(args.max_dex_kb * KIB)) if args.max_dex_kb is not None else None
                ),
                "max_stored_ushader_bytes": args.max_stored_ushader_bytes,
                "max_unity_ratio": args.max_unity_ratio,
            }
            evaluation = evaluate_apk_budget(
                inspection,
                profile=args.profile,
                unity_apk=args.unity_apk,
                overrides=overrides,
            )
            output["apk_budget"] = evaluation
            text_sections.append(format_apk_report_text(evaluation))
            if not evaluation["passed"]:
                ok = False

        if args.check_fairness:
            fairness = check_fairness_report(
                args.check_fairness,
                require_all_fields=not args.allow_missing_fairness_fields,
            )
            output["fairness"] = fairness
            text_sections.append(format_fairness_report_text(fairness))
            if not fairness["valid"]:
                ok = False
    except (FileNotFoundError, ValueError, zipfile.BadZipFile, json.JSONDecodeError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    payload: dict[str, Any]
    if len(output) == 1:
        payload = next(iter(output.values()))
    else:
        payload = {"passed": ok, **output}

    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        print("\n\n".join(text_sections))

    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
