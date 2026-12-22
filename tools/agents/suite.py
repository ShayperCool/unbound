#!/usr/bin/env python3
"""Run every Unity-reference probe on one engine build and compare it with its own comparator.

    python3 tools/agents/suite.py [--cli PATH] [--label L] [--only P,...] [--jobs N]
                                  [--against DIR|none] [--update-baseline]
    python3 tools/agents/suite.py --promote LABEL      make an earlier run the baseline

Every directory tests/projects/<probe> with a Reference/ is a probe. Most have a recipe below,
taken from its README, its run.py modes (unbound/engine, then its comparator or verifier) and the
old regress script. A probe without one runs what it declares in tests/projects/<probe>/gate.json:

    {"commands": ["python3 tests/projects/<probe>/run.py check"], "summary": "\\\\d+/\\\\d+ records match.*"}

commands are the shell commands it gives `land.py --probe`, run in order from the repository root
with $UNBOUND, $UNBOUND_CLI, $UNBOUND_MANAGED_DIR and $UNBOUND_PROBE_UNITY_VERSION (the release;
a command names no other) set for it to use; each must exit 0 and admits its own heavy jobs.
summary (optional) is a regex: the step's summary is every match in its output, else its last
line. Optional engine_paths lists repository-relative files, directories or globs whose edits
select this probe in land.py; they must name the parts of other probes the probe's scripts use
(tools/agents/gate_paths.py adds them; land.py refuses a probe changed without them). fast_commands lists static/short checks to run on every code landing,
without Editor captures or long engine runs. exclusive (optional boolean) runs the probe alone
between concurrent groups, and makes a landing command selecting it a barrier. Metadata-only declarations may accompany a recipe
already defined in this file. Automatic checks share land.py's printed time budget; explicit
--probe commands retain their existing behavior. A probe that declares
nothing, or declares it wrongly, is listed as "no recipe" with the reason; none is skipped
silently. Comparators, references and tolerances are used as they are.

A decided rise of a failing probe's counted failures is declared in
tests/projects/<probe>/gate-accepted.json:

    [{"against": "<baseline label>", "baseline": 599, "accepted": 601, "reason": "..."}]

Against the baseline run with that label, a count of the probe's summary that was exactly 599 may
be up to 601 without being worse; the comparison lists it as `accepted` with the reason. Every
other count must not rise. Against any other baseline the entry does nothing and is listed as
`stale`, to be withdrawn. A new entry needs an Oracle-Change trailer (tools/agents/oracle_guard.py);
a file that is not such a list fails the comparison.

The engine is --cli, else $UNBOUND, else this checkout's release build (the target that
`tools/build.py --print-env` selects). Its managed directory is $UNBOUND_MANAGED_DIR, else the
`managed/` next to or above the executable. Engine runs go through ~/.cache/compat/with-heavy-job;
drivers that already use the launcher are not wrapped again. Probes run in parallel (--jobs,
default: the pool's engine slots + 2); the launcher's pools bound the machine.

No step may start the Unity Editor: a suite run compares the engine with the committed Reference/
and never records one. Every step gets UNBOUND_SUITE_NO_EDITOR=1, which tests/editor_runner.py
honours by refusing, and a shared Linux watcher (over /proc) stops any step whose processes start an
Editor or queue an Editor job at the launcher; that probe fails with "step N (kind) launched the
Unity Editor: ...". Guarded execution fails explicitly on platforms without Linux /proc and
pidfd support, before starting a probe.

Engine/driver failures retain the legacy summary, checks, failures and failed_step fields through
the first failed engine/driver step. Later steps still run and have explicit status, summary and
failure counts in steps; continuation_summary lists their comparator output. Later results are
compared only when the baseline recorded them too. An Editor launch stops the whole probe.
Each probe uses its ProjectSettings/ProjectVersion.txt release, else the probe default; --release
or $UNBOUND_PROBE_UNITY_VERSION overrides this. The selected release is stored in every result.

Statuses:
  pass       every step exited 0 and the comparator accepted the capture
  fail       a step failed (the line names it) or the comparator rejected the capture
  report     the comparator printed a measurement but has no verdict (some image comparators)
  no recipe  not run; the reason is listed

No run may write into the checkout. Unbound, like the Editor, writes a project's files (.meta
files, settings, the package lock), so engine steps run on private copies of their projects
(stage_project) and drivers make their own (tests/probe_paths.py project_copy). A probe whose
tests/projects/<probe> changed during its run fails with "wrote into the checkout: ..."; when
anything under tests/projects changed, the run lists every file (`checkout_writes` in the summary)
and exits 1.

Run output goes to $XDG_CACHE_HOME/unbound/validation/suite/<label>/<probe>/ (one log per step).
The summary goes to $XDG_CACHE_HOME/unbound/agents/suite/<label>/summary.json. --against compares
with an earlier summary (default: agents/baseline/ when it exists) and lists every probe whose
status or summary changed. --update-baseline copies this run's summary to agents/baseline/;
--promote LABEL does that for an earlier run without running anything.

Image comparators print measurements, not verdicts, except where a recipe gates them
(particles/compare_images.py and urp/compare.py --gate: exact images apart from a probe's listed
residuals, tests/projects/urp/image_gate.py; used by assetbundles, baked, blendshapes, grass,
lighting, particles, shadergraph, terrain, urp, urp2d and video). Probes whose strict value
comparison keeps recorded residuals pass their comparator the probe's residual list
(tests/residuals.py: each listed key with its bounds and reason; any other difference fails):
cameramsaa, flares, indirectspec, lightprobes, lines and terrain. Each run records them (`images` in the
summary: every printed image mean, worst channel difference and count of pixels over 8, by
comparator step and image). A step is identified by its command (step_id: the script and its
arguments, a gate.json command unwrapped, run folders and the label written as placeholders),
never by its position, so a recipe that gains or loses a step compares every other step with
itself; a step whose command changed is compared with the one baseline step of the same script
and first argument. A probe with any status
regresses when one of them gets worse against the baseline: a higher mean as printed (two
decimals), more pixels over the comparator's own bound of 8, or a measurement its step ran but no
longer printed. There is no other tolerance. A baseline step that did not run again and a step
measured for the first time are listed as `unmatched`, not judged, as are pairs under a changed
command (those are judged). Summaries written before
images were recorded give the measurements their stored summary still shows.

Exit codes: 0 when no probe has a new failure against the baseline, no failing probe got worse
(fewer passing or more failing checks or counted failures, or an earlier failing step) and no image
measurement got worse, or, without a baseline, when none failed; 1 otherwise; 2 for usage errors.
"""
import argparse
import concurrent.futures
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import signal
import subprocess
import sys
import threading
import time

REPO = Path(__file__).resolve().parents[2]
PROJECTS = REPO/'tests/projects'
CACHE = Path(os.environ.get('XDG_CACHE_HOME') or Path.home()/'.cache')/'unbound'
AGENTS = CACHE/'agents'
LAUNCHER = Path.home()/'.cache/compat/with-heavy-job'
LIMITS = Path.home()/'.cache/compat/job-limits.json'
ENGINE_TIMEOUT = 1200
DRIVER_TIMEOUT = 5400
TOOL_TIMEOUT = 1800
# macOS arm64, where the Editor and the engine draw with Metal: comparators read a probe's Metal
# reference where it has one (metal_reference).
MACOS_ARM64 = sys.platform == 'darwin' and platform.machine() == 'arm64'
from probe_runtime import (NO_EDITOR, EDITOR_EXIT, EDITOR_MARK, EDITOR_WATCH, Tree,
                           stop_tree, require_process_watch, default_release, probe_release,
                           python_with_pil, probe_path, checkout_state, checkout_writes)
sys.path.insert(0, str(REPO/'tests'))
from probe_paths import metal_counterpart, project_copy, refresh_display_env  # noqa: E402
from runtime_snapshot import (snapshot_runtime, managed_for as snapshot_managed_for,
                              retain, release_reference, cleanup, task_owner, atomic_json)


class Step:
    """One command of a recipe.

    kind: 'engine' wraps argv in the launcher with a timeout; 'driver' runs a script that admits
    its own heavy jobs; 'compare' runs a comparator, whose output gives the probe's summary;
    'identical' compares two files byte for byte (args: reference, capture), after replacing each
    (old, new) pair of `replace` in the capture.
    verdict (compare steps): 'exit' uses the exit code; 'summary' derives pass/fail from the
    comparator's own counts (for comparators that always exit 0); 'differences' requires every
    printed `'differences': N` to be 0; 'none' records a measurement. With any verdict, output
    naming a MISSING capture fails the step.
    args_from: a command whose output (split on whitespace) is appended to argv.
    literal: argv is used as it is, without {placeholder} substitution (declared shell commands).
    summary (compare steps): a regex; the summary is every match in the output, else its last line.
    """

    def __init__(self, kind, argv, env=None, verdict='exit', ok=(0,), args_from=None, launcher_kind=None,
                 timeout=None, replace=(), literal=False, summary=None):
        self.replace, self.literal, self.summary = list(replace), literal, summary
        self.kind, self.argv, self.env, self.verdict = kind, list(argv), dict(env or {}), verdict
        self.ok, self.args_from, self.launcher_kind = tuple(ok), args_from, launcher_kind
        self.timeout = timeout or {'engine': ENGINE_TIMEOUT, 'driver': DRIVER_TIMEOUT}.get(kind, TOOL_TIMEOUT)


class NoRecipe:
    def __init__(self, reason):
        self.reason = reason


def run(*args, env=None, timeout=None, private_display=False):
    """`unbound run -p <probe> ARGS` with OUT variables in env. private_display: on its own X
    display (tests/private_display.py), for probes that read what the desktop shares, such as
    the clipboard."""
    wrapper = ['{python}', '{repo}/tests/private_display.py', '--'] if private_display else []
    return Step('engine', [*wrapper, '{cli}', 'run', '-p', '{probe}', *args], env, timeout=timeout)


def py(script, *args, env=None, verdict='exit', ok=(0,)):
    """A comparator or verifier: script is relative to the probe, or to tests/projects with a '/'."""
    path = '{projects}/'+script if '/' in script else '{probe}/'+script
    return Step('compare', ['{python}', path, *args], env, verdict=verdict, ok=ok)


def driver(script, *args, env=None):
    path = '{projects}/'+script if '/' in script else '{probe}/'+script
    return Step('driver', ['{python}', path, *args], env)


def ref(name=''):
    return '{probe}/Reference' + ('/'+name if name else '')


def gated_image(reference, candidate, residuals=None):
    """urp/compare.py of one image as a gate: pixel for pixel, apart from what the probe's residual
    list records (tests/projects/urp/image_gate.py)."""
    return py('urp/compare.py', reference, candidate, '--gate', *((residuals,) if residuals else ()))


def classic(variable, out, run_args, compare=None, images=None, verdict='summary', extra_env=None,
            image_gate=False, residuals=None, private_display=False):
    """The original probe layout: an *_OUT variable, `unbound run`, compare.py REFERENCE OUT.
    residuals: the probe's residual list for its compare.py, whose exit status then decides.
    private_display: see run()."""
    target = '{work}/'+out
    steps = [run(*run_args, env={variable: target, **(extra_env or {})}, private_display=private_display)]
    arguments = [*(compare or [ref(), target]), *(('--residuals', residuals) if residuals else ())]
    steps.append(py('compare.py', *arguments, verdict='exit' if residuals else verdict))
    if images:
        # compare_images.py prints means and exits 0: a measurement, not a verdict; with
        # image_gate (probes whose images are exact on the Linux GPU) every image must match its
        # reference pixel for pixel and the step decides.
        # image_gate: True for exact images, or a residual list's path.
        gate = ('--gate',) + ((image_gate,) if isinstance(image_gate, str) else ()) if image_gate else ()
        steps.append(py('particles/compare_images.py', ref(images if images is not True else ''), target,
                        *gate, verdict='exit' if image_gate else 'none'))
    return steps


def color_variants(variable, frames, variants):
    steps = []
    for variant in variants:
        work = '{work}/'+variant
        steps += [Step('driver', ['{python}', '{projects}/../project_variant.py', '{probe}', work,
                                 'Gamma' if variant == 'Gamma' else 'Linear']),
                  Step('engine', ['{cli}', 'run', '-p', work+'/project', '--frames', str(frames),
                                  '--size', '128x128', '--no-watch'],
                       {variable: work+'/out', **({'RECT_CLIP_MSAA': '1' if variant == 'LinearMSAA' else '0'}
                                                if variable == 'RECT_CLIP_OUT' else {})}),
                  py('compare.py', ref(variant), work+'/out', verdict='exit')]
    return steps


def guarded(probe_compare, capture='unbound', *, extra=()):
    """Drivers with `run.py unbound --release R --label L` writing validation/runs/<probe>/<L>/."""
    return [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}', *extra,
                   env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
            py('compare.py', *probe_compare(f'{{runs}}/{capture}'))]


def single_ref(suffix='jsonl'):
    return '{probe}/Reference/unity-{release}.'+suffix


