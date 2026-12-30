#!/usr/bin/env python3
"""Build with a private Cargo target and a shared compiler cache.

Use `tools/build.py -- build --release --locked -p unbound`.
The installed heavy-job launcher is used once. --direct is for an existing lease.
No global Cargo/shell settings are changed and no target is copied or seeded.
Outside CI, auto selects a compatible Forge installation on macOS and for
native Linux dev builds, runs and tests. Other Linux jobs use Cargo + LLVM
with kache or sccache when available.
"""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import shlex
import subprocess
import sys
import time


def build_root(env=os.environ):
    """The cache volume holding every checkout's private target and the compiler cache."""
    return Path(env.get('UNBOUND_BUILD_ROOT') or
                Path(env.get('XDG_CACHE_HOME') or Path.home()/'.cache')/'unbound/builds').resolve()


def default_target(root, cache):
    """The private target of the checkout at `root`: one directory per checkout path."""
    identity = hashlib.sha256(os.fsencode(Path(root).resolve())).hexdigest()[:16]
    return Path(cache)/'targets'/identity


_CHANNEL_RE = re.compile(r'^\s*channel\s*=\s*"([^"]+)"', re.MULTILINE)
_SEMVER_RE = re.compile(r'^(\d+)\.(\d+)\.(\d+)$')


def read_toolchain_channel(root):
    """Return the channel pinned in `root/rust-toolchain.toml`, or None if absent."""
    path = Path(root)/'rust-toolchain.toml'
    if not path.is_file():
        return None
    match = _CHANNEL_RE.search(path.read_text(encoding='utf-8', errors='replace'))
    return match.group(1).strip() if match else None


def forge_home_dir(env=os.environ):
    return Path(env.get('FORGE_HOME') or Path.home()/'.forge').expanduser().resolve()


def forge_binary(env=os.environ):
    """Return the Prism Forge binary inside FORGE_HOME (never an unrelated `forge` on PATH)."""
    return forge_home_dir(env)/'bin'/'forge'


def _forge_plugin_ext(platform=None):
    return 'dylib' if (platform or sys.platform) == 'darwin' else 'so'


def registered_forge_toolchains(forge_home, platform=None):
    """Return Forge toolchains registered by `forge setup` under `forge_home/backend`."""
    backend_dir = Path(forge_home)/'backend'
    if not backend_dir.is_dir():
        return []
    ext = _forge_plugin_ext(platform)
    candidates = [backend_dir]
    candidates.extend(sorted(p for p in backend_dir.iterdir() if p.is_dir()))
    found = []
    seen = set()
    for directory in candidates:
        marker = directory/'librustc_codegen_forge.rustc-version'
        plugin = directory/f'librustc_codegen_forge.{ext}'
        if not (marker.is_file() and plugin.is_file()):
            continue
        toolchain = None
        for line in marker.read_text(encoding='utf-8', errors='replace').splitlines():
            if line.startswith('toolchain:'):
                toolchain = line.split(':', 1)[1].strip()
                break
        if toolchain and toolchain not in seen:
            seen.add(toolchain)
            found.append(toolchain)
    return found


def match_forge_toolchain(expected, registered):
    """Pick a registered Forge toolchain compatible with `expected`.

    For semver channels (e.g. `1.99.0`), matches the exact version or the highest
    patch release in the same MAJOR.MINOR (`1.99.1`), never a different minor
    release (which could accept newer stdlib APIs and break Linux/release builds).
    """
    if not registered:
        return None
    if not expected:
        return registered[0]
    if expected in registered:
        return expected
    want = _SEMVER_RE.match(expected)
    if not want:
        return None
    want_minor = (int(want.group(1)), int(want.group(2)))
    matches = []
    for name in registered:
        got = _SEMVER_RE.match(name)
        if got and (int(got.group(1)), int(got.group(2))) == want_minor:
            matches.append((int(got.group(3)), name))
    if not matches:
        return None
    matches.sort(reverse=True)
    return matches[0][1]


