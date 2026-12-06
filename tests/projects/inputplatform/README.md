# Input and host display answers

Unity 6000.0.71f1, Linux Editor, Play mode, Input System 1.19.0, both input backends.
`Reference/unity-6000.0.71f1/` has one capture for each display context, published
only after two independent GPU Editor processes exited successfully with identical records.
Repeats and their supervisor receipts stay in the validation cache. The `large` and `control`
contexts use `--display-only`; their references cover display facts only. A preliminary
large full-API pair exposed variable Game view focus and is retained only as raw cache output;
it is not a pointer oracle. Focused pointer behavior is checked by the normal private capture.

```
python3 tests/projects/inputplatform/run.py editor --release 6000.0.71f1 --label capture
python3 tests/projects/inputplatform/run.py publish --release 6000.0.71f1 --label capture
# Sequential captures on the authenticated host desktop:
python3 tests/projects/inputplatform/run.py editor --release 6000.0.71f1 --label host --host-display
python3 tests/projects/inputplatform/run.py publish --release 6000.0.71f1 --label host --host-display
UNBOUND=/path/to/unbound python3 tests/projects/inputplatform/run.py check --release 6000.0.71f1
```

The engine gate uses a private 1280x720 Xvfb with GPU rendering through VirtualGL.
It changes only that private display's clipboard. Dependencies are Xvfb, VirtualGL,
xclip, xrandr and xdotool. Host recording temporarily changes the host clipboard. The engine harness focuses its
private window before sampling; it cannot use the host Wayland connection.
`clipboard_control.py` is an independent X11 owner/reader. Reads run asynchronously
while the Editor pumps its event loop; external writes get five frames for ownership
notifications. Tests include empty, non-text, Unicode, line endings, 1 MiB text,
null, cross-property reads/writes and calls from another thread.

## Contracts and measured answers

