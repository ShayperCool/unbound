#!/usr/bin/env python3
"""Persistent worker checkouts ("slots") and cleanup of finished worktrees.

A slot is a git worktree that outlives its tasks. Its checkout path never changes, so its private
build target (tools/build.py: one target per checkout path) and its ignored caches (probe
Library/, managed obj/) stay warm from one task to the next. No target is shared or copied.

    python3 tools/agents/slot.py create [--count 10]      make missing slots, detached at main
    python3 tools/agents/slot.py list                     state of every slot
    python3 tools/agents/slot.py prepare <slot> <branch>  start a task: fresh branch from main
    python3 tools/agents/slot.py reap [--idle-hours 6] [--dry-run]

prepare refuses a slot that still holds work: tracked changes, untracked files that are not
ignored, or commits that are not on main. --discard drops them; only use it for work that is
landed or abandoned. Ignored files (caches) are kept.

reap first prunes git's records of worktrees whose directory is gone, and deletes orphaned build
targets: targets whose checkout is neither a registered worktree nor a git checkout any more and that
no live process uses. That step does not depend on the run-cache link walk below, so it also works
while other workers' runs are changing. Then it removes worktrees that are not slots, not locked and
not the main checkout once they are clean and idle for --idle-hours, together with their build
targets. Branches and commits are retained. It skips a worktree that a symlink under the run caches
points into, and refuses to remove any worktree when those links cannot be inspected completely.

Slots live in $UNBOUND_SLOT_ROOT, else next to the build root (tools/build.py), so checkouts and
targets share the cache volume.
"""
import argparse
import errno
import fcntl
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build  # noqa: E402
import git_hooks  # noqa: E402

DEFAULT_COUNT = 10
SLOT_PREFIX = 'slot-'


def git(*args, cwd, check=True, timeout=None):
    result = subprocess.run(['git', *args], cwd=cwd, capture_output=True, text=True, timeout=timeout)
    if check and result.returncode:
        raise SystemExit(f'git {" ".join(args)} in {cwd}: {result.stderr.strip()}')
    return result.stdout.strip()


def main_checkout(cwd):
    """The repository's main checkout: the worktree whose git dir is the common dir."""
    common = Path(git('rev-parse', '--path-format=absolute', '--git-common-dir', cwd=cwd))
    return common.parent.resolve()


def slot_root(env=os.environ):
    return Path(env.get('UNBOUND_SLOT_ROOT') or build.build_root(env).parent/'slots').resolve()


def slot_name(number):
    return f'{SLOT_PREFIX}{number:02d}'


def worktrees(repo):
    """(path, head, branch or None) for every worktree git knows, main checkout first."""
    entries, current = [], {}
    for line in git('worktree', 'list', '--porcelain', cwd=repo).splitlines() + ['']:
        if not line:
            if current:
                entries.append((Path(current['worktree']).resolve(), current.get('HEAD'),
                                current.get('branch', '').removeprefix('refs/heads/') or None))
            current = {}
            continue
        key, _, value = line.partition(' ')
        current[key] = value
    return entries


def locked_worktrees(repo):
    """Worktrees git marks as locked (active land trains, the post-land checker)."""
    locked, current = set(), None
    for line in git('worktree', 'list', '--porcelain', cwd=repo).splitlines():
        if line.startswith('worktree '):
            current = Path(line[len('worktree '):]).resolve()
        elif line == 'locked' or line.startswith('locked '):
            locked.add(current)
    return locked


def unmerged_commits(path, repo):
    head = git('rev-parse', 'HEAD', cwd=path)
    return int(git('rev-list', '--count', f'main..{head}', cwd=repo))


def changed_paths(path, *, timeout=None):
    # --no-optional-locks: a check must not refresh the index, whose mtime measures idleness.
    return len(git('--no-optional-locks', 'status', '--porcelain', '--untracked-files=all',
                   '--ignore-submodules=none', cwd=path, timeout=timeout).splitlines())