def detect_forge(root, env, platform=None):
    """Return `(forge_home, matched_toolchain, reason)` for Prism Forge."""
    home = forge_home_dir(env)
    binary = home/'bin'/'forge'
    if not (binary.is_file() and os.access(binary, os.X_OK)):
        return None, None, f'forge is not installed at {binary}'
    registered = registered_forge_toolchains(home, platform=platform)
    if not registered:
        return None, None, f'no registered Forge backend plugins in {home/"backend"} (run `forge setup`)'
    expected = env.get('RUSTUP_TOOLCHAIN') or read_toolchain_channel(root)
    matched = match_forge_toolchain(expected, registered)
    if not matched:
        return (None, None,
                f'no Forge plugin matches rust-toolchain {expected} '
                f'(installed: {", ".join(registered)})')
    return home, matched, None


def linux_dev_iteration(args, env):
    """Limit automatic Forge use to native, non-benchmark developer commands."""
    if not args or args[0] not in ('build', 'test', 'run'):
        return False
    if env.get('UNBOUND_LAND_GATE') or env.get('CARGO_BUILD_TARGET'):
        return False
    options = iter(args[1:])
    for arg in options:
        if arg == '--':  # Only the test harness can still request benchmark mode.
            return args[0] != 'test' or '--bench' not in options
        key, equal, value = arg.partition('=')
        if key == '--profile':
            if (value if equal else next(options, None)) not in ('dev', 'test'):
                return False
        elif key in ('--release', '--target', '--config', '--bench', '--benches', '--all-targets'):
            return False
        elif re.match(r'^-[vq]*r', arg):  # -r or a short-option group such as -vr
            return False
    return True


def build_directory(root, target, backend, args):
    """Separate Cargo fingerprints, incremental state and OUT_DIR by compiler and source."""
    options = iter(args)
    for arg in options:
        if arg == '--':
            break
        key, equal, value = arg.partition('=')
        if key == '--manifest-path':
            # A copy of the workspace can produce the same crate names and hashes.
            # Keep its test binaries separate even with an explicit CARGO_TARGET_DIR.
            manifest = (root/(value if equal else next(options, ''))).resolve()
            if not manifest.is_relative_to(root):
                identity = hashlib.sha256(os.fsencode(manifest)).hexdigest()[:16]
                target = target/'external'/identity
            break
    return target/('build-forge' if backend == 'forge' else 'build')