| API / documentation, Unity 6000.0 | Documented guarantee or limitation | Measured Play mode behavior |
| --- | --- | --- |
| [systemCopyBuffer](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GUIUtility-systemCopyBuffer.html) | System-wide clipboard access | Real clipboard; null becomes empty text; absent/non-text becomes empty; both properties enforce the main thread. |
| [currentResolution](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Screen-currentResolution.html) | Windowed players report desktop size; VR has separate texture-size APIs | Desktop size, 60/1, even when the host mode is approximately 59.962 Hz. |
| [resolutions](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Screen-resolutions.html) | Monitor modes for exclusive full-screen players; do not assume those player guarantees in the Editor | Standard Editor sizes at 60/1, filtered by desktop dimensions, ordered by height then width. This differs from both Xvfb's single mode and the host's advertised modes. Display controls cover 1280x720, 1920x1080, 8192x8192 and a nonstandard 1234x777 desktop. The large control reveals all 66 standard sizes; every smaller list is its dimension-wise filter. |
| [dpi](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Screen-dpi.html) | Physical density, zero if unknown; Android reports a logical density bucket | Zero on both displays, which report no physical dimensions. Scaled logical density is not substituted. |
| [mainWindowDisplayInfo](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Screen-mainWindowDisplayInfo.html) / [GetDisplayLayout](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Screen.GetDisplayLayout.html) | Desktop standalone support; allocation guarantee excludes the Editor | Real host name, desktop size, work area and unreduced mode-clock/total ratio. Host: 173000000/2885120 and work area [0,32,1920,960]. Xvfb: 0/1 and [0,0,1280,720]. Null list throws ArgumentNullException. |
| [Display.displays](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Display-displays.html) | Player display enumeration; initial display is primary | One active Game view display; system and rendering sizes both equal the Game view, 640x360, on either desktop. |
| [Mouse.WarpCursorPosition](https://docs.unity3d.com/Packages/com.unity.inputsystem@1.19/api/UnityEngine.InputSystem.Mouse.html#UnityEngine_InputSystem_Mouse_WarpCursorPosition_UnityEngine_Vector2_) | Player window coordinates; platform restrictions apply | Asynchronous. On focused Linux X11 Game views, warps apply floor pixel rounding in X11 top-left coordinates (including outside-window targets clamped only by the X11 root screen, without warning), report displacement deltas in both backends and `Mouse X`/`Mouse Y` when unlocked, freeze reported position outside the X11 window unless a mouse button is held (re-entry reports jump delta), leave `CursorLockMode.Confined` unconfined in Editor Play mode, and keep `CursorLockMode.Locked` centered with `1.0x` `Mouse.current.delta` and `0.25x` legacy `Input.mousePositionDelta`. The Editor's fit scale/toolbar contributes a constant offset. The host Game view did not honor either warp in the earlier `run.py` host captures. No public `Cursor.WarpCursorPosition` or `Input.WarpMousePosition` exists in this release. |
| [imeCompositionMode](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Input-imeCompositionMode.html) | Auto enables IME for selected text fields; On/Off force composition availability | Initial Auto, empty composition, zero cursor position, false selection. On/Off/Auto and cursor position round-trip. Composition remains empty and selection false. |

The comparator reports every missing, extra or different record. Display-dependent values
are compared against the private display's OS rule, not literal values from the host capture.
Warp checks compare displacement, asynchronous state and agreement between legacy and package
input. They do not impose the Editor window's toolbar offset on an application window.
The displacement tolerance is 0.001 pixels for the captured fit-scale rounding.

## macOS NSPasteboard clipboard capture

`macos_clipboard.py` records and checks macOS Unity 6000.0.71f1 `GUIUtility.systemCopyBuffer` and
`EditorGUIUtility.systemCopyBuffer` against `NSPasteboard.generalPasteboard` in both windowed Play
mode (`Reference/unity-6000.0.71f1/macos-clipboard/values.jsonl`) and `-batchmode -nographics`
(`Reference/unity-6000.0.71f1/macos-clipboard-batch/values.jsonl`), each published from two
byte-identical macOS Editor runs (and identical to each other).

```
python3 tests/projects/inputplatform/macos_clipboard.py record --release 6000.0.71f1 --label L
python3 tests/projects/inputplatform/macos_clipboard.py publish --release 6000.0.71f1 L-1 L-2
python3 tests/projects/inputplatform/macos_clipboard.py record --release 6000.0.71f1 --label L --batch
python3 tests/projects/inputplatform/macos_clipboard.py publish --release 6000.0.71f1 L-1 L-2 --batch
python3 tests/projects/inputplatform/macos_clipboard.py check --release 6000.0.71f1
```

`clipboard_control.py` uses AppKit `NSPasteboard` on macOS (`get`, `set`, `nontext` via
`NSPasteboardTypePNG`, and `clear` via `clearContents`), snapshots the host pasteboard before each
run, tracks `NSPasteboard.changeCount` on every probe write (both `GUIUtility`/`EditorGUIUtility`
and `clipboard_control.py`), and restores the snapshot only when `changeCount` still matches the
probe's last write (checked immediately before `clearContents`). Because macOS
`NSPasteboard.generalPasteboard` is shared across an Aqua login session without an atomic
compare-and-swap API, run `macos_clipboard.py` in a dedicated macOS login session when full
isolation from an interactive desktop clipboard is required. The macOS matrix covers empty string, `\n`/`\r\n`/`\r`/`\t`, Unicode (BMP and
emoji), 1 MiB text, `null` (coerced to `""`), cross-property reads/writes between `GUIUtility` and
`EditorGUIUtility`, external pasteboard reads/writes, non-text PNG (`""`), cleared pasteboard
(`""`), off-main-thread `UnityException` checks for all four accessors, and zero warnings/errors.
`macos_clipboard.py check` runs Unbound in both windowed and `--headless` modes on macOS and
reports not applicable with 0 failures on other operating systems.

## macOS Mouse.WarpCursorPosition capture

`macos_warp.py` records and checks macOS Unity 6000.0.71f1 `Mouse.current.WarpCursorPosition`
in windowed Play mode (`Reference/unity-6000.0.71f1/macos-warp/values.jsonl`), published from
two byte-identical macOS Editor runs (222 records).

```
python3 tests/projects/inputplatform/macos_warp.py record --release 6000.0.71f1 --label L
python3 tests/projects/inputplatform/macos_warp.py publish --release 6000.0.71f1 L-1 L-2
python3 tests/projects/inputplatform/macos_warp.py check --release 6000.0.71f1
```

`macos_warp.py` saves the host macOS pointer position before each run and restores it (and
mouse-cursor association) in `finally`. The parity capture covers asynchronous timing (immediate
same-frame reads remain unchanged; the next frame and settled frames report the target in both
`Input.mousePosition` and `Mouse.current.position` with `[0, 0]` in both `Mouse.current.delta` and
`Input.mousePositionDelta`), in-window targets, fractional coordinates (`(180.4, 110.6)`),
outside-window targets on all four sides (`(-40, 80)`, `(120, -30)`, `(680, 140)`, `(240, 400)`),
returning inside the window, repeated same-position warps, `CursorLockMode.Confined` (in-window
and outside-window), `CursorLockMode.Locked` (in-window and outside-window, preserving lock state),
post-unlock warps, and zero warnings/errors. `macos_warp.py check` runs both the stationary-warp
Editor parity capture (222 records) and an engine-side live macOS host verification pass (46 checks,
268 total: moving onto a 2x Retina display when attached to verify `backingScaleFactor >= 2` and
actual host AppKit cursor displacement in points, immediate unlocked HID motion after a warp,
`Confined` and same-frame `Locked` warps, cumulative locked post-warp Quartz warp-jump delta
subtraction including single zero-delta native `NSEvent` delivery and subsequent locked motion, and
a live CoreGraphics interposer trace verifying that unlocked/`Confined` warps cancel suppression via
`CGAssociateMouseAndMouseCursorPosition(true)` while same-frame and settled locked warps keep the
cursor disassociated until unlock; post-warp locked motion is verified on Unbound's host path with
injected `CGEvent` mouse-move events and has no live hardware Editor reference capture) on macOS,
and reports not applicable with 0 failures on other operating systems.

## Linux X11 Mouse.WarpCursorPosition, outside-window motion, and locked-cursor capture

`linux_warp.py` records and checks Linux X11 Unity 6000.0.71f1 `Mouse.current.WarpCursorPosition`,
outside-window pointer motion/warps/drags, and `CursorLockMode.Confined`/`Locked` in windowed
Play mode on a private `1920x1080x24` Xvfb with VirtualGL (`Reference/unity-6000.0.71f1/linux-warp/values.jsonl`),
published from two independent byte-identical GPU Editor runs.

```
python3 tests/projects/inputplatform/linux_warp.py editor --release 6000.0.71f1 --label L
python3 tests/projects/inputplatform/linux_warp.py publish --release 6000.0.71f1 --label L
UNBOUND=/path/to/unbound python3 tests/projects/inputplatform/linux_warp.py check --release 6000.0.71f1
```

The Editor parity capture covers asynchronous timing (immediate same-frame position, delta, axis,
and OS X11 pointer coordinates unchanged), in-window warps, positive and negative fractional floor
rounding (`(180.1, 110.1)`/`(180.9, 110.9)` and `(-40.1, -30.1)`/`(-40.9, -30.9)`), outside-Game-View
warps on all four sides (`(-40, 80)`, `(120, -30)`, `(680, 140)`, `(240, 400)`), returning inside and
repeated same-position warps, unlocked X11 pointer motion inside, outside the Game View, outside the
entire X11 window (OS pointer moves while reported position freezes with zero delta), re-entry jump
delta, mouse-button drag outside the entire X11 window, `CursorLockMode.Confined` (unconfined in
Editor Play mode per Unity 6000.0 `Cursor.lockState` docs), `CursorLockMode.Locked` (same-frame
lock-before-warp, settled in-window/outside-window/root-clamped warps, post-warp X11 relative motion
deltas at `1.0x` in `Mouse.current.delta` and `0.25x` in `Input.mousePositionDelta` / `Mouse X`/`Y`,
view-center pinning), unlocking after warp, and zero warnings/errors. In the Linux Editor reference,
locked `Input.mousePosition` reports the GTK container center (`[700, 450]`, so the first post-unlock
legacy `Input.mousePositionDelta` measures from that container center rather than the Game View
center), whereas Unbound reports the Game View center (`[320, 180]`) consistently for both backends.
`linux_warp.py check` runs both the Editor parity capture (583 records against Unbound at `1200x680`
with `640x360` 1:1 custom rendering resolution) and a bare `640x360` standalone window verification
pass (53 checks: exact absolute targets, outside-640x360-window OS X11 cursor warps with zero
warnings, outside-window freeze and re-entry, locked center `[320, 180]`, locked motion,
`Cursor.visible` controls across lock/unlock, and same-frame unlock + outside-window warp; 636 total)
on Linux, and reports not applicable with 0 failures on other operating systems.

## Limits and follow-ups

No configured input method was available, so composition is unsupported with a clear warning;
committed text still travels through ordinary input events. There is no composition parity claim.
Other releases keep the prior host-mode interpretation. Multiple monitors,
physical-size DPI and native Wayland display metadata need their own captures.
Clipboard transport uses arboard's X11/Wayland and NSPasteboard backends; Wayland
clipboard behavior has not been measured here. The clipboard's host-error fallback stays
explicitly diagnosed. A blocking X11 event connection invalidates the cache on RandR changes and desktop
work-area properties. The work-area control changes the same output without recreating its
monitor, observes [0,40,1280,640], and then restores the full area. Its two Editor captures
match. Mode-change event tests retain the same screen identity while changing geometry;
Xvfb on this machine does not support adding another output mode. Frame pacing uses the
actual host refresh, separately from the public Editor resolution answer.

The work-area control waits up to ten seconds for each requested rectangle, including
restoration, rather than sampling after a fixed frame count. The gate also delays each
external change by 30 frames with `--work-area-delay-frames 30`, so it exercises a
notification arriving after the former ten-frame sample. Both controls compare with
the same byte-identical Editor reference.
