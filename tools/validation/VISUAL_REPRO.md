# Focused Android gameplay comparisons

Use `visual_repro.py` with Python 3, NumPy and Pillow. The private Python
runner, both games, injected deterministic drivers, APKs and run data stay
outside Git. Use a trusted runner and the same driver revision throughout.

## Capture once

Wrap the usual full two-sided run. Keep the normal runner arguments,
including the full frame schedule and environment settings. Use a private
output directory per concurrent run.

```sh
tool=tools/validation/visual_repro.py
python3 "$tool" run "$runner" --game "$game" --out-dir "$out" "${runner_args[@]}"
```

The wrapper forwards the runner's exit status and archives any fresh
`$out/$game/detector_report.json`, including failed comparisons. If the
runner succeeds without writing a fresh report or archiving fails, the
wrapper exits 2. Always read the original verdict. A detector can report
FAIL and exit 0. To archive a completed run directly, keep its sibling
`frames/{a,u}/fNNNN.png` files and optional `logs/` together.

```sh
batch=$(python3 "$tool" export "$out/$game/detector_report.json")
jq '.drivers, (.cases | to_entries[:5])' "$batch/index.json"
```

Each invocation prints a new directory under
`${XDG_CACHE_HOME:-$HOME/.cache}/unbound/validation/visual-repro/`. It follows
the validation cache onto its storage volume. It contains the
unaltered report and one pair of PNGs per affected frame. `index.json`
maps each case ID to the original frame and finding, including its
`[x, y, width, height]` in pixels from the top left. Overlapping regions,
specialized findings and persistent samples stay distinct. A failing
category without a region gets a representative full frame. For each
persistently failing screen edge the archive identifies the frame with
the largest tile error on that edge and the corresponding pixel strip. Both sides'
scene, camera and gameplay metrics are stored by frame. Driver names come
from injection metadata or the start of the local log for prebuilt APKs.
Missing metadata remains unknown. Missing images and invalid regions are
reported in the index and fail export. Retain the batch while working on
the defect and record its path and case ID with the private issue. These
archives survive normal run cleanup. Retire unreferenced batches when
the full verification is complete and the evidence is no longer needed.

## Iterate

Select a case ID from the index. To compare a fresh Unbound PNG captured
at the same moment and resolution, run

```sh
python3 "$tool" check "$batch" "$case_id" "$candidate_png"
```

The PNG alone cannot prove the gameplay state or capture environment.
For a new capture, build a signed Unbound APK with the original driver
and use a **dedicated disposable Android emulator**. The runner takes
the fleet AVD lock, uninstalls and installs the package, changes display
and network settings and removes the app afterwards. Do not use an active
worker's emulator.

```sh
python3 "$tool" replay "$batch" "$case_id" --runner "$runner" \
    --apk "$candidate_apk" --serial "$dedicated_emulator_serial"
```

Replay verifies the package, ABI and signature on a temporary private
copy of the APK and installs that same copy. Keep space for one extra APK.
For older reports without a recorded FPS mode, supply the original
`--fps-mode det50_uncapped` or `--fps-mode det50_native_fps`. Replay runs
the game from startup through the selected simulation frame with one
screenshot barrier. It reuses the archived Unity frame. Skipping earlier
screenshot pauses can affect timing. Replay checks the original recorded
Unbound scene, camera, phase and action count when present. If the state
changes, inspect the replay log and `runtime.json` and run the original
schedule. A real fix may change the camera or progression itself.

Both commands verify archived report and image digests, Unity provenance
and environment parity. Each comparison writes a fresh subdirectory with
the candidate, a full 4× absolute RGB difference heatmap, a crop strip
(original Unbound, candidate, Unity, heatmap) and `comparison.json`. It
reports full-frame RGB MAE, maximum 16×16 tile MAE, region MAE and peak
channel error before and after. Exit 0 indicates an exact RGB match,
1 means some pixels differ and 2 signals invalid evidence or a failed
replay. These statuses are diagnostic only.

After a fix, add a permanent regression test or probe and repeat the full
interactive two-sided gameplay run. Use the unchanged detector, tolerances
and gameplay, environment and performance gates to decide parity.