def environment(root, cache, backend, env, platform=None, cargo_args=()):
    plat = platform or sys.platform
    env = dict(env)
    home = Path(env['HOME']).expanduser() if env.get('HOME') else Path.home()
    cargo_bin = home/'.cargo/bin'
    env['PATH'] = str(cargo_bin)+os.pathsep+env.get('PATH', '')
    target = Path(env.get('CARGO_TARGET_DIR') or default_target(root, cache))
    if not target.is_absolute():
        target = root/target
    target = target.resolve()
    env['CARGO_TARGET_DIR'] = str(target)
    env.setdefault('CARGO_BUILD_JOBS', '6')
    pinned = home/'.cache/unbound/tools/kache-2.0.0/kache'
    kache = str(pinned) if pinned.is_file() else shutil.which('kache', path=env['PATH'])
    sccache = shutil.which('sccache', path=env['PATH'])
    if backend == 'forge' and plat == 'linux' and env.get('UNBOUND_LAND_GATE'):
        backend = 'auto'  # Integration must use LLVM even for explicit Forge requests.
    if backend == 'auto':
        backend = 'kache' if kache else 'sccache' if sccache else 'none'
        eligible = plat == 'darwin' or (plat == 'linux' and linux_dev_iteration(cargo_args, env))
        if eligible and not env.get('CI'):
            forge_home, forge_tc, _ = detect_forge(root, env, platform=plat)
            # An explicit rustup override cannot be shifted to a nearby plugin patch.
            if forge_home and (not env.get('RUSTUP_TOOLCHAIN') or env['RUSTUP_TOOLCHAIN'] == forge_tc):
                backend = 'forge'
    elif backend == 'forge':
        forge_home, forge_tc, forge_reason = detect_forge(root, env, platform=plat)
        if not forge_home:
            raise ValueError(f'{forge_reason}; pass --cache none to build with Cargo + LLVM')

    env['CARGO_BUILD_BUILD_DIR'] = str(build_directory(root, target, backend, cargo_args))
    if backend == 'forge':
        # Forge sets its own RUSTC_WRAPPER and caches C/C++ objects in FORGE_HOME/native-cache.
        env.pop('RUSTC_WRAPPER', None)
        env['FORGE_HOME'] = str(forge_home)
        if plat == 'linux':
            # Keep dependency artifacts on the build volume so worktrees can reflink them.
            env.setdefault('FORGE_STORE', str(cache/'forge'))
        if forge_tc and not env.get('RUSTUP_TOOLCHAIN'):
            env['RUSTUP_TOOLCHAIN'] = forge_tc
        return env, backend

    wrapper = kache if backend == 'kache' else sccache
    if backend == 'none':
        wrapper = ''
    elif not wrapper:
        raise ValueError(f'{backend} is not installed; see tools/validation/README.md')
    env['RUSTC_WRAPPER'] = wrapper
    if backend == 'kache':
        env.setdefault('KACHE_CACHE_DIR', str(cache/'kache'))
        env.setdefault('KACHE_BASE_DIR', str(root.resolve()))
        env['KACHE_LOCAL_ONLY'] = '1'
        # unbound-host writes managed/native files OUTSIDE OUT_DIR. A cached
        # build-script run would omit those side effects in a fresh target.
        env['KACHE_BUILD_SCRIPT_CACHE'] = '0'
        env['KACHE_BUILD_SCRIPT_HERMETIC'] = '0'
        env['KACHE_SEED_NEW_TARGETS'] = '0'
        env['KACHE_SEED_INCREMENTAL'] = '0'
        env['KACHE_AUTO_RECOVER_TARGETS'] = '0'
        env['KACHE_AUTO_CLEAN_UNUSED_UNITS_DAYS'] = '0'
        env['KACHE_AUTO_CLEAN_IDLE_TARGETS_DAYS'] = '0'
        env['KACHE_TRUST_DAEMON_EXECUTION'] = '0'
        env.setdefault('KACHE_MAX_SIZE', '30GiB')
    elif backend == 'sccache':
        env.setdefault('SCCACHE_BASEDIRS', str(root.resolve()))
    # cc-rs recognizes both wrappers. Explicit CC/CXX also cover other native
    # build systems. Preserve an explicitly selected compiler or cross compiler.
    if wrapper:
        env.setdefault('CC', shlex.join([wrapper, 'cc']))
        env.setdefault('CXX', shlex.join([wrapper, 'c++']))
    return env, backend


# How long a build waits for a daemon it started to listen (kache starts in well under a second).
DAEMON_READY_SECONDS = 10


def cache_daemon_running(wrapper, env):
    try:
        status = subprocess.run([wrapper, 'daemon', 'status', '--json'], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=30)
        return bool(json.loads(status.stdout).get('daemon_running'))
    except (OSError, subprocess.SubprocessError, ValueError, AttributeError):
        return False


