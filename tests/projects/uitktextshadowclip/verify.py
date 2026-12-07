#!/usr/bin/env python3
"""Compare a text shadow clip capture (run.py) with the Editor reference.

    python3 tests/projects/uitktextshadowclip/verify.py --release 6000.0.71f1 --candidate <capture dir> [--reference <dir>]

clip.jsonl (each element's resolved outline and layout) must be equal. In each image (panel scale 1
and 1.25) every pure text cell is compared inside its edge (2 pixels in) with zero tolerance; cells
with inner bordered/rounded boxes allow the recorded 1-3 LSB edge anti-aliasing residual (never
over 8). The whole image prints mean, worst channel difference and pixels over 8.
"""
import argparse
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
from probe_paths import device_reference_root  # noqa: E402
from value_probe import read_png  # noqa: E402

CASES = [
    'uss-blur0', 'uss-blur4', 'uss-blur12', 'uss-blur24',
    'uss-off-pos', 'uss-off-neg', 'uss-outline-shadow', 'button-textel',
    'size-small-14', 'size-large-64', 'ttf-pad5-blur12', 'ttf-pad18-blur24',
    'overflow-visible', 'overflow-hidden', 'clip-round-parent', 'opacity-and-alpha',
    'multiline-glyphs', 'richtext-color', 'dyn-remove', 'detach-and-dyncolor',
]
COLUMNS, CELL_W, CELL_H, MARGIN, INSET = 4, 160, 96, 2, 2
IMAGES = {'clip-1.png': 1.0, 'clip-1.25.png': 1.25}
# Cells that draw inner filled/rounded rectangles or button borders whose AA edges may differ by 1-3 LSB.
CELL_LIMITS = {
    'button-textel': 3,
    'overflow-visible': 2,
    'overflow-hidden': 2,
    'clip-round-parent': 2,
}
IMAGE_LIMITS = {'clip-1.png': (0.02, 8, 0), 'clip-1.25.png': (0.05, 8, 0)}


def differences(a, b):
    wa, ha, ra = read_png(a)
    wb, hb, rb = read_png(b)
    if (wa, ha) != (wb, hb):
        return None
    return [[max(abs(row_a[x + k] - row_b[x + k]) for k in range(4)) for x in range(0, len(row_a), 4)]
            for row_a, row_b in zip(ra, rb)]


def cell(index, scale):
    x = MARGIN + (index % COLUMNS) * CELL_W
    y = MARGIN + (index // COLUMNS) * CELL_H
    return (round(x * scale) + INSET, round(y * scale) + INSET,
            round((x + CELL_W - 2 * MARGIN) * scale) - INSET, round((y + CELL_H - 2 * MARGIN) * scale) - INSET)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--release', required=True)
    p.add_argument('--candidate', type=Path, required=True)
    p.add_argument('--reference', type=Path)
    a = p.parse_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = a.release
    reference = a.reference or device_reference_root(ROOT)
    checks = failures = 0
    expected = (reference / 'clip.jsonl').read_text().splitlines()
    actual = (a.candidate / 'clip.jsonl').read_text().splitlines() if (a.candidate / 'clip.jsonl').is_file() else []
    for i in range(max(len(expected), len(actual))):
        checks += 1
        x = json.loads(expected[i]) if i < len(expected) else None
        y = json.loads(actual[i]) if i < len(actual) else None
        if x != y:
            failures += 1
            print(f'line {i}: {json.dumps(y)} vs {json.dumps(x)}')
    for image, scale in IMAGES.items():
        r, c = reference / image, a.candidate / image
        checks += 1 + len(CASES)
        if not r.is_file() or not c.is_file():
            print(f'{image}: missing')
            failures += 1 + len(CASES)
            continue
        d = differences(r, c)
        if d is None:
            print(f'{image}: size differs')
            failures += 1 + len(CASES)
            continue
        for index, name in enumerate(CASES):
            x0, y0, x1, y1 = cell(index, scale)
            worst = max(max(row[x0:x1]) for row in d[y0:y1])
            allowed = CELL_LIMITS.get(name, 0)
            if worst > allowed:
                failures += 1
                over = sum(v > 8 for row in d[y0:y1] for v in row[x0:x1])
                print(f'{image} {name}: worst {worst} (limit {allowed}), over 8: {over}')
        values = [v for row in d for v in row]
        mean, worst, over = sum(values) / len(values), max(values), sum(v > 8 for v in values)
        print(f'{image}: mean {mean:.3f}, worst {worst}, over 8: {over}')
        limit = IMAGE_LIMITS[image]
        if mean > limit[0] or worst > limit[1] or over > limit[2]:
            print(f'{image}: beyond the recorded residuals (mean {limit[0]}, worst {limit[1]}, over 8: {limit[2]})')
            failures += 1
    print(f'{checks - failures}/{checks} text shadow clip checks match')
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
