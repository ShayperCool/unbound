#!/usr/bin/env python3
"""Record and compare fresh-session, enabled legacy analytics, and reload editor-services parity."""
import argparse
import base64
import os
from pathlib import Path
import re
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent/'analyticssession', ('Packages', 'ProjectSettings'))]
VARIABLE = 'EDITORSERVICES_LIFECYCLE_OUT'
MODE_VAR = 'EDITORSERVICES_LIFECYCLE_MODE'
COMPANY = 'UnboundProbes'

PROFILES = {
    'fresh-clean': {},
    'consent-malformed': {'prefs': {'unity.end_user_consent': 'not-valid-json{'}},
    'consent-partial': {'prefs': {'unity.end_user_consent': '{"AdsIntent":1,"AnalyticsIntent":"bad"}'}},
    'consent-seeded': {'prefs': {
        'unity.end_user_consent': '{"AdsIntent":99,"AnalyticsIntent":-5}',
        'unity_connect.installation_id': 'preseeded-install-id',
    }},
    'legacy-enabled': {'legacy': True, 'perf': True, 'crash': True},
    'no-editor-capture': {'legacy': True, 'crash': True, 'capture_editor': False, 'init_startup': False},
    'perf-only': {'perf': True},
    'crash-only': {'crash': True},
    'reload': {'legacy': True, 'perf': True, 'crash': True},
}


def prefs_xml(entries):
    lines = ['<unity_prefs version_major="1" version_minor="1">']
    for key, value in sorted(entries.items()):
        encoded = base64.b64encode(value.encode('utf-8')).decode('ascii')
        lines.append(f'\t<pref name="{key}" type="string">{encoded}</pref>')
    lines.append('</unity_prefs>')
    return '\n'.join(lines) + '\n'


def product_name(profile):
    return 'EditorServicesLifecycle_' + profile.replace('-', '_')


def private_player_prefs_home(out, profile, entries):
    real = Path(os.environ['HOME'])
    home = out/'home'
    prefs_rel = Path('.config/unity3d')/COMPANY/product_name(profile)/'prefs'

    def mirror(source, target, keep):
        target.mkdir(parents=True, exist_ok=True)
        for entry in source.iterdir():
            path = target/entry.name
            if keep and entry.name == keep[0]:
                if len(keep) > 1 and entry.is_dir():
                    mirror(entry, path, keep[1:])
                continue
            path.symlink_to(entry)

    mirror(real, home, prefs_rel.parts)
    if entries is not None:
        (home/prefs_rel).parent.mkdir(parents=True, exist_ok=True)
        (home/prefs_rel).write_text(prefs_xml(entries))
    return {'HOME': str(home), MODE_VAR: profile}


def configure(project, profile, prefs_out=None):
    spec = PROFILES[profile]
    ps_path = project/'ProjectSettings/ProjectSettings.asset'
    ps = re.sub(r'^  companyName:.*$', f'  companyName: {COMPANY}', ps_path.read_text(), flags=re.M)
    ps = re.sub(r'^  productName:.*$', f'  productName: {product_name(profile)}', ps, flags=re.M)
    ps_path.write_text(ps)

    uc_path = project/'ProjectSettings/UnityConnectSettings.asset'
    uc = re.sub(r'(m_(?:EventOldUrl|EventUrl|ConfigUrl|DashboardUrl):) https?://[^\n]+',
                r'\1 http://127.0.0.1:9', uc_path.read_text())
    if spec.get('legacy'):
        uc = uc.replace('  UnityAnalyticsSettings:\n    m_Enabled: 0\n',
                        '  UnityAnalyticsSettings:\n    m_Enabled: 1\n', 1)
    if spec.get('init_startup') is False:
        uc, changed = re.subn(r'(  UnityAnalyticsSettings:\n(?:    [^\n]*\n)*?    m_InitializeOnStartup:) 1',
                              r'\1 0', uc)
        if changed != 1:
            raise ValueError('cannot clear m_InitializeOnStartup')
    if spec.get('perf'):
        uc = uc.replace('  PerformanceReportingSettings:\n    m_Enabled: 0',
                        '  PerformanceReportingSettings:\n    m_Enabled: 1', 1)
    if spec.get('crash'):
        uc = uc.replace('    m_EnableCloudDiagnosticsReporting: 0',
                        '    m_EnableCloudDiagnosticsReporting: 1', 1)
    if spec.get('capture_editor') is False:
        uc = uc.replace('    m_CaptureEditorExceptions: 1',
                        '    m_CaptureEditorExceptions: 0', 1)
    uc_path.write_text(uc)

    if prefs_out is not None and 'prefs' in spec:
        prefs_out.parent.mkdir(parents=True, exist_ok=True)
        prefs_out.write_text(prefs_xml(spec['prefs']))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    parser.add_argument('--profile', choices=PROFILES)
    args = parser.parse_args()
    if any(label in ('.', '..') or Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    selected = (args.profile,) if args.profile else tuple(PROFILES)
    if args.mode == 'publish':
        for profile in selected:
            labels = [f'{label}-{profile}' for label in args.labels]
            value_probe.verify_sealed_value_repeats([value_probe.run_root(PROBE, label).resolve() for label in labels])
            if code := value_probe.publish(PROBE, labels, profile=profile):
                return code
        return 0
    codes = []
    for profile in selected:
        label = f'{args.label}-{profile}'
        spec = PROFILES[profile]
        if args.mode == 'record':
            value_probe.record(
                PROBE, 'ImguiSkinRunner.Record', VARIABLE, label, batch=True,
                timeout=300, base=BASE,
                configure=lambda project, p=profile: configure(project, p),
                editor_env=lambda out, p=profile, s=spec: private_player_prefs_home(out, p, s.get('prefs')))
            value_probe.seal_value_capture(value_probe.run_root(PROBE, label).resolve())
        else:
            prefs_path = value_probe.run_root(PROBE, label)/'prefs'
            codes.append(value_probe.gate(
                PROBE, VARIABLE, label, 0,
                ['--headless', '120', '--player-prefs', str(prefs_path)],
                base=BASE, profile=profile,
                configure=lambda project, p=profile, pp=prefs_path: configure(project, p, pp),
                engine_env=lambda out, p=profile: {MODE_VAR: p}))
    return max(codes, default=0)


if __name__ == '__main__':
    sys.exit(main())
