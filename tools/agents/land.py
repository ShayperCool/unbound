#!/usr/bin/env python3
"""Land the current worktree branch on main: lock, rebase, oracle guard, gate, fast-forward.

Run from a worker worktree with everything committed:

    python3 tools/agents/land.py --check --probe 'python3 tests/projects/foo/run.py ...'
    python3 tools/agents/land.py         --probe 'python3 tests/projects/foo/run.py ...'

--check runs the gate on the current tree without the lock and without merging, including the
automatic checks that trains leave to the post-land checker. A pass is remembered per tree and
probe list; a train does not reuse it for a code change. Landing registers the branch and its probes in a queue.
The machine-wide lock holder rebases queued branches in order and runs one combined gate in
an integration worktree. On pass it fast-forwards main through every branch and pushes once.
Conflicts reject only their branch. A failed train is bisected to land the passing prefix;
each caller waits for its own result and receives its gate log. A single queued branch keeps
its original worktree and warm build target.
If another caller for this repository is already selecting checks, a ready caller allows
up to five seconds for it to register before taking the land lock. A lone caller proceeds
immediately.

Before queueing and again on the candidate tree, --probe checks shell syntax, simple
command names, literal Python/shell script paths and literal suite selections. Compound
commands, expansions and build outputs are left to the actual probe after the build.
Before joining the queue, the caller runs standalone Python unit tests declared in the
affected probes' fast_commands. These checks retain their post-land coverage on main.


Gate:
  - the oracle guard (tools/agents/oracle_guard.py);
  - the release build, which generates compatibility stubs at build time into
    target/managed-build/generated-stubs/<family>/ and fails on "WITHOUT compatibility stubs";
  - when managed/, the compatibility profile or this gate changed: `$UNBOUND gen-stubs` with the
    gate's own build, which verifies the hand-written code builds without stubs and generates
    cleanly against the canonical API reference without modifying the checkout;
  - API declarations, attribute lookups and API tooling tests in that managed step;
  - managed unit tests, where only failures not listed in known-test-failures.txt count;
  - Rust tests of the touched crates, with their own log (<gate log>.rust-tests.log), at the same
    time as the API checks and managed tests: after the build's runtime is frozen for the probes
    and after gen-stubs, because `cargo test` may relink the build and build scripts watch
    managed/. The first failing of the two lanes stops the other;
  - the checkout stays as it was: a gate step that writes into it fails the gate, with every
    file it created, changed or removed listed (probes and tests run on copies of their projects,
    tests/probe_paths.py project_copy);
  - each --probe command, in a bounded parallel driver pool with exclusive recipe barriers,
    which must exit 0. $UNBOUND names the built CLI and
    $UNBOUND_PROBE_UNITY_VERSION the release: the exported value, else the release of the probe
    projects the command names (their ProjectSettings/ProjectVersion.txt), else the default of
    tests/probe_paths.py (6000.0.71f1). Probe steps share the suite's Editor launch guard.
    Guarded probes require Linux /proc and pidfd support; unsupported platforms fail explicitly.
Automatic checks select affected probes through their files and gate.json engine_paths, plus
static/short fast_commands on every code landing. Each train unites its branch selections and
runs them in bounded parallel groups within one printed 600s budget, at most 300s per check.
Exclusive recipes remain barriers. Each automatic check gets a separate log. When nothing else
failed, checks stopped by a time limit run once more after the batch, a few at a time, with
the same 300s limit; failing again fails the gate. Explicit --probe commands
retain their existing time limits. Suite recipes keep the sheriff baseline's regression policy.
Train gates under the land lock record the automatic checks with each landed branch instead of
running them; tools/agents/postland.py runs them on the new main after landing. --check runs
them in its gate. Changes that touch only Markdown/docs skip the build and tests. --full forces every step
(all Rust crates).

Exit codes:
  0  ok
  2  usage or state error
  3  conflict with main: run `git rebase main`, resolve, re-test, land again
  4  refused by the oracle guard
  5  gate failed
"""
import argparse
import contextlib
import concurrent.futures
import datetime
import fcntl
import fnmatch
import hashlib
import io
import json
import mmap
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time
import threading
import tomllib
import xml.etree.ElementTree as ET

GATE_VERSION = '8'
# Driver concurrency only; each driver still admits its heavy jobs through the shared pool.
EXPLICIT_PROBE_WORKERS = 16
AUTO_PROBE_BUDGET_SECONDS = 600
AUTO_PROBE_TIMEOUT_SECONDS = 300
# The job runner's engine pool when job-limits.json does not say (its own default).
DEFAULT_ENGINE_SLOTS = 2
AUTO_SELECTION_TIMEOUT_SECONDS = 10
# Exit code of an automatic check stopped by its time limit or by the exhausted shared budget.
TIME_LIMIT_EXIT = 124
STATE = Path(os.environ.get('XDG_CACHE_HOME') or Path.home()/'.cache')/'unbound/agents'
LAUNCHER = Path.home()/'.cache/compat/with-heavy-job'
DOCS_ONLY = re.compile(r'(\.md$)|(^docs/)')
GENERATED = 'managed/UnityEngine/Generated'
# What the generated stubs are made from: the hand-written API and the generator (managed/), the
# profile's stub family and platform modules (unbound-compat), and the choice of Unity's files the
# generator reads (the API reference, its download and the command). Gate changes exercise this step too.
STUB_INPUTS = re.compile(r'^(managed/|crates/unbound-compat/|crates/unbound-project/src/(?:install|editor_archive|compile)\.rs$'
                         r'|crates/unbound/src/commands\.rs$|tools/agents/(?:land|test_land)\.py$)')
STUB_PROJECT = 'tests/projects/packages'
# A change of the public type inventory (a hand-written Unity type added, removed or changed) must
# land with its default-state rows: the gate compares the built inventory with the base's reference
# (`run.py inventory`, no Editor or engine run) and then runs the probe's check inside the gate.
INVENTORY_PROBE = 'python3 tests/projects/defaultstate/run.py check'
INVENTORY_CHANGED = 3
HERE = Path(__file__).resolve().parent
CATALOG_SOURCE = (HERE/'probe_catalog.py').read_text()
from probe_runtime import (RELEASE_VARIABLE, default_release, probe_release, NO_EDITOR, probe_path,
                           EDITOR_WATCH, EDITOR_MARK, EDITOR_EXIT, PROBE_DIR, require_process_watch, stop_tree,
                           checkout_state, checkout_writes, refresh_display_env)
from probe_schedule import parallel_groups
from runtime_snapshot import snapshot_runtime, pin_main, atomic_json, release_reference
from slot import changed_paths, hidden_index_paths, inside_any, live_process_paths, slot_root


def integration_root():
    return slot_root().parent/'land-trains'


def die(code, message):
    print('land: ' + message, file=sys.stderr, flush=True)
    raise SystemExit(code)


def git(*args, cwd=None, check=True):
    result = subprocess.run(['git', *args], cwd=cwd, capture_output=True, text=True)
    if check and result.returncode:
        die(2, f'git {" ".join(args)} failed:\n{result.stderr.strip()}')
    return result.stdout.strip()


def main_worktree(cwd=None):
    path = None
    for line in git('worktree', 'list', '--porcelain', cwd=cwd).splitlines():
        if line.startswith('worktree '):
            path = Path(line[len('worktree '):])
        elif line == 'branch refs/heads/main':
            return path
    return None


def require_clean(where, label, allow_untracked=False):
    dirty = [line for line in git('--no-optional-locks', 'status', '--porcelain', '--untracked-files=all',
                                 '--ignore-submodules=none', cwd=where).splitlines()
             if not (allow_untracked and line.startswith('??'))]
    if dirty:
        listing = '\n  '.join(dirty[:20])
        die(2, f'{label} has uncommitted or untracked files (commit them, delete them or add them '
               f'to .gitignore; untracked sources would pass here and break main):\n  {listing}')

    if hidden_index_paths(where):
        die(2, f'{label} has tracked paths hidden by index flags; preserve any work and clear the flags first')


def stamp():
    return f'{datetime.datetime.now():%F %T}'


def tail(log, lines=30):
    text = log.read_text(errors='replace').splitlines()
    return '\n'.join(text[-lines:])


PYTHON = re.compile(r'python(?:3(?:\.\d+)?)?')
PYTHON_FLAGS = ('-u', '-B', '-I', '-E', '-s', '-S', '-q', '-O', '-OO')


def suite_arguments(command):
    """Recognize a simple suite invocation; mentioning it in another command is no coverage."""
    try:
        argv = shlex.split(command, comments=True)
    except ValueError:
        return None
    if any(token in argv for token in (';', '&&', '||', '|')):
        return None
    if argv and argv[0] == 'tools/agents/suite.py':
        return argv[1:]
    if argv and PYTHON.fullmatch(Path(argv[0]).name):
        index = 1
        while index < len(argv) and argv[index] in PYTHON_FLAGS:
            index += 1
        if index < len(argv) and argv[index] == 'tools/agents/suite.py':
            return argv[index+1:]
    return None