def particle_family(verifier='verify.py', extra_verify=()):
    """prepare, engine, then verify.py --actual in the probe's private work directory."""
    common = ('--unity-version', '{release}', '--work', '{work}', '--label', 'engine')
    return [driver('run.py', 'prepare', *common),
            driver('run.py', 'engine', *common, '--cli', '{cli}', '--runtime', '{managed}'),
            py(verifier, '--unity-version', '{release}', '--actual', '{work}/engine.jsonl',
               '--output', '{work}/report.json', *extra_verify)]


def query_family(variable):
    """2D query probes: SCENE_SETTINGS_CLI + <X>_WORK, prepare/engine --label, verify.py --actual."""
    env = {variable: '{work}', 'SCENE_SETTINGS_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}
    return [driver('run.py', 'prepare', '--label', 'engine', env=env),
            driver('run.py', 'engine', '--label', 'engine', env=env),
            py('verify.py', '--actual', '{work}/engine.json', '--report', '{work}/report.json')]


def physics2d(prefix, suite):
    env = {prefix+'_WORK': '{work}', prefix+'_PROJECT': 'project-suite', 'UNBOUND_CLI': '{cli}',
           'UNBOUND_MANAGED_DIR': '{managed}'}
    return [driver('run.py', 'prepare', '--label', 'suite', env=env),
            driver('run.py', 'engine', '--label', 'final', env=env),
            py('verify.py', '--suite', suite, '--candidate', '{work}/final.json',
               '--output', '{work}/report.json')]


def trigger2d(probes):
    env = {'TRIGGER_WORK': '{work}', 'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}
    steps = [driver('run.py', 'prepare', '--probe', name, env=env) for name in probes]
    steps += [driver('run.py', 'engine', '--probe', name, '--label', 'final', env=env) for name in probes]
    steps.append(py('verify.py', '--work', '{work}', '--output', '{work}/report.json', env=env))
    return steps


NOTES = {}
GATE_FILE = 'gate.json'
ACCEPTED_FILE = 'gate-accepted.json'
RELEASE_NAME = re.compile(r'\b\d{4}\.\d+\.\d+[abfp]\d+\b')


def gate_spec(path):
    """Read and validate a gate declaration, including optional landing selection metadata."""
    if not path.is_file():
        return None
    try:
        spec = json.loads(path.read_text())
    except ValueError as error:
        return NoRecipe(f'{GATE_FILE} is not JSON: {error}')
    if not isinstance(spec, dict):
        return NoRecipe(f'{GATE_FILE} is not a JSON object')
    unknown = sorted(set(spec) - {'commands', 'summary', 'engine_paths', 'fast_commands', 'exclusive'})
    if unknown:
        return NoRecipe(f'{GATE_FILE} has unknown keys: {", ".join(unknown)}')
    if type(spec.get('exclusive', False)) is not bool:
        return NoRecipe(f'{GATE_FILE} "exclusive" must be a boolean')
    commands, summary = spec.get('commands'), spec.get('summary')
    if commands is not None and not (isinstance(commands, list) and commands and all(isinstance(c, str) and c.strip() for c in commands)):
        return NoRecipe(f'{GATE_FILE} needs "commands": a non-empty list of shell commands')
    if summary is not None:
        try:
            re.compile(summary)
        except (re.error, TypeError) as error:
            return NoRecipe(f'{GATE_FILE} "summary" is not a regex: {error}')
    for key in ('engine_paths', 'fast_commands'):
        entries = spec.get(key, [])
        if not isinstance(entries, list) or not all(isinstance(v, str) and v.strip() for v in entries):
            return NoRecipe(f'{GATE_FILE} "{key}" must be a list of non-empty strings')
    for pattern in spec.get('engine_paths', []):
        if pattern.startswith('/') or '..' in pattern.split('/') or '\\' in pattern:
            return NoRecipe(f'{GATE_FILE} "engine_paths" must be repository-relative: {pattern}')
    return spec


def accepted_entry(entry):
    """Whether a declared accepted count is well formed: a rise from one count of one baseline run."""
    def count(value):
        return isinstance(value, int) and not isinstance(value, bool) and value >= 0

    def text(value):
        return isinstance(value, str) and bool(value.strip())
    return (isinstance(entry, dict) and set(entry) == {'against', 'baseline', 'accepted', 'reason'}
            and text(entry['against']) and text(entry['reason'])
            and count(entry['baseline']) and count(entry['accepted']) and entry['accepted'] > entry['baseline'])


def accepted_counts(names, projects=None):
    """The accepted counts each named probe declares in its ACCEPTED_FILE: a list of entries, or a
    string saying why the file cannot be used. Probes without the file are left out."""
    counts = {}
    for name in names:
        path = (PROJECTS if projects is None else projects)/name/ACCEPTED_FILE
        if not path.is_file():
            continue
        try:
            entries = json.loads(path.read_text())
        except ValueError as error:
            counts[name] = f'{ACCEPTED_FILE} is not JSON: {error}'
            continue
        if isinstance(entries, list) and all(accepted_entry(entry) for entry in entries):
            counts[name] = entries
        else:
            counts[name] = (f'{ACCEPTED_FILE} must be a list of '
                            '{"against": baseline label, "baseline": count, "accepted": higher count, "reason": text}')
    return counts


def declared(name, release, projects=None):
    """The declared commands, with exit codes as verdicts, or NoRecipe for a bad declaration."""
    spec = gate_spec((PROJECTS if projects is None else projects)/name/GATE_FILE)
    if spec is None or isinstance(spec, NoRecipe):
        return spec
    commands, summary = spec.get('commands'), spec.get('summary')
    if commands is None and any(key in spec for key in ('engine_paths', 'fast_commands', 'exclusive')):
        return None  # selection metadata for a built-in recipe, not a second recipe
    if not commands:
        return NoRecipe(f'{GATE_FILE} needs "commands": a non-empty list of shell commands')
    others = sorted(set(RELEASE_NAME.findall(' '.join(commands))) - {release})
    if others:
        return NoRecipe(f'{GATE_FILE} names release {", ".join(others)}, this run is {release}: '
                        'use $UNBOUND_PROBE_UNITY_VERSION')
    env = {'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}', 'PYTHONUNBUFFERED': '1'}
    return [Step('compare', ['bash', '-c', command], env, timeout=DRIVER_TIMEOUT, literal=True, summary=summary)
            for command in commands]


def recipe_for(name, table, release, projects=None):
    """The probe's recipe here, else the one it declares, else NoRecipe with the reason."""
    if name in table:
        return table[name]
    return declared(name, release, projects) or NoRecipe(f'no recipe in tools/agents/suite.py and no {GATE_FILE}')


def recipes(release):
    """Recipe per probe name. Built per run, as some expand over the probe's reference files."""
    R = {}
    headless = ('--headless', '300000')

    # Probes recorded through *_PROBE_OUT and compared by compare.py (README / regress recipes).
    R['graphics'] = classic('GRAPHICS_PROBE_OUT', 'out.json', ['--no-watch', '--frames', '30'],
                            [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['sorting'] = [run('--size', '960x540', '--no-watch', '--screenshot', '{work}/out.png', '--frames', '10',
                        env={'SORTING_PROBE_OUT': '{work}/out.json', 'SORTING_PROBE_SCREENSHOT': '1'}),
                    py('compare.py', single_ref('json'), '{work}/out.json', '{work}/out.png')]
    R['playables'] = classic('PLAYABLES_PROBE_OUT', 'out.json', ['--headless', '1200'],
                             [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['physics'] = classic('PHYSICS_PROBE_OUT', 'out.json', ['--headless', '600'],
                           [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['editor'] = classic('EDITOR_PROBE_OUT', 'out.json', ['--frames', '20', '--size', '320x180', '--no-watch'],
                          [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['jobs'] = classic('JOBS_PROBE_OUT', 'out.json', ['--headless', '2000'],
                        [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['properties'] = classic('PROPERTIES_PROBE_OUT', 'out.json', ['--headless', '5', '--no-watch'],
                              [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['input'] = [Step('engine', ['sh', '{probe}/run-unbound.sh', single_ref(), '{work}/out.jsonl', '{cli}'],
                       env={'UNBOUND_PROBE_PROJECT': '{project}'}, launcher_kind='engine-cpu'),
                  py('compare.py', single_ref(), '{work}/out.jsonl')]
    R['messages'] = [run('--headless', '445', '--size', '960x540', '--no-watch',
                         env={'MESSAGES_PROBE_OUT': '{work}/out.jsonl'},),
                     py('compare.py', single_ref(), '{work}/out.jsonl')]
    R['messages'][0].args_from = ['{python}', '{probe}/compare.py', 'args', single_ref()]
    R['lifecycle'] = [run('--headless', '12', '--no-watch', env={'LIFECYCLE_PROBE_OUT': '{work}/out.jsonl'}),
                      Step('identical', [single_ref(), '{work}/out.jsonl'])]
    # The regress script's normalisation of one exception text, kept as it was.
    R['mainthread'] = [run('--headless', '30', '--no-watch', env={'MAINTHREAD_PROBE_OUT': '{work}/out.jsonl'}),
                       py('compare.py', single_ref(), '{work}/out.jsonl')]
    R['platform'] = [run('--headless', '5', '--no-watch', env={'PLATFORM_PROBE_OUT': '{work}/out.jsonl'}),
                     Step('identical', [single_ref(), '{work}/out.jsonl'],
                          replace=[('instance of an object.', 'instance of an object')])]
    R['particles'] = [run('--frames', '60', '--size', '320x180', '--no-watch',
                          env={'PARTICLES_PROBE_OUT': '{work}/out.jsonl', 'PARTICLES_IMAGE_DIR': '{work}/images'}),
                      py('compare.py', single_ref(), '{work}/out.jsonl', verdict='summary'),
                      # Exact images, apart from the residuals image-residuals.json records.
                      py('compare_images.py', ref('images'), '{work}/images', '--gate', '{probe}/image-residuals.json')]
    if MACOS_ARM64 and (PROJECTS/'lighting/Reference'/f'unity-{release}'/'metal').is_dir():
        R['lighting'] = [run('--frames', '10', '--size', '320x180', '--no-watch',
                             env={'LIGHTING_PROBE_OUT': '{work}/out-metal'}),
                         py('particles/compare_images.py', ref('unity-{release}/metal'), '{work}/out-metal',
                            '--gate', '{probe}/image-residuals-metal.json')]
    else:
        R['lighting'] = [run('--frames', '10', '--size', '320x180', '--no-watch', '--force-glcore',
                             env={'LIGHTING_PROBE_OUT': '{work}/out'}),
                         py('particles/compare_images.py', ref('images'), '{work}/out', '--gate', '{probe}/image-residuals.json')]
        # On the Vulkan device too, against the Vulkan Editor's capture (shadow biases differ).
        if (PROJECTS/'lighting/Reference'/f'unity-{release}'/'vulkan').is_dir():
            R['lighting'] += [run('--frames', '10', '--size', '320x180', '--no-watch', '--force-vulkan',
                                  env={'LIGHTING_PROBE_OUT': '{work}/out-vulkan'}),
                              py('particles/compare_images.py', ref('unity-{release}/vulkan'), '{work}/out-vulkan',
                                 '--gate', '{probe}/image-residuals-vulkan.json')]
    R['materials'] = classic('MATERIALS_PROBE_OUT', 'out.json', ['--no-watch', '--frames', '10'],
                             [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['builtinrp'] = classic('BUILTIN_PROBE_OUT', 'out', ['--frames', '30', '--size', '640x480', '--no-watch'],
                             [ref(), '{work}/out', '-q'])
    R['builtinfx'] = classic('BUILTINFX_PROBE_OUT', 'out', ['--frames', '2000', '--size', '640x480', '--no-watch'],
                             [ref(), '{work}/out', '-q'], verdict='exit')
    R['resources'] = classic('RESOURCES_PROBE_OUT', 'out', ['--frames', '2000', '--size', '640x480', '--no-watch'],
                             [ref(), '{work}/out', '-q'], verdict='exit')
    R['display'] = [run('--no-watch', '--size', '320x180', '--snapshot', '4:{work}/display.png',
                        env={'DISPLAY_PROBE_OUT': '{work}/out'}),
                    # display/compare.py always exits 0: its values count decides, its image is measured.
                    py('compare.py', ref(), '{work}/out', '{work}/display.png')]
    R['baked'] = [run('--no-watch', '--frames', '20', '--size', '320x180', env={'BAKED_PROBE_OUT': '{work}/out.png'}),
                  gated_image(single_ref('png'), '{work}/out.png', '{probe}/image-residuals.json')]
    R['shadergraph'] = [run('--no-watch', '--frames', '30', '--size', '320x180',
                            env={'SHADERGRAPH_PROBE_OUT': '{work}/out.png'}),
                        gated_image(single_ref('png'), '{work}/out.png')]
    R['uitk'] = classic('UITK_PROBE_OUT', 'out.jsonl', ['--no-watch', '--frames', '30'],
                        [single_ref(), '{work}/out.jsonl'], verdict='exit')
    R['twod'] = classic('TWOD_PROBE_OUT', 'out.json', ['--no-watch', '--frames', '40'],
                        [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['navmesh'] = classic('NAVMESH_PROBE_OUT', 'out.json', ['--no-watch', '--frames', '300'],
                           [single_ref('json'), '{work}/out.json'], verdict='exit')
    R['navmesh'].append(driver('carving_route.py', 'gate'))
    step = driver('surface_height.py', 'gate', '--release', '{release}', '--label', '{label}-height')
    step.kind = 'compare'
    step.summary = r'\d+ scenario\(s\) differ'
    R['navmesh'].append(step)
    for name, variable, frames in [('urp', 'URP_PROBE_DIR', '60'), ('urp2d', 'URP2D_PROBE_DIR', '40')]:
        scenarios = sorted((PROJECTS/name/'Reference/scenarios').glob('*.png'))
        R[name] = [run('--no-watch', '--frames', frames, '--size', '320x180', env={variable: '{work}/out'})]
        R[name] += [gated_image(str(png), '{work}/out/'+png.name, '{probe}/image-residuals.json') for png in scenarios]
    R['urp'].append(py('compare_constants.py', ref('scenarios/per-object-constants.jsonl'),
                       '{work}/out/per-object-constants.jsonl'))
    R['urp'].append(py('compare_constants.py', ref('scenarios/texture-formats.jsonl'),
                       '{work}/out/texture-formats.jsonl'))
    R['urp'].append(py('compare_constants.py', ref('scenarios/texture-samples.jsonl'),
                       '{work}/out/texture-samples.jsonl'))
    R['urp'].append(py('compare_constants.py', ref('scenarios/light-order.jsonl'),
                       '{work}/out/light-order.jsonl'))
    # The rendering path scenarios (a run of their own) on each graphics device the Editor
    # recorded them on: OpenGL Core (Deferred falls back to Forward) and Vulkan (URP's Deferred
    # path). Each run selects its device explicitly.
    for device, flag in (('opengl', '--force-glcore'), ('vulkan', '--force-vulkan')):
        paths = PROJECTS/'urp/Reference'/f'unity-{release}'/f'paths-{device}'
        if not paths.is_dir():
            continue
        out = '{work}/paths' + ('' if device == 'opengl' else '-'+device)
        R['urp'].append(run('--no-watch', '--frames', '200', '--size', '320x180', flag,
                            env={'URP_PROBE_DEFERRED_DIR': out}))
        R['urp'] += [gated_image(str(png), out+'/'+png.name, '{probe}/image-residuals.json')
                     for png in sorted(paths.glob('*.png'))]
        R['urp'].append(py('compare_constants.py', str(paths/'modes.jsonl'), out+'/modes.jsonl'))
    R['terrain'] = classic('TERRAIN_PROBE_OUT', 'out',
                           ['--frames', '300', '--fixed-fps', '60', '--size', '320x180', '--no-watch'],
                           images=True, image_gate='{probe}/image-residuals.json',
                           residuals='{probe}/residuals.json')
    R['lod'] = classic('LOD_PROBE_OUT', 'out', ['--frames', '20000', '--size', '320x180', '--no-watch'])
    R['assetbundles'] = classic('BUNDLE_PROBE_OUT', 'out', ['--frames', '600', '--size', '320x180', '--no-watch'],
                                images=True, image_gate=True)
    R['video'] = classic('VIDEO_PROBE_OUT', 'out', ['--frames', '30000', '--size', '320x180', '--no-watch'], images=True,
                         image_gate='{probe}/image-residuals.json')
    R['blendshapes'] = classic('BLEND_PROBE_OUT', 'out', ['--frames', '600', '--size', '320x180', '--no-watch'],
                               images=True, image_gate=True)
    R['grass'] = classic('GRASS_PROBE_OUT', 'out', ['--frames', '600', '--size', '320x180', '--no-watch'], images=True,
                         image_gate='{probe}/image-residuals.json')
    R['ambient'] = declared('ambient', release)
    R['xr'] = classic('XR_PROBE_OUT', 'out', ['--frames', '300', '--size', '320x180', '--no-watch'])
    R['wind'] = classic('WIND_PROBE_OUT', 'out', ['--frames', '100000', '--size', '320x180', '--no-watch'],
                        [ref('unity-{release}'), '{work}/out'])
    for name, variable in [('vehicles', 'VEHICLES_PROBE_OUT'), ('joints', 'JOINTS_PROBE_OUT'),
                           ('controller', 'CONTROLLER_PROBE_OUT'), ('cloth', 'CLOTH_PROBE_OUT'),
                           ('bundleanim', 'ANIM_PROBE_OUT')]:
        R[name] = classic(variable, 'out', headless)
    for name, variable, verdict in [('bundleaudio', 'AUDIO_PROBE_OUT', 'exit'),
                                    ('settings', 'SETTINGS_PROBE_OUT', 'exit')]:
        R[name] = classic(variable, 'out', [*headless, '--fixed-fps', '60'], verdict=verdict)
    # EditorGUIUtility.systemCopyBuffer reads the clipboard; its reference is an empty one.
    R['editorui'] = classic('EDITORUI_PROBE_OUT', 'out', [*headless, '--fixed-fps', '60'], verdict='exit',
                            private_display=True)
    if sys.platform == 'darwin':
        R['gamepad'] = [driver('macos_pen.py', 'check', '--label', '{label}')]
    else:
        gamepad = ('"$UNBOUND" run -p "$UNBOUND_PROBE_PROJECT" --headless 300000 --fixed-fps 60')
        R['gamepad'] = [Step('engine', ['sg', 'input', '-c', gamepad], launcher_kind='engine-cpu',
                             env={'UNBOUND': '{cli}', 'UNBOUND_PROBE_PROJECT': '{project}',
                                  'GAMEPAD_PROBE_OUT': '{work}/out'}),
                        py('compare.py', ref('gamepad.jsonl'), '{work}/out/gamepad.jsonl'),
                        Step('driver', ['sg', 'input', '-c',
                                        '"$GAMEPAD_PYTHON" "$GAMEPAD_HAT_DRIVER" check --label "$GAMEPAD_RUN_LABEL"'],
                             env={'GAMEPAD_PYTHON': '{python}', 'GAMEPAD_HAT_DRIVER': '{probe}/legacy_hats.py',
                                  'GAMEPAD_RUN_LABEL': '{label}'}),
                        Step('driver', ['sg', 'input', '-c',
                                        '"$GAMEPAD_PYTHON" "$GAMEPAD_EXTRA_DRIVER" check --label "$GAMEPAD_RUN_LABEL"'],
                             env={'GAMEPAD_PYTHON': '{python}', 'GAMEPAD_EXTRA_DRIVER': '{probe}/rumble_and_joystick.py',
                                  'GAMEPAD_RUN_LABEL': '{label}'}),
                        Step('driver', ['sg', 'input', '-c',
                                        '"$GAMEPAD_PYTHON" "$GAMEPAD_PEN_DRIVER" check --label "$GAMEPAD_RUN_LABEL"'],
                             env={'GAMEPAD_PYTHON': '{python}', 'GAMEPAD_PEN_DRIVER': '{probe}/linux_pen.py',
                                  'GAMEPAD_RUN_LABEL': '{label}'}),
                        driver('macos_pen.py', 'check', '--label', '{label}')]
    R['avoidance'] = []
    for config in sorted((PROJECTS/'avoidance/Configs').glob('*.txt')):
        scene = ['--scene', 'Assets/Scenes/Walls.unity'] if config.stem.startswith('walls-') else []
        R['avoidance'] += [run(*scene, '--headless', '100000', '--no-watch',
                               env={'AVOIDANCE_CONFIG': str(config), 'AVOIDANCE_OUT': f'{{work}}/{config.name}'}),
                           py('compare.py', ref(config.name), f'{{work}}/{config.name}')]
    for name, variable in [('animator', 'ANIMATOR_PROBE_OUT'), ('constraints', 'CONSTRAINT_PROBE_OUT'),
                           ('effectors', 'EFFECTORS_PROBE_OUT'), ('forces', 'FORCES_PROBE_OUT'),
                           ('joints2d', 'JOINTS2D_PROBE_OUT'), ('rayhits', 'RAYHITS_PROBE_OUT')]:
        R[name] = classic(variable, 'out', ['--headless', '30000', '--no-watch'], verdict='exit')
    R['particlestreams'] = classic('PARTICLE_STREAMS_OUT', 'out', ['--frames', '8', '--size', '320x180', '--no-watch'],
                                   verdict='exit')
    R['particlenoise'] = classic('PARTICLE_NOISE_OUT', 'out', ['--frames', '8', '--size', '320x180', '--no-watch'],
                                 verdict='exit')
    R['uicolors'] = color_variants('UI_COLORS_OUT', 8, ('Linear', 'Gamma'))
    # Two of the probe's fonts are not committed: fonts.py copies them into the staged project and
    # checks them against the reference, or the engine would skip every case of both.
    R['textcore'] = [driver('fonts.py', '{project}', single_ref('jsonl.gz')),
                     Step('engine', ['{cli}', 'run', '-p', '{project}', '--headless', '5', '--no-watch'],
                          {'TEXTCORE_PROBE_OUT': '{work}/out.jsonl'}),
                     py('compare.py', single_ref('jsonl.gz'), '{work}/out.jsonl')]
    R['physicsdefaults'] = [run('--headless', '30000', '--no-watch', env={'PHYSICS_DEFAULTS_OUT': '{work}/out.jsonl'}),
                            py('verify.py', '--candidate', '{work}/out.jsonl')]
    # `unbound test` exits like the Editor: 2 when tests fail, as some do on purpose.
    R['testrunner'] = []
    for platform, stem in [('EditMode', 'editmode'), ('PlayMode', 'playmode')]:
        R['testrunner'] += [Step('engine', ['{cli}', 'test', '-p', '{probe}', '--platform', platform,
                                            '--results', f'{{work}}/{stem}.xml'], ok=(0, 2)),
                            py('compare.py', ref(f'{stem}-{{release}}.xml'), f'{{work}}/{stem}.xml')]
    R['networkstreaming'] = [
        driver('run-probe.py', '{work}/engine', '--', 'env', 'UNBOUND_MANAGED_DIR={managed}', '{cli}', 'run',
               '-p', '{project}', '--scene', 'Assets/Scenes/Probe.unity', '--frames', '200000', '--size', '320x180',
               '--no-watch'),
        py('compare.py', single_ref(), '{work}/engine/records.jsonl')]
    # run.sh scripts whose engine modes hard-code an old executable: the same command, current build.
    R['canvaslifecycle'] = classic('CANVAS_LIFECYCLE_OUT', 'out', ['--frames', '24', '--size', '640x480', '--no-watch'],
                                   verdict='exit')
    R['uirectclipping'] = color_variants('RECT_CLIP_OUT', 24, ('Linear', 'Gamma', 'LinearMSAA'))
    R['cameramsaa'] = []
    for profile, extra in [('Linear', {}), ('Gamma', {'CAMERA_MSAA_COLOR_SPACE': 'Gamma'}),
                           ('FocusedLinear', {'CAMERA_MSAA_FOCUSED': '1'}),
                           ('FocusedGamma', {'CAMERA_MSAA_FOCUSED': '1', 'CAMERA_MSAA_COLOR_SPACE': 'Gamma'})]:
        env = {'CAMERA_MSAA_OUTPUT': '{work}/'+profile, 'CAMERA_MSAA_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}',
               'UNBOUND_NATIVE_DIR': '{managed}', **extra}
        listed = (('--residuals', '{probe}/residuals-'+profile+'.json')
                  if (PROJECTS/'cameramsaa'/f'residuals-{profile}.json').is_file() else ())
        R['cameramsaa'] += [Step('driver', ['bash', '{probe}/run.sh', 'engine', 'suite'], env),
                            py('compare.py', '{probe}/Reference/unity-{release}/'+profile, '{work}/'+profile, *listed)]
    R['materialcolortransfer'] = []
    R['terrainlightmaps'] = []
    for space in ('Linear', 'Gamma'):
        R['materialcolortransfer'] += [
            Step('driver', ['bash', '{probe}/run.sh', 'engine', 'suite'],
                 {'MATERIAL_COLOR_TRANSFER_OUT': '{work}/'+space, 'MATERIAL_COLOR_TRANSFER_CLI': '{cli}',
                  'MATERIAL_COLOR_TRANSFER_COLOR_SPACE': space, 'UNBOUND_MANAGED_DIR': '{managed}'}),
            py('compare.py', '{probe}/Reference/unity-{release}/'+space, '{work}/'+space)]
        R['terrainlightmaps'] += [
            Step('driver', ['bash', '{probe}/run.sh', 'engine', 'suite', space],
                 {'TERRAIN_LIGHTMAP_OUT': '{work}/'+space, 'TERRAIN_LIGHTMAP_CLI': '{cli}',
                  'UNBOUND_MANAGED_DIR': '{managed}', 'UNBOUND_NATIVE_DIR': '{managed}'}),
            py('compare.py', '{probe}/Reference/unity-{release}/'+space, '{work}/'+space)]

    # run.py drivers: `unbound` mode into validation/runs/<probe>/<label>, then the comparator.
    jsonl = lambda name: (lambda runs: [single_ref(), f'{runs}/{name}'])
    folder = lambda runs: ['{probe}/Reference/unity-{release}', runs, '--report', '{work}/report.json']
    for name in ('activationorder', 'destroycontract', 'shaderpasscount', 'shaderkeywords'):
        R[name] = guarded(lambda runs: [single_ref(), runs, '--report', '{work}/report.json'])
    for name in ('animatoradditive', 'coreapis', 'editorcallbacks', 'humanoid', 'instantiateasync', 'modelclips',
                 'modelroot', 'navlinks'):
        R[name] = guarded(jsonl('values.jsonl'))
    for profile in ('projection', 'staleness', 'overlap', 'wallmove', 'linkversion', 'assignment'):
        step = driver('projection.py', 'gate', '--profile', profile,
                      '--release', '{release}', '--label', f'{{label}}-{profile}')
        step.kind = 'compare'
        step.summary = r'total: records .* failing/missing/extra value\(s\)'
        R['navlinks'].append(step)
    # Scene-loop companions retain the original callback comparator and its raw failures.
    for profile, flags in (('additive', []), ('single', ['--single-first']), ('forced', ['--force-only']),
                           ('starts', ['--starts-only']), ('queue', ['--queue-only']),
                           ('three', ['--queue-three'])):
        step = driver('scene_loop.py', 'check', '--release', '{release}',
                      '--label', '{label}-scene-' + profile, *flags)
        step.kind = 'compare'
        step.summary = r'[0-9]+/[0-9]+ receiver/driver streams match.*'
        R['editorcallbacks'].append(step)
    for profile, flags in [('quit', []), ('quit-throw', ['--throw-unloaded']), ('leave', ['--leave']),
                           ('leave-no-reload', ['--leave', '--skip-domain-reload'])]:
        step = driver('quit_control.py', 'check', '--release', '{release}',
                      '--label', '{label}-' + profile, *flags)
        step.kind = 'compare'
        step.summary = r'quitcontrol: [0-9]+/[0-9]+ values match.*'
        R['editorcallbacks'].append(step)
    # The integration-budget profile, after the existing steps so their baseline positions hold.
    step = driver('scene_loop.py', 'check', '--release', '{release}', '--label', '{label}-scene-budget', '--queue-budget')
    step.kind = 'compare'
    step.summary = r'[0-9]+/[0-9]+ receiver/driver streams match.*'
    R['editorcallbacks'].append(step)
    R['droppedparams'] = guarded(jsonl('capture.jsonl'))
    R['spriteimport'] = guarded(jsonl('sprites.jsonl'))
    R['lightmapuvs'] = guarded(lambda runs: [single_ref(), f'{runs}/lightmapuvs.jsonl', '--uv2', '--expect',
                                             'Cube,Multi,Pieces,Sphere,Ico,Barrel,Rock,Compound,Twins,Grid,TwoUV,Cylinder,Organic,'
                                             'BowTie,Doubled,Fin,FlatQuad,FlatTri,Flipped,Folded,Lines,Pinch,Slivers,SphereFin,WeldQuad,default',
                                             '--expect-variants', 'Calc,Default,Distort,Hard30,Manual,Off,Raw,RawOff,Repair,RepairOff,Names,'
                                             'OptPolygons,OptVertices,OldOptOff,OldOptOn,NoWeld,NoWeldOff,NoWeldRaw,NormImport,NormCalc,NormCalc30,NormCalc180,NormLegacy,NormUnweighted,'
                                             'NormArea,NormAngle,NormGroups,NormFromAngle,NormNoSplit,NormNone'])
    R['lightmapuvs'] += [py('compare_normals.py', single_ref(), '{runs}/unbound/lightmapuvs.jsonl', '--expect',
                              'Authored,Bare,Bridge,BridgeObj,Cross,Cube,Cylinder,Edges,Faces,FlatPoly,FlatQuad,FlatTri,Grid,Groups,Ico,Kite,Multi,Organic,Pieces,Pinch,Polys,Prism,Seam,Slit,SlitGroups,Sphere,Star,StarObj,Tent,Torus,Triangle,TwoUV,WeldDiag,WeldQuad,WeldTri')]
    for name in ('appfacts', 'customrt', 'gpubuffers', 'lines', 'rtdepth'):
        R[name] = guarded(folder)
    R['flares'] = guarded(lambda runs: [*folder(runs), '--residuals', '{probe}/residuals.json'])
    # rtdepth on the Vulkan device too (screen and render texture orientation, reversed depth);
    # on macOS arm64 the probe runs on Metal only.
    if not MACOS_ARM64 and (PROJECTS/'rtdepth/Reference'/f'unity-{release}'/'vulkan').is_dir():
        R['rtdepth'] += [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}-vulkan',
                                '--device', 'vulkan', env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
                         py('compare.py', '{probe}/Reference/unity-{release}/vulkan', '{runs}-vulkan/unbound',
                            '--report', '{work}/report-vulkan.json')]
    # Keep the full strict verdict, including the disjoint cap/reversal controls.
    R['lines'] = guarded(lambda runs: [*folder(runs), '--mode', 'miter', '--residuals', '{probe}/residuals.json'])
    R['assetclones'] = guarded(lambda runs: ['{probe}/Reference/unity-{release}/Main.jsonl', f'{runs}/values.jsonl',
                                             '--report', '{work}/report.json'])
    R['lightprobes'] = guarded(lambda runs: ['{probe}/Reference/unity-{release}/probe.jsonl', f'{runs}/probe.jsonl',
                                             '--residuals', '{probe}/residuals.json'])
    for profile, comp, fname in (
        ('lifecycle', 'compare_lifecycle.py', 'lifecycle.jsonl'),
        ('async-perscene', 'compare_async_perscene.py', 'async-perscene.jsonl'),
        ('unload-geometry', 'compare_async_perscene.py', 'unload-geometry.jsonl'),
    ):
        if (PROJECTS/'lightprobes/Reference'/f'unity-{release}'/fname).is_file():
            R['lightprobes'] += [
                driver('run.py', f'{profile}-unbound', '--release', '{release}', '--label', f'{{label}}-{profile}',
                       env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
                py(comp, f'{{probe}}/Reference/unity-{{release}}/{fname}', f'{{runs}}-{profile}/unbound/{fname}',
                   '--report', f'{{work}}/report-{profile}.json')]
    # These drivers compare inside `unbound` mode and exit nonzero on a difference.
    for name in ('cullinggroup', 'inputframes'):
        R[name] = [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}',
                          env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})]
        R[name][0].kind = 'compare'
        R[name][0].timeout = DRIVER_TIMEOUT
    if sys.platform.startswith('linux'):
        keyboard = driver('capture_configuration.py', 'unbound', '--host',
                          '--release', '{release}', '--label', '{label}-host',
                          env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})
        keyboard.kind = 'compare'
        keyboard.timeout = DRIVER_TIMEOUT
        R['inputframes'].append(keyboard)
    R['screencapture'] = []
    for space in ('Linear', 'Gamma'):
        R['screencapture'] += [
            driver('run.py', 'unbound', '--release', '{release}', '--space', space, '--label', '{label}-'+space,
                   env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
            py('compare.py', '{probe}/Reference/unity-{release}/'+space, f'{{runs}}-{space}/unbound',
               '--report', f'{{work}}/report-{space}.json')]
    if sys.platform.startswith('linux') and (PROJECTS/'screencapture/Reference'/f'unity-{release}'/'active').is_dir():
        for space in ('Linear', 'Gamma'):
            step = driver('run.py', 'gate', '--release', '{release}', '--profile', 'active',
                          '--space', space, '--label', '{label}-active-'+space,
                          env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})
            step.kind = 'compare'
            R['screencapture'].append(step)
    R['camerastack'] = []
    for space in ('Linear', 'Gamma'):
        R['camerastack'] += [
            driver('run.py', 'unbound', '--release', '{release}', '--space', space, '--label', '{label}-'+space,
                   env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
            py('compare.py', '{probe}/Reference/unity-{release}/'+space, f'{{runs}}-{space}/unbound')]
        # On the Vulkan device too, against the Vulkan Editor's capture (its top-down screen).
        if (PROJECTS/'camerastack/Reference'/f'unity-{release}'/'vulkan'/space).is_dir():
            R['camerastack'] += [
                driver('run.py', 'unbound', '--release', '{release}', '--space', space, '--device', 'vulkan',
                       '--label', '{label}-vulkan-'+space, env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
                py('compare.py', '{probe}/Reference/unity-{release}/vulkan/'+space, f'{{runs}}-vulkan-{space}/unbound')]
    R['indirectspec'] = []
    for profile in ('linear', 'gamma'):
        R['indirectspec'] += [
            driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}-'+profile, '--profile', profile,
                   env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
            py('compare.py', f'{{probe}}/Reference/unity-{{release}}/{profile}.jsonl',
               f'{{runs}}-{profile}/{profile}/unbound/indirectspec.jsonl', '--profile', profile,
               '--report', f'{{work}}/report-{profile}.json', '--residuals', f'{{probe}}/residuals-{profile}.json')]
    for name, comparator, profiles in [('modelimport', 'compare.py', ('Gamma', 'Linear', 'URP', 'URPHookRecord', 'BuiltinBlend')),
                                       ('texturearrays', 'compare.py', ('Android', 'Gamma', 'Linear')),
                                       ('textureimport', 'compare.py', ('Android', 'Gamma', 'Linear')),
                                       ('texturepixels', 'texturearrays/compare.py', ('Gamma', 'Linear'))]:
        R[name] = [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}',
                          env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})]
        R[name] += [py(comparator, f'{{probe}}/Reference/unity-{{release}}/{p}.jsonl', f'{{runs}}/unbound/{p}.jsonl')
                    for p in profiles]
    R['modelimport'].append(py('compare.py', '{probe}/Reference/unity-{release}/descriptions.txt',
                               '{runs}/unbound/Gamma.descriptions.txt'))
    slots = driver('material_slots.py', 'unbound', '--release', '{release}', '--label', '{label}',
                   env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})
    slots.kind = 'compare'
    R['modelimport'].append(slots)
    mtl = driver('mtl_properties.py', 'unbound', '--release', '{release}', '--label', '{label}',
                 env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})
    mtl.kind = 'compare'
    R['modelimport'].append(mtl)
    smoothing = driver('smoothing.py', 'unbound', '--release', '{release}', '--label', '{label}',
                       env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'})
    smoothing.kind = 'compare'
    R['modelimport'].append(smoothing)
    R['humanfirstpose'] = [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}',
                                  '--frozen-runtime', '{runtime}'),
                           py('compare.py', single_ref(), '{runs}/unbound/values.jsonl',
                              '--json', '{work}/full-union.json')]
    R['textureraw'] = [driver('run.py', 'engine', '--release', '{release}', '--label', '{label}',
                              '--runtime', '{runtime}', '--manifest', '{runtime}/runtime-manifest.json'),
                       py('compare.py', single_ref(), '{runs}/engine.jsonl', '--report', '{work}/report.json')]

    # prepare/engine/verify drivers with an explicit work directory.
    for name in ('particleemission', 'particlelifetime', 'particleseedaxis', 'particletrigger',
                 'particletriggerboundary', 'particletriggerlifetime'):
        R[name] = particle_family()
    R['particleforcefield'] = particle_family('compare.py')
    R['particleforcefield'][-1].argv = ['{python}', '{probe}/compare.py', '--unity-version', '{release}',
                                        '--actual', '{work}/engine.jsonl', '--output', '{work}/report.json']
    R['geometryframe2d'] = [
        driver('run.py', 'prepare', '--unity-version', '{release}', '--work', '{work}', '--label', 'engine'),
        driver('run.py', 'engine', '--unity-version', '{release}', '--work', '{work}', '--label', 'engine',
               '--cli', '{cli}', env={'UNBOUND_MANAGED_DIR': '{managed}'}),
        py('verify.py', '--unity-version', '{release}', '--actual', '{work}/engine.json',
           '--report', '{work}/report.json')]
    R['colliderskin2d'] = query_family('SKIN_WORK')
    R['query2dties'] = query_family('QUERY_TIES_WORK')
    R['querycontactfeatures'] = query_family('QUERY_CONTACT_WORK')
    R['query2dcontinuation'] = query_family('QUERY_WORK')
    R['physics2ddynamics'] = physics2d('DYNAMICS', 'dynamics')
    R['physics2dmotion'] = physics2d('MOTION', 'motion')
    R['trigger2dtiming'] = trigger2d(['timing', 'order'])
    R['trigger2dlifecycle'] = trigger2d(['lifecycle', 'receivers'])
    for name in ('solverbodyorder', 'solverpairorder'):
        R[name] = [driver('run.py', 'prepare', '--release', '{release}', '--work', '{work}', '--label', 'engine'),
                   driver('run.py', 'engine', '--release', '{release}', '--work', '{work}', '--label', 'engine',
                          '--project', 'engine', '--runtime', '{runtime}'),
                   py('verify.py' if name == 'solverbodyorder' else 'public.py', '--release', '{release}',
                      '--candidate', '{work}/engine.json', '--output', '{work}/report.json')]
    R['quaternioneuler'] = [
        driver('run.py', 'prepare', '--release', '{release}', '--work', '{work}', '--label', 'engine'),
        driver('run.py', 'engine', '--release', '{release}', '--work', '{work}', '--label', 'engine',
               '--project', 'engine', '--runtime', '{runtime}'),
        py('run.py', 'compare', '--release', '{release}', '--work', '{work}', '--label', 'compare',
           '--candidate', '{work}/engine.json', '--output', '{work}/report.json')]
    R['captureclock'] = []
    for profile, duration, scale in [('slow', '3', '1'), ('fps60', '0.01666666753590107', '1'),
                                     ('fps60-half', '0.01666666753590107', '0.5'),
                                     ('dsp48000', '0.02133333310484886', '1'),
                                     ('dsp48000-scaled', '0.02133333310484886', '1.5')]:
        R['captureclock'] += [
            driver('run.py', 'engine', '--release', '{release}', '--work', '{work}', '--label', profile+'-engine',
                   '--duration', duration, '--scale', scale, '--cli', '{cli}', '--runtime', '{managed}'),
            py('verify.py', '--release', '{release}', '--profile', profile,
               '--candidate', f'{{work}}/{profile}-engine/capture.jsonl', '--report', f'{{work}}/{profile}.json')]
    R['trailautodestruct'] = [
        driver('run.py', 'engine', '--release', '{release}', '--work', '{work}', '--label', 'candidate',
               '--cli', '{cli}', '--runtime', '{managed}'),
        py('compare.py', single_ref(), '{work}/candidate/engine/events.jsonl', '--report', '{work}/report.json')]
    for name, capture in [('uitextmetrics', 'metrics.jsonl'), ('uitkpixels', ''), ('samplerbias', 'values.jsonl'),
                          ('uitransitioncallbacks', 'callbacks.jsonl'), ('uitransitioninline', 'inline.jsonl')]:
        candidate = '{work}/engine/capture' + ('/'+capture if capture else '')
        R[name] = [driver('run.py', 'engine', '--release', '{release}', '--output', '{work}/engine',
                          '--cli', '{cli}', '--managed', '{managed}'),
                   py('verify.py', '--release', '{release}', '--candidate', candidate, '--output', '{work}/report.json')]
    # The sampler probe on the Vulkan device too (its own reference set).
    R['samplerbias'] += [
        driver('run.py', 'engine', '--device', 'vulkan', '--release', '{release}', '--output', '{work}/engine-vulkan',
               '--cli', '{cli}', '--managed', '{managed}'),
        py('verify.py', '--device', 'vulkan', '--release', '{release}',
           '--candidate', '{work}/engine-vulkan/capture/values.jsonl', '--output', '{work}/report-vulkan.json')]
    # Render textures as samplers under each anisotropic policy, on both devices.
    for device in ('opengl', 'vulkan'):
        R['samplerbias'] += [
            driver('run.py', 'engine', '--target-control', '--device', device, '--release', '{release}',
                   '--output', f'{{work}}/engine-target-{device}', '--cli', '{cli}', '--managed', '{managed}'),
            py('verify.py', '--target-control', '--device', device, '--release', '{release}',
               '--candidate', f'{{work}}/engine-target-{device}/capture/values.jsonl',
               '--output', f'{{work}}/report-target-{device}.json')]
    R['uitransitions'] = [driver('run.py', 'engine', '--release', '{release}', '--output', '{work}/engine',
                                 '--cli', '{cli}', '--managed', '{managed}'),
                          py('compare.py', single_ref(), '{work}/engine/capture/transitions.jsonl')]
    R['modules'] = []
    # editor-play is compared with the Play reference too (README).
    for scenario in ('compile', 'play', 'editor-play'):
        R['modules'] += [driver('run.py', 'engine', scenario, '--release', '{release}', '--label', 'engine-'+scenario,
                                '--work', '{work}', '--cli', '{cli}', '--runtime', '{managed}'),
                         py('compare.py', f'{{work}}/engine-{scenario}/result.json')]

    # Profiles with a reference that the recipe does not run; listed with the result.

    # Audio probes whose engine run needs the project their Native run authors in the Editor: the
    # committed authored set (tests/authored_project.py) assembled into the work directory.
    def native_project(name, sets):
        return [Step('driver', ['{python}', '{repo}/tests/authored_project.py', 'assemble', name, item,
                                '--release', '{release}', '--out', '{work}/native-'+item]) for item in sets]
    R['mixerecho'] = native_project('mixerecho', ['default'])
    for rate in ('48000', '44100'):
        R['mixerecho'] += [
            driver('engine.py', '--release', '{release}', '--rate', rate, '--native-project', '{work}/native-default',
                   '--runtime', '{runtime}', '--work', '{work}/engine-'+rate),
            py('compare.py', '--release', '{release}', '--rate', rate, '--candidate', f'{{work}}/engine-{rate}/capture',
               '--report', f'{{work}}/report-{rate}.jsonl.gz')]
    # Reference profile, authored set, engine.py flags, compare.py selection (README's profile table).
    filters = [('rate-48000', 'default', ['--rate', '48000', '--renderer', '--listener'], ['--rate', '48000']),
               ('rate-44100', 'default', ['--rate', '44100', '--renderer', '--listener'], ['--rate', '44100']),
               ('renderer-api', 'default', ['--api', '--renderer'], ['--profile', 'renderer-api']),
               ('startup', 'startup', ['--startup', '--renderer'], ['--profile', 'startup']),
               ('renderer-pcm', 'pcm', ['--pcm', '--listener', '--renderer'], ['--profile', 'renderer-pcm']),
               ('gain', 'gain', ['--gain', '--listener', '--renderer'], ['--profile', 'gain']),
               ('callbacks', 'callbacks', ['--callbacks', '--listener', '--renderer'], ['--profile', 'callbacks'])]
    R['mixerfilters'] = native_project('mixerfilters', sorted({item for _, item, _, _ in filters}))
    for profile, item, flags, select in filters:
        R['mixerfilters'] += [
            driver('engine.py', '--release', '{release}', *flags, '--native-project', '{work}/native-'+item,
                   '--runtime', '{runtime}', '--work', '{work}/engine-'+profile),
            py('compare.py', '--release', '{release}', *select, '--candidate', f'{{work}}/engine-{profile}/capture',
               '--report', f'{{work}}/report-{profile}.json')]
    suspend = [('suspension', 'default', [], rates) for rates in ('48000', '44100')]
    suspend += [(profile, profile, ['--'+profile], rate) for profile in ('submission', 'lifecycle')
                for rate in ('48000', '44100')]
    suspend.append(('generators', 'generators', ['--generators'], '48000'))
    R['mixersuspend'] = native_project('mixersuspend', sorted({item for _, item, _, _ in suspend}))
    for profile, item, flags, rate in suspend:
        label = f'{profile}-{rate}'
        R['mixersuspend'] += [
            driver('engine.py', '--release', '{release}', *flags, '--rate', rate, '--native-project',
                   '{work}/native-'+item, '--runtime', '{runtime}', '--work', '{work}/engine-'+label),
            py('compare.py', '--release', '{release}', '--rate', rate, '--profile', profile,
               '--candidate', f'{{work}}/engine-{label}/capture', '--report', f'{{work}}/report-{label}.jsonl.gz')]
    # Keep the original raw reset residuals visible and gate the independent state controls too.
    R['mixersuspend'].append(driver('state.py', 'gate', '--release', '{release}', '--runtime', '{runtime}',
                                     '--work', '{work}/state'))
    R['mixersuspend'].append(driver('reset_data.py', 'gate', '--release', '{release}', '--runtime', '{runtime}',
                                     '--work', '{work}/reset-data'))
    R['mixersuspend'].append(driver('delivery.py', 'gate', '--release', '{release}', '--runtime', '{runtime}',
                                     '--work', '{work}/delivery'))
    R['mixersuspend'].append(driver('stream_clocks.py', 'gate', '--release', '{release}', '--runtime', '{runtime}',
                                     '--work', '{work}/stream-clocks'))
    R['mixersuspend'].append(driver('stream_completion.py', 'gate', '--release', '{release}', '--runtime', '{runtime}',
                                     '--work', '{work}/stream-completion'))
    for name in ('audiogeneratorboundaries', 'audiogeneratorlifecycle'):
        R[name] = native_project(name, ['default']) + [
            driver('run.py', 'engine', '--release', '{release}', '--work', '{work}/engine', '--runtime', '{runtime}',
                   '--native-project', '{work}/native-default'),
            py('compare.py', '--release', '{release}', '--candidate', '{work}/engine/capture',
               '--report', '{work}/report.jsonl.gz')]
    # Every suite and contact-pairs profile that has a reference, with the README's original absolute
    # 1e-5 bound on physical data (--numeric). Preserve the full raw controls report, then
    # gate stable controls separately from the two process-dependent hash literals (README).
    R['contactevents3d'] = []
    for suite, profiles in [('contacts', range(4)), ('controls', [0]), ('geometry', [0]), ('capsule', [0]),
                            ('sweeps', [0])]:
        for profile in profiles:
            reference = f'{{probe}}/Reference/unity-{{release}}/{suite}' + (f'-p{profile}' if suite == 'contacts' else '')
            R['contactevents3d'] += [
                driver('run.py', 'engine', '--suite', suite, '--unity-version', '{release}', '--work', '{work}',
                       '--label', 'engine', '--profile', str(profile), '--cli', '{cli}',
                       env={'UNBOUND_MANAGED_DIR': '{managed}'})]
            compare = ('compare.py', reference+'.jsonl', f'{{work}}/{suite}-engine-p{profile}.jsonl',
                       '--output', f'{{work}}/{suite}-p{profile}.json', *(() if suite == 'controls' else ('--numeric',)))
            # The raw controls comparison is kept in full but decides nothing: its only differences
            # are the two process-dependent hash literals, and verify_controls.py gates the rest.
            R['contactevents3d'].append(driver(*compare) if suite == 'controls'
                                        else py(*compare, verdict='differences'))
            if suite == 'controls':
                R['contactevents3d'].append(py('verify_controls.py', reference+'.jsonl',
                    f'{{work}}/{suite}-engine-p{profile}.jsonl', '--output', '{work}/controls-verdict.json'))
    # report.py reads <probe>-<label>.json for each query suite from QUERY_WORK.
    env = {'QUERY_WORK': '{work}', 'SCENE_SETTINGS_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}
    R['query2dparity'] = []
    for suite in ('queries', 'geometry', 'selection', 'selection-fine', 'boundary', 'tests'):
        R['query2dparity'] += [driver('run.py', 'prepare', '--probe', suite, '--label', suite+'-final', env=env),
                               driver('run.py', 'engine', '--probe', suite, '--label', suite+'-final', env=env)]
    R['query2dparity'].append(py('report.py', '--work', '{work}', '--label', 'final', '--output', '{work}/reports'))
    # engine.py prepares the project; the README runs the engine with PARTICLES_IMAGE_DIR=<work>/capture.
    R['particletrailwitness'] = [
        driver('engine.py', '--release', '{release}', '--work', '{work}/engine'),
        Step('engine', ['{cli}', 'run', '-p', '{work}/engine/project', '--frames', '600', '--size', '320x180',
                        '--no-watch'], {'PARTICLES_IMAGE_DIR': '{work}/engine/capture'}),
        py('compare_public.py', '--release', '{release}', '--actual', '{work}/engine/capture/witness.jsonl',
           '--out', '{work}/report.json')]
    env = {'SCENE_WORK': '{work}', 'SCENE_SETTINGS_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}
    R['physicsscenesettings'] = [driver('run.py', 'prepare', env=env), driver('run.py', 'final', env=env),
                                 driver('contactpairs.py', 'final', env=env),
                                 driver('contactpairs.py', 'final', '--noise', env=env),
                                 py('verify.py', '--matrix-output', '{work}', env=env)]
    # The checked-in Assets are the project that `create` authors in the Editor: `checkout` copies them.
    env = {'LOADING_WORK': '{work}', 'SCENE_SETTINGS_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}
    R['inactive3dloading'] = [driver('run.py', 'checkout', env=env)]
    for order in ('transform-first', 'rigidbody-first'):
        R['inactive3dloading'] += [driver('run.py', 'prepare', '--order', order, '--label', 'final', env=env),
                                   driver('run.py', 'engine', '--order', order, '--label', 'final', env=env)]
    R['inactive3dloading'].append(py('verify.py', '--captures', '{work}', '--label', 'final'))
    R['oroorder'] = [driver('run.py', 'unbound', '--release', '{release}', '--label', '{label}',
                            env={'UNBOUND_CLI': '{cli}', 'UNBOUND_MANAGED_DIR': '{managed}'}),
                     py('compare.py', single_ref(), '{runs}/unbound/values.jsonl', '--report', '{work}/report.json')]
    return R


# --- verdicts -------------------------------------------------------------------------------------

def summary_verdict(text):
    """pass/fail from a print-only comparator's own counts, clause by clause; None without counts.

    A clause with 'N differ' passes when every such N is 0. Otherwise 'A/B ... match|within' passes
    when A equals B (comparators that accept expected differences count them as matched). A clause
    with only a mean (an image measurement) has no verdict: then the result is None unless another
    clause failed.
    """
    if missing_capture(text):
        return False
    verdicts = []
    for clause in re.split(r'[;\n]', text):
        differ = [int(n) for n in re.findall(r'\b(\d+) (?:record\(s\) )?differ\b', clause)]
        if differ:
            verdicts.append(all(n == 0 for n in differ))
            continue
        ratios = re.findall(r'\b(\d+)/(\d+)\b[^,;()]*?\b(?:match|within)', clause)
        verdicts += [int(a) >= int(b) for a, b in ratios]
        if not ratios and re.search(r'\bmean\b', clause):
            verdicts.append(None)  # an image measurement without a bound: no verdict
    if False in verdicts:
        return False
    return None if None in verdicts or not verdicts else True


def measurement(text):
    """The aggregate line of a comparator without a verdict: its last 'worst' line, else its first."""
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    worst = [line for line in lines if re.search(r'\bworst\b', line)]
    return (worst[-1] if worst else lines[0] if lines else '')[:300]


def missing_capture(text):
    return bool(re.search(r'\bMISSING\b', text))


def differences_verdict(text):
    counts = [int(n) for n in re.findall(r"['\"]differences['\"]: (\d+)", text)]
    return bool(counts) and all(n == 0 for n in counts)


IMAGE_LINES = [
    # particles/compare_images.py: one line per image, then its worst mean.
    re.compile(r'^(?P<name>[^:\n]+): mean (?P<mean>\d+(?:\.\d+)?), worst (?P<worst>\d+), over 8: (?P<over>\d+)',
               re.M),
    re.compile(r'^(?P<name>worst mean) (?P<mean>\d+(?:\.\d+)?)\s*$', re.M),
    # urp/compare.py (also baked, shadergraph, urp2d).
    re.compile(r'(?P<name>)mean max-channel difference (?P<mean>\d+(?:\.\d+)?), worst (?P<worst>\d+), '
               r'pixels over 8: (?P<over>\d+)'),
    # display/compare.py.
    re.compile(r'(?P<name>)image mean (?P<mean>\d+(?:\.\d+)?), worst (?P<worst>\d+)'),
]


def image_measures(text):
    """{image name: {'mean', 'worst', 'over'}} of the image comparators' printed measurements
    ('' names the single image of urp/ and display/ comparators)."""
    found = {}
    for pattern in IMAGE_LINES:
        for match in pattern.finditer(text or ''):
            values = match.groupdict()
            found.setdefault(values['name'].strip(), {
                'mean': float(values['mean']),
                'worst': int(values['worst']) if values.get('worst') else None,
                'over': int(values['over']) if values.get('over') else None})
    return found


COMMAND_LIMIT = 400  # characters of a step's command kept in its record
INTERPRETERS = re.compile(r'(python3?(\.\d+)?|bash|sh|env)$')


def split_command(text):
    """A recorded command line's argv. A command cut at COMMAND_LIMIT may end inside a quoted
    argument (often the whole of a `bash -c '...'`): it is closed there."""
    for ending in ('', "'", '"'):
        try:
            return shlex.split(text + ending)
        except ValueError:
            continue
    return text.split()


def step_id(argv, label=None, cut=False):
    """A compare step's identity across runs and checkouts, from its command alone (its argv, or
    the recorded command line): the script and every argument in order, with a `bash -c`/`sh -c`
    command unwrapped and the interpreter left out. A repository path (a script, a reference, a
    residual list: under tests/) keeps its last two parts; a path in the run's own folders keeps
    its part inside them ('{work}/out/lit.png'; a runs/ folder from its '{label}' part on); any
    other path (a checkout, a runtime snapshot) is left out. So identities do not change with the
    run, and inserting or removing a step changes no other step's identity
    ('urp/compare.py scenarios/lit.png {work}/out/lit.png --gate urp/image-residuals.json',
    'residentdrawer/run.py check --profile motion'). label is the run's {label} value
    ('suite-<run label>'), which some recipes pass as an argument: it reads '{label}'. cut: argv
    is a recorded command cut at COMMAND_LIMIT, whose last (partial) argument is left out."""
    if isinstance(argv, str):
        argv = split_command(argv)
    tokens = [token.replace(label, '{label}') for token in argv] if label else list(argv)
    if len(tokens) >= 3 and Path(tokens[0]).name in ('bash', 'sh') and tokens[1] == '-c':
        return step_id(split_command(tokens[2]), cut=cut)
    if cut:
        tokens = tokens[:-1]
    while len(tokens) > 1 and INTERPRETERS.fullmatch(Path(tokens[0]).name):
        tokens = tokens[1:]
    return ' '.join(part for part in (identity_token(token) for token in tokens) if part)


# A suite step's work folder: <cache>/validation/suite/<run label>/<probe>.
WORK_FOLDER = re.compile(r'^.*?/validation/suite/[^/]+/[^/]+(?=/|$)')


def identity_token(token):
    option, separator, value = token.partition('=') if token.startswith('-') else ('', '', token)
    if '/' not in value:
        return token
    path = value.replace('\\', '/')
    if path.startswith('tests/') or '/tests/' in path:
        kept = '/'.join(Path(path).parts[-2:])
    elif WORK_FOLDER.match(path):
        kept = WORK_FOLDER.sub('{work}', path)
    elif '{label}' in path:
        kept = path[path.rfind('/', 0, path.index('{label}'))+1:]
    else:
        return option + separator if option else ''
    return option + separator + kept


def coarse_id(sid):
    """A step identity's script and first argument: what matched_steps pairs a step whose command
    changed by (a profile option added, a residual list renamed)."""
    tokens = sid.partition(' #')[0].split()
    first = next((token for token in tokens[1:] if not token.startswith('-')), '')
    return ' '.join(tokens[:1] + [first])


def changed_command(old, new):
    """Whether new is old's command changed by paths or by added or removed arguments, not by
    another value of the same arguments ('--profile motion' is not '--profile occlusion'): the
    arguments that are not paths of one are in the other, in order."""
    def words(sid):
        return [token for token in sid.partition(' #')[0].split() if '/' not in token]
    def within(short, long):
        rest = iter(long)
        return all(token in rest for token in short)
    a, b = words(old), words(new)
    return within(a, b) or within(b, a)


def step_ids(steps, label=None):
    """(step record, identity, complete) of each compare step that ran, a repeated identity
    numbered in order. The identity is the one the step recorded ('step'); records written before
    that are identified by their recorded command, which may be cut at COMMAND_LIMIT: such a cut
    command loses its last (partial) argument and its identity is incomplete, a prefix of the
    full identity. label: the run's {label} value, for those records."""
    seen, out = {}, []
    for step in steps or []:
        if step.get('kind') in ('compare', 'identical'):
            command = step.get('command', '')
            complete = 'step' in step or len(command) < COMMAND_LIMIT
            base = step['step'] if 'step' in step else step_id(command, label, cut=not complete)
            seen[base] = seen.get(base, 0) + 1
            out.append((step, base if seen[base] == 1 else f'{base} #{seen[base]}', complete))
    return out


def collect_images(steps, label=None):
    """{step identity: {image name: measures}} from the steps' recorded measurements."""
    return {sid: step['images'] for step, sid, _ in step_ids(steps, label) if step.get('images')}


def recorded_images(result, label=None):
    """A result's image measurements by step identity, from each step's own record. Summaries
    written before steps recorded them: read from each compare step's part of the stored summary,
    leaving out parts the truncation may have cut."""
    steps = result.get('steps')
    if any('images' in step for step in steps or []):
        return collect_images(steps, label)
    if 'images' in result:
        return result['images'] if not steps else {}
    summary = result.get('summary') or ''
    parts = summary.split(' || ')
    if len(summary) >= 1000:
        parts = parts[:-1]
    images = {}
    for (step, sid, _), part in zip(step_ids(steps, label), parts):
        measures = image_measures(part) if len(part) < 300 else {}
        if measures:
            images[sid] = measures
    return images


def matched_steps(old, new, labels=(None, None), with_changed=False):
    """{baseline step identity: this run's step identity} for the compare steps of both runs, by
    their commands, not their positions. An incomplete baseline identity (a cut command) matches
    the first unmatched step of this run whose identity extends it. Steps left over on both sides
    are paired when their script and first argument (coarse_id) are those of exactly one step on
    each side and one command is the other changed (changed_command): a step whose command changed
    is still judged. A result without step records is
    identified by its recorded measurements. labels: each run's {label} value (run_label).
    with_changed: also the baseline identities paired that way."""
    after = [sid for _, sid, _ in step_ids(new.get('steps'), labels[1])] or list(recorded_images(new, labels[1]))
    before = ([(sid, complete) for _, sid, complete in step_ids(old.get('steps'), labels[0])]
              or [(sid, True) for sid in recorded_images(old, labels[0])])
    matched, pending, changed = {}, [], []
    for sid, complete in before:
        if sid in after:
            matched[sid] = sid
        elif not complete:
            pending.append(sid)
    used = set(matched.values())
    for sid in pending:
        base = sid.partition(' #')[0]
        candidates = [other for other in after if other not in used
                      and (other == base or other.startswith(base + ' '))]
        if candidates:
            matched[sid] = candidates[0]
            used.add(candidates[0])
    left = [sid for sid, _ in before if sid not in matched]
    right = [sid for sid in after if sid not in used]
    for sid in left:
        key = coarse_id(sid)
        olds = [other for other in left if coarse_id(other) == key]
        news = [other for other in right if coarse_id(other) == key]
        if len(olds) == 1 and len(news) == 1 and changed_command(sid, news[0]):
            matched[sid] = news[0]
            changed.append(sid)
    return (matched, changed) if with_changed else matched


def images_worse(old, new, labels=(None, None)):
    """What got worse in the baseline's image measurements, for each compare step that ran again
    (matched_steps): a higher printed mean, more pixels over the comparator's own bound of 8, or a
    measurement the step no longer prints. No tolerance: the numbers as printed."""
    before, after = recorded_images(old, labels[0]), recorded_images(new, labels[1])
    matched = matched_steps(old, new, labels)
    changes = []
    for sid in sorted(set(before) & set(matched)):
        for name, a in sorted(before[sid].items()):
            b, label = after.get(matched[sid], {}).get(name), f'{matched[sid]} {name}'.rstrip()
            if b is None:
                changes.append(f'{label}: no longer measured (mean was {a["mean"]:.2f})')
            elif b['mean'] > a['mean']:
                changes.append(f'{label}: mean {a["mean"]:.2f} -> {b["mean"]:.2f}')
            elif a.get('over') is not None and b.get('over') is not None and b['over'] > a['over']:
                changes.append(f'{label}: pixels over 8 {a["over"]} -> {b["over"]}')
    return changes


def images_unmatched(old, new, labels=(None, None)):
    """Image measurements whose step has no counterpart, and steps judged under a changed command:
    (the baseline's steps without one in this run (an earlier failure, a removed profile), this
    run's steps without one in the baseline, [(baseline identity, this run's identity)] of steps
    paired by coarse_id). Listed, not judged: images_worse judges every pair."""
    before, after = recorded_images(old, labels[0]), recorded_images(new, labels[1])
    matched, paired = matched_steps(old, new, labels, with_changed=True)
    gone = sorted(sid for sid in before if sid not in matched)
    added = sorted(sid for sid in after if sid not in set(matched.values()))
    changed = sorted((sid, matched[sid]) for sid in paired if sid in before)
    return gone, added, changed


def matched_summary(text, pattern):
    """Every match of a declared summary regex in text, else its last line."""
    found = [match.group(0).strip() for match in re.finditer(pattern, text, re.M)]
    return ' | '.join(found)[:300] if found else last_lines(text)


def last_lines(text, count=1):
    # A comparator that ends with an indented JSON report: summarize it on one line.
    start = text.rfind('\n{')
    if text.rstrip().endswith('}') and (start >= 0 or text.startswith('{')):
        try:
            return json.dumps(json.loads(text[start+1 if start >= 0 else 0:]), separators=(',', ':'))[:300]
        except ValueError:
            pass
    # Lines of only JSON brackets carry no information (comparators that print a JSON report).
    lines = [line.strip() for line in text.splitlines() if line.strip(' \t[]{},')
             and not re.fullmatch(r'/\S+', line.strip())]
    return ' | '.join(lines[-count:])[:300]


# --- running --------------------------------------------------------------------------------------

def substitute(value, values):
    if isinstance(value, dict):
        return {key: substitute(item, values) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return type(value)(substitute(item, values) for item in value)
    return value.format_map(values) if isinstance(value, str) else value


def stage_project(source, work):
    """Stage a legacy recipe's authored project privately (tests/probe_paths.py project_copy)."""
    source = Path(source)
    if not source.is_absolute():
        source = REPO/source
    source = source.resolve()
    if not source.is_relative_to(PROJECTS.resolve()) or not (source/'Assets').is_dir():
        return None
    return project_copy(source, work/'projects'/source.relative_to(PROJECTS.resolve()))


def private_project(argv, work):
    """Rewrite direct engine project arguments to their per-run staged projects."""
    argv = list(argv)
    for index, argument in enumerate(argv):
        if argument in ('-p', '--project') and index+1 < len(argv):
            value, position = argv[index+1], index+1
            prefix = ''
        elif argument.startswith('--project='):
            prefix, value, position = '--project=', argument.split('=', 1)[1], index
        else:
            continue
        project = stage_project(value, work)
        if project is not None:
            argv[position] = prefix+str(project)
    return argv


def metal_reference(argument, probe, release):
    """On macOS arm64 the probe's Metal reference in place of `argument` where it names one of the
    probe's references of `release` and the Metal one exists (tests/probe_paths.py
    metal_counterpart). The graphics device's answers and rounding follow the macOS Editor there
    (AGENTS.md Platforms); a probe without a Metal reference compares with the Linux one, as before."""
    if not isinstance(argument, str):
        return argument
    metal = metal_counterpart(argument, probe, release)
    return str(metal) if metal is not None and metal.exists() else argument


def step_argv(step, values):
    argv = list(step.argv) if step.literal else substitute(step.argv, values)
    if MACOS_ARM64 and step.kind in ('compare', 'identical') and not step.literal and 'probe' in values:
        argv = [metal_reference(a, values['probe'], values.get('release')) for a in argv]
    return private_project(argv, Path(values['work'])) if step.kind == 'engine' else argv


def run_step(step, values, log, base_env):
    """Exit code and output text of one step; the output also goes to log."""
    require_process_watch()
    argv = step_argv(step, values)
    env = dict(base_env, **substitute(step.env, values))
    log.parent.mkdir(parents=True, exist_ok=True)
    if step.kind == 'identical':
        reference, capture = argv
        try:
            actual = Path(capture).read_text()
        except OSError as error:
            text = f'missing capture: {error}'
            log.write_text(text+'\n')
            return 1, text
        for old, new in step.replace:
            actual = actual.replace(old, new)
        same = Path(reference).read_text() == actual
        text = 'identical' if same else 'DIFFERENT'
        log.write_text(text+'\n')
        return (0 if same else 1), text
    if step.args_from:
        extra = subprocess.run(substitute(step.args_from, values), env=env, capture_output=True, text=True)
        if extra.returncode:
            log.write_text(extra.stdout + extra.stderr)
            return extra.returncode, 'args command failed: ' + last_lines(extra.stderr or extra.stdout)
        argv = [*argv, *extra.stdout.split()]
    if step.kind == 'engine':
        kind = step.launcher_kind or ('engine-cpu' if any(arg.startswith('--headless') for arg in argv) else 'engine-gpu')
        prefix = [str(LAUNCHER), '--kind', kind]
        argv = [*prefix, 'timeout', str(step.timeout), *argv]
    with log.open('w') as out:
        out.write('$ ' + shlex.join(argv) + '\n')
        out.flush()
        try:
            # Own process group: a timeout stops the launcher, the engine and a driver's children.
            process = subprocess.Popen(argv, cwd=REPO, env=env, stdout=out, stderr=subprocess.STDOUT,
                                       stdin=subprocess.DEVNULL, start_new_session=True)
            with RUNNING_LOCK:
                RUNNING.add(process.pid)
            EDITOR_WATCH.add(process.pid)
            try:
                code = process.wait(timeout=step.timeout + 600)
            except subprocess.TimeoutExpired:
                stop_tree(process)
                out.write('\nsuite: step timed out\n')
                code = 124
            finally:
                with RUNNING_LOCK:
                    RUNNING.discard(process.pid)
                editor = EDITOR_WATCH.remove(process.pid)
            if editor:
                out.write(f'\nsuite: {EDITOR_MARK}: {editor}\n')
                code = EDITOR_EXIT
        except OSError as error:
            out.write(f'\nsuite: {error}\n')
            code = 127
    text = log.read_text(errors='replace').split('\n', 1)[-1]
    return code, text


RUNNING = set()
RUNNING_LOCK = threading.Lock()


def stop_children(*_):
    """Steps run in their own process groups; stop them all when the suite itself is stopped."""
    with RUNNING_LOCK:
        groups = list(RUNNING)
    for pid in groups:
        tree = Tree(pid)
        tree.signal(signal.SIGTERM)
        tree.close()
    os._exit(130)


def run_probe(name, recipe, context):
    started = time.time()
    result = {'probe': name, 'release': context['values'].get('release')}
    if isinstance(recipe, NoRecipe):
        result.update(status='no recipe', reason=recipe.reason, summary=recipe.reason, seconds=0)
        return result
    work = context['work_root']/name
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    values = dict(context['values'], probe=str(PROJECTS/name), work=str(work),
                  runs=str(CACHE/'validation/runs'/name/context['values']['label']))
    # Explicit project placeholders also cover drivers and shell-wrapped commands.
    if any(not step.literal and '{project}' in repr((step.argv, step.env, step.args_from)) for step in recipe):
        values['project'] = str(stage_project(PROJECTS/name, work) or PROJECTS/name)
    steps, summaries, verdicts, status, stopped = [], [], [], None, None
    continued = []
    for index, step in enumerate(recipe, 1):
        # Legacy aggregate fields cover the same prefix older suites reached. Every step also
        # records its own status and counts, including profiles after that prefix.
        after_stop = stopped is not None
        step_summaries, step_verdicts = [], []
        log = work/f'step{index:02d}-{step.kind}.log'
        code, text = run_step(step, values, log, context['env'])
        argv = step_argv(step, values)
        record = {'kind': step.kind, 'exit': code, 'log': str(log),
                  'command': shlex.join(argv)[:COMMAND_LIMIT]}
        if step.kind in ('compare', 'identical'):
            record['step'] = step_id(argv, values['label'])
        steps.append(record)
        if code == EDITOR_EXIT and EDITOR_MARK in text:
            status, stopped = 'fail', stopped or index
            record['editor'] = True
            record['status'] = 'fail'
            summaries.append(f'step {index} ({step.kind}) launched the Unity Editor: '
                             + text.rsplit(EDITOR_MARK+': ', 1)[-1].strip()[:200])
            break
        if step.kind in ('compare', 'identical'):
            summary = (measurement(text) if step.verdict == 'none' else
                       matched_summary(text, step.summary) if step.summary else last_lines(text))
            step_summaries.append(summary)
            measures = image_measures(text)
            if measures:
                record['images'] = measures
            if code not in step.ok or missing_capture(text):
                step_verdicts.append(False)
            elif step.verdict == 'summary':
                step_verdicts.append(summary_verdict(text))
            elif step.verdict == 'differences':
                step_verdicts.append(differences_verdict(text))
            elif step.verdict == 'none':
                step_verdicts.append(None)
            else:
                step_verdicts.append(True)
            record['verdict'] = step_verdicts[-1]
        elif code not in step.ok:
            status, stopped = 'fail', stopped or index
            step_summaries.append(f'step {index} ({step.kind}) exited {code}: {last_lines(text)}')
        record['status'] = ('fail' if code not in step.ok or any(v is False for v in step_verdicts)
                            else 'report' if any(v is None for v in step_verdicts) else 'pass')
        record['summary'] = ' || '.join(step_summaries)
        record['failures'] = count_failures(record['summary'])
        if after_stop:
            continued.extend(step_summaries)
        else:
            summaries.extend(step_summaries)
            verdicts.extend(step_verdicts)
    if status is None:
        if any(v is False for v in verdicts):
            status = 'fail'
        elif any(v is None for v in verdicts):
            status = 'report'
        else:
            status = 'pass'
    if name in NOTES:
        summaries.append('partial: ' + NOTES[name])
        result['note'] = NOTES[name]
    result.update(status=status, failed_step=stopped, failures=count_failures('\n'.join(summaries)),
                  seconds=round(time.time() - started, 1), summary=' || '.join(summaries)[:1000],
                  checks={'passed': sum(v is True for v in verdicts), 'failed': sum(v is False for v in verdicts),
                          'report': sum(v is None for v in verdicts), 'total': len(verdicts)},
                  images=collect_images(steps), steps=steps, continuation_summary=' || '.join(continued))
    return result


def note_checkout_writes(result, written):
    """Fail a probe whose run wrote into the checkout's tests/projects/<probe> (`written`, from
    checkout_writes): probes run on copies of their projects (tests/probe_paths.py project_copy)."""
    if not written:
        return result
    shown = ', '.join(written[:5]) + (f' and {len(written)-5} more' if len(written) > 5 else '')
    return dict(result, status='fail', checkout_writes=written,
                summary=f'wrote into the checkout: {shown} || {result.get("summary", "")}'[:1000])


def discover():
    return sorted(path.name for path in PROJECTS.iterdir() if (path/'Reference').is_dir())


def managed_for(cli):
    try:
        return snapshot_managed_for(cli)
    except ValueError as error:
        raise SystemExit(f'suite: {error}') from error


def make_runtime(root, cli, managed):
    """Keep this suite's reference to a shared, immutable matching runtime."""
    return snapshot_runtime(cli, managed, root/'runtime')


def default_cli():
    if os.environ.get('UNBOUND'):
        return Path(os.environ['UNBOUND'])
    selected = subprocess.run([sys.executable, str(REPO/'tools/build.py'), '--print-env'], cwd=REPO,
                              capture_output=True, text=True)
    if selected.returncode:
        return None
    return Path(json.loads(selected.stdout)['CARGO_TARGET_DIR'])/'release/unbound'


def promote(summary):
    baseline = AGENTS/'baseline'
    value = json.loads(summary.read_text())
    reference = Path(value['work'])/'runtime' if value.get('work') else None
    if (reference is None or not reference.exists()) and value.get('runtime_snapshot'):
        reference = Path(value['runtime_snapshot'])
    if reference is not None:
        if not reference.exists():
            raise ValueError(f'cannot promote: recorded runtime is no longer available: {reference}')
        retain(reference, summary.parent/'runtime')
        retain(reference, baseline/'runtime', replace=True)
    baseline.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(summary, baseline/'summary.json')
    record_durations(value, baseline/DURATIONS)
    print(f'suite: baseline is now {summary}')


# The probe durations of the last promoted baselines, oldest first, in the baseline's directory.
# tools/agents/postland.py times a check by the shortest complete run among the recent ones, so
# that one baseline that ran beside other heavy work does not stretch its limit.
DURATIONS = 'durations.json'
DURATIONS_KEPT = 5


def record_durations(summary, path):
    """Adds a promoted summary's probe durations to `path` (a new entry for a label promoted
    again), keeping the last DURATIONS_KEPT. An unreadable file is started again: it is derived
    from the summaries, and a duration missing from it only leaves a limit as it was."""
    entry = {'label': summary.get('label'),
             'probes': {name: {key: probe.get(key) for key in ('seconds', 'release', 'status')}
                        for name, probe in summary.get('probes', {}).items() if isinstance(probe, dict)}}
    try:
        kept = json.loads(path.read_text())['baselines']
        kept = [item for item in kept if isinstance(item, dict) and item.get('label') != entry['label']]
    except (OSError, ValueError, KeyError, TypeError):
        kept = []
    atomic_json(path, {'baselines': [*kept, entry][-DURATIONS_KEPT:]})


def default_jobs():
    try:
        return json.loads(LIMITS.read_text()).get('engine_slots', 2) + 2
    except (OSError, ValueError):
        return 4


FAILURE_COUNT = re.compile(r'''\b(\d+) (?:of \d+ values differ\b|(?:record\(s\) )?(?:differences|differ|failures|failed|missing|extra))\b'''
                           r'''|["']?(?:differences|failures|failed|missing|extra)["']?:\s*(\d+)''')
FAILED_STEP = re.compile(r'(?:^|\|\| )step (\d+) \(')


def counted(text):
    """Every count the failure rule reads in a summary, in the summary's order."""
    return [int(a or b) for a, b in FAILURE_COUNT.findall(text or '')]


def count_failures(text):
    return sum(counted(text))


def covered(old, new, accepted):
    """Whether the accepted entries cover every count that rose between two records' summaries:
    each risen count was exactly an entry's baseline count and is at most its accepted count. A
    summary with other counts than before (cut short, another format) is never covered."""
    before, after = counted(old.get('summary')), counted(new.get('summary'))
    risen = [(a, b) for a, b in zip(before, after) if b > a]
    return (len(before) == len(after) and bool(risen)
            and all(any(entry['baseline'] == a and b <= entry['accepted'] for entry in accepted) for a, b in risen))


def failed_step(result):
    """The index of the step that stopped a probe, or None (older summaries: from the text)."""
    if 'failed_step' in result:
        return result['failed_step']
    found = FAILED_STEP.search(result.get('summary', ''))
    return int(found[1]) if found else None


def worse(old, new, accepted=()):
    """Why a probe that failed before fails worse now (None if it does not): a step that ran before
    fails now, fewer checks pass or more fail, or its comparators count more failures and the
    probe's accepted entries for this baseline (`accepted`) do not cover the rise."""
    for index, (a, b) in enumerate(zip(old.get('steps', []), new.get('steps', [])), 1):
        if 'status' not in a or 'status' not in b:
            continue
        if a['status'] != 'fail' and b['status'] == 'fail':
            return f'step {index} now fails'
        if b.get('failures', 0) > a.get('failures', 0) and not covered(a, b, accepted):
            return f'step {index} counts {b["failures"]} failures, was {a.get("failures", 0)}'
    old_step, new_step = failed_step(old), failed_step(new)
    if new_step is not None and (old_step is None or new_step < old_step):
        return f'now fails at step {new_step}'
    if old_step is not None and (new_step is None or new_step > old_step):
        return None  # it gets further: checks it never reached before are not a regression
    old_checks, new_checks = old.get('checks') or {}, new.get('checks') or {}
    if new_checks.get('failed', 0) > old_checks.get('failed', 0):
        return f'{new_checks["failed"]} failing checks, was {old_checks.get("failed", 0)}'
    if new_checks.get('passed', 0) < old_checks.get('passed', 0):
        return f'{new_checks["passed"]} passing checks, was {old_checks["passed"]}'
    if 'failures' in old and 'failures' in new:
        before, after = old['failures'], new['failures']
    else:  # older summaries: count what the stored (truncated) summary still shows
        before, after = count_failures(old.get('summary')), count_failures(new.get('summary'))
    if after > before and not covered(old, new, accepted):
        return f'{after} counted failures, was {before}'
    return None


def run_label(summary):
    """The {label} value of a summary's run, which its recipes received ('suite-<label>')."""
    return 'suite-' + summary['label'] if summary.get('label') else None


def compare_runs(current, previous, accepted=None):
    """Lines describing what changed since the previous summary; and whether a failure is new or
    an earlier failure got worse. `accepted` is accepted_counts() of the probes: a rise that the
    entries declared against this very baseline run cover is listed as accepted, with their
    reasons, instead of worse; entries against another baseline are listed as stale and an
    unusable declaration counts as a regression."""
    lines, regressed = [], False
    before = previous.get('probes', {})
    for name, result in sorted(current['probes'].items()):
        old = before.get(name)
        entries = (accepted or {}).get(name, [])
        if isinstance(entries, str):
            lines.append(f'invalid   {name}: {entries}')
            entries, regressed = [], True
        applying = [entry for entry in entries if entry['against'] == previous.get('label')]
        if old is None:
            lines.append(f'new       {name}: {result["status"]}')
            regressed |= result['status'] == 'fail'
        elif old['status'] != result['status']:
            lines.append(f'changed   {name}: {old["status"]} -> {result["status"]}')
            regressed |= result['status'] == 'fail'
        elif result['status'] == 'fail' and worse(old, result, applying):
            lines.append(f'worse     {name}: {worse(old, result, applying)}\n'
                         f'       was {old.get("summary", "")[:150]}\n'
                         f'       ->  {result.get("summary", "")[:150]}')
            regressed = True
        elif result['status'] == 'fail' and worse(old, result):
            rises = {a for step, was in zip(result.get('steps', [result]), old.get('steps', [old]))
                     for a, b in zip(counted(was.get('summary')), counted(step.get('summary'))) if b > a}
            reasons = '; '.join(entry['reason'] for entry in applying if entry['baseline'] in rises)
            lines.append(f'accepted  {name}: {worse(old, result)} ({ACCEPTED_FILE}: {reasons})\n'
                         f'       was {old.get("summary", "")[:150]}\n'
                         f'       ->  {result.get("summary", "")[:150]}')
        elif old.get('summary') != result.get('summary') and result['status'] != 'no recipe':
            lines.append(f'summary   {name}: {old.get("summary", "")[:150]}\n'
                         f'       ->  {result.get("summary", "")[:150]}')
        for entry in entries:
            if entry not in applying:
                lines.append(f'stale     {name}: the {ACCEPTED_FILE} entry against {entry["against"]} does not '
                             f'apply to this baseline ({previous.get("label")}); withdraw it')
        labels = (run_label(previous), run_label(current))
        images = images_worse(old, result, labels) if old is not None else []
        if images:
            lines.append(f'images    {name}: ' + '; '.join(images[:8])
                         + (f'; and {len(images) - 8} more' if len(images) > 8 else ''))
            regressed = True
        gone, added, changed = images_unmatched(old, result, labels) if old is not None else ([], [], [])
        if gone or added or changed:
            # Listed, not judged: a baseline step without a counterpart in this run (an earlier
            # failure is listed above), a step measured for the first time; a step paired under a
            # changed command is judged above.
            lines.append(f'unmatched {name}: ' + '; '.join(
                [f'baseline step {sid} has no counterpart in this run' for sid in gone]
                + [f'step {sid} has no baseline' for sid in added]
                + [f'step {b} compared with baseline step {a} (command changed)' for a, b in changed]))
    for name in sorted(set(before) - set(current['probes'])):
        lines.append(f'gone      {name} (was {before[name]["status"]})')
    return lines, regressed


def argument_parser():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--cli', type=Path, help='the unbound executable (default: $UNBOUND, else this '
                        "checkout's release build)")
    parser.add_argument('--label', help='run name (default: date-time and short commit)')
    parser.add_argument('--release', help='override every probe release (default: '
                        '$UNBOUND_PROBE_UNITY_VERSION, else each project version, else tests/probe_paths.py)')
    parser.add_argument('--only', help='comma-separated probe names')
    parser.add_argument('--jobs', type=int, default=default_jobs())
    parser.add_argument('--against', type=Path, help='earlier summary.json or its directory '
                        '(default: ~/.cache/unbound/agents/baseline/ when it exists; "none" for no comparison)')
    parser.add_argument('--update-baseline', action='store_true', help='copy this summary to agents/baseline/')
    parser.add_argument('--promote', metavar='LABEL', help="make run LABEL's summary the baseline; run nothing")
    parser.add_argument('--list', action='store_true', help='print each probe and its recipe, run nothing')
    return parser


def main():
    parser = argument_parser()
    args = parser.parse_args()
    if args.promote:
        summary = AGENTS/'suite'/args.promote/'summary.json'
        if not summary.is_file():
            parser.error(f'no summary for run {args.promote}: {summary}')
        if json.loads(summary.read_text()).get('only'):
            parser.error(f'run {args.promote} ran only some probes (--only); promote a full run')
        promote(summary)
        return 0

    probes = discover()
    if args.only:
        wanted = args.only.split(',')
        unknown = sorted(set(wanted) - set(probes))
        if unknown:
            parser.error('not a probe with a Reference/: ' + ', '.join(unknown))
        probes = [name for name in probes if name in wanted]
    releases = {name: args.release or probe_release(f'tests/projects/{name}', REPO) for name in probes}
    tables = {release: recipes(release) for release in set(releases.values())}
    table = {name: recipe_for(name, tables[releases[name]], releases[name]) for name in probes}
    if args.list:
        for name in probes:
            recipe = table[name]
            if isinstance(recipe, NoRecipe):
                print(f'{name}: no recipe: {recipe.reason}')
            else:
                print(f'{name} ({releases[name]}):' + (f' ({GATE_FILE})' if recipe and recipe[0].literal else ''))
                for step in recipe:
                    print(f'    {step.kind:8} {shlex.join(step.argv)[:200]}')
        return 0
    if args.update_baseline and args.only:
        parser.error('--update-baseline needs a full run, not --only')
    try:
        require_process_watch()
    except RuntimeError as error:
        parser.error(str(error))
    cli = args.cli or default_cli()
    if not cli:
        parser.error('give --cli or set UNBOUND')
    cli = cli.resolve()
    if not os.access(cli, os.X_OK):
        parser.error(f'not an executable: {cli}')
    managed = managed_for(cli)
    commit = subprocess.run(['git', 'rev-parse', '--short=10', 'HEAD'], cwd=REPO, capture_output=True,
                            text=True).stdout.strip()
    label = args.label or f'{datetime.datetime.now():%Y%m%d-%H%M%S}-{commit}-{os.getpid()}-{time.time_ns()}'
    if Path(label).name != label:
        parser.error('label must be a single directory name')
    summary_dir = AGENTS/'suite'/label
    work_root = CACHE/'validation/suite'/label
    if summary_dir.exists() or work_root.exists():
        parser.error(f'label {label} was used already: choose another')
    work_root.mkdir(parents=True)
    summary_dir.mkdir(parents=True)
    runtime = make_runtime(work_root, cli, managed)
    cli, managed = runtime/'unbound', runtime/'managed'
    libraries = str(managed)
    if os.environ.get('LD_LIBRARY_PATH'):
        libraries += os.pathsep+os.environ['LD_LIBRARY_PATH']
    env = dict(os.environ, UNBOUND=str(cli), UNBOUND_CLI=str(cli), UNBOUND_MANAGED_DIR=str(managed),
               UNBOUND_RUNTIME=str(runtime), LD_LIBRARY_PATH=libraries, PYTHONDONTWRITEBYTECODE='1',
               **{NO_EDITOR: '1'})
    env['PATH'] = probe_path(env, AGENTS/'python')
    env = refresh_display_env(env, default_display=':0')
    context = {'work_root': work_root, 'env': env,
               'values': {'cli': str(cli), 'managed': str(managed), 'runtime': str(runtime), 'repo': str(REPO),
                          'projects': str(PROJECTS), 'label': run_label({'label': label}),
                          'python': python_with_pil()}}

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, stop_children)
    print(f'suite: {len(probes)} probes, {args.jobs} at a time; cli {cli}; work {work_root}', flush=True)
    started = time.time()
    results = {}
    lock = threading.Lock()
    # What the checkout's probe projects held before the run: no run may write into them.
    checked = PROJECTS.relative_to(REPO).as_posix()
    before = checkout_state(REPO, (checked,))
    from probe_schedule import parallel_groups
    def exclusive(name):
        spec = gate_spec(PROJECTS/name/GATE_FILE)
        return isinstance(spec, dict) and spec.get('exclusive', False)

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        for group in parallel_groups(probes, exclusive):
            futures = {pool.submit(run_probe, name, table[name], dict(context,
                        env=dict(env, UNBOUND_PROBE_UNITY_VERSION=releases[name]),
                        values=dict(context['values'], release=releases[name]))): name for name in group}
            for future in concurrent.futures.as_completed(futures):
                name = futures[future]
                try:
                    result = future.result()
                except Exception as error:  # a broken recipe must not stop the other probes
                    result = {'probe': name, 'status': 'fail', 'failed_step': 0, 'seconds': 0,
                              'summary': f'suite error: {error!r}'}
                result = note_checkout_writes(result, checkout_writes(REPO, before, (f'{checked}/{name}',)))
                with lock:
                    results[name] = result
                    print(f'{result["status"]:9} {name:26} {result["seconds"]:6.0f}s  {result["summary"][:220]}',
                          flush=True)

    written = checkout_writes(REPO, before, (checked,))
    counts = {status: sum(r['status'] == status for r in results.values())
              for status in ('pass', 'fail', 'report', 'no recipe')}
    summary = {'label': label, 'release': next(iter(set(releases.values()))) if len(set(releases.values())) == 1 else None,
               'releases': releases, 'only': args.only, 'commit': commit, 'cli': str(cli), 'managed': str(managed),
               'work': str(work_root), 'runtime_snapshot': str(runtime.resolve()),
               'started': datetime.datetime.fromtimestamp(started).isoformat(timespec='seconds'),
               'seconds': round(time.time() - started), 'counts': counts,
               'probes': {name: results[name] for name in sorted(results)}, 'checkout_writes': written}
    (summary_dir/'summary.json').write_text(json.dumps(summary, indent=2)+'\n')
    print(f'suite: {counts["pass"]} pass, {counts["fail"]} fail, {counts["report"]} report, '
          f'{counts["no recipe"]} no recipe in {summary["seconds"]}s; {summary_dir/"summary.json"}', flush=True)

    against = args.against or (AGENTS/'baseline' if (AGENTS/'baseline/summary.json').is_file() else None)
    if against and str(against) == 'none':
        against = None
    regressed = counts['fail'] > 0
    if against:
        path = against/'summary.json' if against.is_dir() else against
        previous = json.loads(path.read_text())
        if args.only:
            previous['probes'] = {k: v for k, v in previous.get('probes', {}).items() if k in results}
        changes, regressed = compare_runs(summary, previous, accepted_counts(results))
        print(f'suite: against {path}: ' + (f'{len(changes)} change(s)' if changes else 'no changes'))
        for line in changes:
            print('  ' + line)
    if written:
        regressed = True
        print(f'suite: the run wrote into the checkout\'s {checked} (probes run on copies of their '
              'projects, tests/probe_paths.py project_copy):', file=sys.stderr)
        for line in written:
            print('  ' + line, file=sys.stderr)
    if args.update_baseline:
        promote(summary_dir/'summary.json')
    if task_owner()['branch'] in ('', 'main'):
        release_reference(runtime, automatic=True)
    try:
        cleanup(days=1/24, repo=REPO)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'suite: runtime cleanup deferred: {error}', file=sys.stderr)
    return 1 if regressed else 0


if __name__ == '__main__':
    raise SystemExit(main())
