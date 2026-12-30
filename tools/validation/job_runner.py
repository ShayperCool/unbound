#!/usr/bin/env python3
"""Bounded Editor/engine/build pools; unknown heavy commands keep exclusive access.

Every pooled job reserves all it needs at once, without blocking while it holds
anything: Editor count slots, memory tokens (one GiB each, weighted by kind from
measured peaks), engine slots, a build slot, a test slot and a GPU slot. A job that cannot get
everything releases what it took and retries, so a waiting job never pins tokens
and never blocks other jobs whose resources are free. Only an exclusive 'heavy' job
keeps the entry lock while it waits, so newer pooled jobs queue behind it.
Jobs outside a landing gate run at a lower CPU priority (ordinary_nice), so the gate that
holds the machine-wide land lock gets the CPU first. Every job appends its wait and run time
to job-timings.jsonl."""
import contextlib
import fcntl
import getopt
import hashlib
import json
import os
from pathlib import Path
import random
import re
import signal
import shlex
import subprocess
import sys
import time
import uuid

# Tests point UNBOUND_JOB_RUNNER_STATE at a private directory for locks and policy.
CACHE = Path(os.environ.get('UNBOUND_JOB_RUNNER_STATE') or Path.home()/'.cache/compat')
CONFIG = CACHE/'job-limits.json'
TIMINGS = CACHE/'job-timings.jsonl'
BUILD_WAITERS = CACHE/'build-waiters'
# Bound the cost even when several months of launcher telemetry are available.
HISTORY_BYTES = 512*1024
TIMING_COMMAND_CHARS = 300
BUILD_TOOLS = {'cargo': {'build', 'test', 'check', 'bench', 'clippy', 'doc',
                         'rustc', 'rustdoc', 'fetch', 'metadata', 'update',
                         'generate-lockfile', 'clean', 'fix'},
               'rustc': None,
               'dotnet': {'build', 'test', 'publish', 'restore', 'msbuild', 'pack', 'format'}}


# GPU slot 0 keeps the name of the former single GPU mutex, so a job admitted by
# the previous runner still occupies one GPU slot while the new runner is rolled out.
KINDS = ['editor-cpu', 'editor-gpu', 'engine-cpu', 'engine-gpu', 'build', 'test', 'tool']
# CPU job kinds that run in the build slice with the per-build memory limits.
CPU_KINDS = ('build', 'test', 'tool')
LAND_PRIORITY = 'UNBOUND_LAND_GATE'
GPU_SLOT_NAMES = ['parity-editor-gpu.lock']+['parity-gpu-slot-'+str(i)+'.lock' for i in range(1, 8)]


def policy():
    value = json.loads(CONFIG.read_text())
    assert 1 <= value['editor_slots'] <= 64
    assert value['memory_max_bytes'] == 16*2**30
    assert value['engine_memory_max_bytes'] == 8*2**30
    assert value['engine_job_memory_max_bytes'] == 4*2**30
    value.setdefault('build_slice', 'unbound-builds.slice')
    value.setdefault('build_memory_high_bytes', 7*2**30)
    value.setdefault('build_memory_max_bytes', 9*2**30)
    value.setdefault('build_slots', 1)
    # Let one interactive build bypass FIFO until the oldest ordinary job
    # has waited two short-job budgets. Keep older policies usable.
    value.setdefault('short_build_seconds', 60)
    value.setdefault('build_fifo_after_seconds', 120)
    value.setdefault('engine_slots', 2)
    value.setdefault('gpu_slots', 1)
    value.setdefault('tool_slots', 2)
    # Test runs (`dotnet test`) have their own slots: a long test run must not hold
    # a build slot that compilers in other worktrees are waiting for.
    value.setdefault('test_slots', 2)
    # Optional memory tokens (one GiB each, weighted by kind). Without them only
    # the count caps and the systemd slices bound the pools.
    value.setdefault('memory_tokens', 0)
    value.setdefault('weights', {})
    # CPU niceness of jobs started outside a landing gate. Gate jobs keep their caller's
    # niceness, so the gate holding the land lock wins the CPU on an oversubscribed machine.
    value.setdefault('ordinary_nice', 10)
    assert 1 <= value['engine_slots'] <= 8
    assert 1 <= value['build_slots'] <= 3
    for key in ('short_build_seconds','build_fifo_after_seconds'):
        assert type(value[key]) is int and value[key] >= 0, key
    assert 1 <= value['gpu_slots'] <= len(GPU_SLOT_NAMES)
    assert 1 <= value['tool_slots'] <= 8
    assert 1 <= value['test_slots'] <= 4
    assert 0 <= value['memory_tokens'] <= 64
    assert type(value['ordinary_nice']) is int and 0 <= value['ordinary_nice'] <= 19
    assert value['memory_tokens']*2**30 <= value['memory_max_bytes']
    if value['memory_tokens']:
        for kind in KINDS:
            assert 1 <= value['weights'][kind] <= value['memory_tokens'], kind
    return value