def hidden_index_paths(path):
    # These flags can conceal edited tracked files even from worktree removal.
    # Keep the checkout until its owner clears them rather than changing its index.
    return any(row and (row[0].islower() or row[0] == 'S')
               for row in git('ls-files', '-v', cwd=path).splitlines())


def leftover_work(path, repo):
    """What a checkout holds that is not on main: a list of human-readable reasons."""
    reasons = []
    if changed := changed_paths(path):
        reasons.append(f'{changed} changed or untracked paths')
    if unmerged := unmerged_commits(path, repo):
        reasons.append(f'{unmerged} commits not on main')
    return reasons


def idle_seconds(path):
    """Seconds since the checkout's index or HEAD last changed."""
    git_dir = Path(git('rev-parse', '--absolute-git-dir', cwd=path))
    stamps = [p.stat().st_mtime for p in (git_dir/'index', git_dir/'HEAD') if p.exists()]
    return time.time() - max(stamps, default=0)


def cmd_create(args, repo):
    root = slot_root()
    root.mkdir(parents=True, exist_ok=True)
    known = {path for path, _, _ in worktrees(repo)}
    for number in range(1, args.count + 1):
        path = root/slot_name(number)
        if path in known:
            continue
        if path.exists():
            raise SystemExit(f'{path} exists but is not a worktree of {repo}')
        git('worktree', 'add', '--detach', str(path), 'main', cwd=repo)
        print(f'created {path}')
    return 0


def warm_target(path, cache):
    target = build.default_target(path, cache)
    return any((target/profile).is_dir() for profile in ('debug', 'release'))


def last_subsystem(path):
    # The prepare lock persists between tasks. Its contents are only a scheduling hint.
    try:
        return (path.parent/'.locks'/path.name).read_text().strip()
    except FileNotFoundError:
        return ''


def available_slots(repo, active):
    """Exclude assigned slots even before a new worker makes its first edit."""
    root, cache = slot_root(), build.build_root()
    locked = locked_worktrees(repo)
    result = []
    for path, head, branch in sorted(worktrees(repo)):
        if (path.parent != root or path.name in active or path in locked or
                not path.is_dir() or unmerged_commits(path, repo)):
            continue
        # A cold git status can take minutes during disk contention. Only the
        # advisory scan skips slow slots. Prepare always repeats the full check.
        try:
            if changed_paths(path, timeout=2) or hidden_index_paths(path):
                continue
        except subprocess.TimeoutExpired:
            print(f'dispatch: skipping {path.name} (slow git status)', file=sys.stderr)
            continue
        result.append(dict(name=path.name, expect=f'{head}:{branch or ""}',
                           warm=warm_target(path, cache), subsystem=last_subsystem(path)))
    return result


def cmd_list(args, repo):
    root = slot_root()
    cache = build.build_root()
    rows = [(path, branch) for path, _, branch in worktrees(repo) if path.parent == root]
    if not rows:
        print(f'no slots in {root}; run `slot.py create`')
    for path, branch in sorted(rows):
        work = leftover_work(path, repo)
        state = 'busy: ' + ', '.join(work) if work else 'free'
        warm = 'warm' if warm_target(path, cache) else 'cold'
        print(f'{path.name}  {branch or "(detached)"}  {state}  idle {idle_seconds(path)/3600:.1f} h  '
              f'target {warm}  {last_subsystem(path) or "-"}  {path}')
    return 0


