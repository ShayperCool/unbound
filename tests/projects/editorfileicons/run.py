#!/usr/bin/env python3
"""Record and check generic Editor file icons."""
import argparse
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import private_label  # noqa: E402
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes',)),
        (PROBE.parent/'analyticssession', ('ProjectSettings', 'Packages'))]
METHOD = 'EditorFileIconsProbe.Record'
VARIABLE = 'EDITOR_FILE_ICONS_OUT'
PROFILES = {'dark': 1, 'light': 0}


def check_skin(root, profile):
    values = value_probe.read_values(root/'capture'/value_probe.VALUES)
    if values.get('skin') != str(bool(PROFILES[profile])):
        raise SystemExit(f'{root.name} did not record the {profile} skin')


def gate(profile, label):
    def engine_env(out):
        return {**value_probe.private_editor_prefs(out, {'UserSkin': PROFILES[profile]}),
                'EDITOR_FILE_ICONS_ENGINE': '1'}

    return value_probe.gate(PROBE, VARIABLE, f'{label}-{profile}', 0, ['--headless', '120'], base=BASE,
                            profile=profile, engine_env=engine_env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=private_label())
    parser.add_argument('--profile', choices=PROFILES)
    args = parser.parse_intermixed_args()
    if any(not label or label in ('.', '..') or Path(label).name != label
           for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error('record and publish require a skin profile')
    if args.mode == 'record':
        editor_env = None
        if sys.platform == 'linux':
            editor_env = lambda out: value_probe.private_editor_home(out, {'UserSkin': PROFILES[args.profile]})
        value_probe.record(PROBE, METHOD, VARIABLE, args.label, batch=True, base=BASE, macos_batch=True,
                           editor_env=editor_env)
        root = value_probe.run_root(PROBE, args.label).resolve()
        check_skin(root, args.profile)
        value_probe.seal_value_capture(root)
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        for root in roots:
            check_skin(root, args.profile)
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    profiles = [args.profile] if args.profile else PROFILES
    return int(any([gate(profile, args.label) for profile in profiles]))


if __name__ == '__main__':
    sys.exit(main())
