"""Record a Unity Editor run in a fresh private copy of this project."""
import os
from pathlib import Path
import subprocess
import sys

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parents[1]))
from probe_paths import project_copy, validation_cache

version, run = sys.argv[1:]
dest = validation_cache() / 'assetasync' / version / run
project = project_copy(here, dest / 'project', fresh=True, package_cache=False)
out = dest / 'events.txt'
out.unlink(missing_ok=True)
editor = Path.home() / 'Unity/Hub/Editor' / version / 'Editor/Unity'
bundle = here.parent / 'assetbundles/Reference/bundles/lz4/things'
subprocess.run([editor, '-batchmode', '-nographics', '-projectPath', project,
                '-executeMethod', 'RunAsyncProbe.Record', '-logFile', dest / 'editor.log'],
               env=dict(os.environ, ASYNC_OUTPUT=str(out), ASYNC_BUNDLE=str(bundle)),
               timeout=150, check=True)
print(out.read_text())
reference = here / 'Reference' / f'unity-{version}.txt'
if reference.exists():
    import difflib
    delta = list(difflib.unified_diff(reference.read_text().splitlines(True),
                                      out.read_text().splitlines(True), str(reference), str(out)))
    if delta:
        sys.exit(''.join(delta))