def cmd_prepare(args, repo):
    root = slot_root()
    path = (root/args.slot if '/' not in args.slot else Path(args.slot)).resolve()
    if path.parent != root or path not in {p for p, _, _ in worktrees(repo)}:
        raise SystemExit(f'{path} is not a slot in {root}; run `slot.py create` or pick from `slot.py list`')
    lock_dir = root/'.locks'
    lock_dir.mkdir(exist_ok=True)
    with (lock_dir/path.name).open('a+') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit(f'{path.name} is being prepared by another process')
        if args.expect is not None:
            if path in locked_worktrees(repo) or hidden_index_paths(path):
                raise SystemExit(f'{path.name} is locked or has hidden changes')
            head = git('rev-parse', 'HEAD', cwd=path)
            branch = git('branch', '--show-current', cwd=path)
            if args.expect != f'{head}:{branch}':
                raise SystemExit(f'{path.name} changed since dispatch; request a fresh assignment')
            if git('show-ref', '--verify', f'refs/heads/{args.branch}', cwd=path, check=False):
                raise SystemExit(f'branch {args.branch} already exists')
        work = leftover_work(path, repo)
        if work and not args.discard:
            raise SystemExit(f'{path.name} still holds work ({", ".join(work)}); land it, '
                             f'or pass --discard if it is landed or abandoned')
        if work:
            git('reset', '--hard', cwd=path)
            git('clean', '-fd', cwd=path)  # untracked, not ignored: caches stay
        from runtime_snapshot import finish_task
        finish_task(path, repo=repo)
        # A work branch has no upstream, whatever the base (origin/main sets one by default):
        # the post-commit hook pushes only a branch that tracks its own name (git_hooks.py).
        git('switch', '--no-track', '-c' if args.expect is not None else '-C',
            args.branch, args.base, cwd=path)
        if git('config', '--get', f'branch.{args.branch}.merge', cwd=path, check=False):
            git('branch', '--unset-upstream', args.branch, cwd=path)
        git_hooks.install(repo)
        lock.truncate(0)
        lock.write(args.subsystem)
    print(f'{path.name} is on {args.branch} from {args.base}: cd {path}')
    print(f'build target: {build.default_target(path, build.build_root())}')
    return 0


def _symlink_targets(base, checkouts, index):
    """Run-cache links at any depth, including caches stored behind directory aliases."""
    from run_cache_index import DirectoryChanged
    found = set()
    base = base.absolute()
    checkouts = set(checkouts)
    # Compiler/Editor installations hold no live probe projects. Following the build
    # cache would scan every private target on each reap.
    excluded = {'builds', 'editors', 'tools'}

    prefixes = {}

    def inside(path, roots):
        key = frozenset(roots)
        if key not in prefixes:
            prefixes[key] = tuple((str(root), str(root).rstrip(os.sep)+os.sep) for root in roots)
        value = str(path)
        return any(value == root or value.startswith(prefix) for root, prefix in prefixes[key])

    def unreadable(error):
        if isinstance(error, DirectoryChanged):
            raise error  # symlink_targets() walks again
        if error.errno in (errno.ENOENT, errno.ENOTDIR, errno.ELOOP):
            return  # a run was cleaned up, or its link no longer resolves
        raise SystemExit(f'cannot inspect run-cache links: {error}; refusing to reap worktrees')

    resolved, resolving = {}, set()

    def resolve(path):
        # Cache physical prefixes too: run snapshots repeat the same runtime links.
        if path in resolved:
            return resolved[path]
        if path in resolving:
            return path  # a cyclic link cannot be traversed, but its targets are retained
        if path.parent == path:
            return Path(os.path.realpath(path))
        resolving.add(path)
        parent = resolve(path.parent)
        candidate = parent.parent if path.name == '..' else parent/path.name
        try:
            raw = Path(os.readlink(candidate))
        except OSError as error:
            if error.errno != errno.EINVAL:
                unreadable(error)
            result = candidate
        else:
            found.add(candidate)  # every source in a chain, including directory links
            target = raw if raw.is_absolute() else candidate.parent/raw
            found.add(target)
            result = resolve(target)
        resolving.remove(path)
        resolved[path] = result
        return result

    base = resolve(base)
    excluded_roots = {resolve(base/name) for name in excluded}
    pending, visited = [base], set()
    while pending:
        batch = pending[-index.batch_size:]
        del pending[-index.batch_size:]
        for directory, info in zip(batch, index.stat_many(batch)):
            # Descents into a checkout meet its root; links into a subdirectory were
            # already recorded by resolve(). Avoid rebuilding every ancestor per node.
            if directory in checkouts or (directory == base and inside(base, checkouts)):
                found.add(directory)
            try:
                if isinstance(info, OSError):
                    raise info
                identity = (info.st_dev, info.st_ino)
                if identity in visited:
                    continue
                visited.add(identity)
                for entry in index.entries(directory, info):
                    if directory == base and entry.name in excluded:
                        continue
                    try:
                        if entry.is_symlink():
                            target = resolve(Path(entry.path))
                            found.add(target)
                            if inside(target, excluded_roots):
                                continue
                            if stat.S_ISDIR(entry.stat().st_mode):
                                if target.parent == target:
                                    raise SystemExit(f'cannot scan filesystem root through run-cache alias {entry.path}')
                                pending.append(target)
                        elif entry.is_dir(follow_symlinks=False):
                            pending.append(Path(entry.path))
                    except OSError as error:
                        unreadable(error)
            except OSError as error:
                unreadable(error)
    return found


