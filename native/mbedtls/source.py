#!/usr/bin/env python3
"""Fetch and prepare the pinned Mbed TLS release for the Unity TLS binding (native/unbound_tls.c).

The Unity TLS binding (Unity.TLS.LowLevel.Binding, which Unity Transport drives) is a layer over
Mbed TLS 3: its handshake states are Mbed TLS 3's (`UNITYTLS_SSL_HANDSHAKE_OVER` is 27, after the
TLS 1.3 states) and its transport callbacks return Mbed TLS's own codes (`-0x6900` would block).
Only the library sources, headers and licence are kept, with Mbed TLS threading enabled
(`MBEDTLS_THREADING_C` + `MBEDTLS_THREADING_PTHREAD` on POSIX, `MBEDTLS_THREADING_ALT` on Windows)
so concurrent TLS handshakes sharing PSA Crypto and system roots are thread-safe.
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import pinned_source  # noqa: E402

VERSION = '3.6.7'
# The release archive's SHA-256, as the release's mbedtls-3.6.7-sha256sum.txt lists it.
SHA256 = 'a7e8bcbec0e6f761b4af24f25677626b35f762f68eef79c08677a363212d11f6'
URL = f'https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-{VERSION}/mbedtls-{VERSION}.tar.bz2'

_THREADING_ALT_HEADER = """\
#ifndef UNBOUND_MBEDTLS_THREADING_ALT_H
#define UNBOUND_MBEDTLS_THREADING_ALT_H

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

typedef struct mbedtls_threading_mutex_t {
    CRITICAL_SECTION cs;
    int is_valid;
} mbedtls_threading_mutex_t;
#endif

#endif
"""

_THREADING_CONFIG_BLOCK = """\
#define MBEDTLS_THREADING_C
#if defined(_WIN32)
#define MBEDTLS_THREADING_ALT
#else
#define MBEDTLS_THREADING_PTHREAD
#endif"""


def _enable_threading(root: Path) -> None:
    config_path = root / 'include' / 'mbedtls' / 'mbedtls_config.h'
    config = config_path.read_text(encoding='utf-8')
    marker = '//#define MBEDTLS_THREADING_C'
    if config.count(marker) != 1:
        raise RuntimeError(f'expected exactly one {marker!r} in {config_path}')
    config_path.write_text(config.replace(marker, _THREADING_CONFIG_BLOCK, 1), encoding='utf-8')
    (root / 'include' / 'threading_alt.h').write_text(_THREADING_ALT_HEADER, encoding='utf-8')


def prepare():
    return pinned_source.prepare(
        name='mbedtls', label=VERSION, url=URL, sha256=SHA256,
        archive_name=f'mbedtls-{VERSION}.tar.bz2', archive_variable='UNBOUND_MBEDTLS_ARCHIVE',
        limit=64 * 1024 * 1024, top=f'mbedtls-{VERSION}',
        select=lambda relative: relative.parts[0] in ('library', 'include') or relative.as_posix() == 'LICENSE',
        adjust=_enable_threading, inputs=[__file__])


if __name__ == '__main__':
    try:
        print(prepare())
    except Exception as error:
        sys.exit(f'Mbed TLS dependency: {error}')
