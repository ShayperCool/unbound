#!/usr/bin/env python3
"""Plan the next wave for the orchestrator. Without tasks, print a host snapshot.

    dispatch.py --host mac --limit 2 --active slot-01=audio
    dispatch.py --local linux-gpu --portable physics --peer /path/to/mac.json

Only the orchestrator knows active assignments before the first edit. Pass
--active for each one, including workers dispatched since the last snapshot.
This command does not contact peers, switch branches or interrupt running jobs.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

import slot
import janitor
from validation import job_runner  # tools/ is on sys.path via slot

# Scheduling hints, independent of the runner's hard limits. The default build
# slice holds 9 GiB across three slots. Once one in ten seconds is lost to I/O
# across all runnable tasks, avoid launching a second wave into that backlog.
WORKER_GIB = 3
IO_FULL_PERCENT = 10
# Allow a handoff of the snapshot through the orchestrator, not a later wave.
MAX_AGE_SECONDS = 120


def memory_gib(platform, report):
    if platform == 'darwin':
        size = re.search(r'page size of (\d+) bytes', report)
        pages = dict(re.findall(r'^Pages (free|inactive):\s+(\d+)', report, re.M))
        if size and 'free' in pages and 'inactive' in pages:
            return sum(map(int, pages.values())) * int(size[1]) / janitor.GIB
    else:
        available = re.search(r'^MemAvailable:\s+(\d+) kB', report, re.M)
        if available:
            return int(available[1])*1024 / janitor.GIB
    raise ValueError('cannot read available memory')


def io_stall(report):
    match = re.search(r'^full .*?avg60=([\d.]+)', report, re.M)
    return float(match[1]) if match else None


def snapshot(host, limit, active):
    repo = slot.main_checkout(Path.cwd())
    main = slot.git('rev-parse', 'main', cwd=repo)
    pressure = Path('/proc/pressure/io')
    memory = (subprocess.check_output(['vm_stat'], text=True) if sys.platform == 'darwin'
              else Path('/proc/meminfo').read_text())
    queue = job_runner.build_queue_status() if job_runner.CONFIG.exists() else None
    free = janitor.free_space(repo, [slot.slot_root()])
    host = dict(host=host, time=int(time.time()), main=main, limit=limit, active=active,
                memory_gib=round(memory_gib(sys.platform, memory), 2),
                disk_gib=round(min(free.values()) / janitor.GIB, 2),
                io_full=io_stall(pressure.read_text()) if pressure.exists() else None,
                busy_cpu=os.getloadavg()[0] >= (os.cpu_count() or 1), queue=queue)
    # A cold git status on every checkout can itself exacerbate I/O stalls.
    host['slots'] = slot.available_slots(repo, active) if capacity(host) else []
    return host


def capacity(host):
    """How many more workers to launch now. Never withdraw a running job."""
    active = len(host['active'])
    room = min(host['limit'] - active, int(host['memory_gib'] // WORKER_GIB))
    if 'slots' in host:
        room = min(room, len(host['slots']))
    queue = host['queue']
    if (host['disk_gib'] < janitor.HARD_STOP_FREE_GIB or
            (host['io_full'] or 0) >= IO_FULL_PERCENT or host['busy_cpu'] or
            (queue and (queue['waiting'] or queue['running'] >= queue['capacity']))):
        room = min(room, 1 - active)
    return max(0, room)


def assign(hosts, local, portable):
    """Fill local-only tasks first. Never place a subsystem or a slot twice."""
    first = hosts[0]
    available, busy = {}, set()
    for host in hosts:
        name = host['host']
        if (not name or name in available or host['main'] != first['main'] or
                abs(host['time']-first['time']) > MAX_AGE_SECONDS):
            raise ValueError(f'duplicate, stale or different main for {name!r}; refresh snapshots')
        busy.update(host['active'].values())
        slots = {s['name']: s for s in host['slots'] if s['name'] not in host['active']}
        available[name] = (capacity(host), slots)
    start, defer = [], []
    pending = set(local + portable)
    for area, pool in [(a, hosts[:1]) for a in local] + [(a, hosts) for a in portable]:
        pending.discard(area)
        choices = []
        for host in pool:
            name = host['host']
            room, slots = available[name]
            if room <= 0 or area in busy:
                continue
            for s in slots.values():
                # Preserve matching warm checkouts. Among equivalent slots, prefer
                # a machine with space for more work and keep a local tie local.
                warm = s['warm']
                score = (warm and s['subsystem'] == area,
                         not (warm and s['subsystem'] in pending),
                         warm, room, name == first['host'])
                choices.append((score, name, s))
        if not choices:
            defer.append(area)
            continue
        _, name, chosen = max(choices, key=lambda c: c[0])
        room, slots = available[name]
        del slots[chosen['name']]
        available[name] = room-1, slots
        busy.add(area)
        start.append(dict(subsystem=area, host=name, slot=chosen['name'], expect=chosen['expect']))
    return dict(start=start, defer=defer, capacity={h['host']: capacity(h) for h in hosts})


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--host', default='local', help='orchestrator environment ID or an unambiguous alias')
    parser.add_argument('--limit', type=int, default=5, help='maximum simultaneous workers on this host')
    parser.add_argument('--active', action='append', default=[], metavar='SLOT=SUBSYSTEM')
    parser.add_argument('--peer', type=Path, action='append', default=[], help='fresh peer snapshot')
    parser.add_argument('--local', action='append', default=[], metavar='SUBSYSTEM')
    parser.add_argument('--portable', action='append', default=[], metavar='SUBSYSTEM')
    args = parser.parse_args(argv)
    if args.limit < 0 or not args.host or not all(args.local + args.portable):
        parser.error('expected non-negative limit and non-empty host and subsystem names')
    active = {}
    for pair in args.active:
        key, _, value = pair.partition('=')
        if not key or not value or key in active:
            parser.error('each --active must be a distinct SLOT=SUBSYSTEM')
        active[key] = value
    try:
        here = snapshot(args.host, args.limit, active)
        if args.local or args.portable:
            hosts = [here] + [json.loads(p.read_text()) for p in args.peer]
            result = assign(hosts, args.local, args.portable)
        else:
            result = here
        print(json.dumps(result))
    except (OSError, ValueError, TypeError, KeyError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