# Complete walks of the run caches while live runs change them. A repeated walk reuses the
# listings of unchanged directories, so only the directories that changed are read again.
LINK_WALK_ATTEMPTS = 3


def symlink_targets(base, checkouts=(), *, seconds=None):
    from run_cache_index import DirectoryChanged, DirectoryIndex
    import sqlite3
    for attempt in range(1, LINK_WALK_ATTEMPTS+1):
        index = None
        try:
            index = DirectoryIndex(base.absolute(), seconds=seconds)
            result = _symlink_targets(base, checkouts, index)
            index.finish()
            return result
        except DirectoryChanged as error:
            if attempt == LINK_WALK_ATTEMPTS:
                raise SystemExit(f'cannot inspect run-cache links: {error} (in {attempt} complete walks); '
                                 'refusing to reap worktrees')
            print(f'run-cache directory changed during walk {attempt}; walking again', flush=True)
        except (OSError, sqlite3.Error, ValueError) as error:
            raise SystemExit(f'cannot inspect run-cache links: {error}; refusing to reap worktrees')
        finally:
            if index is not None:
                index.close()


def run_cache(env=os.environ):
    return Path(env.get('XDG_CACHE_HOME') or Path.home()/'.cache')/'unbound'


def referenced_checkouts(links, checkouts):
    """Build membership once instead of walking every link's parents per checkout."""
    roots = {str(path): path for path in checkouts}
    found = set()
    for link in links:
        value = str(link)
        while value:
            if value in roots:
                found.add(roots[value])
            parent = os.path.dirname(value)
            if parent == value:
                break
            value = parent
    return found


def cmd_index(args, repo):
    started = time.monotonic()
    print(f'warm run-cache listings: budget {args.seconds}s; reap validates the complete tree', flush=True)
    found = symlink_targets(run_cache(), [entry[0] for entry in worktrees(repo)], seconds=args.seconds)
    print(f'{len(found)} reference paths indexed in {time.monotonic()-started:.1f}s; no worktrees removed')
    return 0


def orphaned_targets(cache, checkouts):
    """Targets whose checkout is gone: the marker names neither a registered worktree nor a directory
    holding a git checkout (a missing path, or a leftover directory without .git). A path that still
    holds .git may be a clone outside this repository, so its target is kept."""
    registered = {str(path) for path in checkouts}
    targets = cache/'targets'
    found = []
    for target in sorted(targets.iterdir()) if targets.is_dir() else []:
        if target.is_symlink() or not target.is_dir():
            continue
        try:
            owner = (target/'.unbound-source-root').read_text().strip()
        except (FileNotFoundError, NotADirectoryError):
            continue
        if owner and owner not in registered and not os.path.lexists(os.path.join(owner, '.git')):
            found.append((target, owner))
    return found


def cache_daemon(executable, arguments):
    """The compiler cache's server (tools/build.py starts kache's). It serves its cache directory;
    its working directory and environment only name the checkout whose compiler started it."""
    return Path(executable).name.startswith('kache') and b'daemon' in arguments[1:]


