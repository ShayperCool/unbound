#!/usr/bin/env python3
"""Settled streamed/compressed completion, buffer lifetime, seek restoration and negative-pitch controls."""
import argparse
import datetime
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys

FIXTURE = Path(__file__).resolve().parent
REPO = FIXTURE.parents[2]
sys.path.insert(0, str(REPO/'tests'))
from editor_runner import EditorJob, run, summary, result_problem
from probe_paths import project_copy, shared_runtime
from compare import compare, header, samples
from pack import pack


REQUIRED_ASSETS = (
    'pcm_long', 'pcm_48_below', 'pcm_48_at', 'pcm_44_below', 'pcm_44_at',
    'vorbis_long', 'vorbis_short', 'vorbis_decomp', 'vorbis_cim',
    'adpcm_long', 'adpcm_short',
    'vorbis_4ch_cim', 'vorbis_4ch_stream_short', 'pcm_4ch_cim',
)


def verify(root, release, rate):
    meta = header(root)
    assert meta['release'] == release and meta['rate'] == rate == 48000
    for name in REQUIRED_ASSETS:
        for field in ('samples', 'channels', 'frequency', 'loadType', 'initLoad',
                      'getData', 'getDataLog', 'afterGetDataLoad', 'setData', 'setDataLog',
                      'loadAfterPlay', 'loadAfterStop'):
            assert f'asset.{name}.{field}' in meta, f'missing asset.{name}.{field}'
    for key, blocks in (
        ('clock.pcm_48_below.once', 7),
        ('clock.pcm_48_at.once', 7),
        ('seek.before.pcm_long', 6),
        ('seek.replace.clipB', 3),
        ('oneshot.pcm_long', 39),
        ('negpitch.oneshot.pcm_on_vorbis', 15),
        ('userstream.once', 10),
        ('userstream.loop', 10),
    ):
        assert meta[key] == dict(file=key+'.f32', frames=blocks*1024, channels=2), key
        data = samples(root, meta[key])
        assert len(data) == blocks*2048 and all(map(math.isfinite, data))
        assert any(abs(v) > 0.01 for v in data), key
    for key in ('clock.vorbis_long.once', 'clock.adpcm_long.once', 'oneshot.vorbis_long'):
        assert any(meta.get(f'{key}.audible.{i}') for i in range(38)), key
    assert 'negpitch.preassign.render.1' in meta
    assert 'negpitch.oneshot.vorbis_on_pcm.render.1' in meta
    assert 'unload.clone.vorbis_4ch_cim.cloneAfter' in meta
    assert 'overlap.a.render.42' in meta and 'overlap.b.render.9' in meta
    print('Complete stream completion capture:', root, flush=True)


def capture(args, do_verify=True, check_exit=True):
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=False)
    project = work/'project'
    returncode = 0
    if args.mode == 'native':
        project_copy(FIXTURE, project, fresh=True, package_cache=False)
        for name, part in [('StreamCompletionProbe.cs', 'Scripts'), ('StreamCompletionRunner.cs', 'Editor')]:
            (project/'Assets'/part).mkdir(parents=True, exist_ok=True)
            shutil.copy2(FIXTURE/'Controls'/name, project/'Assets'/part/name)
        result = run(EditorJob(project, work/'editor.log', work/'editor', batch=True,
                               args=['-executeMethod', 'StreamCompletionRunner.Record'],
                               env={'P057_OUT': str(work/'capture')},
                               editor=Path.home()/'Unity/Hub/Editor'/args.release/'Editor/Unity', timeout=600))
        print(summary(result), flush=True)
        problem = result_problem(work/'editor', gpu=True)
        if problem:
            raise SystemExit(problem)
    else:
        if (FIXTURE/'Controls/StreamCompletionProbe.cs').read_bytes() != (args.project/'Assets/Scripts/StreamCompletionProbe.cs').read_bytes():
            raise SystemExit('Stream completion source changed; record a fresh authored project')
        project_copy(args.project, project, fresh=True)
        env = dict(os.environ, P057_OUT=str(work/'capture'),
                   UNBOUND_MANAGED_DIR=str(args.runtime/'managed'), LD_LIBRARY_PATH=str(args.runtime/'managed'),
                   UNBOUND_CACHE=str(work/'cache'))
        with (work/'engine.log').open('w') as log:
            proc = subprocess.run([str(Path.home()/'.cache/compat/with-heavy-job'), '--kind', 'engine-cpu', 'timeout', '600',
                                   str(args.runtime/'unbound'), 'run', '-p', str(project),
                                   '--scene', 'Assets/Scenes/StreamCompletion.unity',
                                   '--headless', '2000', '--no-watch', '--fixed-fps', '60'], env=env, stdout=log,
                                  stderr=subprocess.STDOUT, check=check_exit)
            returncode = proc.returncode
    if do_verify:
        verify(work/'capture', args.release, args.rate)
    if (work/'capture').exists():
        pack(work/'capture')
    return returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('native', 'engine', 'publish', 'gate'))
    parser.add_argument('--release', required=True)
    parser.add_argument('--rate', type=int, choices=(48000,), default=48000)
    parser.add_argument('--work', type=Path)
    parser.add_argument('--project', type=Path)
    parser.add_argument('--runtime', type=Path)
    parser.add_argument('--candidate', type=Path)
    parser.add_argument('--repeat', type=Path)
    parser.add_argument('--report', type=Path)
    args = parser.parse_args()
    reference = FIXTURE/'Reference'/('unity-'+args.release)/f'stream-completion-rate-{args.rate}'
    if args.mode in ('native', 'engine'):
        capture(args)
    elif args.mode == 'publish':
        if args.candidate.resolve() == args.repeat.resolve():
            parser.error('two independent captures required')
        for root in (args.candidate, args.repeat):
            verify(root, args.release, args.rate)
        if compare(args.candidate, args.repeat, args.report, exact=True):
            raise SystemExit('Native repeats differ')
        if reference.exists():
            shutil.rmtree(reference)
        shutil.copytree(args.candidate, reference)
        pack(reference)
    else:
        work = args.work or Path.home()/'.cache/unbound'/('p057-stream-completion-gate-'+datetime.datetime.now().strftime('%Y%m%d-%H%M%S-%f'))
        work.mkdir(parents=True, exist_ok=False)
        runtime = args.runtime or shared_runtime(Path(os.environ['UNBOUND']), work/'runtime')
        subprocess.run([sys.executable, str(REPO/'tests/authored_project.py'), 'assemble', 'mixersuspend', 'stream-completion',
                        '--release', args.release, '--out', str(work/'authored')], check=True)
        child = argparse.Namespace(mode='engine', work=work/'engine-48000', project=work/'authored',
                                   runtime=runtime, release=args.release, rate=48000)
        rc = capture(child, do_verify=False, check_exit=False)
        capture_dir = child.work/'capture'
        capture_dir.mkdir(parents=True, exist_ok=True)
        manifest_corrupt = False
        manifest_path = capture_dir/'capture.json'
        if manifest_path.exists():
            try:
                parsed = json.loads(manifest_path.read_text())
                if not isinstance(parsed, dict):
                    manifest_corrupt = True
            except (json.JSONDecodeError, UnicodeDecodeError):
                manifest_corrupt = True
            if manifest_corrupt:
                manifest_path.rename(child.work/'capture.json.corrupt')
        failed = compare(reference, capture_dir, work/'report-48000.jsonl.gz')
        if rc == 0 and not manifest_corrupt and failed == 0:
            verify(capture_dir, args.release, 48000)
        return bool(rc or manifest_corrupt or failed)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
