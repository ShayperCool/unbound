#!/usr/bin/env python3
"""Measure native audio DSP effects in AudioMixer, setposition/getfloatbuffer callbacks, and non-stereo spatializers."""
import argparse
import os
from pathlib import Path
import platform
import shlex
import shutil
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


def plugin_meta(guid: str, preloaded: bool) -> str:
    text = (PROBE / 'Plugins/plugin.meta.template').read_text()
    text = text.replace('@GUID@', guid).replace('@PRELOADED@', '1' if preloaded else '0')
    if MACOS:
        return text.replace('CPU: x86_64', 'CPU: ARM64').replace('OS: Linux', 'OS: OSX')
    return text


def build_plugins(project: Path):
    plugins = project / 'Assets/Plugins' / ('macOS' if MACOS else 'x86_64')
    plugins.mkdir(parents=True, exist_ok=True)
    cc = shlex.split(os.environ.get('CC') or 'cc')
    src = PROBE / 'Plugins/native_dsp_probe.c'
    ext = lib_ext()
    base_name = 'libAudioPluginNativeDspProbe'
    out_lib = plugins / (base_name + ext)
    cmd = [
        str(HEAVY), '--kind', 'build', *cc,
        '-shared', '-fPIC', '-O2', '-fvisibility=hidden',
        '-o', str(out_lib), str(src), '-lm', '-lpthread',
    ]
    subprocess.run(cmd, check=True)
    (plugins / (base_name + ext + '.meta')).write_text(
        plugin_meta('b8410300000000000000000000000001', preloaded=True))


def start_surround_server(root: Path):
    """Private 8-channel PulseAudio null sink so the Editor reports 7.1 driverCapabilities."""
    binary = shutil.which('pulseaudio')
    if not binary:
        raise SystemExit('audionativedsp record needs pulseaudio for a private 7.1 sink')
    root.mkdir(parents=True, exist_ok=True)
    socket = root / 'native'
    (root / 'server.pa').write_text(
        f'load-module module-native-protocol-unix socket={socket} auth-anonymous=1\n'
        'load-module module-null-sink sink_name=surround rate=48000 channels=8 '
        'channel_map=front-left,front-right,front-center,lfe,rear-left,rear-right,side-left,side-right\n'
        'set-default-sink surround\n'
    )
    env = dict(os.environ, PULSE_RUNTIME_PATH=str(root), PULSE_STATE_PATH=str(root),
               DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(root / 'no-session-bus'))
    server = subprocess.Popen(
        [binary, '-n', '-F', str(root / 'server.pa'), '--daemonize=no', '--exit-idle-time=-1',
         '--use-pid-file=no', '--system=false'],
        env=env,
        stdout=(root / 'server.log').open('wb'),
        stderr=subprocess.STDOUT,
    )
    for _ in range(100):
        if socket.exists():
            break
        if server.poll() is not None:
            raise SystemExit(f'private PulseAudio server failed; see {root / "server.log"}')
        time.sleep(0.1)
    else:
        server.kill()
        raise SystemExit('private PulseAudio server did not start')
    return server, 'unix:' + str(socket)


def stop_surround_server(server, address: str):
    try:
        modules = subprocess.check_output(['pactl', '--server', address, 'list', 'short', 'modules'], text=True)
        for row in modules.splitlines():
            fields = row.split('\t')
            if len(fields) > 1 and fields[1] == 'module-null-sink':
                subprocess.run(['pactl', '--server', address, 'unload-module', str(int(fields[0]))], check=False)
    except Exception:
        pass
    finally:
        server.terminate()
        server.wait()


def build_and_import(project: Path):
    build_plugins(project)
    sys.path.insert(0, str(PROBE.parents[1]))
    import editor_runner  # noqa: E402
    out = project.parent / 'import'
    out.mkdir(parents=True, exist_ok=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out, ['-quit'], batch=True, graphics=True,
                                  timeout=600, label=f'{PROBE.name}-import')
    print(editor_runner.summary(editor_runner.run(job)))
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
        pulse_dir = value_probe.run_root(PROBE, label + '-pulse')
        server, address = start_surround_server(pulse_dir)
        try:
            return value_probe.record(
                PROBE, 'ProbeRunner.Record', 'AUDIO_NATIVE_DSP_OUT', label,
                batch=True, timeout=300, base=base, configure=build_and_import,
                editor_env=lambda _out: {'PULSE_SERVER': address},
            )
        finally:
            stop_surround_server(server, address)
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(
        PROBE, 'AUDIO_NATIVE_DSP_OUT', label,
        tolerance=0.002,
        engine_args=['--frames', '5000', '--size', '320x180'],
        base=base,
        configure=build_plugins,
        engine_env=lambda _out: {'UNBOUND_AUDIO_DEVICE_CHANNELS': '8'},
    )


if __name__ == '__main__':
    sys.exit(main())