def live_process_paths(proc=Path('/proc'), *, uid=None, exclude_pid=None, privileged=True):
    """Paths that live processes of this user hold: working directory, executable, open and mapped
    files, as the kernel reports them (a removed directory carries ' (deleted)'). The compiler
    cache's daemon is skipped. Unlike the janitor's reference scan (tools/agents/janitor.py), command
    arguments and environment values do not count: the daemon's would name every checkout whose
    compiler once started one.

    A process that exits meanwhile is skipped. Some processes of this user are not dumpable (sandboxes,
    containers); they are read through this function run by passwordless sudo, else OSError is raised."""
    if not (proc/'self/stat').is_file():
        raise OSError('live process inspection requires Linux /proc')
    uid = os.getuid() if uid is None else uid
    found = set()
    for process in proc.glob('[0-9]*'):
        try:
            if process.stat().st_uid != uid or int(process.name) in (os.getpid(), exclude_pid):
                continue
            executable = os.readlink(process/'exe')
            if cache_daemon(executable, (process/'cmdline').read_bytes().split(b'\0')):
                continue
            found.update((executable, os.readlink(process/'cwd')))
            for descriptor in os.listdir(process/'fd'):
                try:
                    found.add(os.readlink(process/'fd'/descriptor))
                except FileNotFoundError:
                    pass  # closed meanwhile
            for line in (process/'maps').read_text().splitlines():
                fields = line.split(maxsplit=5)
                if len(fields) == 6 and fields[5].startswith('/'):
                    found.add(fields[5])
        except (FileNotFoundError, ProcessLookupError):
            continue  # exited during inspection
        except OSError as error:
            if not process.exists():
                continue
            if isinstance(error, PermissionError) and privileged:
                command = ['sudo', '-n', sys.executable, '-B', str(Path(__file__).resolve()), 'live-paths',
                           '--uid', str(uid), '--exclude-process', str(os.getpid())]
                result = subprocess.run(command, capture_output=True, text=True, timeout=60,
                                        stdin=subprocess.DEVNULL)
                if result.returncode == 0:
                    return set(json.loads(result.stdout))
                raise OSError(f'cannot inspect live process {process.name}; '
                              f'read-only helper failed: {result.stderr.strip()}') from error
            raise OSError(f'cannot inspect live process {process.name}: {error}') from error
    return found


def inside_any(root, paths):
    """Whether one of `paths` is `root` or lies below it."""
    root = str(root)
    prefix = root.rstrip(os.sep)+os.sep
    return any(path == root or path.startswith(prefix) for path in map(str, paths))


def reap_orphaned_targets(cache, checkouts, dry_run):
    """Remove orphaned targets that no live process uses (live_process_paths). Returns how many
    were removed."""
    orphans = orphaned_targets(cache, checkouts)
    if not orphans:
        return 0
    try:
        used = live_process_paths()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'keep {len(orphans)} orphaned targets: cannot inspect live processes: {error}')
        return 0
    removed = 0
    for target, owner in orphans:
        if inside_any(target, used):
            print(f'keep orphaned target {target} ({owner}): a live process uses it')
            continue
        print(f'{"would remove" if dry_run else "remove"} orphaned target {target} ({owner})')
        if not dry_run:
            shutil.rmtree(target)
        removed += 1
    return removed