def suite_coverage(command, fallback_release):
    """Credit only an executing suite's effective final selection and release."""
    from suite import argument_parser
    argv = suite_arguments(command)
    if argv is None:
        return set()
    try:
        with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
            args, unknown = argument_parser().parse_known_args(argv)
    except SystemExit:
        return set()
    if unknown or args.list or args.promote or not args.only:
        return set()
    return {(name, args.release or fallback_release) for name in args.only.split(',')}


def simple_command(command):
    """Only inspect literal, standalone invocations. Never evaluate shell expressions."""
    if any(c in command for c in '\n|&;()<>`'):
        return []
    try:
        # shlex's comment mode also truncates a hash inside an unquoted path.
        argv = shlex.split(command)
        for i, word in enumerate(argv):
            if word.startswith('#'):
                return argv[:i]
        return argv
    except ValueError:
        return []


def python_arguments(argv):
    args = argv[1:]
    while args and args[0] in (*PYTHON_FLAGS, '-W', '-X'):
        skip = 2 if args[0] in ('-W', '-X') else 1
        args = args[skip:]
    return args


def unit_check(command):
    """Other fast checks may call the newly built CLI, e.g. doctor or api-check."""
    argv = simple_command(command)
    if not argv or not PYTHON.fullmatch(Path(argv[0]).name):
        return False
    args = python_arguments(argv)
    return args[:2] == ['-m', 'unittest'] or bool(args and Path(args[0]).match('test_*.py'))


def has_expansion(word):
    return any(c in word for c in '$~*?[')


def validate_suite(worktree, argv, label):
    """Parse a literal suite invocation strictly. Coverage inference tolerates unknown options."""
    from suite import argument_parser
    if not argv or (worktree/argv[0]).resolve() != (worktree/'tools/agents/suite.py').resolve():
        return
    # Only --jobs needs integer conversion. Let the real suite parse its
    # expanded count while we still check static names and option syntax.
    options = argv[1:]
    for i, word in enumerate(options):
        if has_expansion(word):
            if word.startswith('--jobs='):
                options[i] = '--jobs=1'
            elif i and options[i-1] == '--jobs':
                options[i] = '1'
    errors = io.StringIO()
    try:
        with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
            parser = argument_parser()
            args, unknown = parser.parse_known_args(options)
            if any(not has_expansion(arg) for arg in unknown):
                parser.error('unrecognized arguments: ' + ' '.join(unknown))
    except SystemExit as exit:
        if exit.code:
            die(2, f'{label}: {errors.getvalue().strip()}')
        return  # --help
    if args.promote or args.only is None:
        return
    if args.update_baseline and not args.list:
        die(2, f'{label}: --update-baseline needs a full run')
    projects = worktree/'tests/projects'
    for name in args.only.split(','):
        if has_expansion(name):
            continue
        if not name or Path(name).name != name or not (projects/name/'Reference').is_dir():
            die(2, f'{label}: no probe with a Reference/ directory: {name}')


def validate_probes(worktree, probes, environment=None):
    """Catch mistakes before waiting for a train or building a candidate."""
    def literal(word):
        return not has_expansion(word) and not Path(word).is_relative_to('target')

    for index, command in enumerate(probes, 1):
        label = f'--probe {index} ({command!r})'
        if not any(line.strip() and not line.lstrip().startswith('#') for line in command.splitlines()):
            die(2, f'{label}: empty command')
        syntax = subprocess.run(['/bin/sh', '-n', '-c', command], cwd=worktree, env=environment,
                                capture_output=True, text=True)
        if syntax.returncode:
            die(2, f'{label}: {syntax.stderr.strip()}')
        argv = simple_command(command)
        while argv and re.match(r'(?!PATH=)[A-Za-z_][A-Za-z_0-9]*=', argv[0]):
            argv = argv[1:]
        if not argv or '=' in argv[0] or not literal(argv[0]):
            continue
        if '/' in argv[0]:
            # Some shells report any existing path for command -v, even directories.
            path = worktree/argv[0]
            if not path.is_file() or not os.access(path, os.X_OK):
                die(2, f'{label}: no executable at {path}')
        # Ask the same shell used at execution so builtins and PATH work alike.
        elif subprocess.run(['/bin/sh', '-c', 'command -v -- "$1"', 'sh', argv[0]],
                            cwd=worktree, env=environment, capture_output=True).returncode:
            die(2, f'{label}: command not found: {argv[0]}')
        interpreter = Path(argv[0]).name
        python = PYTHON.fullmatch(interpreter)
        script = argv
        if python or interpreter in ('sh', 'bash', 'dash'):
            args = python_arguments(argv) if python else argv[1:]
            if args and args[0] == '--':
                args = args[1:]
            if args and not args[0].startswith('-') and literal(args[0]):
                path = worktree/args[0]
                if not path.is_file() and not (python and (path/'__main__.py').is_file()):
                    die(2, f'{label}: no script at {path}')
            script = args
        validate_suite(worktree, script, label)


def candidate_recipes(worktree, requested):
    """Resolve recipes in guarded candidate interpreters with one shared planning budget."""
    if not requested:
        return {}
    source = worktree/'tools/agents/suite.py'
    if not source.is_file():  # Partial repositories used by the metadata unit controls.
        source = HERE/'suite.py'
    helper = worktree/'tools/agents/probe_catalog.py'
    helper_command = ([sys.executable, str(helper)] if helper.is_file() else
                      [sys.executable, '-c', CATALOG_SOURCE])
    require_process_watch()
    print(f'land: recipe selection: {len(requested)} probes, '
          f'budget {AUTO_SELECTION_TIMEOUT_SECONDS}s', flush=True)
    groups, catalog = {}, {}
    for name, release in requested:
        groups.setdefault(release, []).append((name, release))
    deadline = time.monotonic()+AUTO_SELECTION_TIMEOUT_SECONDS
    for release, group in groups.items():
        remaining = deadline-time.monotonic()
        if remaining <= 0:
            die(2, 'candidate recipe selection exhausted its planning budget')
        environment = dict(os.environ, **{NO_EDITOR: '1', RELEASE_VARIABLE: release})
        environment.pop('UNBOUND_LAND_GATE', None)  # Planning never claims a heavy-job gate lease.
        process = subprocess.Popen([*helper_command, str(source), str(worktree/'tests/projects')], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   env=environment, start_new_session=True)
        EDITOR_WATCH.add(process.pid)
        timed_out = False
        try:
            try:
                output, errors = process.communicate(json.dumps(group).encode(), timeout=remaining)
            except subprocess.TimeoutExpired:
                timed_out = True
                stop_tree(process)
                output, errors = process.communicate()
        except BaseException:
            stop_tree(process)
            raise
        finally:
            editor = EDITOR_WATCH.remove(process.pid)
        if timed_out or editor or process.returncode:
            logs = STATE/'selection-logs'
            logs.mkdir(parents=True, exist_ok=True)
            log = logs/f'{os.getpid()}-{time.time_ns()}.log'
            log.write_bytes(output+b'\n'+errors)
            reason = ('timed out' if timed_out else f'{EDITOR_MARK}: {editor}' if editor else f'exit {process.returncode}')
            die(2, f'candidate recipe selection {reason}; full log: {log}')
        try:
            records = json.loads(output)
            if (not isinstance(records, dict) or set(records) != {name for name, _ in group}
                    or any(not isinstance(row, dict) or type(row.get('builtin')) is not bool
                           or row.get('error') is not None and not isinstance(row['error'], str)
                           for row in records.values())):
                raise ValueError('invalid catalog entries')
        except ValueError:
            die(2, 'candidate recipe selection did not return its complete JSON catalog')
        catalog.update(records)
    return catalog


def selection_only_change(worktree, path):
    """Whether a changed probe gate.json differs from its version where the branch left main only in
    engine_paths, which select the probe for other paths' changes and do not change what it runs: it
    does not make its probe touched. A file git cannot compare counts as a change."""
    if not path.startswith('tests/projects/') or not path.endswith('/gate.json'):
        return False
    try:
        base = subprocess.run(['git', '-C', str(worktree), 'merge-base', 'HEAD', 'main'],
                              capture_output=True, text=True, check=True).stdout.strip()
        old = subprocess.run(['git', '-C', str(worktree), 'show', f'{base}:{path}'], capture_output=True, text=True)
        before = json.loads(old.stdout) if old.returncode == 0 else None
        after = json.loads((Path(worktree)/path).read_text())
    except (subprocess.CalledProcessError, ValueError, OSError):
        return False
    if not isinstance(after, dict):
        return False
    # A new file is selection metadata alone only when it holds nothing but engine_paths.
    if before is None:
        return set(after) == {'engine_paths'}
    if not isinstance(before, dict):
        return False
    drop = lambda spec: {key: value for key, value in spec.items() if key != 'engine_paths'}
    return drop(before) == drop(after)


