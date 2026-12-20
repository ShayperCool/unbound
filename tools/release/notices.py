#!/usr/bin/env python3
"""Write THIRD_PARTY_NOTICES.md for a release archive.

Collects the license texts of everything the archive ships besides Unbound's own code:

  - the vendored native libraries under native/ (PhysX, NvCloth, libvorbis, libtess2, ...);
  - third-party code and data in managed/, crates/, and data/ (Box2D, DotRecast, Yoga, SDL_GameControllerDB, ...);
  - the Rust crates linked into the `unbound` binary (normal dependencies only, for the build's
    target platform), including the C/C++ libraries that -sys crates compile in;
  - the NuGet packages copied into managed/ (from the managed build's project.assets.json).

Identical license texts are printed once with the list of components using them.

    python3 tools/release/notices.py --out THIRD_PARTY_NOTICES.md
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LICENSE_NAME = re.compile(
    r'(?:^|[-_.])(licen[cs]e|copying|notice|unlicense|copyright|third-?party-?notices)', re.I)
NOT_TEXT = {'.html', '.htm', '.rs', '.py', '.c', '.h', '.cpp', '.cs', '.cfg', '.json', '.toml', '.yml', '.sh', '.cmake'}
SKIP_DIRS = {'test', 'tests', 'testdata', 'examples', 'docs', 'doc', 'benches', '.git'}


def license_files(directory, depth):
    """License files in `directory`, searching `depth` levels of subdirectories."""
    found = []
    try:
        entries = sorted(os.scandir(directory), key=lambda e: e.name)
    except OSError:
        return found
    for entry in entries:
        if entry.is_file() and LICENSE_NAME.search(entry.name) \
                and Path(entry.name).suffix.lower() not in NOT_TEXT:
            found.append(Path(entry.path))
        elif entry.is_dir() and depth > 0 and entry.name.lower() not in SKIP_DIRS:
            found.extend(license_files(entry.path, depth - 1))
    return found


def read_text(path):
    text = path.read_text(encoding='utf-8', errors='replace')
    return rtf_to_text(text) if path.suffix.lower() == '.rtf' else text.strip()


def rtf_to_text(rtf):
    """The text of a simple RTF document (NuGet packages' ThirdPartyNotices.rtf)."""
    # Drop destination groups ({\*...}, font and colour tables) by brace matching.
    out, i = [], 0
    while i < len(rtf):
        if rtf[i] == '{' and re.match(r'\{\\(\*|fonttbl|colortbl)', rtf[i:]):
            depth = 0
            while i < len(rtf):
                depth += {'{': 1, '}': -1}.get(rtf[i], 0)
                i += 1
                if depth == 0:
                    break
            continue
        out.append(rtf[i])
        i += 1
    text = ''.join(out)
    text = re.sub(r'\\par\b ?\r?\n?', '\n', text)
    text = re.sub(r"\\'([0-9a-fA-F]{2})", lambda m: bytes([int(m.group(1), 16)]).decode('cp1252'), text)
    text = re.sub(r'\\[a-zA-Z]+-?\d* ?', '', text)
    text = text.replace('{', '').replace('}', '')
    return '\n'.join(line.rstrip() for line in text.splitlines()).strip()


# Standard license texts for components that ship no license file, by SPDX identifier.
STANDARD = {
    'MIT': 'MIT.txt',
    'MIT-0': 'MIT-0.txt',
    'Apache-2.0': 'Apache-2.0.txt',
    'BSL-1.0': 'BSL-1.0.txt',
    'OFL-1.1': 'OFL-1.1.txt',
    'Ubuntu-font-1.0': 'Ubuntu-font-1.0.txt',
}
# Of alternatives (`A OR B`), the one whose text is printed.
PREFERENCE = ['MIT', 'MIT-0', 'Apache-2.0', 'BSL-1.0', 'OFL-1.1', 'Ubuntu-font-1.0']


def standard_texts(name, expression, copyright):
    """The license texts for an SPDX-like expression (`MIT OR Apache-2.0`, `MIT/Apache-2.0`,
    `A AND B`), choosing one of alternatives; fails on a license without a standard text."""
    texts = []
    for conjunct in re.split(r'\s+AND\s+', expression.strip().strip('()')):
        choices = [c.strip().strip('()') for c in re.split(r'\s+OR\s+|/', conjunct)]
        chosen = next((c for c in PREFERENCE if c in choices), None)
        if chosen is None:
            sys.exit(f'notices: {name} ships no license file and its license "{expression}" has '
                     'no standard text in tools/release/licenses/; add one')
        text = read_text(ROOT / 'tools/release/licenses' / STANDARD[chosen])
        texts.append(text.replace('{copyright}', copyright))
    return texts


class Section:
    def __init__(self, title, intro):
        self.title = title
        self.intro = intro
        self.components = []  # (name, detail)
        self.texts = {}  # hash -> (text, [component names])

    def add(self, name, detail, texts):
        self.components.append((name, detail))
        for text in texts:
            key = hashlib.sha256(text.encode()).hexdigest()
            users = self.texts.setdefault(key, (text, []))[1]
            if name not in users:
                users.append(name)

    def render(self):
        out = [f'## {self.title}', '', self.intro, '']
        for name, detail in self.components:
            out.append(f'- {name}' + (f': {detail}' if detail else ''))
        out.append('')
        for text, users in self.texts.values():
            out.append(f'### {", ".join(users)}')
            out.append('')
            out.append('```')
            out.append(text.replace('```', "'''"))
            out.append('```')
            out.append('')
        return '\n'.join(out)


# Native libraries whose license notice lives inside a source or README file (either in
# `native/<dir>` or in the fetched source directory printed by `native/<dir>/source.py`):
# directory name -> (relative path, first-line marker, last-line marker).
NATIVE_IN_FILE_NOTICES = {
    'amd_bc4': ('encode.cpp', 'Copyright (c) 2007-2024', 'THE SOFTWARE.'),
    'libxmp_lite': ('README', 'Extended Module Player Lite', 'THE SOFTWARE.'),
    'stb_dxt': ('stb_dxt.h', 'stb_dxt.h - v1.04', 'ported to C by stb'),
}
# Additional license files inside skipped subdirectories (such as `docs/`) of fetched native sources.
EXTRA_NATIVE_LICENSES = {
    'freetype': ('freetype2/docs/FTL.TXT',),
}


def fetched_native_dir(directory):
    source_script = directory / 'source.py'
    if not source_script.is_file():
        return None
    out = subprocess.run([sys.executable, '-B', source_script], check=True,
                         capture_output=True, text=True, encoding='utf-8', cwd=ROOT).stdout.strip()
    if not out or not Path(out).is_dir():
        sys.exit(f'notices: {source_script} did not print a directory: {out!r}')
    return Path(out)


def native_section():
    section = Section('Native libraries',
                      'Compiled from `native/` (vendored or fetched at build time): PhysX, '
                      'NvCloth, libtess2 and Mbed TLS into the `unbound_physx` library in '
                      '`managed/`, the others into `bin/unbound`.')
    for directory in sorted((ROOT / 'native').iterdir()):
        if not directory.is_dir() or directory.name == '__pycache__' or directory.name.startswith('.'):
            continue
        files = license_files(directory, 2)
        fetched = None
        if not files:
            fetched = fetched_native_dir(directory)
            if fetched is not None:
                files = license_files(fetched, 2)
                for extra in EXTRA_NATIVE_LICENSES.get(directory.name, ()):
                    extra_path = fetched / extra
                    if not extra_path.is_file():
                        sys.exit(f'notices: native/{directory.name} expected license file '
                                 f'{extra_path} is missing')
                    if extra_path not in files:
                        files.append(extra_path)
        texts = [read_text(f) for f in files]
        if not texts and directory.name in NATIVE_IN_FILE_NOTICES:
            rel_path, first, last = NATIVE_IN_FILE_NOTICES[directory.name]
            base = fetched if fetched is not None else directory
            notice_path = base / rel_path
            if not notice_path.is_file():
                sys.exit(f'notices: native/{directory.name} notice file {notice_path} is missing')
            texts = [quoted_notice(f'native/{directory.name}', notice_path, first, last)]
        if not texts:
            sys.exit(f'notices: native/{directory.name} has no license file')
        section.add(directory.name, None, texts)
    return section


# Third-party code in Unbound's own sources whose notice is a comment in the file:
# (component, file, a text on the notice's first line, a text on its last line, MIT copyright
# holder or None). Those lines are quoted; for MIT-licensed code without the license text in the
# file, the MIT License follows with that holder.
IN_FILE_NOTICES = [
    ('Yoga 1.9.0 (C# port)', 'managed/UnityEngine/UIElements/Layout/Yoga.cs',
     'Yoga is Copyright', 'yoga/blob/1.9.0/LICENSE', 'Facebook, Inc. and its affiliates (2014-present)'),
    ('Clipper 6.4.2 (C#)', 'managed/UnityEngine/Physics2D/Clipper/clipper.cs',
     'Author    :  Angus Johnson', 'LICENSE_1_0.txt', None),
    ('Ooura FFT (fft4g, Rust port)', 'crates/unbound-audio/src/pitch.rs',
     'Copyright Takuya OOURA', 'Permission: use, copy', None),
    ('NVIDIA Video Codec SDK header (nvEncodeAPI.h)', 'crates/unbound-remote/native/nvenc/nvEncodeAPI.h',
     'This copyright notice applies', 'OTHER DEALINGS IN THE SOFTWARE', None),
]


def quoted_notice(name, path, first, last):
    lines = (ROOT / path).read_text(encoding='utf-8', errors='replace').splitlines()
    start = next((i for i, line in enumerate(lines) if first in line), None)
    end = next((i for i in range(start or 0, len(lines)) if last in lines[i]), None)
    if start is None or end is None:
        sys.exit(f'notices: the {name} notice ("{first}" ... "{last}") is no longer in {path}')
    return '\n'.join(line.rstrip() for line in lines[start:end + 1])


def ported_section():
    section = Section('Ported source code and bundled data',
                      'Third-party code and data in `managed/` (compiled into '
                      '`UnityEngine.CoreModule.dll`), `crates/`, or `data/` '
                      '(linked into `bin/unbound`).')
    tracked = subprocess.run(['git', 'ls-files', 'managed', 'crates', 'data'], check=True,
                             capture_output=True, text=True, encoding='utf-8', cwd=ROOT).stdout.splitlines()
    by_directory = {}
    for path in tracked:
        if LICENSE_NAME.search(Path(path).name) and Path(path).suffix.lower() not in NOT_TEXT:
            by_directory.setdefault(Path(path).parent.as_posix(), []).append(ROOT / path)
    for directory, files in sorted(by_directory.items()):
        section.add(directory, None, [read_text(f) for f in sorted(files)])
    for name, path, first, last, mit_holder in IN_FILE_NOTICES:
        notice = quoted_notice(name, path, first, last)
        if mit_holder is not None:
            notice += '\n\n' + read_text(ROOT / 'tools/release/licenses/MIT.txt').replace(
                '{copyright}', mit_holder)
        section.add(name, path, [notice])
    return section


def host_triple():
    out = subprocess.run(['rustc', '-vV'], check=True, capture_output=True, text=True,
                         encoding='utf-8', cwd=ROOT).stdout
    return next(line.split(': ', 1)[1] for line in out.splitlines() if line.startswith('host: '))


def rust_section(triple, binary='unbound'):
    metadata = json.loads(subprocess.run(
        ['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', triple],
        check=True, capture_output=True, text=True, encoding='utf-8', cwd=ROOT).stdout)
    packages = {p['id']: p for p in metadata['packages']}
    nodes = {n['id']: n for n in metadata['resolve']['nodes']}
    root = next(p['id'] for p in metadata['packages']
                if p['name'] == binary and p['source'] is None)
    workspace = set(metadata['workspace_members'])
    seen, stack = set(), [root]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]['deps']:
            if any(kind['kind'] is None for kind in dep['dep_kinds']):
                stack.append(dep['pkg'])
    section = Section('Rust crates',
                      f'Linked into `bin/{binary}`. A -sys crate\'s entry includes the licenses of '
                      'the C/C++ library it compiles in.')
    for package in sorted((packages[i] for i in seen - workspace),
                          key=lambda p: (p['name'], p['version'])):
        directory = Path(package['manifest_path']).parent
        depth = 4 if package['name'].endswith('-sys') else 0
        texts = [read_text(f) for f in license_files(directory, depth)]
        license = package.get('license') or 'see license file'
        if not texts:
            authors = ', '.join(package.get('authors') or []) or f'the {package["name"]} authors'
            texts = standard_texts(package['name'], package.get('license') or '', authors)
        section.add(f'{package["name"]} {package["version"]}', license, texts)
    return section


