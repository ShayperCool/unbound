#!/usr/bin/env python3
"""Record and verify Editor tag addition and the return from Play mode."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import private_label  # noqa: E402
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent/'analyticssession', ('ProjectSettings', 'Packages'))]
VARIABLE = 'EDITOR_ADD_TAG_OUT'
CYCLE_VARIABLE = 'EDITOR_ADD_TAG_CYCLE_OUT'
REOPEN_VARIABLE = 'EDITOR_ADD_TAG_REOPEN_OUT'
COMPACT_RENDERING_ITEMS = {
    'compact-rendering-name': b'  - - [First,\n    ]\n',
    'compact-rendering-boundary': b'  - - [First,\n]\n',
    'compact-rendering-dash-map': b'  - - First\n    - Nested: Value\n',
    'compact-rendering-padding': b'  - - First  \n    Second  \n',
    'compact-rendering-comment': b'  - - First\n  # comment\n  - After\n',
    'compact-rendering-blank': b'  - - First\n   \n    Second\n',
    'compact-rendering-block': b'  - - First\n    | # Label: text\n      Body\n',
    'compact-rendering-tab-header': b'  - - First:\t\n    Body\n',
    'compact-rendering-tab-field': b'  - - First\n  \ttags: [Tabbed]\n',
    'compact-rendering-unicode-key': '  - - First\n    "Key"\u00a0: Value\n'.encode('utf-8'),
    'compact-rendering-head-child-map': b'  - - First:\n      Child: Value\n',
    'compact-rendering-continued-child-map': b'  - - First\n    Key:\n      Child: Value\n',
    'compact-rendering-tab-space-key': b'  - - First\n  \t tags: [Tabbed]\n',
    'compact-rendering-terminal-tail': b'  - - First\n    Key: Value:\n      Child\n',
    'compact-rendering-scalar-escape': b'  - - First\n    "\\uD800": Value\n',
    'compact-rendering-flow-map': b'  - - First\n    {Key: Value}\n',
    'compact-rendering-shallow-child': b'  - - First\n      Key:\n    Child: Value\n',
    'compact-rendering-nbsp-child': '  - - First\n    Key:\n      Child:\u00a0\n'.encode('utf-8'),
    'compact-rendering-quoted-flow-value': b'  - - First\n    {Key: "Value: Next"}\n',
    'compact-rendering-quoted-child-outer-field': b'  - - First\n    {Key: {Inner: "Value"}, Other: Plain}\n',
    'compact-rendering-opening-flow-quoted-field': b'  - - {Key: "Value", Other: Plain}\n',
    'compact-rendering-quoted-flow-sequence': b'  - - First\n    ["Key: Value", "Other"]\n',
    'compact-rendering-nested-quoted-flow-list': b'  - - First\n    {Key: ["Value: Next"]}\n',
}
PROFILES = {'edit': 'EditorAddTagProbe.Record', 'play': 'ImguiSkinRunner.Record',
            'cycle': 'EditorAddTagCycleProbe.Record', 'reopen': 'EditorAddTagReopenProbe.Read',
            'layers': 'EditorAddTagReopenProbe.RecordLayerNames',
            'continuations': 'EditorAddTagReopenProbe.ReadContinuations',
            'dash': 'EditorAddTagReopenProbe.ReadDashName',
            'apostrophe': 'EditorAddTagReopenProbe.ReadApostropheName',
            'quoted-markers': 'EditorAddTagReopenProbe.RecordQuotedMarkers',
            'quoted-layout': 'EditorAddTagReopenProbe.RecordQuotedLayout',
            'trailing-separator': 'EditorAddTagReopenProbe.RecordTrailingSeparator',
            'untagged-settings': 'EditorAddTagReopenProbe.RecordUntaggedSettings',
            'tagged-boundary': 'EditorAddTagReopenProbe.RecordTaggedBoundary',
            'quoted-whitespace': 'EditorAddTagReopenProbe.RecordQuotedWhitespace',
            'layout-recovery': 'EditorAddTagReopenProbe.RecordLayoutRecovery',
            'quoted-padding': 'EditorAddTagReopenProbe.RecordQuotedPadding',
            'reset-rendering': 'EditorAddTagReopenProbe.RecordRenderingReset',
            'quoted-save': 'EditorAddTagReopenProbe.ReadQuotedLayout',
            'recovered-save': 'EditorAddTagReopenProbe.ReadRecoveredLayout',
            'typed-save': 'EditorAddTagReopenProbe.ReadTypedLayout',
            'flow-edit': 'EditorAddTagReopenProbe.RecordFlowEdit',
            'flow-edit-wrapped': 'EditorAddTagReopenProbe.RecordWrappedFlowEdit',
            'flow-save': 'EditorAddTagReopenProbe.ReadFlowSettings',
            'padded-fields': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'flow-boundaries': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'flow-recovery': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'flow-tab-value': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'empty-layer-entries': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'first-tag': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'missing-tag-field': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-tag-body': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'empty-sorting-map': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tag-body-boundary': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-tab-field': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-tag-hash': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'nested-rendering-item': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-map': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-map-values': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-default-removal': 'EditorAddTagReopenProbe.RecordSortingDefaultRemoval',
            'block-sorting-maps': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'block-structured-names': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'quoted-sorting-fields': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'numeric-sorting-fields': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'block-collection-break': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-tab-name': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'sorting-item-padding': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'quoted-tab-key': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-scalar': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-scalar-body': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-boundary': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-compact-map': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-eof-spaces': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-quoted-separator': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-terminal': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-tab-marker': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-utf8-header': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-consecutive': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-block': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-flow': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-quote': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-bare': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-zero': 'EditorAddTagReopenProbe.RecordSettingsEdits',
            'tabbed-block-resumed-header': 'EditorAddTagReopenProbe.RecordSettingsEdits'}
PROFILES.update(dict.fromkeys(COMPACT_RENDERING_ITEMS, 'EditorAddTagReopenProbe.RecordSettingsEdits'))
WRITERS = {'reopen': 'EditorAddTagReopenProbe.Write',
           'continuations': 'EditorAddTagReopenProbe.WriteContinuations',
           'dash': 'EditorAddTagReopenProbe.WriteDashName',
           'apostrophe': 'EditorAddTagReopenProbe.WriteApostropheName',
           'quoted-save': 'EditorAddTagReopenProbe.WriteQuotedLayout',
           'recovered-save': 'EditorAddTagReopenProbe.WriteRecoveredLayout',
           'typed-save': 'EditorAddTagReopenProbe.WriteTypedLayout',
           'flow-save': 'EditorAddTagReopenProbe.WriteFlowSettings'}

TABBED_BLOCK_BODIES = ('tabbed-block-scalar-body', 'tabbed-block-boundary', 'tabbed-block-compact-map',
                       'tabbed-block-eof-spaces', 'tabbed-block-quoted-separator', 'tabbed-block-terminal',
                       'tabbed-block-tab-marker', 'tabbed-block-utf8-header', 'tabbed-block-consecutive',
                       'tabbed-block-resumed-block', 'tabbed-block-resumed-flow', 'tabbed-block-resumed-quote',
                       'tabbed-block-resumed-bare', 'tabbed-block-resumed-zero', 'tabbed-block-resumed-header')

COLD_READS = ('layers', 'quoted-markers', 'quoted-layout', 'trailing-separator', 'untagged-settings',
              'tagged-boundary', 'quoted-whitespace', 'layout-recovery', 'quoted-padding', 'reset-rendering',
              'flow-edit', 'flow-edit-wrapped', 'padded-fields', 'flow-boundaries',
              'flow-recovery', 'flow-tab-value', 'empty-layer-entries', 'first-tag', 'missing-tag-field',
              'tabbed-tag-body', 'empty-sorting-map', 'tag-body-boundary', 'sorting-tab-field', 'tabbed-tag-hash',
              'nested-rendering-item', 'sorting-map', 'sorting-map-values', 'sorting-default-removal',
              'block-sorting-maps', 'block-structured-names', 'quoted-sorting-fields', 'numeric-sorting-fields',
              'block-collection-break', 'sorting-tab-name', 'sorting-item-padding', 'quoted-tab-key',
              'tabbed-block-scalar') + TABBED_BLOCK_BODIES + tuple(COMPACT_RENDERING_ITEMS)
TAG_FIXTURES = {'continuations': 'TagContinuations.txt', 'quoted-markers': 'TagQuotedMarkers.txt',
                'quoted-layout': 'TagQuotedLayout.txt', 'tagged-boundary': 'TagTaggedBoundary.txt',
                'quoted-whitespace': 'TagQuotedWhitespace.txt', 'quoted-padding': 'TagQuotedPadding.txt',
                'quoted-save': 'TagQuotedLayout.txt', 'recovered-save': 'TagTaggedBoundary.txt'}
SETTINGS_TAILS = {'trailing-separator': b'--- # trailing separator\n',
                  'untagged-settings': b'--- &2\nTagManager:\n  tags:\n  - Second\n',
                  'layout-recovery': b'...\n--- &2\nIgnored:\n  list: [\n'}


def verify_method(root, method):
    launch = json.loads((root/value_probe.editor_runner.RESULT).read_text())
    command = launch['command']
    if '-executeMethod' not in command or command[command.index('-executeMethod') + 1:][:1] != [method]:
        raise SystemExit(f'{root.name} did not launch {method}')
    return launch


def verify_profile(root, profile):
    launch = verify_method(root, PROFILES[profile])
    values = value_probe.read_values(root/'capture'/value_probe.VALUES)
    if profile in WRITERS:
        saved_launch = verify_method(root/'write', WRITERS[profile])
        if saved_launch['project'] != launch['project']:
            raise SystemExit(f'{root.name} did not reopen the saved project')
        saved = value_probe.read_values(root/'write'/'capture'/value_probe.VALUES)
        if saved != values:
            raise SystemExit(f'{root.name} differs before and after reopening')
    elif profile == 'cycle':
        states = ('edit.initial', 'play.initial', 'edit.afterPlay')
        if [str(values.get(key, '')).split('|', 1)[0] for key in states] != ['False', 'True', 'False']:
            raise SystemExit(f'{root.name} did not complete an Edit to Play to Edit cycle')
    elif profile in ('edit', 'play') and values.get('initial.playing') != str(profile == 'play'):
        raise SystemExit(f'{root.name} did not record in {profile} mode')


def assemble_editor_session(root, profile):
    project = value_probe.assemble(PROBE, root, BASE)
    if profile in COLD_READS or (profile in WRITERS and profile != 'reopen'):
        fixture = (PROBE/'Fixtures'/'TagManager.asset').read_bytes()
        if profile in TAG_FIXTURES:
            names = (PROBE/'Fixtures'/TAG_FIXTURES[profile]).read_bytes()
            if profile in ('quoted-layout', 'quoted-save'):
                names = names.replace(b"--- Tail'\n", b"--- Tail'  \n", 1)
            elif profile == 'quoted-whitespace':
                names = names.replace(b'<TAB>', b'\t').replace(b'<NBSP>', '\u00a0'.encode())
            elif profile == 'quoted-padding':
                names = names.replace(b'<SP>', b' ')
            fixture = fixture.replace(b'  - Ordinary\n', names, 1)
        if profile == 'layout-recovery':
            fixture = fixture.replace(b'--- !u!78 &1\n', b'---\n--- !u!78 &1\n', 1)
            fixture = fixture.replace(b'  m_RenderingLayers:\n  - Default\n  - ~\n', b'  m_RenderingLayers:\n', 1)
        if profile == 'typed-save':
            fixture = fixture[:fixture.index(b'  layers:\n')] + (PROBE/'Fixtures'/'TagManagerSaveTypes.txt').read_bytes()
        if profile in ('flow-edit', 'flow-edit-wrapped', 'flow-save'):
            fixture = fixture.replace(b'TagManager:\n', b'TagManager:  \n', 1)
            fixture = fixture.replace(b'  - Ordinary\n', b'  - "Ordinary" Second\n    Tail\n  - Following\n', 1)
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: [{name: Default, uniqueID: 0, locked: 0},\n'
                b'    {name: null, uniqueID: 42, locked: 0}, {name: "Sort, Name", uniqueID: 77, locked: 0}]\n'
            )
            if profile == 'flow-edit':
                fixture += b'  m_RenderingLayers: [Custom0, "~", "Draw, Last"]  \n'
            else:
                fixture += b'  m_RenderingLayers: [Custom0,\n    "~", "Draw, Last"]  \n'
        if profile in ('padded-fields', 'tabbed-block-scalar') or profile in TABBED_BLOCK_BODIES:
            fixture = fixture.replace(b'  tags:\n', b'  tags:  \n', 1)
            fixture = fixture.replace(b'  layers:\n  - Default\n  - TransparentFX\n  - Ignore Raycast\n',
                                      b'  layers:\n  - First\n  - Second\n  - Third\n', 1)
            fixture = fixture.replace(b'  - Water\n  - UI\n', b'  - Fifth\n  - Sixth\n', 1)
        if profile == 'flow-boundaries':
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: [{name: Default, uniqueID: 0, locked: 0}, {name: , uniqueID: 42, locked: 0}]\n'
                b'  m_RenderingLayers: [Default, Designer\'s Layer, "Before  \n    After"] # note\n'
            )
        if profile == 'flow-recovery':
            fixture = fixture.replace(b'  tags:\n  - Ordinary\n', b'  tags:\t[Ordinary]\n', 1)
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: [{name: Default, uniqueID: 0, locked: 0}, {name:"Tight", uniqueID: 42, locked: 0}]\n'
                b'  m_RenderingLayers: [Default,\n    # note\n    Custom, A:\tB]\n'
            )
        if profile == 'empty-layer-entries':
            fixture = fixture.replace(b'  - Ordinary\n', b'  - Ordinary\n  - A:\tB\n', 1)
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: []\n'
                b'  m_RenderingLayers: [Default, Plain\n\n    Wrapped]\n'
            )
        if profile == 'flow-tab-value':
            fixture = fixture.replace(b'  m_RenderingLayers:\n  - Default\n  - ~\n',
                                      b'  m_RenderingLayers: [Default, A:\tB]\n', 1)
        if profile == 'first-tag':
            fixture = fixture.replace(b'  tags:\n  - Ordinary\n', b'  tags:  \n', 1)
        if profile == 'missing-tag-field':
            fixture = fixture.replace(b'  tags:\n  - Ordinary\n', b'', 1)
        if profile in COMPACT_RENDERING_ITEMS:
            fixture = fixture[:fixture.index(b'  tags:\n')] + (
                b'  m_RenderingLayers:\n  - Default\n' + COMPACT_RENDERING_ITEMS[profile] + b'  - Tail\n'
                b'  tags: [Following]\n  m_SortingLayers:\n'
                b'  - {name: Default, uniqueID: 0, locked: 0}\n'
                b'  - {name: Later, uniqueID: 42, locked: 0}\n'
            )
        if profile == 'tabbed-tag-body':
            fixture = fixture.replace(b'  tags:\n', b'  tags:\t\n', 1)
            fixture = fixture.replace(b'  m_RenderingLayers:\n  - Default\n  - ~\n',
                                      b'  m_RenderingLayers: [Default, {name: Wrong}, After]\n', 1)
        if profile == 'empty-sorting-map':
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: {}\n  m_RenderingLayers:\n  - Default\n  - ~\n'
            )
        if profile == 'tag-body-boundary':
            fixture = fixture.replace(b'  tags:\n', b'  tags:  \n  # note before tags\n', 1)
        if profile == 'sorting-tab-field':
            fixture = fixture.replace(b'  - name: null\n', b'  - name:\tNext\n', 1)
            fixture = fixture.replace(b'  - ~\n', b'  - CustomDraw\n', 1)
        if profile == 'tabbed-tag-hash':
            fixture = fixture.replace(b'  tags:\n', b'  tags:\t\n  # note\n', 1)
        if profile in ('nested-rendering-item', 'sorting-default-removal'):
            fixture = fixture.replace(b'  m_RenderingLayers:\n  - Default\n  - ~\n',
                                      b'  m_RenderingLayers: [Default, {name: [Wrong]}, After]\n', 1)
        if profile in ('sorting-map', 'sorting-map-values'):
            sorting = (b'{name: Custom, uniqueID: 42}' if profile == 'sorting-map' else
                       b'{first: {name: Other, uniqueID: 77}, unused: [One, Two], last: {name: Tail}}')
            fixture = fixture[:fixture.index(b'  m_SortingLayers:\n')] + (
                b'  m_SortingLayers: ' + sorting + b'\n  m_RenderingLayers: [Default, Extra]\n'
            )
        if profile == 'block-sorting-maps':
            fixture = fixture.replace(
                b'  - name: null\n    uniqueID: 42\n    locked: 0\n',
                b'  - {name:"Next", uniqueID: 42, locked: 0}\n', 1)
        if profile == 'block-structured-names':
            fixture = fixture.replace(b'  - Ordinary\n', b'  - Ordinary\n  - [WrongTag]\n  - After tag\n', 1)
            fixture = fixture.replace(b'  - ~\n', b'  - [WrongLayer]\n  - After\n', 1)
        if profile == 'quoted-sorting-fields':
            fixture = fixture.replace(
                b'  - name: null\n    uniqueID: 42\n    locked: 0\n',
                b"  - 'name': Main\n    'uniqueID': 42\n    'locked': 0\n", 1)
        if profile == 'numeric-sorting-fields':
            fixture = fixture.replace(
                b'  - name: null\n    uniqueID: 42\n    locked: 0\n',
                b'  - name: Main\n    uniqueID: 4.2e1\n    locked: 0\n', 1)
        if profile == 'block-collection-break':
            fixture = fixture.replace(
                b'  - Ordinary\n',
                b'  - Ordinary\n  - [First,\n    More]\n  - First survives\n  - [\n    Dropped]\n  - After stop\n', 1)
        if profile in ('sorting-tab-name', 'sorting-item-padding'):
            item = (b'  - {name: "Fore:\tGround", uniqueID: 42, locked: 0}\n' if profile == 'sorting-tab-name' else
                    b'  -  {name: "Next", uniqueID: 42, locked: 0}\n'
                    b'  -  name: Field\n     uniqueID: 77\n     locked: 0\n')
            fixture = fixture.replace(b'  - name: null\n    uniqueID: 42\n    locked: 0\n', item, 1)
        if profile == 'quoted-tab-key':
            fixture = fixture.replace(b'  tags:\n  - Ordinary\n', b'  "tags":\t[Ordinary]\n', 1)
        if profile == 'tabbed-block-scalar':
            fixture = fixture.replace(b'  - ~\n', b'  - | # Marker:\tcomment\n', 1)
        if profile in TABBED_BLOCK_BODIES:
            first = b'  - | # Marker:\tcomment\n    Body\n'
            remaining = b'  - > # Folded:\tcomment\n    Folded body\n  - Tail\n'
            if profile == 'tabbed-block-boundary':
                first += b'\n'
            elif profile == 'tabbed-block-compact-map':
                first = first.replace(b'| # Marker:\tcomment', b'| # Mark: er:\tcomment: More', 1)
            elif profile == 'tabbed-block-eof-spaces':
                remaining = b'  '
            elif profile == 'tabbed-block-quoted-separator':
                first = first.replace(b'| # Marker:', b'| # Mark: "Quoted: Text":', 1)
            elif profile == 'tabbed-block-terminal':
                first = first.replace(b':\tcomment\n', b':\t\n', 1)
            elif profile == 'tabbed-block-tab-marker':
                first += b'  \t# boundary\n'
            elif profile == 'tabbed-block-utf8-header':
                first = first.replace(b'| # Marker:', '| # Mark: "Quot\\éed":'.encode(), 1)
            elif profile == 'tabbed-block-consecutive':
                first += b"   - 'First extra'\n   - 'Second extra'\n"

            elif profile == 'tabbed-block-resumed-block':
                first = (b'  - | # Mark:\tcomment\n      Body\n'
                         b'    - | # Two:\tcomment\n     Body\n   - More\n')
                remaining = b'  - Tail\n'
            elif profile in ('tabbed-block-resumed-flow', 'tabbed-block-resumed-zero'):
                indentation = b'' if profile == 'tabbed-block-resumed-zero' else b'  '
                first += b'   - [First,\n' + indentation + b']\n'
                remaining = b'  - Tail\n'
            elif profile == 'tabbed-block-resumed-quote':
                first += b'   - ["First\n  Second"]\n   - [Valid,\n    Deeper]\n'
                remaining = b'  - Tail\n'
            elif profile == 'tabbed-block-resumed-bare':
                first += b'   -\n   - Next\n'
                remaining = b'  - Tail\n'
            elif profile == 'tabbed-block-resumed-header':
                first += b'   - ["First\n'
                remaining = b'--- !u!78 &2\nTagManager:\n  tags: [Other]\n'

            names = first + remaining
            if profile == 'tabbed-block-resumed-header':
                fixture = fixture[:fixture.index(b'  m_SortingLayers:')] + b'  m_RenderingLayers:\n  - Default\n' + names
            elif profile in ('tabbed-block-boundary', 'tabbed-block-terminal', 'tabbed-block-tab-marker',
                           'tabbed-block-resumed-block', 'tabbed-block-resumed-flow', 'tabbed-block-resumed-quote',
                           'tabbed-block-resumed-bare', 'tabbed-block-resumed-zero'):
                sorting = fixture.index(b'  m_SortingLayers:')
                rendering = fixture.index(b'  m_RenderingLayers:')
                rendering_field = b'  m_RenderingLayers:\n  - Default\n' + names
                sorting_field = fixture[sorting:rendering]
                if profile.startswith('tabbed-block-resumed-'):
                    sorting_field = sorting_field.replace(b'  - name: null\n', b'  - name: Later\n', 1)
                fixture = fixture[:sorting] + rendering_field + sorting_field
            else:
                fixture = fixture.replace(b'  - ~\n', names, 1)
        fixture += SETTINGS_TAILS.get(profile, b'')
        (project/'ProjectSettings'/'TagManager.asset').write_bytes(fixture)
    return project


def record_editor_session(root, label, profile):
    project = assemble_editor_session(root, profile)
    editor = value_probe.editor_runner
    launches = [('read', root, PROFILES[profile])]
    if profile in WRITERS:
        launches.insert(0, ('write', root/'write', WRITERS[profile]))
    for phase, out, method in launches:
        capture = out/'capture'
        capture.mkdir(parents=True)
        job = editor.EditorJob(project, out/'editor.log', out, ['-executeMethod', method], batch=True,
                               graphics=True, env={REOPEN_VARIABLE: str(capture)}, label=f'{label}-{phase}',
                               timeout=value_probe.RECORD_TIMEOUT)
        print(editor.summary(editor.run(job)))
        problem = editor.result_problem(out, gpu=True) or editor.jsonl_complete()(capture)
        if problem:
            raise SystemExit(f'{out}: {problem}')
        value_probe.seal_value_capture(out)


def gate_editor_session(profile, label):
    root = value_probe.run_root(PROBE, label)
    project = assemble_editor_session(root, profile)
    if profile in COLD_READS:
        result = gate_editor_process(project, root, profile, REOPEN_VARIABLE, {'EDITOR_ADD_TAG_REOPEN_ENGINE': profile})
        if result == 0 and profile != 'layers':
            return check_settings_audit(project, root, profile)
        return result
    if profile in WRITERS:
        for phase, out in (('write', root/'write'), ('read', root)):
            trigger = phase if profile == 'reopen' else f'{profile}-{phase}'
            if gate_editor_process(project, out, profile, REOPEN_VARIABLE, {'EDITOR_ADD_TAG_REOPEN_ENGINE': trigger}):
                return 1
        return check_settings_audit(project, root, profile) if profile in ('reopen', 'quoted-save', 'recovered-save', 'typed-save', 'flow-save') else 0
    variable, trigger = ((CYCLE_VARIABLE, 'EDITOR_ADD_TAG_CYCLE_ENGINE') if profile == 'cycle'
                         else (VARIABLE, 'EDITOR_ADD_TAG_ENGINE_EDIT'))
    return gate_editor_process(project, root, profile, variable, {trigger: '1'})


def check_settings_audit(project, root, profile):
    report = root/'doctor.json'
    log_path = root/'doctor.log'
    command = [str(value_probe.LAUNCHER), '--kind', 'tool', 'timeout', '120',
               value_probe.engine_cli(), 'doctor', '-p', str(project), '--json']
    with report.open('w') as output, log_path.open('w') as log:
        code = subprocess.run(command, stdout=output, stderr=log).returncode
    if code:
        print(f'{PROBE.name} {profile}: doctor exit {code}, log {log_path}')
        return 1
    incomplete = json.loads(report.read_text())['projectSettingsFields']['incomplete']
    failures = [row for row in incomplete if row.get('asset') == 'ProjectSettings/TagManager.asset']
    for failure in failures:
        print(json.dumps(failure))
    print(f'{PROBE.name} {profile}: {len(failures)} TagManager audit errors, report {report}')
    return int(bool(failures))


def gate_editor_process(project, out, profile, variable, trigger):
    capture = out/'engine'
    capture.mkdir(parents=True, exist_ok=False)
    command = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
               '--results', str(out/'results.xml')]
    env = {**os.environ, variable: str(capture), **trigger}
    with (out/'engine.log').open('w') as log:
        code = subprocess.run([str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '120', *command],
                              env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    reference = value_probe.reference_dir(PROBE, profile=profile)/value_probe.VALUES
    expected = value_probe.read_values(reference)
    try:
        actual = value_probe.read_values(capture/value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'{PROBE.name} {profile}: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    matched, failures = value_probe.compare(expected, actual, 0)
    for failure in failures:
        print(json.dumps(failure))
    print(f'{PROBE.name} {profile}: {matched}/{len(expected)} values match, {len(failures)} failures; engine exit {code}; logs {out}')
    return int(bool(failures or code))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=private_label())
    parser.add_argument('--profile', choices=PROFILES)
    args = parser.parse_intermixed_args()
    if any(not label or label in ('.', '..') or Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error('record and publish require a profile')
    if args.mode == 'record':
        root = value_probe.run_root(PROBE, args.label).resolve()
        if args.profile in WRITERS or args.profile in COLD_READS:
            record_editor_session(root, args.label, args.profile)
        else:
            variable = CYCLE_VARIABLE if args.profile == 'cycle' else VARIABLE
            value_probe.record(PROBE, PROFILES[args.profile], variable, args.label, batch=True, base=BASE, macos_batch=True)
            value_probe.seal_value_capture(root)
        verify_profile(root, args.profile)
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        if args.profile in WRITERS:
            value_probe.verify_sealed_value_repeats([root/'write' for root in roots])
        for root in roots:
            verify_profile(root, args.profile)
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    results = []
    for profile in PROFILES:
        if profile != 'play' and args.profile in (profile, None):
            results.append(gate_editor_session(profile, f'{args.label}-{profile}'))
    if args.profile in ('play', None):
        results.append(value_probe.gate(PROBE, VARIABLE, f'{args.label}-play', 0, ['--headless','120'],
                                        base=BASE, profile='play'))
    return int(any(results))


if __name__ == '__main__':
    sys.exit(main())