def automatic_probes(worktree, changed, explicit, environment=None, *, preliminary=None):
    """Select touched recipes and short checks, validating recipes in the candidate interpreter."""
    from suite import gate_spec, NoRecipe
    projects = worktree/'tests/projects'
    selected, records = [], []
    seen = {(command, probe_release(command, worktree, environment)) for command in explicit}
    explicit_suites = {pair for command in explicit
                       for pair in suite_coverage(command, probe_release(command, worktree, environment))}
    for project in sorted(projects.iterdir()) if projects.is_dir() else []:
        # Match suite discovery. Support projects and shared fixtures have no Reference/ and
        # can still be checked by the worker's explicit --probe commands.
        if not project.is_dir() or not (project/'Reference').is_dir():
            continue
        name = project.name
        prefix = f'tests/projects/{name}/'
        touched = any(path.startswith(prefix) and not selection_only_change(worktree, path) for path in changed)
        spec = gate_spec(project/'gate.json')
        if isinstance(spec, NoRecipe):
            # Invalid optional metadata cannot silently hide a dependency or fast check.
            die(2, f'{name}: {spec.reason}')
        spec = spec or {}
        dependencies = spec.get('engine_paths', [])
        affected = touched or any(
            path == pattern.rstrip('/') or path.startswith(pattern.rstrip('/')+'/')
            or fnmatch.fnmatchcase(path, pattern)
            for path in changed for pattern in dependencies)
        records.append((name, prefix, touched, affected, spec))
    # A changed probe names in its engine_paths the parts of other probes its scripts use, so that
    # their changes select it (gate_paths.py adds them).
    from gate_paths import undeclared
    edited = {path.split('/')[2] for path in changed if path.startswith('tests/projects/') and path.endswith('/gate.json')}
    edited.update(name for name, _, touched, _, _ in records if touched)
    missing = undeclared(worktree, only=edited) if edited else {}
    if missing:
        die(2, 'gate.json engine_paths lack parts of other probes the probes use (python3 tools/agents/gate_paths.py --write): '
            + '; '.join(f'{name}: {", ".join(entries)}' for name, entries in missing.items()))
    requested = [(name, probe_release(prefix, worktree, environment))
                 for name, prefix, _, affected, _ in records if affected]
    catalog = candidate_recipes(worktree, requested)
    for name, prefix, touched, affected, spec in records:
        release = probe_release(prefix, worktree, environment)
        if affected and preliminary is not None:
            preliminary.extend((name, command, 'unit check', release)
                               for command in spec.get('fast_commands', []) if unit_check(command))
        commands = [(None, 'changed files' if touched else 'engine paths')] if affected else []
        commands.extend((command, 'fast check') for command in spec.get('fast_commands', []))
        for command, reason in commands:
            if command is None:
                # A full declared recipe already supplied verbatim needs no duplicate run.
                declared = spec.get('commands', [])
                release = probe_release(prefix, worktree, environment)
                recipe = catalog[name]
                if recipe.get('error'):
                    die(2, f'{name}: {recipe["error"]}')
                if (name, release) in explicit_suites or (not recipe['builtin'] and declared and all((c, release) in seen for c in declared)):
                    continue
                if not recipe['builtin']:
                    seen.update((command, release) for command in declared)
                command = shlex.join([sys.executable, 'tools/agents/suite.py', '--only', name,
                                      '--jobs', '1', '--label',
                                      f'land-{os.getpid()}-{time.time_ns()}-{name}'])
            if (command, release) not in seen:
                selected.append((name, command, reason))
                seen.add((command, release))
    return selected


def suite_label(argv):
    """The label an executing suite takes: argparse keeps the last --label."""
    label = None
    for position, token in enumerate(argv):
        if token == '--label' and position+1 < len(argv):
            label = argv[position+1]
        elif token.startswith('--label='):
            label = token.split('=', 1)[1]
    return label


def fresh_suite_label(command):
    """(command, new label): a fixed explicit suite label whose output exists gets a new one.

    Train failure isolation and repeated landings run the same explicit command again, and
    suite.py refuses a label it has used. The earlier output stays; this run appends a later
    --label, which the suite's parser takes. Labels made by shell expansion, and commands with
    a trailing comment or a further line that would swallow the appended option, are left
    unchanged."""
    argv = suite_arguments(command)
    if argv is None or '\n' in command or '\r' in command:
        return command, None
    label = suite_label(argv)
    if label is None or re.search(r'[$`*?\[\]{}~\\]', label):
        return command, None
    try:
        if shlex.split(command, comments=True) != shlex.split(command):
            return command, None
    except ValueError:
        return command, None
    import suite
    if not ((suite.AGENTS/'suite'/label).exists() or (suite.CACHE/'validation/suite'/label).exists()):
        return command, None
    fresh = f'{label}-retry-{time.time_ns()}'
    return f'{command} --label {shlex.quote(fresh)}', fresh


def fresh_automatic_label(command):
    """An automatic suite command with a new output label; other commands unchanged."""
    argv = suite_arguments(command)
    if argv is None:
        return command
    name = re.sub(r'^land-\d+-\d+-', '', suite_label(argv) or 'check')
    return shlex.join([sys.executable, 'tools/agents/suite.py', *without_suite_label(argv),
                       '--label', f'land-{os.getpid()}-{time.time_ns()}-{name}'])


def retry_workers():
    """Time-limited automatic checks run again at most this many at a time: the engine pool's
    slot count (job-limits.json engine_slots), so their engine runs do not queue for each other."""
    try:
        slots = json.loads((LAUNCHER.parent/'job-limits.json').read_text())['engine_slots']
    except (OSError, ValueError, KeyError, TypeError):
        return DEFAULT_ENGINE_SLOTS
    return slots if isinstance(slots, int) and not isinstance(slots, bool) and slots >= 1 else DEFAULT_ENGINE_SLOTS


def without_suite_label(argv):
    result, skip = [], False
    for token in argv:
        if skip:
            skip = False
        elif token == '--label':
            skip = True
        elif not token.startswith('--label='):
            result.append(token)
    return result


def automatic_key(command, release):
    """Unite equivalent suite checks independently of interpreter and output directory."""
    argv = suite_arguments(command)
    if argv is not None:
        return ('suite', tuple(without_suite_label(argv)), release)
    return ('command', command, release)


def automatic_checks(worktree, changed, explicit, environment=None, *, full=False, preliminary=None):
    if not full and all(DOCS_ONLY.search(path) for path in changed):
        return []
    selected = automatic_probes(worktree, changed, explicit, environment, preliminary=preliminary)
    return [(name, command, reason, probe_release(f'tests/projects/{name}', worktree, environment))
            for name, command, reason in selected]


def run_preliminary(worktree, checks):
    """Run only on the submitting checkout, before acquiring the integration lock."""
    if not checks:
        return
    log = STATE/'logs'/f'preflight-{os.getpid()}-{time.time_ns()}.log'
    log.parent.mkdir(parents=True, exist_ok=True)
    gate = Gate(worktree, 'main', [], False, log, automatic=automatic_union([checks]))
    gate.env.update(PATH=probe_path(gate.env, STATE/'python'), PYTHONDONTWRITEBYTECODE='1')
    print(f'land: preliminary unit checks, log {log}', flush=True)
    with gate.guard_checkout():
        gate.run_automatic_probes()


def automatic_union(groups, explicit=()):
    seen = {automatic_key(command, release) for command, release in explicit}
    suites = {pair for command, release in explicit for pair in suite_coverage(command, release)}
    selected = []
    for group in groups:
        for row in group:
            key = automatic_key(row[1], row[3])
            covered = key[0] == 'suite' and (row[0], row[3]) in suites
            if key not in seen and not covered:
                selected.append(row)
                seen.add(key)
    return selected


def automatic_limit_key(row):
    """An automatic check's identity for a per-check time limit: probe, command and release. A
    suite command is the same check with or without the frozen baseline (--against), whatever
    its interpreter and label."""
    release = row[3] if len(row) > 3 else None
    argv = suite_arguments(row[1])
    if argv is None:
        return (row[0], 'command', row[1], release)
    kept, skip = [], False
    for token in without_suite_label(argv):
        if skip:
            skip = False
        elif token == '--against':
            skip = True
        elif not token.startswith('--against='):
            kept.append(token)
    return (row[0], 'suite', tuple(kept), release)