def start_cache_daemon(wrapper, env):
    """Start kache's daemon for this cache directory unless it runs. Started by the first compiler
    of a build instead, it would keep that build's CPU niceness (the job runner lowers jobs outside
    a landing gate, the post-land checker runs lower still) and serve every later build of the
    cache, gate builds included, at it. The user service manager starts it at its own niceness;
    without systemd-run, a plain start behaves as before; with an unreachable service manager the
    first compiler starts it as before. Nothing here fails a build.

    A unit that already exists means another build is starting the same daemon: this build waits
    for it instead of starting one at its own niceness."""
    if cache_daemon_running(wrapper, env):
        return
    cache = env.get('KACHE_CACHE_DIR', '')
    unit = 'unbound-kache-'+hashlib.sha256(os.fsencode(cache)).hexdigest()[:12]
    settings = [f'--setenv={key}={value}' for key, value in env.items()
                if key.startswith('KACHE_') or key in ('PATH', 'HOME')]
    service = ['systemd-run', '--user', '--quiet', '--collect', f'--unit={unit}', '--property=Nice=0',
               *settings, wrapper, 'daemon', 'run']
    try:
        subprocess.run(service, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=30)
    except OSError:
        # No service manager on this machine.
        try:
            subprocess.run([wrapper, 'daemon', 'start'], env=env, stdin=subprocess.DEVNULL,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
        except (OSError, subprocess.SubprocessError):
            return
    except subprocess.SubprocessError:
        pass
    # The service returns before the daemon listens; a compiler that finds no daemon starts its own.
    deadline = time.monotonic()+DAEMON_READY_SECONDS
    while time.monotonic() < deadline and not cache_daemon_running(wrapper, env):
        time.sleep(.2)


def claim_target(target, root):
    target.mkdir(parents=True, exist_ok=True)
    # Readers cannot see the empty interval between creating and writing a marker.
    with (target/'.unbound-source-root').open('a+') as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        handle.seek(0)
        owner = handle.read().strip()
        if owner and owner != str(root):
            raise ValueError(f'target belongs to another checkout: {owner}')
        if not owner:
            handle.write(str(root)+'\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cache', choices=['auto', 'forge', 'kache', 'sccache', 'none'])
    parser.add_argument('--direct', action='store_true', help='caller already holds a build lease')
    parser.add_argument('--print-env', action='store_true', help='inspect the selected build environment')
    parser.add_argument('cargo_args', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    cargo_args = args.cargo_args
    if cargo_args[:1] == ['--']:
        cargo_args = cargo_args[1:]
    if args.cache is None:
        args.cache = os.environ.get('UNBOUND_BUILD_CACHE') or 'auto'
        # Standalone release checks and benchmarks have no landing priority marker.
        if (sys.platform == 'linux' and args.cache == 'forge' and
                (os.environ.get('CI') or not linux_dev_iteration(cargo_args, os.environ))):
            args.cache = 'auto'
    root = Path.cwd().resolve()
    cache = build_root()
    try:
        env, backend = environment(root, cache, args.cache, os.environ, cargo_args=cargo_args)
    except ValueError as error:
        parser.error(str(error))
    selected = {key: value for key, value in env.items()
                if key.startswith(('CARGO_', 'KACHE_', 'FORGE_'))
                or key in ('RUSTC_WRAPPER', 'CC', 'CXX', 'RUSTUP_TOOLCHAIN')}
    if args.print_env:
        print(json.dumps(selected, indent=2))
        return 0
    if not cargo_args:
        parser.error('supply a Cargo command after --')
    if any(arg == '--target-dir' or arg.startswith('--target-dir=') for arg in cargo_args):
        parser.error('set CARGO_TARGET_DIR in the environment so native/managed outputs use the same target')
    if backend == 'forge' and cargo_args[0].startswith('+') and not os.environ.get('RUSTUP_TOOLCHAIN'):
        env.pop('RUSTUP_TOOLCHAIN', None)
    try:
        claim_target(Path(env['CARGO_TARGET_DIR']), root)
    except ValueError as error:
        parser.error(str(error))
    launcher = Path.home()/'.cache/compat/with-heavy-job'
    command = [str(forge_binary(env)), *cargo_args] if backend == 'forge' else ['cargo', *cargo_args]
    if not args.direct and launcher.is_file():
        command = [str(launcher), '--kind', 'build', *command]
    if backend == 'kache':
        start_cache_daemon(env['RUSTC_WRAPPER'], env)
    if args.cache == 'auto' and backend != 'forge' and sys.platform == 'darwin' and forge_binary(os.environ).is_file():
        _, _, reason = detect_forge(root, os.environ)
        why = 'CI environment' if os.environ.get('CI') else (reason or 'unavailable')
        print(f'build: forge skipped ({why}); using {backend}', file=sys.stderr, flush=True)
    detail = f'forge (rustc {env["RUSTUP_TOOLCHAIN"]})' if backend == 'forge' and env.get('RUSTUP_TOOLCHAIN') else backend
    print(f'build: {detail}; target={env["CARGO_TARGET_DIR"]}', file=sys.stderr, flush=True)
    os.execvpe(command[0], command, env)


if __name__ == '__main__':
    raise SystemExit(main())
