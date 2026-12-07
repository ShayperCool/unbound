#!/usr/bin/env python3
"""Verify `.github/workflows/release.yml` sparse-checkout covers every `tests/` build input.

The release workflow checks out the repository without `tests/` (which holds over a gigabyte of
probe projects), except for the reference files embedded by the release build. This script parses
the managed projects built for `unbound` (`managed/Unbound.Host/Unbound.Host.csproj` and its
transitive `<ProjectReference>` graph), finds every `tests/` item they include, and checks that:

  1. `.github/workflows/release.yml` keeps `tests/` excluded by default (`sparse-checkout-cone-mode: false`);
  2. every `tests/` build input matches at least one git-tracked file;
  3. every matched file is included by the workflow's `sparse-checkout` rules; and
  4. every matched file is present on disk (catching missing files right after checkout in CI).

    python3 -B tools/release/check_sparse_checkout.py
"""
import argparse
import posixpath
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = Path('.github/workflows/release.yml')
HOST_CSPROJ = Path('managed/Unbound.Host/Unbound.Host.csproj')
BUILD_ITEM_TAGS = {'EmbeddedResource', 'Compile', 'None', 'Content', 'AdditionalFiles'}
UNALLOWLISTED_SENTINEL = 'tests/projects/__unbound_sparse_sentinel__/probe.txt'


def parse_sparse_checkout(workflow_text):
    """Return the ordered non-cone `sparse-checkout` rules from `release.yml`."""
    lines = workflow_text.splitlines()
    cone_mode = None
    rules = None
    index = 0
    while index < len(lines):
        line = lines[index]
        stripped = line.strip()
        if stripped.startswith('sparse-checkout-cone-mode:'):
            value = stripped.split(':', 1)[1].split('#', 1)[0].strip().strip('\'"').lower()
            cone_mode = value
            index += 1
        elif rules is None and re.match(r'^sparse-checkout:\s*\|[+-]?\s*(?:#.*)?$', stripped):
            base_indent = len(line) - len(line.lstrip(' '))
            rules = []
            index += 1
            while index < len(lines):
                block_line = lines[index]
                if not block_line.strip():
                    index += 1
                    continue
                indent = len(block_line) - len(block_line.lstrip(' '))
                if indent <= base_indent:
                    break
                content = block_line[indent:].rstrip()
                if content and not content.startswith('#'):
                    rules.append(content)
                index += 1
        else:
            index += 1
    if cone_mode != 'false':
        raise ValueError('release.yml must set `sparse-checkout-cone-mode: false`')
    if not rules:
        raise ValueError('release.yml has no `sparse-checkout: |` block')
    return rules


def _glob_to_regex(pattern):
    """Translate a gitignore / MSBuild POSIX glob pattern into an anchored regex."""
    out = ['^']
    i = 0
    n = len(pattern)
    while i < n:
        ch = pattern[i]
        if ch == '\\' and i + 1 < n:
            out.append(re.escape(pattern[i + 1]))
            i += 2
        elif ch == '*':
            if i + 1 < n and pattern[i + 1] == '*':
                if i + 2 < n and pattern[i + 2] == '/':
                    out.append('(?:.*/)?')
                    i += 3
                else:
                    out.append('.*')
                    i += 2
            else:
                out.append('[^/]*')
                i += 1
        elif ch == '?':
            out.append('[^/]')
            i += 1
        elif ch == '[':
            end = i + 1
            if end < n and pattern[end] in ('!', '^'):
                end += 1
            if end < n and pattern[end] == ']':
                end += 1
            while end < n and pattern[end] != ']':
                end += 1
            if end >= n:
                out.append(r'\[')
                i += 1
            else:
                body = pattern[i + 1:end]
                if body.startswith('!'):
                    body = '^' + body[1:]
                out.append('[' + body + ']')
                i = end + 1
        else:
            out.append(re.escape(ch))
            i += 1
    out.append('$')
    return re.compile(''.join(out))


def _pattern_matches_candidate(pattern, candidate):
    """Whether one normalized gitignore pattern (without leading `!` or trailing `/`) matches `candidate`."""
    if '/' in pattern:
        anchored = pattern.lstrip('/')
        return _glob_to_regex(anchored).match(candidate) is not None
    basename = candidate.rsplit('/', 1)[-1]
    return _glob_to_regex(pattern).match(basename) is not None


def sparse_checkout_includes(rules, rel_path):
    """Evaluate Git non-cone sparse-checkout rules against a repo-relative POSIX file path.

    Git (`path_matches_pattern_list`) checks from the file itself up through its ancestor
    directories; at the deepest path level matched by any rule, the last matching rule wins.
    """
    parsed = []
    for raw in rules:
        rule = raw.rstrip(' ')
        if not rule or rule.startswith('#'):
            continue
        negated = rule.startswith('!')
        if negated:
            rule = rule[1:]
        dir_only = rule.endswith('/')
        if dir_only:
            rule = rule.rstrip('/')
        if not rule:
            continue
        parsed.append((rule, negated, dir_only))

    path = rel_path.strip('/')
    parts = path.split('/')
    candidates = [(path, False)] + [('/'.join(parts[:k]), True) for k in range(len(parts) - 1, 0, -1)]
    for candidate, is_dir in candidates:
        for rule, negated, dir_only in reversed(parsed):
            if dir_only and not is_dir:
                continue
            if _pattern_matches_candidate(rule, candidate):
                return not negated
    return False


