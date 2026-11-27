#!/usr/bin/env python3
"""Measure native audio spatializer and ambisonic decoder plugins (AudioPluginInterface.h)."""
import argparse
import os
from pathlib import Path
import platform
import shlex
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Editor', 'Assets/Scenes', 'Packages', 'ProjectSettings')
HEAVY = Path.home() / '.cache/compat/with-heavy-job'
MACOS = sys.platform == 'darwin' and platform.machine() == 'arm64'


def lib_ext():
    return '.dylib' if MACOS else '.so'


def plugin_meta(meta_name: str) -> str:
    text = (PROBE / 'Plugins' / meta_name).read_text()
    if MACOS:
        return text.replace('CPU: x86_64', 'CPU: ARM64').replace('OS: Linux', 'OS: OSX')
    return text


def build_plugins(project: Path):
    plugins = project / 'Assets/Plugins' / ('macOS' if MACOS else 'x86_64')
    plugins.mkdir(parents=True, exist_ok=True)
    cc = shlex.split(os.environ.get('CC') or 'cc')
    src = PROBE / 'Plugins/audio_probe_plugin.c'
    ext = lib_ext()
    for base_name, extra in (
        ('libAudioPluginSpatializerProbe', []),
        ('libNonAudioPrefixProbe', ['-DNON_AUDIO_PREFIX']),
    ):
        out_lib = plugins / (base_name + ext)
        cmd = [
            str(HEAVY), '--kind', 'build', *cc,
            '-shared', '-fPIC', '-O2', '-fvisibility=hidden',
            *extra, '-o', str(out_lib), str(src), '-lm', '-lpthread',
        ]
        subprocess.run(cmd, check=True)
        (plugins / (base_name + ext + '.meta')).write_text(plugin_meta(base_name + '.so.meta'))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=None)
    args = parser.parse_args()
    label = args.label or time.strftime('check-%Y%m%d-%H%M%S-') + str(os.getpid())
    base = (PROBE.parent / 'video', BASE)
    if args.mode == 'record':
        return value_probe.record(
            PROBE, 'ProbeRunner.Record', 'AUDIO_SPATIALIZER_OUT', label,
            batch=True, timeout=240, base=base, configure=build_plugins,
        )
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(
        PROBE, 'AUDIO_SPATIALIZER_OUT', label,
        tolerance=0.002,
        engine_args=['--frames', '5000', '--size', '320x180'],
        base=base,
        configure=build_plugins,
    )


if __name__ == '__main__':
    sys.exit(main())