def cmd_reap(args, repo):
    root = slot_root()
    main = main_checkout(repo)
    cache = build.build_root()
    # Records of worktrees whose directory (or its .git) is gone would fail every git command below.
    git('worktree', 'prune', *(['--dry-run'] if args.dry_run else []), cwd=repo)
    entries = worktrees(repo)
    locked = locked_worktrees(repo)
    # A dry run leaves prunable records in place; count them as gone, as the real run will.
    checkouts = [path for path, _, _ in entries if os.path.lexists(path/'.git') or path in locked]
    # Independent of the run-cache walk below, which refuses while live runs keep changing.
    removed = reap_orphaned_targets(cache, checkouts, args.dry_run)
    linked = None
    kept_unmerged = 0
    for path, head, branch in entries:
        if not os.path.lexists(path/'.git'):
            if args.verbose and path.exists():
                print(f'keep {path} ({branch or "detached"}): not a checkout (no .git)')
            continue
        if path == main or path.parent == root:
            kept_unmerged += bool(unmerged_commits(path, repo))
            continue
        # Cheapest checks first: there are many worktrees and `git status` is the slow one.
        reason = None
        if path in locked:
            reason = 'locked'
        elif idle_seconds(path) < args.idle_hours*3600:
            reason = 'recently active'
        elif changed_paths(path):
            reason = 'has changed or untracked paths'
        elif hidden_index_paths(path):
            reason = 'has tracked paths hidden by index flags'
        else:
            if linked is None:
                print('inspect run-cache references: full validation, no time limit', flush=True)
                roots = [entry[0] for entry in entries]
                linked = referenced_checkouts(symlink_targets(run_cache(), checkouts=roots), roots)
            if path in linked:
                reason = 'a symlink under the run caches points into it'
        if reason:
            kept_unmerged += bool(unmerged_commits(path, repo))
            if args.verbose:
                print(f'keep {path} ({branch or "detached"}): {reason}')
            continue
        # Branch worktrees retain their commits on removal. Give an otherwise unreferenced
        # detached commit a branch as well so pruning the worktree cannot lose committed work.
        if branch is None and unmerged_commits(path, repo) and not git(
                'for-each-ref', '--contains', head, '--format=%(refname)', 'refs/heads', cwd=repo):
            saved = f'reaped-worktree/{head}'
            print(f'{"would preserve" if args.dry_run else "preserve"} detached commits as {saved}')
            if not args.dry_run:
                git('branch', saved, head, cwd=repo)
        target = build.default_target(path, cache)
        print(f'{"would remove" if args.dry_run else "remove"} {path} ({branch or "detached"})'
              f'{" and " + str(target) if target.exists() else ""}')
        if not args.dry_run:
            from runtime_snapshot import finish_task
            finish_task(path, repo=repo)
            git('worktree', 'remove', str(path), cwd=repo)
            if target.exists():
                shutil.rmtree(target)
        removed += 1
    if not args.dry_run:
        git('worktree', 'prune', cwd=repo)
    print(f'{removed} removed' if not args.dry_run else f'{removed} would be removed')
    print(f'{kept_unmerged} kept with unmerged commits')
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest='command', required=True)
    create = sub.add_parser('create', help='make missing slots')
    create.add_argument('--count', type=int, default=DEFAULT_COUNT)
    sub.add_parser('list', help='show every slot')
    index = sub.add_parser('index', help='warm the run-reference index without reaping')
    index.add_argument('--seconds', type=int, default=300, choices=range(1, 301), metavar='1..300')
    prepare = sub.add_parser('prepare', help='put a slot on a fresh task branch')
    prepare.add_argument('slot', help='slot name (slot-03) or path')
    prepare.add_argument('branch')
    prepare.add_argument('--base', default='main')
    prepare.add_argument('--subsystem', default='', help='prefer this slot for the same subsystem next time')
    safety = prepare.add_mutually_exclusive_group()
    safety.add_argument('--expect', help='require the HEAD:branch from dispatch and a new branch name')
    safety.add_argument('--discard', action='store_true', help='drop leftover work that is landed or abandoned')
    reap = sub.add_parser('reap', help='remove finished non-slot worktrees and orphaned targets')
    reap.add_argument('--idle-hours', type=float, default=6)
    reap.add_argument('--dry-run', action='store_true')
    reap.add_argument('--verbose', action='store_true')
    live = sub.add_parser('live-paths')  # the read-only helper of live_process_paths(), run by sudo
    live.add_argument('--uid', type=int, required=True)
    live.add_argument('--exclude-process', type=int)
    args = parser.parse_args(argv)
    if args.command == 'live-paths':
        print(json.dumps(sorted(live_process_paths(uid=args.uid, exclude_pid=args.exclude_process,
                                                   privileged=False))))
        return 0
    repo = main_checkout(Path.cwd())
    return {'create': cmd_create, 'list': cmd_list, 'prepare': cmd_prepare, 'reap': cmd_reap,
            'index': cmd_index}[args.command](args, repo)


if __name__ == '__main__':
    raise SystemExit(main())