def nuget_section():
    # managed/Directory.Build.props keeps the managed build under the checkout's target/, whatever
    # CARGO_TARGET_DIR is.
    assets = ROOT / 'target/managed-build/obj/Unbound.Host/project.assets.json'
    if not assets.is_file():
        sys.exit(f'notices: {assets} is missing; build the managed engine first')
    data = json.loads(assets.read_text(encoding='utf-8'))
    folders = list(data['packageFolders'])
    section = Section('.NET packages', 'Copied into `managed/` from NuGet.')
    for key, library in sorted(data['libraries'].items()):
        if library['type'] != 'package':
            continue
        directory = next((Path(f) / library['path'] for f in folders
                          if (Path(f) / library['path']).is_dir()), None)
        if directory is None:
            sys.exit(f'notices: NuGet package {key} is not in {folders}')
        license, copyright, authors = 'see license file', '', ''
        nuspec = next(directory.glob('*.nuspec'), None)
        if nuspec is not None:
            tree = ET.parse(nuspec)
            for element in tree.iter():
                tag = element.tag.rsplit('}', 1)[-1]
                if tag == 'license' and element.text:
                    license = element.text.strip()
                elif tag == 'copyright' and element.text:
                    copyright = element.text.strip()
                elif tag == 'authors' and element.text:
                    authors = element.text.strip()
        texts = [read_text(f) for f in license_files(directory, 0)]
        if not texts:
            holder = re.sub(r'^(Copyright\s*)?(\(c\)|©)?\s*', '', copyright) or authors \
                or f'the {key.split("/")[0]} authors'
            texts = standard_texts(key, license, holder)
        section.add(key.replace('/', ' '), license, texts)
    return section


def hub_assets():
    section = Section('Hub artwork', 'Icons and fonts embedded into `bin/unbound-hub`.')
    section.add('Lucide and Feather', None, [read_text(ROOT / 'crates/unbound-hub/icons/LICENSE')])
    for font in ['PlexSans', 'PlexMono']:
        path = ROOT / 'crates/unbound-editor-ui/fonts' / f'{font}.LICENSE'
        section.add(font, None, [read_text(path)])
    return section


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--triple', help='Rust target triple (default: the host)')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--hub', action='store_true', help='only the standalone Hub dependencies')
    args = parser.parse_args()
    triple = args.triple or host_triple()
    sections = ([hub_assets(), rust_section(triple, 'unbound-hub')] if args.hub else
                [native_section(), ported_section(), rust_section(triple), nuget_section()])
    header = ('# Third-party notices\n\nUnbound itself is licensed under the MIT License '
              '(`LICENSE`). This archive also contains the following third-party software, '
              'each under its own license.\n')
    args.out.write_text(header + '\n' + '\n'.join(s.render() for s in sections), encoding='utf-8')
    print(f'notices: {sum(len(s.components) for s in sections)} components -> {args.out}')


if __name__ == '__main__':
    main()
