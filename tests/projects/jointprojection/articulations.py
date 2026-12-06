#!/usr/bin/env python3
"""Record and compare articulation trees, damping and solver contacts."""
import argparse
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import value_probe

PROFILES = {"articulation-tree": "ARTICULATION_TREE_OUT", "articulation-axes": "ARTICULATION_AXES_OUT",
            "articulation-ownership": "ARTICULATION_OWNERSHIP_OUT",
            "articulation-settings": "ARTICULATION_SETTINGS_OUT",
            "articulation-runtime": "ARTICULATION_RUNTIME_OUT",
            "articulation-controls": "ARTICULATION_CONTROLS_OUT",
            "articulation-drives": "ARTICULATION_DRIVES_OUT",
            "articulation-dynamics": "ARTICULATION_DYNAMICS_OUT",
            "articulation-mass": "ARTICULATION_MASS_OUT",
            "articulation-batch": "ARTICULATION_BATCH_OUT",
            "articulation-invdyn": "ARTICULATION_INVDYN_OUT",
            "articulation-layers-ccd": "ARTICULATION_LAYERS_CCD_OUT",
            "articulation-nonconvex": "ARTICULATION_NONCONVEX_OUT",
            "articulation-topology": "ARTICULATION_TOPOLOGY_OUT"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("record", "publish", "gate"))
    parser.add_argument("labels", nargs="+")
    parser.add_argument("--profile", choices=PROFILES, required=True)
    args = parser.parse_args()
    if args.mode == "publish":
        return value_probe.publish(ROOT, args.labels, profile=args.profile)
    label, = args.labels
    variable = PROFILES[args.profile]
    if args.mode == "record":
        value_probe.record(ROOT, "ProbeRunner.Record", variable, label, batch=True)
        return 0
    return value_probe.gate(ROOT, variable, label, 1e-4, ["--headless", "10000"],
                            profile=args.profile)


if __name__ == "__main__":
    sys.exit(main())