def _strip_ns(tag):
    return tag.rsplit('}', 1)[-1]


def release_csproj_paths(root):
    """Collect the managed project files built for `unbound` via `<ProjectReference>` from Unbound.Host."""
    root = Path(root).resolve()
    start = (root / HOST_CSPROJ).resolve()
    if not start.is_file():
        raise FileNotFoundError(f'missing host project: {HOST_CSPROJ}')
    seen = set()
    ordered = []
    stack = [start]
    for extra in (
        'Directory.Build.props',
        'Directory.Build.targets',
        'managed/Directory.Build.props',
        'managed/Directory.Build.targets',
    ):
        candidate = (root / extra).resolve()
        if candidate.is_file():
            stack.append(candidate)
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        ordered.append(current)
        tree = ET.parse(current)
        for element in tree.getroot().iter():
            if _strip_ns(element.tag) != 'ProjectReference':
                continue
            include = element.attrib.get('Include')
            if not include:
                continue
            ref = (current.parent / include.replace('\\', '/')).resolve()
            if not ref.is_file():
                raise FileNotFoundError(
                    f'{current.relative_to(root).as_posix()} references missing project {include}')
            stack.append(ref)
    return sorted(ordered, key=lambda p: p.relative_to(root).as_posix())


def csproj_test_includes(root, project_paths):
    """Return `(project_rel, repo_rel_pattern)` for every `tests/` item in `project_paths`."""
    root = Path(root).resolve()
    found = []
    errors = []
    for project in project_paths:
        project_rel = Path(project).resolve().relative_to(root).as_posix()
        project_dir = posixpath.dirname(project_rel)
        tree = ET.parse(project)
        for element in tree.getroot().iter():
            if _strip_ns(element.tag) not in BUILD_ITEM_TAGS:
                continue
            raw_include = element.attrib.get('Include')
            if not raw_include:
                continue
            for item in raw_include.split(';'):
                entry = item.strip().replace('\\', '/')
                if not entry or entry.startswith('@('):
                    continue
                if '$(' in entry:
                    if 'tests/' in entry or entry.endswith('/tests'):
                        errors.append(
                            f'{project_rel}: unsupported MSBuild property in tests/ Include "{entry}"')
                    continue
                normalized = posixpath.normpath(posixpath.join(project_dir, entry))
                if normalized == 'tests' or normalized.startswith('tests/'):
                    found.append((project_rel, normalized))
    return found, errors


def tracked_test_files(root):
    """Return sorted git-tracked repo-relative POSIX paths under `tests/`."""
    out = subprocess.run(
        ['git', 'ls-files', '-z', '--', 'tests'],
        check=True, capture_output=True, cwd=root,
    ).stdout
    return sorted(p.decode('utf-8') for p in out.split(b'\0') if p)


def check(root=ROOT, tracked_files=None):
    """Validate release workflow sparse-checkout rules and disk presence.

    Returns `(verified_files, errors)`.
    """
    root = Path(root).resolve()
    errors = []
    workflow_path = root / WORKFLOW
    if not workflow_path.is_file():
        return [], [f'missing release workflow: {WORKFLOW}']
    try:
        rules = parse_sparse_checkout(workflow_path.read_text(encoding='utf-8'))
    except ValueError as exc:
        return [], [str(exc)]

    if sparse_checkout_includes(rules, UNALLOWLISTED_SENTINEL):
        errors.append(
            f'{WORKFLOW}: sparse-checkout includes all of tests/ '
            f'(matched sentinel {UNALLOWLISTED_SENTINEL}); keep `!/tests/` active')

    project_paths = release_csproj_paths(root)
    includes, include_errors = csproj_test_includes(root, project_paths)
    errors.extend(include_errors)

    if tracked_files is None:
        tracked_files = tracked_test_files(root)
    else:
        tracked_files = sorted(tracked_files)

    verified = set()
    for project_rel, pattern in includes:
        matcher = _glob_to_regex(pattern)
        matches = [path for path in tracked_files if matcher.match(path)]
        if not matches:
            errors.append(f'{project_rel}: tests/ include "{pattern}" matched no tracked files')
            continue
        for path in matches:
            if not sparse_checkout_includes(rules, path):
                errors.append(
                    f'{WORKFLOW}: sparse-checkout does not include "{path}" '
                    f'(required by {project_rel} "{pattern}")')
            if not (root / path).is_file():
                errors.append(
                    f'{path}: missing on disk (required by {project_rel} "{pattern}")')
            else:
                verified.add(path)

    return sorted(verified), errors


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--root', type=Path, default=ROOT, help='repository root directory')
    args = parser.parse_args()
    verified, errors = check(args.root)
    if errors:
        for error in errors:
            print(f'sparse-checkout check failed: {error}', file=sys.stderr)
        return 1
    print(f'sparse-checkout: {len(verified)} embedded test reference(s) verified:')
    for path in verified:
        print(f'  {path}')
    return 0


if __name__ == '__main__':
    sys.exit(main())
