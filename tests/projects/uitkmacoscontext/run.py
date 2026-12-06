#!/usr/bin/env python3
"""UI Toolkit macOS contextual menu triggers and UXML <Columns>/<SortColumnDescriptions> probe."""
import argparse
import json
import os
from pathlib import Path
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'sliderdrag', ('Assets/Scenes', 'Packages', 'ProjectSettings'))
PROFILES = ('uxml', 'macos')
OUT_VAR = 'UITK_MACOS_CONTEXT_OUT'
PROFILE_VAR = 'UITK_MACOS_CONTEXT_PROFILE'
ENGINE_ARGS = ['--frames', '120', '--size', '640x480']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=None)
    parser.add_argument('--profile', choices=PROFILES, default=None)
    args = parser.parse_intermixed_args()

    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error(f'{args.mode} requires --profile ({", ".join(PROFILES)})')

    label = args.label or time.strftime('check-%Y%m%d-%H%M%S-') + str(os.getpid())

    if args.mode == 'record':
        if args.profile == 'macos' and sys.platform != 'darwin':
            parser.error('macos profile can only be recorded on macOS')
        value_probe.record(
            PROBE, 'ProbeRunner.Record', OUT_VAR, label,
            batch=True, base=BASE, macos_batch=True,
            editor_env=lambda _out: {PROFILE_VAR: args.profile},
        )
        value_probe.seal_value_capture(value_probe.run_root(PROBE, label).resolve())
        return 0

    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, name).resolve() for name in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        expected_version = value_probe.unity_version()
        for root in roots:
            try:
                values = value_probe.read_values(root/'capture'/value_probe.VALUES)
            except (ValueError, json.JSONDecodeError, KeyError, TypeError) as error:
                raise SystemExit(f'{root}: invalid capture values: {error}') from error
            actual_profile = values.get('probe.profile')
            if actual_profile != args.profile:
                raise SystemExit(f'{root}: captured profile {actual_profile!r} does not match --profile {args.profile!r}')
            actual_version = values.get('probe.unityVersion')
            if actual_version != expected_version:
                raise SystemExit(f'{root}: captured Unity version {actual_version!r} does not match target release {expected_version!r}')
        return value_probe.publish(PROBE, args.labels, profile=args.profile)

    # gate
    selected = [args.profile] if args.profile else list(PROFILES)
    status = 0
    for profile in selected:
        if profile == 'macos' and sys.platform != 'darwin':
            if args.profile == 'macos':
                print('uitkmacoscontext macos: requires macOS host')
                return 1
            print('uitkmacoscontext macos: skipped on non-macOS host (macOS press-time triggers gated on macOS)')
            continue
        code = value_probe.gate(
            PROBE, OUT_VAR, f'{label}-{profile}', 1e-4, ENGINE_ARGS,
            base=BASE, profile=profile,
            engine_env=lambda _out, p=profile: {PROFILE_VAR: p},
        )
        status = max(status, code)
    return status


if __name__ == '__main__':
    sys.exit(main())
