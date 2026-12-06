#!/usr/bin/env python3
"""macOS SystemInfo machine identity, hardware, Metal GPU and battery parity probe; see README.md.

    run.py native --label L     two macOS Editor captures (batchmode, Metal), L-1 and L-2
    run.py publish L-1 L-2      two identical captures -> Reference/unity-<release>/macos.jsonl
    run.py check                an Unbound capture compared with the reference (the land gate)

Personal machine identifiers (deviceName and deviceUniqueIdentifier) are verified in-process and
against external macOS utilities during `check`, and are never published into Reference/.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(REPO/'tests'))
from probe_paths import reference_root, validation_cache  # noqa: E402
import macos_editor  # noqa: E402

OUT = 'values.jsonl'
WORK = validation_cache()/'runs'/PROBE.name
HEAVY = Path.home()/'.cache/compat/with-heavy-job'

HARDWARE_OS_KEYS = (
    'os.version',
    'os.model',
    'os.cpuBrand',
    'os.ncpu',
    'os.memMiB',
    'os.tbfreq',
    'os.metal.name',
    'os.metal.workingSetMiB',
    'os.metal.maxBufferLength',
)
HARDWARE_UNITY_KEYS = (
    'unity.operatingSystem',
    'unity.processorType',
    'unity.processorModel',
    'unity.processorManufacturer',
    'unity.processorCount',
    'unity.processorFrequency',
    'unity.systemMemorySize',
    'unity.deviceModel',
    'unity.graphicsDeviceName',
    'unity.graphicsMemorySize',
    'unity.maxGraphicsBufferSize',
)
BATTERY_OS_KEYS = (
    'os.battery.present',
    'os.battery.powerSourceState',
    'os.battery.isCharged',
    'os.battery.isCharging',
    'os.battery.capacity',
)
BATTERY_UNITY_KEYS = (
    'unity.batteryLevel',
    'unity.batteryStatus',
)


def reference():
    return reference_root(PROBE)/'macos.jsonl'


def copy_project(target):
    if target.exists():
        raise SystemExit(f'refusing to overwrite {target}')
    for part in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(PROBE/part, target/part)


def rows(path):
    return {r['k']: r['v'] for r in (json.loads(line) for line in Path(path).read_text().splitlines() if line.strip())}


def external_computer_name():
    return subprocess.check_output(['/usr/sbin/scutil', '--get', 'ComputerName'], text=True).rstrip('\r\n')


def external_platform_uuid():
    out = subprocess.check_output(['/usr/sbin/ioreg', '-rd1', '-c', 'IOPlatformExpertDevice'], text=True)
    m = re.search(r'"IOPlatformUUID"\s*=\s*"([^"]+)"', out)
    if not m:
        raise RuntimeError('IOPlatformUUID not found in ioreg output')
    return m.group(1)


def native(label):
    ok = True
    for repeat in (f'{label}-1', f'{label}-2'):
        out = WORK/repeat
        copy_project(out/'project')
        code = macos_editor.capture(out/'project', out, ['-executeMethod', 'ProbeRunner.Record'],
                                    {'MAC_SYSINFO_OUT': str(out)}, windowed=False)
        print(repeat, 'exit', code)
        ok = ok and code == 0 and (out/OUT).is_file()
    return 0 if ok else 1


def publish(labels):
    dirs = [WORK/label for label in labels]
    # Privacy guard: verify raw computer name and hardware UUID never appear in values.jsonl.
    for d in dirs:
        raw_path = d/'raw.json'
        if raw_path.is_file():
            raw = json.loads(raw_path.read_text())
            text = (d/OUT).read_text()
            for field in ('deviceName', 'deviceUniqueIdentifier'):
                val = raw.get(field) or ''
                if val and val in text:
                    raise SystemExit(f'{d.name}/{OUT} contains raw {field}; refusing to publish')
    return macos_editor.publish(dirs, reference(), OUT)


def engine(label):
    out = WORK/f'{label}-{time.time_ns()}'
    copy_project(out/'project')
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    launcher = [str(HEAVY), '--kind', 'engine-gpu'] if HEAVY.is_file() else []
    command = [*launcher, 'timeout', '600', cli, 'run', '-p', str(out/'project'), '--no-watch', '--headless', '5']
    with (out/'engine.log').open('w') as log:
        code = subprocess.run(command, env=dict(os.environ, MAC_SYSINFO_OUT=str(out)), stdout=log,
                              stderr=subprocess.STDOUT).returncode
    got = rows(out/OUT) if (out/OUT).is_file() else {}
    if code or 'fatal' in got or got.get('complete') is not True:
        print(f'macsysinfo: engine exit {code}, {got.get("fatal", "incomplete capture")}; see {out}')
        return None, out
    return got, out


def check():
    got, out = engine('check')
    if got is None:
        return 1
    want = rows(reference())
    failures = 0

    missing_os = sorted(k for k in want if k.startswith('os.') and k not in got)
    if missing_os:
        print(f'macsysinfo: the capture lacks {", ".join(missing_os)}')
        return 1

    # Always compare every machine-independent unity.* contract and match key.
    hardware_same = all(want.get(k) == got.get(k) for k in HARDWARE_OS_KEYS)
    battery_same = all(want.get(k) == got.get(k) for k in BATTERY_OS_KEYS)

    compared = 0
    for key in sorted(set(want) | set(got)):
        if key.startswith('os.'):
            continue
        if key in HARDWARE_UNITY_KEYS and not hardware_same:
            continue
        if key in BATTERY_UNITY_KEYS and not battery_same:
            continue
        compared += 1
        if want.get(key) != got.get(key):
            print(f'differs {key}: unity {json.dumps(want.get(key))} unbound {json.dumps(got.get(key))}')
            failures += 1

    # Cross-check private raw.json against external macOS tools (never printed or committed).
    raw_path = out/'raw.json'
    if not raw_path.is_file():
        print('macsysinfo: missing private raw.json')
        failures += 1
    else:
        raw = json.loads(raw_path.read_text())
        compared += 2
        if raw.get('deviceName') != external_computer_name():
            print('differs raw.deviceName: does not match scutil --get ComputerName')
            failures += 1
        if raw.get('deviceUniqueIdentifier') != external_platform_uuid():
            print('differs raw.deviceUniqueIdentifier: does not match ioreg IOPlatformUUID')
            failures += 1

    scope = []
    if not hardware_same:
        scope.append('host hardware differs from reference')
    if not battery_same:
        scope.append('battery state differs from reference')
    note = f' ({"; ".join(scope)})' if scope else ''
    print(f'macsysinfo: {compared - failures}/{compared} checks match, {failures} failures{note}')
    return 1 if failures else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['native', 'publish', 'check'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    args = parser.parse_args()
    if args.mode == 'check' and sys.platform != 'darwin':
        print('macsysinfo: macOS SystemInfo queries; not applicable on this OS (0 failures)')
        return 0
    if sys.platform != 'darwin':
        raise SystemExit('macsysinfo: the captures need the macOS Editor')
    if args.mode == 'native':
        if not args.label:
            parser.error('native needs --label')
        return native(args.label)
    if args.mode == 'publish':
        if len(args.labels) != 2:
            parser.error('publish takes two capture labels')
        return publish(args.labels)
    return check()


if __name__ == '__main__':
    sys.exit(main())
