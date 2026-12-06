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


INFO_PLIST = '''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
\t<key>CFBundleExecutable</key>
\t<string>{executable}</string>
\t<key>CFBundleIdentifier</key>
\t<string>com.unbound.probe.{bundle}</string>
\t<key>CFBundlePackageType</key>
\t<string>BNDL</string>
</dict>
</plist>
'''


# The probe's native libraries: file name (without extension), the single extra spatializer
# it defines (None: the main probe plugin, see Plugins/audio_probe_plugin.c), whether its
# importer loads it on startup (`isPreloaded`), its .meta GUID, and its macOS packaging
# ('dylib', 'flat_bundle', or ('dir_bundle', CFBundleExecutable)). The extra ones tell apart
# the documented "audioplugin" file name prefix (case-insensitive), the `lib` prefix,
# "Load on startup", and macOS .dylib / directory .bundle / flat .bundle packaging.
LIBRARIES = (
    ('libAudioPluginSpatializerProbe', None, True, 'a8410300000000000000000000000001', 'dylib'),
    ('libNonAudioPrefixProbe', 'NonPrefixSpatializer', False, 'a8410300000000000000000000000002', 'dylib'),
    ('libPreloadOnlyProbe', 'PreloadOnlySpatializer', True, 'a8410300000000000000000000000003', ('dir_bundle', 'PreloadOnlyExec')),
    ('libAudioPluginLazyProbe', 'LibPrefixSpatializer', False, 'a8410300000000000000000000000004', 'flat_bundle'),
    ('AudioPluginBareProbe', 'BarePrefixSpatializer', False, 'a8410300000000000000000000000005', ('dir_bundle', 'AudioPluginBareProbe')),
    ('libaudiopluginLowerProbe', 'LowerPrefixSpatializer', False, 'a8410300000000000000000000000006', 'dylib'),
)


def plugin_meta(guid: str, preloaded: bool, folder: bool = False) -> str:
    text = (PROBE / 'Plugins/plugin.meta.template').read_text()
    text = text.replace('@GUID@', guid).replace('@PRELOADED@', '1' if preloaded else '0')
    if folder:
        text = text.replace('PluginImporter:\n', 'folderAsset: yes\nPluginImporter:\n', 1)
    if MACOS:
        return text.replace('CPU: x86_64', 'CPU: ARM64').replace('OS: Linux', 'OS: OSX')
    return text


def build_plugins(project: Path):
    plugins = project / 'Assets/Plugins' / ('macOS' if MACOS else 'x86_64')
    plugins.mkdir(parents=True, exist_ok=True)
    cc = shlex.split(os.environ.get('CC') or 'cc')
    launcher = [str(HEAVY), '--kind', 'build'] if HEAVY.is_file() else []
    src = PROBE / 'Plugins/audio_probe_plugin.c'
    for base_name, extra_name, preloaded, guid, mac_pkg in LIBRARIES:
        extra = [f'-DEXTRA_SPATIALIZER_NAME="{extra_name}"'] if extra_name else []
        if MACOS and isinstance(mac_pkg, tuple) and mac_pkg[0] == 'dir_bundle':
            exe = mac_pkg[1]
            bundle = plugins / f'{base_name}.bundle'
            contents = bundle / 'Contents'
            (contents / 'MacOS').mkdir(parents=True, exist_ok=True)
            (contents / 'Info.plist').write_text(INFO_PLIST.format(executable=exe, bundle=base_name))
            out_bin = contents / 'MacOS' / exe
            cmd = [
                *launcher, *cc, '-bundle', '-arch', 'arm64', '-O2', '-fvisibility=hidden',
                *extra, '-o', str(out_bin), str(src), '-lm', '-lpthread',
            ]
            subprocess.run(cmd, check=True)
            (plugins / f'{base_name}.bundle.meta').write_text(plugin_meta(guid, preloaded, folder=True))
        elif MACOS and mac_pkg == 'flat_bundle':
            out_lib = plugins / f'{base_name}.bundle'
            cmd = [
                *launcher, *cc, '-bundle', '-arch', 'arm64', '-O2', '-fvisibility=hidden',
                *extra, '-o', str(out_lib), str(src), '-lm', '-lpthread',
            ]
            subprocess.run(cmd, check=True)
            (plugins / f'{base_name}.bundle.meta').write_text(plugin_meta(guid, preloaded))
        else:
            ext = lib_ext()
            out_lib = plugins / (base_name + ext)
            arch_flags = ['-arch', 'arm64'] if MACOS else []
            cmd = [
                *launcher, *cc,
                '-shared', '-fPIC', *arch_flags, '-O2', '-fvisibility=hidden',
                *extra, '-o', str(out_lib), str(src), '-lm', '-lpthread',
            ]
            subprocess.run(cmd, check=True)
            (plugins / (base_name + ext + '.meta')).write_text(plugin_meta(guid, preloaded))


def build_and_import(project: Path):
    """The plugins, then one Editor session that imports the project and quits: the recorded
    session opens an already imported project, as a real one is (plugin discovery at startup
    depends on the plugins' importers)."""
    build_plugins(project)
    sys.path.insert(0, str(PROBE.parents[1]))
    import editor_runner  # noqa: E402
    out = project.parent / 'import'
    out.mkdir(parents=True, exist_ok=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out, ['-quit'], batch=True, graphics=True,
                                  timeout=600, label=f'{PROBE.name}-import')
    print(editor_runner.summary(editor_runner.run(job)))
    # The import session needs only to finish its import: a crash after the batch-mode quit
    # (exit 139 in the driver's exit handler) leaves the imported project intact.
    log = (out / 'editor.log').read_text(errors='replace') if (out / 'editor.log').exists() else ''
    if 'Batchmode quit successfully invoked' not in log:
        raise SystemExit(f'{out}: the import session did not finish ({editor_runner.result_problem(out, gpu=True)})')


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
            batch=True, timeout=240, base=base, macos_batch=True, configure=build_and_import,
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