def land_gate():
    return os.environ.get(LAND_PRIORITY) == '1'


def yield_cpu(config):
    """Lower an ordinary job (and everything it starts) below landing-gate jobs.

    All pools share one CPU cgroup (unbound.slice delegates no cpu controller to its
    pool slices), so niceness orders gate and ordinary jobs across Editors, engines and
    builds. A caller that is already nicer keeps its own value; nothing is ever raised."""
    if land_gate():
        return
    current = os.getpriority(os.PRIO_PROCESS, 0)
    if current < config['ordinary_nice']:
        os.setpriority(os.PRIO_PROCESS, 0, config['ordinary_nice'])


def record(entry):
    try:
        with TIMINGS.open('a') as handle:
            handle.write(json.dumps(entry)+'\n')
    except OSError:
        pass


def own_memory_peak():
    try:
        line = Path('/proc/self/cgroup').read_text().strip().split('\n')[-1]
        path = Path('/sys/fs/cgroup')/line.split('::',1)[1].lstrip('/')/'memory.peak'
        return int(path.read_text())
    except (OSError, ValueError, IndexError):
        return None


def group_path(slice_name):
    return Path('/sys/fs/cgroup/user.slice')/('user-'+str(os.getuid())+'.slice')/(
        'user@'+str(os.getuid())+'.service')/'unbound.slice'/slice_name


@contextlib.contextmanager
def lock(name, mode=fcntl.LOCK_EX, on_wait=None):
    CACHE.mkdir(parents=True, exist_ok=True)
    with (CACHE/name).open('a') as handle:
        if on_wait is None:
            fcntl.flock(handle, mode)
        else:
            try:
                fcntl.flock(handle, mode|fcntl.LOCK_NB)
            except BlockingIOError:
                on_wait()
                # Queue in the kernel after the diagnostic, just as older
                # runners do, rather than racing queued writers on a timer.
                fcntl.flock(handle, mode)
        try:
            yield
        finally:
            fcntl.flock(handle, fcntl.LOCK_UN)


