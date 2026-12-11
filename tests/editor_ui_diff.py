"""Compare a default_workspace GPU capture to a tightly cropped 16:10 design (Pillow).

Set UNBOUND_UI_CAPTURE to an absolute PNG path in the cache and run
python3 tools/build.py -- test --release --locked -p unbound-editor-ui --lib visual_test
then run this script with the reference and capture paths, in that order.
Only the native frame is resampled. No region is shifted or scaled independently.
"""
import argparse
import json
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageChops, ImageCms, ImageStat

# Logical design coordinates. Include the viewport edges in the comparison.
REGIONS = {
    "toolbar": (0, 0, 1344, 69),
    "hierarchy": (0, 69, 250, 601),
    "scene_bar": (250, 69, 1002, 134),
    "inspector": (1002, 69, 1344, 818),
    "project_bar": (0, 601, 1002, 664),
    "project_tree": (0, 664, 248, 818),
    "project_tiles": (248, 664, 1002, 818),
    "status": (0, 818, 1344, 840),
}


def srgb(path):
    image = Image.open(path).convert("RGB")
    if profile := image.info.get("icc_profile"):
        return ImageCms.profileToProfile(image, BytesIO(profile), ImageCms.createProfile("sRGB"))
    return image


def compare(reference, capture, heatmap):
    reference = srgb(reference)
    frame = srgb(capture)
    for image in (reference, frame):
        if abs(image.width * 5 / 8 - image.height) > 1:
            raise ValueError("expected an uncropped workspace with a 16:10 aspect ratio")
    frame = frame.resize(reference.size, Image.Resampling.LANCZOS)
    diff = ImageChops.difference(reference, frame)
    r, g, b = diff.split()
    peak = ImageChops.lighter(r, ImageChops.lighter(g, b))
    mask = Image.new("L", diff.size)
    results = {}

    def measure(name, region):
        stats = ImageStat.Stat(diff, region)
        histogram = peak.histogram(region)
        results[name] = {
            "pixels": stats.count[0],
            "mean_absolute_rgb": round(sum(stats.mean) / 3, 3),
            "max_channel_over_16_percent": round(100 * sum(histogram[17:]) / stats.count[0], 3),
        }

    for name, (left, top, right, bottom) in REGIONS.items():
        box = tuple(round(x * reference.width / 1344) if i % 2 == 0
                    else round(x * reference.height / 840)
                    for i, x in enumerate((left, top, right, bottom)))
        region = Image.new("L", diff.size)
        region.paste(255, box)
        mask.paste(255, box)
        measure(name, region)
    measure("workspace_excluding_scene_content", mask)
    if heatmap:
        heat = Image.merge("RGB", [peak.point(lambda v: v * c) for c in (3, 1.4, 0.6)])
        heat.paste((19, 22, 29), mask=ImageChops.invert(mask))
        heat.save(heatmap)
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--heatmap", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.reference, args.capture, args.heatmap), indent=2))