def freeze_automatic_baseline(checks):
    """Keep a sheriff promotion during the gate from changing its automatic suite verdicts."""
    if not any(suite_arguments(row[1]) is not None for row in checks):
        return checks
    source = STATE/'baseline/summary.json'
    try:
        data = source.read_bytes()
    except FileNotFoundError:
        data = b'{"probes":{}}'
    snapshot = STATE/'baseline-captures'/(hashlib.sha256(data).hexdigest()+'.json')
    if not snapshot.is_file():
        atomic_json(snapshot, json.loads(data))
    selected = []
    for row in checks:
        argv = suite_arguments(row[1])
        if argv is not None and '--against' not in argv and not any(arg.startswith('--against=') for arg in argv):
            command = shlex.join([sys.executable, 'tools/agents/suite.py', *argv,
                                  '--against', str(snapshot)])
            row = (row[0], command, *row[2:])
        selected.append(row)
    return selected


class LaneStopped(Exception):
    """A gate lane whose commands were stopped because another lane failed: not a failure."""


def known_test_failures():
    """Managed tests listed as failing in tools/agents/known-test-failures.txt."""
    return {line.strip() for line in (HERE/'known-test-failures.txt').read_text().splitlines()
            if line.strip() and not line.startswith('#')}


class Gate:
    def __init__(self, worktree, base, probes, full, log, priority=False, *,
                 changed=None, crates=None, releases=None, environment=None, automatic=None, probe_owners=None):
        self.worktree, self.base, self.probes, self.full, self.log = worktree, base, probes, full, log
        self.env = dict(os.environ if environment is None else environment)
        self.changed, self.crates, self.releases = changed, crates, releases
        self.automatic = automatic
        self.probe_owners = probe_owners
        self.env.pop('UNBOUND_LAND_GATE', None)
        if priority:
            self.env['UNBOUND_LAND_GATE'] = '1'
        self.probe_runtime = None
        self.process_lock = threading.Lock()
        self.processes = set()
        self.cancelled = False
        self.durations = {}
        self.failures = []
        # Driver count for automatic checks (None: EXPLICIT_PROBE_WORKERS) and whether they share
        # the gate's wall-clock budget; the post-land checker sets fewer drivers and no budget.
        self.automatic_workers, self.automatic_budget = None, True
        # Per-check time limits by automatic_limit_key for checks without the shared budget (the
        # post-land checker's recorded durations); others keep AUTO_PROBE_TIMEOUT_SECONDS.
        self.automatic_limits = {}
        # Whether the built public type inventory differs from the base's (check_inventory).
        self.inventory_changed = False

    def note(self, text):
        """A timestamped line in the gate log for phases that are not commands."""
        with self.log.open('a') as out:
            out.write(f'land: {text} {stamp()}\n')

    def step(self, name, command, shell=False, env=None, guard_editor=False, timeout=None, log=None):
        if guard_editor:
            require_process_watch()
        print(f'land: {name} ...', flush=True)
        started = time.time()
        with (log or self.log).open('a') as out:
            shown = command if shell else shlex.join(command)
            out.write(f'\n=== {name}: {shown}\nland: {name}: started {stamp()}\n')
            out.flush()
            with self.process_lock:
                if self.cancelled:
                    return 130
                process = subprocess.Popen(command, cwd=self.worktree, env=env or self.env, shell=shell,
                                           stdout=out, stderr=subprocess.STDOUT,
                                           start_new_session=guard_editor)
                self.processes.add(process)
            if guard_editor:
                EDITOR_WATCH.add(process.pid)
            try:
                code = process.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                stop_tree(process)
                process.wait()
                out.write(f'\nland: automatic probe exceeded its {timeout:.1f}s time budget\n')
                code = 124
            except BaseException:
                if guard_editor:
                    stop_tree(process)
                raise
            finally:
                editor = EDITOR_WATCH.remove(process.pid) if guard_editor else None
                with self.process_lock:
                    self.processes.discard(process)
            if editor:
                out.write(f'\nland: {EDITOR_MARK}: {editor}\n')
                code = EDITOR_EXIT
            out.write(f'\nland: {name}: exit {code} after {time.time() - started:.0f}s, finished {stamp()}\n')
        self.durations[log or self.log] = time.time() - started
        print(f'land: {name}: exit {code} after {time.time() - started:.0f}s', flush=True)
        return code

    def fail(self, name, log=None):
        if self.cancelled:
            # Another lane failed and stopped this one; that lane reports the failure.
            raise LaneStopped(name)
        print(tail(log or self.log), file=sys.stderr)
        die(5, f'gate failed at {name}; full log: {log or self.log}')

    def run_lanes(self, lanes):
        """Run independent gate lanes in threads. The first failure stops the other lanes'
        running commands (later steps there do not start) and is raised here."""
        errors, errors_lock = [], threading.Lock()

        def stop_others():
            with self.process_lock:
                self.cancelled = True
                running = list(self.processes)
            for process in running:
                stop_tree(process)

        def run(lane):
            try:
                lane()
            except BaseException as error:  # SystemExit from die() included
                with errors_lock:
                    errors.append(error)
                    first = len(errors) == 1
                if first:
                    stop_others()

        threads = [threading.Thread(target=run, args=(lane,), daemon=True) for lane in lanes]
        for thread in threads:
            thread.start()
        try:
            for thread in threads:
                while thread.is_alive():
                    thread.join(0.5)
        except BaseException:
            stop_others()
            for thread in threads:
                thread.join()
            raise
        if errors:
            raise next((error for error in errors if not isinstance(error, LaneStopped)), errors[0])

    def run(self):
        self.note('gate started')
        with self.guard_checkout():
            self.steps()
        self.note('gate passed')

    @contextlib.contextmanager
    def guard_checkout(self):
        # No gate step may write into the checkout (probes run on copies of their projects).
        before = checkout_state(self.worktree)
        try:
            yield
        except BaseException:
            try:
                self.check_checkout(before, failing=True)
            except Exception as error:  # the gate's own failure stays the one reported
                print(f'land: the checkout could not be checked after the failure: {error!r}', file=sys.stderr)
            raise
        self.check_checkout(before)

    def check_checkout(self, before, failing=False):
        """Fail the gate (or, when it already fails, report) for every file of the checkout a step
        created, changed or removed. The files stay for inspection."""
        written = checkout_writes(self.worktree, before)
        if not written:
            return
        message = ('gate steps wrote into the checkout; probes and tests run on copies of their '
                   'projects (tests/probe_paths.py project_copy), as Unbound and the Editor write '
                   'project files:\n  ' + '\n  '.join(written))
        with self.log.open('a') as out:
            out.write('\nland: ' + message + '\n')
        if failing:
            print('land: ' + message, file=sys.stderr, flush=True)
        else:
            die(5, message)

    def steps(self):
        changed = self.changed if self.changed is not None else git(
            'diff', '--name-only', '--no-renames', f'{self.base}...HEAD', cwd=self.worktree).splitlines()
        guard = subprocess.run([sys.executable, str(HERE/'oracle_guard.py'), self.base, 'HEAD'],
                               cwd=self.worktree)
        if guard.returncode:
            die(4, 'oracle guard refused the change')
        if not self.full and all(DOCS_ONLY.search(path) for path in changed):
            print('land: docs-only change, build and tests skipped', flush=True)
            return
        build_py, target = self.build()
        crates = (self.touched_crates(changed) if self.crates is None else
                  sorted(set(self.crates) & set(self.touched_crates(['Cargo.toml']))))
        # Freeze the build's runtime before any test: `cargo test` may relink target/release
        # while the other lane runs, and probes must run what the build produced. The tests keep
        # the build's own environment; the probes switch to the frozen runtime afterwards.
        self.note('probe runtime snapshot started')
        self.freeze_runtime(target)
        self.note('probe runtime snapshot finished')

        cli = Path(self.env['UNBOUND'])
        stubs = self.full or any(STUB_INPUTS.match(path) for path in changed)

        def dotnet_lane():
            # The .NET steps share the checkout's managed build directory: one sequence.
            if stubs:
                self.api_checks(cli)
                self.check_inventory(cli)
            self.managed_tests(target)

        lanes = [dotnet_lane]
        if self.full or crates:
            # Rust tests use only the Cargo target, built above.
            args = ['--workspace'] if self.full else [arg for crate in crates for arg in ('-p', crate)]
            lanes.append(lambda: self.rust_tests([*build_py, '--', 'test', '--release', '--locked', *args]))
        try:
            if stubs:
                # gen-stubs builds the hand-written assembly without stubs and refreshes the
                # cached stubs before the parallel Rust/managed test lanes start.
                self.generate_stubs(cli)
            self.run_lanes(lanes)
        except BaseException:
            # No probe will run on the frozen runtime: let runtime cleanup retire it.
            try:
                release_reference(self.log.with_suffix('.runtime'), automatic=True)
            except (OSError, ValueError) as error:
                print(f'land: runtime release deferred: {error}', file=sys.stderr)
            raise
        self.use_probe_runtime()

        self.add_inventory_probe()
        self.run_probes()
        if self.automatic is None:
            self.note('automatic probe selection started')
            self.automatic = automatic_checks(self.worktree, changed, self.probes, full=self.full)
        self.run_automatic_probes()

    def rust_tests(self, command):
        """Rust tests with their own log beside the .NET lane; their result line goes to the gate log."""
        log = self.log.with_suffix('.rust-tests.log')
        with self.log.open('a') as out:
            out.write(f'\n=== rust tests: {shlex.join(command)}\nland: rust tests: started {stamp()}\nlog: {log}\n')
        code = self.step('rust tests', command, log=log)
        with self.log.open('a') as out:
            out.write(f'\nland: rust tests: exit {code} after {self.durations.get(log, 0):.0f}s, '
                      f'finished {stamp()}\n')
        if code:
            self.fail('rust tests', log)

    def build(self):
        """The release build of this checkout: (build command prefix, Cargo target)."""
        build_py = [sys.executable, 'tools/build.py']
        selected = json.loads(subprocess.run([*build_py, '--print-env'], cwd=self.worktree, check=True,
                                             capture_output=True, text=True, env=self.env).stdout)
        self.env.update(selected)
        target = Path(selected['CARGO_TARGET_DIR'])
        self.env['UNBOUND'] = str(target/'release/unbound')

        mark = self.log.stat().st_size if self.log.exists() else 0
        if self.step('build', [*build_py, '--', 'build', '--release', '--locked', '-p', 'unbound']):
            self.fail('build')
        with self.log.open(errors='replace') as out:
            out.seek(mark)
            if 'WITHOUT compatibility stubs' in out.read():
                print(tail(self.log), file=sys.stderr)
                die(5, 'the managed engine was built WITHOUT compatibility stubs; check Unity '
                       'reference assembly discovery and rebuild')
        return build_py, target

    def check_only(self):
        """Build this checkout and run its automatic checks: the post-land checker's gate."""
        self.note('post-land checks started')
        _, target = self.build()
        self.prepare_probe_runtime(target)
        self.run_automatic_probes()
        self.note('post-land checks passed')

    def prepare_probe_runtime(self, target):
        """Freeze matching build outputs before any probe, retaining their run reference."""
        self.freeze_runtime(target)
        self.use_probe_runtime()

    def freeze_runtime(self, target):
        self.probe_runtime = snapshot_runtime(Path(self.env['UNBOUND']), target/'managed',
                                              self.log.with_suffix('.runtime'))

    def runtime_env(self, runtime):
        """The gate's environment pointed at a frozen runtime snapshot."""
        runtime = Path(runtime)
        libraries = str(runtime/'managed')
        if self.env.get('LD_LIBRARY_PATH'):
            libraries += os.pathsep+self.env['LD_LIBRARY_PATH']
        return dict(self.env, UNBOUND=str(runtime/'unbound'), UNBOUND_CLI=str(runtime/'unbound'), UNBOUND_RUNTIME=str(runtime),
                    UNBOUND_MANAGED_DIR=str(runtime/'managed'), LD_LIBRARY_PATH=libraries)

    def use_probe_runtime(self):
        """Point the gate's environment (probes and later steps) at the frozen runtime."""
        env = dict(self.runtime_env(self.probe_runtime), PATH=probe_path(self.env, STATE/'python'))
        self.env = refresh_display_env(env)

    def probe_specs(self):
        from suite import gate_spec, NoRecipe
        projects = self.worktree/'tests/projects'
        specs = {}
        for path in sorted(projects.glob('*/gate.json')):
            spec = gate_spec(path)
            if isinstance(spec, NoRecipe):
                die(2, f'{path}: {spec.reason}')
            specs[path.parent.name] = spec
        return specs

    def probe_exclusive(self, probe, specs, names=()):
        names = set(names) | set(PROBE_DIR.findall(probe))
        names.update(name for name, spec in specs.items() if probe in spec.get('commands', []))
        argv = suite_arguments(probe)
        if argv is not None:
            # Inspect only selection flags, leaving shell redirection, expansions and
            # unrelated options to the command itself. Unknown selections are conservative.
            selection = None
            for position, token in enumerate(argv):
                if token == '--only':
                    selection = argv[position+1] if position+1 < len(argv) else None
                elif token.startswith('--only='):
                    selection = token.split('=', 1)[1]
            names.update(selection.split(',') if selection and re.fullmatch(r'[A-Za-z0-9_.-]+(?:,[A-Za-z0-9_.-]+)*', selection) else specs)
        elif 'tools/agents/suite.py' in probe:
            # Shell-wrapped suites may select any declared exclusive recipe.
            names.update(specs)
        return any(specs.get(name, {}).get('exclusive', False) for name in names)

    def run_probes(self):
        """Bounded parallel drivers; exclusive recipes drain the batch on either side."""
        if not self.probes:
            return
        require_process_watch()
        self.note('explicit probes started')
        specs = self.probe_specs()
        commands = []
        logs = self.log.with_suffix('.probes')
        logs.mkdir(parents=True, exist_ok=True)
        for index, probe in enumerate(self.probes, 1):
            try:
                release = self.releases[index-1] if self.releases is not None else probe_release(probe, self.worktree, self.env)
            except ValueError as error:
                die(2, str(error))
            exclusive = self.probe_exclusive(probe, specs)
            command, fresh = fresh_suite_label(probe)
            if fresh:
                message = (f'probe {index}: its suite label has output from an earlier run; '
                           f'this run uses label {fresh}')
                print('land: '+message, flush=True)
                self.note(message)
            owners = self.probe_owners[index-1] if self.probe_owners else []
            name = f'probe {index} ({release})' + (f' [{", ".join(owners)}]' if owners else '')
            log = logs/f'{index:03d}.log'
            commands.append((name, command, release, log, exclusive))
        self.execute_probe_commands(commands)

    def execute_probe_commands(self, commands, *, deadline=None, retry_time_limits=False, workers=None, limit=None):
        """Shared bounded drivers; engine jobs keep their existing pool admission.

        With retry_time_limits, checks stopped only by a time limit while sharing the machine
        with the batch run once more, at most retry_workers() (and at most `workers`) at a time and
        nothing else of this gate beside them, each with the same per-check limit; the retries add
        at most (exclusive retries + ceil(other retries/that count)) per-check limits, as exclusive
        checks run alone. Any other failure fails at once. limit is a number of seconds or a
        function of a command's row."""
        if not commands:
            return
        require_process_watch()
        self.announce(commands)
        results = self.drive(commands, deadline=deadline, limit=limit, workers=workers)
        self.report(results)
        limited = [row for row, code in results if code == TIME_LIMIT_EXIT]
        if retry_time_limits and limited and all(code in (0, TIME_LIMIT_EXIT) for _, code in results):
            batch = min(workers or EXPLICIT_PROBE_WORKERS, len(commands))
            workers = min(retry_workers(), workers or retry_workers())
            each = 'with the same limit each' if callable(limit) else f'{limit or AUTO_PROBE_TIMEOUT_SECONDS}s each'
            message = (f'{len(limited)} automatic checks reached a time limit with up to {batch} checks '
                       f'running at once; running each once more, at most {workers} at a time, {each}')
            print('land: '+message, flush=True)
            self.note(message)
            again = [(f'{name} (retry)', fresh_automatic_label(command), release,
                      log.with_name(log.stem+'.retry.log'), exclusive)
                     for name, command, release, log, exclusive in limited]
            self.announce(again)
            outcomes = self.drive(again, limit=limit or AUTO_PROBE_TIMEOUT_SECONDS, workers=workers)
            self.report(outcomes)
            retried = {row[3]: code for row, (_, code) in zip(limited, outcomes)}
            results = [(row, retried.get(row[3], code)) for row, code in results]
        # The post-land checker reads which checks failed.
        self.failures = [(row, code) for row, code in results if code]
        failed = [row[0] for row, _ in self.failures]
        if failed:
            advice = '; longer checks can be supplied with --probe' if deadline is not None else ''
            self.fail('; '.join(failed)+advice)

    def announce(self, commands):
        for name, command, _, log, exclusive in commands:
            log.touch(exist_ok=True)
            with self.log.open('a') as out:
                out.write(f'\n=== {name}: {command}\nlog: {log}'
                          + (' (exclusive)' if exclusive else '') + '\n')
            print(f'land: {name}: {command}; log {log}' + (' (exclusive)' if exclusive else ''), flush=True)

    def report(self, results):
        with self.log.open('a') as out:
            for row, code in results:
                name, _, _, log, _ = row
                seconds = self.durations.get(log)
                took = f' after {seconds:.0f}s' if seconds is not None else ''
                out.write(f'\nland: {name}: exit {code}{took}; log {log}\n')
                if code:
                    out.write(tail(log)+'\n')

    def drive(self, commands, *, deadline=None, limit=None, workers=None):
        """[(row, exit code)] in request order; deadline is a shared budget, limit a per-command one."""
        def execute(row):
            name, command, release, log, _ = row
            options = {}
            if deadline is not None:
                remaining = deadline-time.monotonic()
                if remaining <= 0:
                    log.write_text(f'automatic probe budget exhausted before {name}\n')
                    return TIME_LIMIT_EXIT
                options['timeout'] = min(remaining, AUTO_PROBE_TIMEOUT_SECONDS)
            elif limit is not None:
                options['timeout'] = limit(row) if callable(limit) else limit
            return self.step(name, command, shell=True,
                             env=dict(self.env, **{RELEASE_VARIABLE: release, NO_EDITOR: '1'}),
                             guard_editor=True, log=log, **options)

        results = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=workers or EXPLICIT_PROBE_WORKERS) as pool:
            try:
                for group in parallel_groups(commands, lambda row: row[4]):
                    futures = {pool.submit(execute, row): row for row in group}
                    completed = {}
                    # Notice driver exceptions immediately; ordinary exit codes still finish
                    # every command. Report their failures in request order for train isolation.
                    for future in concurrent.futures.as_completed(futures):
                        completed[future] = future.result()
                    results.extend((row, completed[future]) for future, row in futures.items())
            except BaseException:
                with self.process_lock:
                    self.cancelled = True
                    running = list(self.processes)
                for process in running:
                    stop_tree(process)
                raise
        return results

    def run_automatic_probes(self):
        """Parallel checks share wall-clock and per-command limits, with barriers."""
        budget = (f'budget {AUTO_PROBE_BUDGET_SECONDS}s total, {AUTO_PROBE_TIMEOUT_SECONDS}s per check'
                  if self.automatic_budget else
                  f'no shared budget, {AUTO_PROBE_TIMEOUT_SECONDS}s per check unless recorded longer '
                  f'({len(self.automatic_limits)} checks)')
        print(f'land: automatic probes: {len(self.automatic)} checks, {budget}; '
              f'explicit --probe commands are separate', flush=True)
        deadline = time.monotonic()+AUTO_PROBE_BUDGET_SECONDS if self.automatic_budget else None
        self.note('automatic probes started')
        specs = self.probe_specs()
        logs = self.log.with_suffix('.automatic')
        logs.mkdir(parents=True, exist_ok=True)
        commands, limits = [], {}
        for index, row in enumerate(self.automatic, 1):
            name, command, reason = row[:3]
            limits[f'{index:03d}'] = self.automatic_limits.get(automatic_limit_key(row), AUTO_PROBE_TIMEOUT_SECONDS)
            release = row[3] if len(row) > 3 else probe_release(f'tests/projects/{name}', self.worktree)
            exclusive = self.probe_exclusive(command, specs, (name,))
            argv = suite_arguments(command)
            if argv is not None:
                command = shlex.join([sys.executable, 'tools/agents/suite.py', *without_suite_label(argv),
                                      '--label', f'land-{os.getpid()}-{time.time_ns()}-{name}'])
            commands.append((f'auto {name} ({reason}, {release})', command, release,
                             logs/f'{index:03d}.log', exclusive))
        # A retry's log is <index>.retry.log beside <index>.log.
        def limit(row):
            return limits[row[3].name.split('.')[0]]
        self.execute_probe_commands(commands, deadline=deadline, retry_time_limits=True,
                                    workers=self.automatic_workers, limit=limit)

    def stub_env(self):
        env = dict(self.env)
        env.pop('UNBOUND_MANAGED_DIR', None)  # the build's own managed engine, next to the CLI
        return env

    def generate_stubs(self, cli):
        """gen-stubs with the gate's build: the hand-written code must build without stubs,
        managed/UnityEngine/Generated/ must stay untracked, and gen-stubs must complete cleanly
        without writing tracked or untracked files into the checkout."""
        # The CLI finds managed/UnityEngine from its crate's compile-time CARGO_MANIFEST_DIR.
        manifest = re.escape(str(self.worktree/'crates/unbound').encode()) + rb'(?!-)'  # not crates/unbound-host etc.
        with open(cli, 'rb') as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as image:
            if not re.search(manifest, image):
                die(5, f'{cli} was not compiled from this worktree ({self.worktree}): its gen-stubs would '
                       'write into another checkout; rebuild without a shared compiler cache result')
        tracked_generated = git('ls-files', '--', GENERATED, cwd=self.worktree).strip()
        if tracked_generated:
            listing = '\n  '.join(tracked_generated.splitlines()[:20])
            die(5, f'gate failed at generated stubs: {GENERATED}/ must not be tracked in Git:\n  {listing}')
        command = [str(cli), 'gen-stubs', '-p', STUB_PROJECT]
        if LAUNCHER.is_file():  # the launcher's kind for unbound subcommands other than run
            command = [str(LAUNCHER), '--kind', 'tool', *command]
        env = self.stub_env()
        before = checkout_state(self.worktree, ('managed',))
        code = self.step('generated stubs', command, env=env)
        written = checkout_writes(self.worktree, before, ('managed',))
        generated_dir = self.worktree/GENERATED
        stray_generated = (
            sorted(str(p.relative_to(self.worktree)) for p in generated_dir.rglob('*') if p.is_file())
            if generated_dir.exists() else []
        )
        if code:
            print(tail(self.log), file=sys.stderr)
            die(5, 'gate failed at generated stubs: gen-stubs failed (does the hand-written code build '
                   f'with -p:UnboundNoStubs=true?); full log: {self.log}')
        if written or stray_generated:
            listing = '\n  '.join((written + stray_generated)[:20])
            die(5, f'gate failed at generated stubs: gen-stubs wrote into the checkout:\n  {listing}\n'
                   f'Generated stubs belong under target/managed-build/generated-stubs/; full log: {self.log}')

    def api_checks(self, cli):
        """Declarations, attribute lookups and API tooling tests after a passing gen-stubs."""
        env = self.stub_env()
        # gen-stubs built the hand-written assembly; the incremental declaration and lookup
        # check reuses that build.
        check = [str(cli), 'api-check', '-p', STUB_PROJECT]
        if LAUNCHER.is_file():
            check = [str(LAUNCHER), '--kind', 'tool', *check]
        if self.step('API declarations and attribute lookups', check, env=env):
            self.fail('API declarations and attribute lookups')
        dotnet = Path.home()/'.dotnet/dotnet'
        tools_tests = [str(dotnet) if dotnet.is_file() else 'dotnet', 'test',
                       'managed/Unbound.ApiTools.Tests/Unbound.ApiTools.Tests.csproj', '-c', 'Release']
        if LAUNCHER.is_file():
            tools_tests = [str(LAUNCHER), '--kind', 'test', *tools_tests]
        if self.step('API tooling tests', tools_tests, env=env):
            self.fail('API tooling tests')

    def covers_inventory(self):
        """Whether an explicit probe already runs the default-state check with a verdict of its own
        (a suite run judged against the baseline could pass a probe that fails as the baseline does)."""
        for index, probe in enumerate(self.probes):
            if INVENTORY_PROBE.split(' ', 1)[1] in probe:
                return True
            argv = suite_arguments(probe)
            if argv is None or not ('--against=none' in argv or
                                    ('--against' in argv and argv[argv.index('--against')+1:][:1] == ['none'])):
                continue
            try:
                release = self.releases[index] if self.releases is not None else probe_release(probe, self.worktree, self.env)
            except ValueError:
                continue
            if any(name == 'defaultstate' for name, _ in suite_coverage(probe, release)):
                return True
        return False

    def check_inventory(self, cli):
        """Compare the gated tree's public type inventory with the base's (the one recorded by the
        gate of the base's tree, else its reference; a tool run, no Editor or engine run, nothing when
        the inventory sources are the base's); a change makes add_inventory_probe gate it."""
        if self.covers_inventory():
            return
        env = (self.runtime_env(self.probe_runtime) if self.probe_runtime is not None
               else dict(self.env, UNBOUND=str(cli), UNBOUND_CLI=str(cli)))
        # The gate's build is of this clean worktree: its inventory is recorded for the tree.
        env['UNBOUND_INVENTORY_RECORD'] = '1'
        code = self.step('public type inventory',
                         [sys.executable, 'tests/projects/defaultstate/run.py', 'inventory', '--base', self.base], env=env)
        if code == INVENTORY_CHANGED:
            self.inventory_changed = True
        elif code:
            self.fail('public type inventory')

    def add_inventory_probe(self):
        """The default-state check as one more explicit probe when the inventory changed."""
        if not self.inventory_changed or self.covers_inventory():
            return
        message = ('the public type inventory changed: the default-state check gates this landing '
                   f'({INVENTORY_PROBE}; new types need their Editor rows, tests/projects/defaultstate/README.md)')
        print('land: '+message, flush=True)
        self.note(message)
        try:
            release = probe_release(INVENTORY_PROBE, self.worktree, self.env)
        except ValueError as error:
            die(2, str(error))
        self.probes = [*self.probes, INVENTORY_PROBE]
        if self.releases is not None:
            self.releases = [*self.releases, release]
        if self.probe_owners:
            owners = list(dict.fromkeys(owner for group in self.probe_owners for owner in group))
            self.probe_owners = [*self.probe_owners, owners]

    def managed_test_failures(self, target, configuration='Release'):
        """Run the managed unit tests built in configuration: (exit code, failing test names, whether
        the run was aborted: a crashed test host lists only the tests that finished)."""
        dotnet = Path.home()/'.dotnet/dotnet'
        dotnet = str(dotnet) if dotnet.is_file() else 'dotnet'
        results = target/'land-test-results'
        name = 'land.trx' if configuration == 'Release' else f'land-{configuration.lower()}.trx'
        trx = results/name
        trx.unlink(missing_ok=True)
        command = [dotnet, 'test', 'managed/UnityEngine.Tests/UnityEngine.Tests.csproj', '-c', configuration,
                   '--logger', f'trx;LogFileName={name}', '--results-directory', str(results)]
        if LAUNCHER.is_file():
            command = [str(LAUNCHER), '--kind', 'test', *command]
        step = 'managed tests' if configuration == 'Release' else f'managed tests ({configuration})'
        code = self.step(step, command)
        if self.cancelled:
            raise LaneStopped(step)
        if not trx.is_file():
            self.fail(f'{step} (no results: build error?)')
        failed, aborted = set(), False
        for result in ET.parse(trx).getroot().iter():
            if result.tag.endswith('UnitTestResult') and result.get('outcome') == 'Failed':
                failed.add(result.get('testName'))
            elif result.tag.endswith('ResultSummary') and result.get('outcome') in ('Aborted', 'Error', 'Timeout'):
                aborted = True
            elif result.tag.endswith('RunInfo') and result.get('outcome') == 'Error':
                aborted = True  # "The active test run was aborted", "Test host process crashed"
        return code, failed, aborted

    def managed_tests(self, target):
        code, failed, aborted = self.managed_test_failures(target)
        known = known_test_failures()
        new = sorted(failed - known)
        fixed = sorted(known - failed)
        if fixed:
            print('land: now passing, remove from tools/agents/known-test-failures.txt: '
                  + ', '.join(fixed), flush=True)
        if new:
            print('land: new managed test failures:\n  ' + '\n  '.join(new), file=sys.stderr)
            die(5, f'gate failed at managed tests; full log: {self.log}')
        if code and (aborted or not failed):
            self.fail('managed tests')

    def touched_crates(self, changed):
        """Crates whose tests the change can affect: crates with changed files, crates whose
        build.rs compiles a changed native/ entry, and consumers of changed locked packages.
        Workspace manifest edits conservatively select every crate. Changed probe files select
        the crates whose Rust sources name that probe. This keeps importer output guards active
        for native sources, dependency changes and probe inputs as well."""
        crates = self.worktree/'crates'
        directories = {path.split('/')[1] for path in changed if path.startswith('crates/')}
        probes = {path.split('/')[2] for path in changed
                  if path.startswith('tests/projects/') and path.count('/') >= 3}
        if probes:
            # Rust tests that read a probe's committed files (importer output guards, Editor
            # reference fixtures) name its directory, as a `projects/<probe>` path or a
            # "<probe>" literal joined onto the probes' root. Over-selection only adds tests.
            names = '|'.join(re.escape(probe) for probe in sorted(probes))
            named = re.compile(rf'projects/(?:{names})(?![\w.-])|"(?:{names})"')
            for manifest in crates.glob('*/Cargo.toml'):
                if any(named.search(source.read_text(errors='replace'))
                       for source in manifest.parent.rglob('*.rs')):
                    directories.add(manifest.parent.name)
        if 'Cargo.toml' in changed:
            directories.update(path.parent.name for path in crates.glob('*/Cargo.toml'))
        native = {path.split('/')[1] for path in changed if path.startswith('native/')}
        if native:
            for build in crates.glob('*/build.rs'):
                text = build.read_text(errors='replace')
                if any(re.search(r'\b' + re.escape(entry) + r'\b', text) for entry in native):
                    directories.add(build.parent.name)
        if 'Cargo.lock' in changed:
            # Compare whole package records; diff context can include unchanged
            # neighbors and misses changes to sources, checksums or dependencies.
            snapshots = []
            for revision in [self.base, 'HEAD']:
                text = git('show', f'{revision}:Cargo.lock', cwd=self.worktree)
                packages = tomllib.loads(text).get('package', [])
                grouped = {}
                for package in packages:
                    key = (package['name'], package['version'], package.get('source', ''))
                    grouped[key] = package
                snapshots.append(grouped)
            before, after = snapshots
            bumped = {key[0] for key in before.keys() | after.keys() if before.get(key)!=after.get(key)}
            # Follow reverse dependencies in both snapshots, including removed
            # edges and renamed manifest dependencies, without repeated scans.
            consumers = {}
            for package in [*before.values(), *after.values()]:
                for dependency in package.get('dependencies', []):
                    consumers.setdefault(dependency.split()[0], set()).add(package['name'])
            pending = list(bumped)
            while pending:
                for consumer in consumers.get(pending.pop(), set())-bumped:
                    bumped.add(consumer)
                    pending.append(consumer)
            for manifest in crates.glob('*/Cargo.toml'):
                data = tomllib.loads(manifest.read_text())
                deps = {data['package']['name']}
                sections = [data, *data.get('target', {}).values()]
                for section in sections:
                    for group in ['dependencies', 'build-dependencies', 'dev-dependencies']:
                        for name, spec in section.get(group, {}).items():
                            deps.add(spec.get('package', name) if isinstance(spec, dict) else name)
                if deps & bumped:
                    directories.add(manifest.parent.name)
        names = set()
        for directory in directories:
            manifest = crates/directory/'Cargo.toml'
            if manifest.is_file():
                match = re.search(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', manifest.read_text(), re.M | re.S)
                if match:
                    names.add(match.group(1))
        return sorted(names)


def stamp_path(tree, probes, full, root, *, base=None, changed=(), crates=(), releases=None, automatic=()):
    releases = releases if releases is not None else [probe_release(probe, root) for probe in probes]
    baseline = STATE/'baseline/summary.json'
    baseline_hash = hashlib.sha256(baseline.read_bytes()).hexdigest() if baseline.is_file() else ''
    checks = [automatic_key(row[1], row[3]) for row in automatic]
    values = [GATE_VERSION, tree, base, full, probes, releases, sorted(changed), sorted(crates),
              checks, baseline_hash, AUTO_PROBE_BUDGET_SECONDS, AUTO_PROBE_TIMEOUT_SECONDS,
              os.environ.get(RELEASE_VARIABLE, '')]
    key = hashlib.sha256(json.dumps(values, sort_keys=True).encode()).hexdigest()
    return STATE/'gate-pass'/key


def run_gate(worktree, base, probes, full, branch, priority=False, *, log=None, changed=None,
             crates=None, releases=None, environment=None, automatic=None, probe_owners=None, postland=()):
    validate_probes(worktree, probes, environment)
    tree = git('rev-parse', 'HEAD^{tree}', cwd=worktree)
    base = git('rev-parse', base, cwd=worktree)
    if changed is None:
        changed = git('diff', '--name-only', '--no-renames', base, 'HEAD', cwd=worktree).splitlines()
    selector = Gate(worktree, base, [], full, Path('/dev/null'))
    if crates is None:
        crates = selector.touched_crates(changed)
    releases = releases if releases is not None else [probe_release(probe, worktree) for probe in probes]
    if automatic is None:
        automatic = automatic_checks(worktree, changed, probes, full=full)
    automatic = freeze_automatic_baseline(automatic)
    stamp = stamp_path(tree, probes, full, worktree, base=base, changed=changed, crates=crates, releases=releases, automatic=automatic)
    runtime_record = stamp.with_suffix('.runtime.json')
    if stamp.is_file():
        record = json.loads(runtime_record.read_text()) if runtime_record.is_file() else {}
        runtime = record.get('runtime')
        if runtime is None or Path(runtime).is_dir():
            message = f'land: gate already passed for tree {tree[:12]} ({stamp.read_text().strip()})'
            print(message, flush=True)
            if log is not None:
                log.parent.mkdir(parents=True, exist_ok=True)
                log.write_text(message+'\n'+str(record.get('log', ''))+'\n')
            return Path(runtime) if runtime else None
    logs = STATE/'logs'
    logs.mkdir(parents=True, exist_ok=True)
    safe = re.sub(r'[^A-Za-z0-9._-]+', '-', branch)
    log = log or logs/f'{datetime.datetime.now():%Y%m%d-%H%M%S}-{safe}.log'
    from janitor import before_gate
    before_gate(worktree)
    print(f'land: gate for tree {tree[:12]}, log {log}', flush=True)
    gate = Gate(worktree, base, probes, full, log, priority=priority, changed=changed, crates=crates,
                releases=releases, environment=environment, automatic=automatic, probe_owners=probe_owners)
    if postland:
        gate.note(f'{len(postland)} automatic checks run after landing on main (tools/agents/postland.py): '
                  + ', '.join(sorted({row[0] for row in postland})) + ';')
    gate.run()
    atomic_json(runtime_record, {'runtime': str(gate.probe_runtime) if gate.probe_runtime else None, 'log': str(log)})
    stamp.parent.mkdir(parents=True, exist_ok=True)
    stamp.write_text(f'{branch} {datetime.datetime.now():%F %T}\n')
    return gate.probe_runtime


def journal_lock(entry):
    """One line per land-lock hold, for lock occupancy; a failed write never affects landing."""
    try:
        with (STATE/'land-lock.jsonl').open('a') as stream:
            stream.write(json.dumps(entry)+'\n')
    except OSError:
        pass


def lock_holders(path):
    """[(pid, shared)] of the processes that hold a flock on `path`, from the kernel's lock table
    (waiting requests excluded); None where there is no /proc/locks."""
    try:
        status = os.stat(path)
        table = Path('/proc/locks').read_text()
    except OSError:
        return None
    file = f'{os.major(status.st_dev):02x}:{os.minor(status.st_dev):02x}:{status.st_ino}'
    holders = []
    for line in table.splitlines():
        # `N: FLOCK  ADVISORY  WRITE 1234 fc:00:7995670 0 EOF`; a waiter has `->` after `N:`.
        fields = line.split()
        if len(fields) >= 6 and fields[1] == 'FLOCK' and fields[5] == file and fields[4].isdigit():
            holders.append((int(fields[4]), fields[3] == 'READ'))
    return holders


def process_alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        pass
    return True


def describe_lock_holders(lock, holder):
    """Who holds the land lock now. A landing records itself in `holder` while it holds the lock,
    but other holders (the push worker's receipts take it shared) do not, and a landing killed
    outright leaves its record behind: the kernel's lock table decides, the record names the
    holder it matches."""
    try:
        recorded = holder.read_text().strip()
    except OSError:
        recorded = ''
    match = re.search(r' pid (\d+) ', recorded+' ')
    recorded_pid = int(match.group(1)) if match else None
    holders = lock_holders(lock)
    if holders is None:
        if recorded and recorded_pid is not None and not process_alive(recorded_pid):
            return f'an unknown process ({recorded} has ended)'
        return recorded or 'an unknown process'
    if not holders:
        return 'nobody now'
    names = []
    for pid, shared in holders:
        if pid == recorded_pid:
            names.append(recorded)
            continue
        try:
            command = Path(f'/proc/{pid}/cmdline').read_bytes().replace(b'\0', b' ').decode(errors='replace').strip()
        except OSError:
            command = ''
        names.append(f'pid {pid}{" (shared)" if shared else ""}: {command[:200] or "command unknown"}')
    return '; '.join(names)


# While a landing waits for the land lock it says again who holds it whenever that changes, at
# most this often: one wait can outlast several holders.
LOCK_REPORT_SECONDS = 30


@contextlib.contextmanager
def land_lock(branch, request=None):
    STATE.mkdir(parents=True, exist_ok=True)
    holder = STATE/'land.holder'
    with open(STATE/'land.lock', 'a+') as handle:
        requested = time.time()
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            who = describe_lock_holders(STATE/'land.lock', holder)
            print(f'land: waiting for the land lock, held by {who}', flush=True)
            taken = threading.Event()

            def report():
                last = who
                while not taken.wait(LOCK_REPORT_SECONDS):
                    now = describe_lock_holders(STATE/'land.lock', holder)
                    if now != last:
                        print(f'land: still waiting for the land lock, now held by {now}', flush=True)
                        last = now
            reporter = threading.Thread(target=report, daemon=True)
            reporter.start()
            try:
                fcntl.flock(handle, fcntl.LOCK_EX)
            finally:
                taken.set()
                reporter.join()
        acquired = time.time()
        # Whole or not at all for a waiter that reads it meanwhile.
        record = holder.with_name(f'{holder.name}.{os.getpid()}.tmp')
        record.write_text(f'{branch} pid {os.getpid()} since {datetime.datetime.now():%F %T}\n')
        os.replace(record, holder)
        try:
            yield
        finally:
            released = time.time()
            journal_lock({'branch': branch, 'request': request, 'pid': os.getpid(), 'requested': round(requested, 1),
                          'acquired': round(acquired, 1), 'released': round(released, 1),
                          'waited_s': round(acquired-requested, 1), 'held_s': round(released-acquired, 1)})
            holder.unlink(missing_ok=True)
            fcntl.flock(handle, fcntl.LOCK_UN)


POSTLAND_ENVIRONMENT = ('PATH', 'DISPLAY', 'XAUTHORITY', 'XDG_RUNTIME_DIR', 'XDG_CACHE_HOME',
                        'DOTNET_ROOT', 'LANG', 'UNBOUND_BUILD_ROOT')


def request_postland(main_checkout):
    """Start the post-land checker from the main checkout in the background.

    It runs the landed branches' automatic checks on the new main at background priority.
    One checker runs at a time and picks up every landing up to the current main, so a request
    while one runs needs nothing more. A failed start never affects the landing: the next
    landing's checker covers this range too."""
    script = Path(main_checkout)/'tools/agents/postland.py'
    if os.environ.get('UNBOUND_POSTLAND') == '0' or not script.is_file():
        return
    env = refresh_display_env(os.environ)
    settings = [f'--setenv={key}={env[key]}' for key in POSTLAND_ENVIRONMENT if key in env]
    command = ['systemd-run', '--user', '--quiet', '--collect', f'--unit=unbound-postland-{time.time_ns()}',
               '--property=Nice=15', f'--working-directory={main_checkout}', *settings,
               sys.executable, str(script), '--repo', str(main_checkout)]
    try:
        subprocess.run(command, check=True, capture_output=True, text=True, timeout=30)
        print('land: post-land checks requested', flush=True)
    except (OSError, subprocess.SubprocessError) as error:
        detail = getattr(error, 'stderr', None) or error
        print(f'land: post-land checks could not be started now; the next landing covers this range: {detail}',
              file=sys.stderr)


def push_main(main_checkout):
    from land_push import enqueue
    try:
        return enqueue(Path(main_checkout), STATE, land_locked=True)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        # The publication outbox remains intact for a later caller to retry.
        print(f'land: push could not be queued; local main retained: {error}', file=sys.stderr)
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--check', action='store_true', help='gate only: no lock, no rebase, no merge')
    parser.add_argument('--probe', action='append', default=[], metavar='CMD',
                        help='shell command run after the build; must exit 0 (repeatable)')
    parser.add_argument('--full', action='store_true', help='run every gate step and all Rust crates')
    args = parser.parse_args()

    worktree = Path(git('rev-parse', '--show-toplevel'))
    os.chdir(worktree)
    branch = git('symbolic-ref', '--quiet', '--short', 'HEAD', check=False)
    if not branch:
        die(2, 'HEAD is detached; land from a named branch')
    if branch == 'main':
        die(2, 'you are on main; land from a worker branch in its own worktree')
    main_checkout = main_worktree()
    if main_checkout and main_checkout.resolve() == worktree.resolve():
        die(2, 'this is the main checkout; land from a worker worktree')
    require_clean(worktree, 'this worktree')

    if args.check:
        if subprocess.run(['git', 'merge-base', '--is-ancestor', 'main', 'HEAD']).returncode:
            print('land: note: the branch is behind main; landing will rebase and re-run the gate', flush=True)
        run_gate(worktree, git('merge-base', 'main', 'HEAD'), args.probe, args.full, branch)
        print('land: check passed', flush=True)
        return 0

    from land_train import LandTrain
    return LandTrain(sys.modules[__name__]).run(worktree, branch, args.probe, args.full)


if __name__ == '__main__':
    raise SystemExit(main())
