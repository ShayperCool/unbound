"""Record a Unity Editor trace or check Unbound against it in a fresh private project."""
import argparse
import difflib
import os
from pathlib import Path
import subprocess
import sys

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parents[1]))
from probe_paths import editor_path, private_label, project_copy, validation_cache

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('version')
parser.add_argument('run', nargs='?', help='label for an independent Editor capture')
parser.add_argument('--check', action='store_true', help='run the supplied engine and compare all events')
args = parser.parse_args()
if args.check == bool(args.run):
    parser.error('specify an Editor capture label or --check')
version = args.version
os.environ['UNBOUND_PROBE_UNITY_VERSION'] = version
reference = here / 'Reference' / f'unity-{version}.txt'
dest = validation_cache() / 'assetasync' / version / (args.run or private_label('engine'))
project = project_copy(here, dest / 'project', fresh=True, package_cache=False)
out = dest / 'events.txt'
out.unlink(missing_ok=True)
bundle = here.parent / 'assetbundles/Reference/bundles/lz4/things'
env = dict(os.environ, ASYNC_OUTPUT=str(out), ASYNC_BUNDLE=str(bundle))

if args.check:
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND')
    if not cli:
        parser.error('set UNBOUND_CLI to the engine under test')
    if not reference.is_file():
        parser.error(f'missing Editor reference {reference}')
    log = dest / 'engine.log'
    with log.open('w') as stream:
        result = subprocess.run([Path.home() / '.cache/compat/with-heavy-job', '--kind', 'engine-cpu',
                                 'timeout', '180', cli, 'test', '-p', project, '--platform', 'EditMode'],
                                env=dict(env, ASYNC_AUTOSTART='1'), stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode or not out.is_file():
        sys.exit(f'assetasync: engine exit {result.returncode}, see {log} and {out}')
else:
    subprocess.run([editor_path(), '-batchmode', '-nographics', '-projectPath', project,
                    '-executeMethod', 'RunAsyncProbe.Record', '-logFile', dest / 'editor.log'],
                   env=env, timeout=150, check=True)
    print(out.read_text())

if reference.exists():
    expected = reference.read_text().splitlines(True)
    actual = out.read_text().splitlines(True)
    if not expected:
        sys.exit(f'empty Editor reference {reference}')
    if actual != expected:
        sys.exit(''.join(difflib.unified_diff(expected, actual, str(reference), str(out))))
    print(f'assetasync: {len(actual)}/{len(expected)} events match')