def try_tokens(stack, names, weight):
    """Lock `weight` of the named files without blocking; False if not enough are free."""
    acquired = 0
    for name in names:
        if acquired == weight:
            break
        handle = (CACHE/name).open('a')
        try:
            fcntl.flock(handle, fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError:
            handle.close()
            continue
        stack.enter_context(handle)
        acquired += 1
    return acquired == weight


def needs(kind, config):
    """(file names, count) pairs a job of this kind reserves together."""
    result = []
    if config['memory_tokens']:
        tokens = ['parity-memory-token-'+str(i)+'.lock' for i in range(config['memory_tokens'])]
        result.append((tokens, config['weights'][kind]))
    if kind.startswith('editor-'):
        result.append((['parity-editor-slot-'+str(i)+'.lock' for i in range(config['editor_slots'])], 1))
    if kind.startswith('engine-'):
        result.append((['parity-engine-slot-'+str(i)+'.lock' for i in range(config['engine_slots'])], 1))
    if kind == 'build':
        result.append((['parity-build-slot-'+str(i)+'.lock' for i in range(config['build_slots'])], 1))
    if kind == 'test':
        result.append((['parity-test-slot-'+str(i)+'.lock' for i in range(config['test_slots'])], 1))
    if kind == 'tool':
        result.append((['parity-tool-slot-'+str(i)+'.lock' for i in range(config['tool_slots'])], 1))
    if kind.endswith('-gpu'):
        result.append((GPU_SLOT_NAMES[:config['gpu_slots']], 1))
    return result


def build_family(args):
    """Group dev test/check invocations across slots and changing test filters."""
    if len(args) < 2 or args[1] not in ('test', 'check'):
        return None
    driver = Path(args[0]).name
    if driver not in ('cargo', 'forge'):
        return None
    profile = 'test' if args[1] == 'test' else 'dev'
    package = target = None
    filtered = library = False
    # Be conservative with unfamiliar options. For example --no-run, workspace
    # builds and --all-targets should never inherit a filtered test's timings.
    options = iter(args[2:])
    for arg in options:
        if arg == '--':
            # Only the first plain test argument can safely be assumed to be a
            # filter. Other arguments could be values for harness switches.
            if not filtered and next(options, '-').startswith('-'):
                return None
            filtered = True
            break
        key, sep, value = arg.partition('=')
        if key in ('-p', '--package', '--target', '--profile', '--features', '-F'):
            value = value if sep else next(options, '')
            if not value:
                return None
            if key in ('--features', '-F'):
                continue
            elif key == '--profile':
                if value not in ('dev', 'test'):
                    return None
                profile = value
            elif key == '--target':
                if target is not None:
                    return None
                target = value
            elif package is not None or not re.fullmatch(r'[\w-]+', value):
                return None
            else:
                package = value
        elif arg == '--lib':
            library = True
        elif not arg.startswith('-'):
            filtered = True
        elif arg not in ('--locked', '--offline', '--no-default-features', '--quiet', '-q'):
            return None
    if not package or (args[1] == 'test' and not filtered and not library):
        return None
    return driver, args[1], package, target, profile, library, filtered


def short_build(command, config):
    """Prioritize quick, repeated tests/checks and local metadata queries."""
    if not config['short_build_seconds'] or not config['build_fifo_after_seconds']:
        return False
    args = payload(command)
    if (len(args) > 1 and Path(args[0]).name in ('cargo', 'forge')
            and args[1] == 'metadata' and '--no-deps' in args):
        return True
    family = build_family(args)
    if not family:
        return False
    try:
        with TIMINGS.open('rb') as history:
            offset = max(0, os.fstat(history.fileno()).st_size - HISTORY_BYTES)
            history.seek(offset)
            tail = history.read(HISTORY_BYTES)
            if offset:
                tail = tail.partition(b'\n')[2]  # Drop the partial leading record.
    except OSError:
        return False
    matches = 0
    for line in reversed(tail.splitlines()):
        try:
            row = json.loads(line)
        except (ValueError, RecursionError):
            continue  # Concurrent append or malformed telemetry.
        if not isinstance(row, dict) or row.get('kind') != 'build':
            continue
        cmd = row.get('cmd')
        if not isinstance(cmd, str) or len(cmd) >= TIMING_COMMAND_CHARS or build_family(cmd.split()) != family:
            continue
        duration = row.get('run_s')
        if type(duration) not in (int, float) or not 0 <= duration <= config['short_build_seconds']:
            return False  # Even a failed run can reveal a long compile.
        if row.get('exit') == 0:
            matches += 1
            if matches == 2:
                return True
    return False


@contextlib.contextmanager
def build_ticket(tier):
    """Publish a locked notice before competing for the entry turnstile."""
    BUILD_WAITERS.mkdir(exist_ok=True)
    with contextlib.ExitStack() as cleanup:
        with lock('parity-build-queue.lock'):
            ticket = BUILD_WAITERS/f'{time.monotonic_ns():020d}-{uuid.uuid4().hex}.{tier}'
            handle = cleanup.enter_context(ticket.open('x'))
            cleanup.callback(ticket.unlink, missing_ok=True)
            fcntl.flock(handle, fcntl.LOCK_EX)
        yield ticket


def busy(path):
    try:
        with path.open('r') as handle:
            fcntl.flock(handle, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        return True
    except FileNotFoundError:
        pass
    return False


def build_waiters():
    # Publication and scanning share a short lock, independent of admission.
    # A killed waiter drops its flock even if it cannot remove the notice.
    if not BUILD_WAITERS.is_dir():
        return []
    with lock('parity-build-queue.lock'):
        live = []
        for ticket in BUILD_WAITERS.glob('*'):
            if not re.fullmatch(r'\d{20}-[a-f0-9]{32}\.(gate|short|normal)', ticket.name):
                continue
            if busy(ticket):
                live.append(ticket)
            else:
                ticket.unlink(missing_ok=True)
        return sorted(live)


def wait_seconds(ticket):
    return (time.monotonic_ns() - int(ticket.name[:20])) / 1e9


def build_queue_status():
    """Snapshot for routing work, including slots held by previous runners."""
    capacity = policy()['build_slots']
    waiters = build_waiters()
    return dict(capacity=capacity,
                running=sum(busy(CACHE/f'parity-build-slot-{i}.lock') for i in range(capacity)),
                waiting=len(waiters), short_waiting=sum(t.suffix == '.short' for t in waiters),
                gate_waiting=sum(t.suffix == '.gate' for t in waiters),
                oldest_wait_s=round(wait_seconds(waiters[0]), 1) if waiters else 0.0)


def build_turn(ticket, config, stack):
    """One job can jump the queue at a time. It still needs a normal slot."""
    waiters = build_waiters()
    first = waiters[0]
    if (first.suffix == '.normal' and config['short_build_seconds']
            and wait_seconds(first) < config['build_fifo_after_seconds']):
        short = next((t for t in waiters if t.suffix == '.short'), None)
        if short and try_tokens(stack, ['parity-build-promotion.lock'], 1):
            first = short
    return ticket == first


def attempt(kind, config, ticket=None):
    """Everything the job needs, or None with nothing held."""
    with contextlib.ExitStack() as stack:
        if ticket is not None and not build_turn(ticket, config, stack):
            return None
        handle = (CACHE/'parity-heavy-job.lock').open('a')
        try:
            fcntl.flock(handle, (fcntl.LOCK_EX if kind == 'heavy' else fcntl.LOCK_SH)|fcntl.LOCK_NB)
        except BlockingIOError:
            handle.close()
            return None
        stack.enter_context(handle)
        if kind != 'heavy':
            for names, count in needs(kind, config):
                if not try_tokens(stack, names, count):
                    return None
        return stack.pop_all()


def blocking_holders(names):
    """Best-effort Linux lock owners, including jobs started by older runners."""
    files = {}
    for name in names:
        try:
            info = (CACHE/name).stat()
            files[(os.major(info.st_dev), os.minor(info.st_dev), info.st_ino)] = name
        except OSError:
            continue
    try:
        rows = Path('/proc/locks').read_text().splitlines()
    except OSError as error:
        return ['holder details unavailable: '+str(error)]
    result = []
    for row in rows:
        fields = row.split()
        if len(fields)<6 or fields[1]!='FLOCK':
            continue
        try:
            major, minor, inode = fields[5].split(':')
            name = files.get((int(major,16), int(minor,16), int(inode)))
            pid = int(fields[4])
            if name is None or pid == os.getpid():
                continue
            proc = Path('/proc')/str(pid)
            command = shlex.join(proc.joinpath('cmdline').read_text().rstrip('\0').split('\0'))
            cwd = os.readlink(proc/'cwd')
            result.append(f'{name}: pid {pid}, cmd={command}, cwd={cwd}')
        except (OSError, ValueError):
            # An owner can exit between the lock snapshot and reading /proc.
            continue
    return result or ['holder details unavailable (owners exited or are inaccessible)']


def pending_land_job(kind, config):
    """Live gate waiters in a competing pool. Exited waiters release their locks automatically."""
    resources = set() if kind == 'heavy' else {name for group, _ in needs(kind, config) for name in group}
    for other in [*KINDS, 'heavy']:
        other_resources = set() if other == 'heavy' else {name for group, _ in needs(other, config) for name in group}
        if kind != 'heavy' and other != 'heavy' and not resources.intersection(other_resources):
            continue
        with (CACHE/f'parity-land-pending-{other}.lock').open('a') as marker:
            try:
                fcntl.flock(marker, fcntl.LOCK_EX|fcntl.LOCK_NB)
            except BlockingIOError:
                return True
    return False


def admit(kind, config, command=()):
    # Only an exclusive job keeps the entry lock while it waits, so new pooled
    # jobs cannot keep bypassing it. A pooled job takes the entry lock just for
    # one attempt: a pooled waiter never delays jobs that need other slots.
    # A live gate notice makes competing ordinary waiters yield before taking any tokens.
    next_report = 0

    def report_wait():
        nonlocal next_report
        if time.monotonic() < next_report:
            return
        next_report = time.monotonic()+5
        names = ['parity-heavy-entry.lock', 'parity-heavy-job.lock']
        names += [f'parity-land-pending-{other}.lock' for other in [*KINDS, 'heavy']]
        if kind != 'heavy':
            names += [name for group, _ in needs(kind, config) for name in group]
        print(f'with-heavy-job: waiting for {kind}; '+ '; '.join(blocking_holders(names)),
              file=sys.stderr, flush=True)

    priority = land_gate()
    with contextlib.ExitStack() as waiting:
        ticket = None
        if priority:
            # This is a notice, not an admission token. Publish it before waiting for the
            # entry turnstile, including when an ordinary exclusive writer owns it.
            waiting.enter_context(lock(f'parity-land-pending-{kind}.lock', fcntl.LOCK_SH))
        if kind == 'build':
            tier = 'gate' if priority else 'short' if short_build(command, config) else 'normal'
            notice = waiting.enter_context(build_ticket(tier))
            if not priority:  # Gate admission continues to bypass ordinary jobs.
                ticket = notice
        while True:
            # Read policy and pending notices on every retry, including notices created after
            # this waiter started. Never retain partial admission tokens across retries.
            try:
                config = policy()
            except (OSError, ValueError, AssertionError):
                pass
            with lock('parity-heavy-entry.lock', on_wait=report_wait):
                while True:
                    defer = not priority and pending_land_job(kind, config)
                    held = None if defer else attempt(kind, config, ticket)
                    if held is not None:
                        return held
                    report_wait()
                    if kind != 'heavy' or defer:
                        break
                    time.sleep(.05)
            # Ordinary writers also release the turnstile for a pending gate. Holding it
            # while yielding to that gate would keep the gate from ever being admitted.
            time.sleep(.05+random.random()*.1)


def run(command):
    # A compiler server must not outlive its lease and keep filling a bounded
    # pool after its command has released the admission tokens.
    env = dict(os.environ, UseSharedCompilation='false', MSBUILDDISABLENODEREUSE='1',
               DOTNET_CLI_USE_MSBUILD_SERVER='0')
    process = subprocess.Popen(command, close_fds=True, env=env)
    prior = {}
    for sig in [signal.SIGINT, signal.SIGTERM, signal.SIGHUP]:
        prior[sig] = signal.signal(sig, lambda number, frame: process.send_signal(number)
                                   if process.poll() is None else None)
    try:
        return process.wait()
    finally:
        for sig, handler in prior.items():
            signal.signal(sig, handler)


def clean_idle_compilers(config):
    # Private test locks cannot establish that the machine-wide pool is idle.
    if CACHE.resolve() != (Path.home()/'.cache/compat').resolve():
        return
    # A waiting writer may hold the turnstile: never block on it while exiting.
    try:
        with lock('parity-heavy-entry.lock', fcntl.LOCK_EX|fcntl.LOCK_NB):
            held = []
            try:
                for index in range(config['editor_slots']):
                    handle = (CACHE/('parity-editor-slot-'+str(index)+'.lock')).open('a')
                    try:
                        fcntl.flock(handle, fcntl.LOCK_EX|fcntl.LOCK_NB)
                    except BlockingIOError:
                        handle.close()
                        return
                    held.append(handle)
                # These scopes belong to this runner. Other users' compilers and
                # the shared Unity licensing service are never selected.
                for path in group_path(config['slice']).glob('unbound-editor-*.scope/cgroup.procs'):
                    try:
                        pids = path.read_text().split()
                    except FileNotFoundError:
                        continue
                    for pid in pids:
                        try:
                            cmd = (Path('/proc')/pid/'cmdline').read_bytes()
                            if b'/Editor/Data/DotNetSdkRoslyn/VBCSCompiler.dll' not in cmd:
                                continue
                            fd = os.pidfd_open(int(pid))
                            try:
                                signal.pidfd_send_signal(fd, signal.SIGTERM)
                            finally:
                                os.close(fd)
                        except (FileNotFoundError, ProcessLookupError):
                            pass
            finally:
                for handle in held:
                    handle.close()
    except BlockingIOError:
        pass


def execute(command, kind, config):
    editor = kind.startswith('editor-')
    engine = kind.startswith('engine-')
    build = kind in CPU_KINDS
    pooled = editor or engine or build
    queued = time.time()
    with contextlib.ExitStack() as held:
        project = engine_project(command) if engine else None
        if project is not None:
            key = hashlib.sha256(str(project).encode()).hexdigest()
            # Wait before taking admission tokens, so another independent
            # project can use the engine pool while this project is busy.
            held.enter_context(lock('parity-engine-project-'+key+'.lock'))
        held.enter_context(admit(kind, config, command))
        started = time.time()
        result = run(command)
        finished = time.time()
    record({'kind': kind, 'start': round(queued, 1), 'wait_s': round(started-queued, 1),
            'run_s': round(finished-started, 1), 'exit': result, 'cwd': os.getcwd(),
            'cmd': ' '.join(command)[:TIMING_COMMAND_CHARS], 'memory_peak': own_memory_peak() if pooled else None,
            'land_gate': land_gate(), 'nice': os.getpriority(os.PRIO_PROCESS, 0)})
    if editor:
        clean_idle_compilers(config)
    return result


def payload(command):
    # Inspect the payload of known wrappers only. An executable passed as a
    # script argument does not make that whole script a pooled engine job.
    args = list(command)
    options = {
        'time': ('af:o:pqvVhl', ['append', 'format=', 'output=', 'portability', 'quiet',
                                'verbose', 'version', 'help']),
        'timeout': ('k:s:v', ['kill-after=', 'signal=', 'foreground', 'preserve-status',
                              'verbose', 'version', 'help']),
        'env': ('i0vu:C:a:S:', ['ignore-environment', 'null', 'debug', 'unset=', 'chdir=',
                               'argv0=', 'split-string=', 'version', 'help']),
    }
    while args:
        name = Path(args[0]).name
        if name not in options:
            break
        try:
            parsed, args = getopt.getopt(args[1:], *options[name])
        except getopt.GetoptError as error:
            raise ValueError(f'cannot inspect {name} wrapper: {error}; '
                             'pass expanded command arguments directly') from error
        if name == 'env':
            if any(option in ['-S', '--split-string'] for option, _ in parsed):
                raise ValueError('env split-string wrappers are unsupported; pass expanded '
                                 'command arguments to the runner. Run tools/build.py directly '
                                 'because it manages its own build lease.')
            if args and args[0] == '-':
                args.pop(0)  # env's alternate spelling of --ignore-environment
            while args and '=' in args[0] and not args[0].startswith('-'):
                args.pop(0)
        if name == 'timeout' and args:
            args.pop(0)  # duration
        if args and args[0].startswith('-'):
            # Some implementations accept options after assignments, a lone
            # env '-', or the timeout duration. Do not mistake those options
            # for an executable and silently fall back to an exclusive job.
            raise ValueError(f'ambiguous {name} wrapper options after positional arguments; '
                             'put wrapper options first. Run tools/build.py directly '
                             'because it manages its own build lease.')
    return args


def engine_project(command):
    args = payload(command)
    if len(args)<2 or Path(args[0]).name!='unbound' or args[1]!='run':
        return None
    for index,arg in enumerate(args[2:],2):
        if arg in ['-p','--project'] and index+1<len(args):
            return Path(args[index+1]).resolve()
        if arg.startswith('--project='):
            return Path(arg.split('=',1)[1]).resolve()
    return Path.cwd().resolve()


def is_build_driver(command):
    args = payload(command)
    if args and re.fullmatch(r'python(?:3(?:\.\d+)?)?', Path(args[0]).name):
        args = args[1:]
        while args and args[0].startswith('-') and args[0]!='-':
            option = args.pop(0)
            if option == '--':
                break
            takes_value = option == '--check-hash-based-pycs'
            if option.startswith('--'):
                if not takes_value and option not in ['--help', '--help-env', '--help-xoptions',
                                                       '--help-all', '--version']:
                    raise ValueError('cannot inspect Python option '+option)
            else:
                for index, flag in enumerate(option[1:], 1):
                    if flag in 'cm':
                        # The rest belongs to the module or code, including
                        # option-looking script arguments. Do not inspect it.
                        return False
                    if flag in 'WX':
                        takes_value = index == len(option)-1
                        break
                    if flag not in 'bBdEhiIOPqRsSuvVx?':
                        raise ValueError('cannot inspect Python option -'+flag)
            if takes_value:
                if not args:
                    raise ValueError('missing Python option value for '+option)
                args.pop(0)
    return bool(args and Path(os.path.normpath(args[0])).parts[-2:]==('tools', 'build.py'))


def classify(command):
    args = payload(command)
    if len(args)>1 and Path(args[0]).name=='unbound' and args[1]=='run':
        headless = any(arg=='--headless' or arg.startswith('--headless=') for arg in args[2:])
        return 'engine-cpu' if headless else 'engine-gpu'
    # Keep support for Editor debugging through gdb --args.
    if any(Path(arg).name=='Unity' and Path(arg).parent.name=='Editor' for arg in command):
        return 'editor-cpu' if '-nographics' in command else 'editor-gpu'
    # Other unbound subcommands (compile, shaders, ...) and .NET tools run as
    # `dotnet Tool.dll` do CPU work without starting Editors or engine runs.
    if len(args)>1 and Path(args[0]).name=='unbound':
        return 'tool'
    if len(args)>1 and Path(args[0]).name=='dotnet' and args[1].endswith('.dll'):
        return 'tool'
    if len(args)>1 and Path(args[0]).name=='dotnet' and args[1]=='test':
        return 'test'
    if args and Path(args[0]).name in BUILD_TOOLS:
        verbs = BUILD_TOOLS[Path(args[0]).name]
        if verbs is None or (len(args)>1 and args[1] in verbs):
            return 'build'
    return 'heavy'


def main(args):
    if args==['--status']:
        config = policy()
        result = dict(config)
        result['build_queue'] = build_queue_status()
        for label, path in [('editor', group_path(config['slice'])),
                            ('engine', group_path(config['engine_slice'])),
                            ('total', group_path(config['slice']).parent)]:
            result[label] = {}
            for name in ['memory.current','memory.peak','memory.max','memory.high','memory.swap.current','memory.swap.max']:
                item = path/name
                result[label][name] = item.read_text().strip() if item.exists() else None
        # Preserve the original status keys for existing consumers.
        result.update(result['editor'])
        print(json.dumps(result,indent=2))
        return 0
    kind = None
    worker = False
    scope_id = uuid.uuid4().hex
    while args and args[0] in ['--kind','--scope-id','--pool-worker']:
        option, value, *args = args
        if option=='--scope-id':
            assert re.fullmatch('[a-f0-9]{32}',value), 'invalid scope id'
            scope_id = value
        else:
            kind = value
            worker = option=='--pool-worker'
    if args and args[0]=='--':
        args = args[1:]
    if not args:
        raise SystemExit('usage: with-heavy-job [--kind '+'|'.join(KINDS)+'|heavy] COMMAND...')
    if is_build_driver(args):
        print('with-heavy-job: run tools/build.py directly; it manages its own build lease. '
              'Wrapping it can deadlock the job pool. Use --direct only inside an existing '
              'build lease.', file=sys.stderr)
        return 125
    config = policy()
    yield_cpu(config)
    if kind is None or (kind=='build' and not worker and classify(args)=='test'):
        # Callers that still pass `--kind build` for `dotnet test` get the test pool.
        kind = classify(args)
    assert kind in [*KINDS,'heavy'], 'invalid job kind'
    if kind!='heavy' and not worker:
        editor = kind.startswith('editor-')
        build = kind in CPU_KINDS
        unit = ('unbound-editor-' if editor else 'unbound-build-' if build else
                'unbound-engine-')+scope_id+'.scope'
        if editor:
            limits = []
        elif build:
            limits = ['--property=MemoryHigh='+str(config['build_memory_high_bytes']),
                      '--property=MemoryMax='+str(config['build_memory_max_bytes'])]
        else:
            limits = [
            '--property=MemoryHigh='+str(config['engine_job_memory_max_bytes']*3//4),
            '--property=MemoryMax='+str(config['engine_job_memory_max_bytes'])]
        return run(['systemd-run','--user','--scope','--quiet',
                    '--slice='+config['build_slice' if build else 'slice' if editor else 'engine_slice'],
                    '--unit='+unit,*limits,sys.executable,str(Path(__file__).resolve()),
                    '--pool-worker',kind,'--',*args])
    return execute(args,kind,config)


if __name__=='__main__':
    try:
        code = main(sys.argv[1:])
    except (OSError,ValueError,AssertionError) as error:
        print('with-heavy-job:',error,file=sys.stderr)
        code = 125
    raise SystemExit(code if code>=0 else 128-code)
