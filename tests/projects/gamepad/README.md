# Gamepads and joysticks

`GamepadProbe` plugs a virtual Xbox 360 pad into the machine (`/dev/uinput`, bus USB, vendor
045e, product 028e, version 0x110), moves its buttons, sticks, triggers and hat, then unplugs it,
and records per frame the Input System's devices and gamepad, and the legacy Input Manager's
joystick names, joystick buttons and axes ("Horizontal", "Vertical", "Fire1", "Jump", "Submit",
"Cancel"). Then it turns on the Input System's touch simulation and drives it with mouse states
it queues, recording the simulated touchscreen and legacy Input's touch answers. Frames take at
least 16 ms so the hotplug lands on nearly the same frames.

Measured (see `crates/unbound-runtime/src/gamepads.rs`, `managed/UnityEngine/Input/Gamepads.cs`,
`NativeInput.cs`): the Editor reads pads through its embedded SDL; Unbound loads the system's SDL2
with the upstream `SDL_GameControllerDB` (`data/profiles/sdl-gamecontrollerdb.txt`) plus minimal
per-family mapping overrides in `crates/unbound-compat/src/gamepads.rs`.
a pad SDL maps is a `Gamepad` of the "SDL" interface, its product the mapping's name, its
manufacturer udev's vendor name, its version the USB version in decimal. Its state is the
`GPAD` format (SDL's axes over 32768, y up). The legacy Input Manager reads the raw joystick:
SDL's button order and axes (over 32767, the dead zone cut out and the rest stretched).
The Editor reads no touchscreen (on Linux, nor in any Editor): touches come from the touch
simulation (or `unbound run --simulate-touch` for legacy Input), and `Input.touchSupported` is false.
Unbound loads the system's SDL2 (`libSDL2-2.0.so.0`) with the upstream SDL controller database and
per-family overrides.

The machine needs write access to `/dev/uinput` (a udev rule giving it to the `input` group, and
the user in it) and SDL2.

Make the probe scene (once; it is committed):

    ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -batchmode -quit -nographics -projectPath tests/projects/gamepad \
        -executeMethod ProbeRunner.Create -logFile ~/.cache/gamepad-create.log

Record Unity's reference: a windowed Editor on an X server of its own, which opens the scene and
enters Play mode:

    Xvfb :78 -screen 0 1920x1080x24 &
    DISPLAY=:78 GAMEPAD_PROBE_OUT=$PWD/tests/projects/gamepad/Reference sg input -c \
        "~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -projectPath tests/projects/gamepad -logFile ~/.cache/gamepad.log"

Run Unbound and compare:

    sg input -c "GAMEPAD_PROBE_OUT=/tmp/gamepad unbound run -p tests/projects/gamepad --headless 300000 --fixed-fps 60"
    python3 tests/projects/gamepad/compare.py tests/projects/gamepad/Reference/gamepad.jsonl /tmp/gamepad/gamepad.jsonl

Every record matches but one expected difference: the Editor's SDL holds back a trigger's first
move until the pad's next event (the right trigger pulled in frame 104 shows only when it is
released in frame 108), the system SDL reports it at once.

## Legacy joystick hats

The Linux Unity 6000.0.71f1 controls cover a mapped D-pad, an unmapped stick
with two hats, and both devices attached with different readings on the
same numbered axis. Unmapped hats come after the raw analog axes. For a
mapped controller, a D-pad press writes its sign and a release writes zero
on axes 6 and 7, in controller event order. The mixed-device control also
checks the all-joysticks and individual-device selectors. A mapped
four-axis pad uses the same D-pad slots. A hat held before attachment
leaves Legacy Input centered until a new direction event.

The suite compares the recorded values with `legacy_hats.py check`. The
mapped trigger-axis differences are retained as exact per-cell residuals.

## Gamepad rumble and unmapped Linux SDL joysticks

`rumble_and_joystick.py` checks three Linux Unity 6000.0.71f1 controls using
virtual `/dev/uinput` devices:

- `rumble`: a mapped Xbox 360 pad with `EV_FF`/`FF_RUMBLE`, verifying direct
  `RMBL` device commands (basic and out-of-range clamping) and
  `Gamepad.SetMotorSpeeds`, `PauseHaptics`, `ResumeHaptics`, and `ResetHaptics`
  against the kernel force-feedback upload/play events.
- `rumble-nohaptic`: the same mapped pad without `EV_FF`, verifying `RMBL`
  returns `GenericFailure` (`-1`) and emits no force-feedback events.
- `joystick`: an unmapped 15-button, 9-axis, 2-hat stick (covering joystick,
  gamepad, and out-of-range button/axis evdev codes), verifying the
  `"Linux"`/`"Joystick"` descriptor, evdev usage-hint `capabilities` JSON,
  generated Input System controls, live button/axis/hat reads, raw `LJOY`
  state memory, and unplug removal.

References live under `Reference/unity-6000.0.71f1/rumble-joystick-*.jsonl`.

## Linux pen and stylus input

`linux_pen.py` records and checks Linux Unity 6000.0.71f1 behavior for legacy pen APIs
(`Input.penEventCount`, `Input.GetPenEvent`, `Input.GetLastPenContactEvent`,
`Input.ResetPenEvents`, `Input.ClearLastPenContactEvent`, `Input.stylusTouchSupported`,
`Input.touchPressureSupported`), main-thread enforcement on all five pen methods, and a virtual
`/dev/uinput` stylus tablet (`BTN_TOOL_PEN`, `BTN_TOUCH`, `BTN_STYLUS`, `ABS_X`, `ABS_Y`,
`ABS_PRESSURE`, `ABS_TILT_X`, `ABS_TILT_Y`) with live contact/pressure/tilt events. Linux
Unity 6000.0.71f1 does not read pen/stylus hardware in either the legacy Input Manager or the
Input System package (`SupportedDevices.md`: Pen on Linux = No): `penEventCount` is 0,
`GetPenEvent` throws `ArgumentException("Invalid pen event index.")`, `GetLastPenContactEvent`
returns `default(PenData)`, `ResetPenEvents`/`ClearLastPenContactEvent` are silent no-ops, all
five enforce the main thread, and the virtual stylus produces no `Pen` or `Joystick` devices.
Reference: `Reference/unity-6000.0.71f1/linux-pen.jsonl`.

## macOS pen input (legacy and Input System)

`macos_pen.py` records and checks five macOS Unity 6000.0.71f1 profiles (each published from two
independent byte-identical macOS Editor captures):

- `legacy` (`Reference/unity-6000.0.71f1/macos-pen.jsonl`, windowed, `activeInputHandler == 2`):
  legacy pen APIs (`Input.penEventCount`, `Input.GetPenEvent`, `Input.GetLastPenContactEvent`,
  `Input.ResetPenEvents`, `Input.ClearLastPenContactEvent`, `Input.stylusTouchSupported`,
  `Input.touchPressureSupported`), main-thread enforcement on all seven APIs, live synthetic Cocoa
  tablet press/drag/release events (`NSEventSubtypeTabletPoint`, verified via positive
  `downReceived` / `upReceived` receipt on both the Editor and Unbound), and repeated calls after
  `ResetPenEvents`/`ClearLastPenContactEvent`. Legacy pen APIs deliver no events even during and
  after received tablet contact and release: `penEventCount` is 0, `GetPenEvent` throws
  `ArgumentException("Invalid pen event index.")` for any index (`-1`, `0`, `1`, `int.MaxValue`),
  `GetLastPenContactEvent` returns `default(PenData)`, `ResetPenEvents`/`ClearLastPenContactEvent`
  are silent no-ops, `stylusTouchSupported`/`touchPressureSupported` are `false`, and all seven
  enforce the main thread with `UnityException`.
- `inputsystem` (`Reference/unity-6000.0.71f1/macos-pen-inputsystem.jsonl`, windowed,
  `activeInputHandler == 1`): Input System `Pen` device enumeration (`id: 3`, `name/layout: "Pen"`,
  `interface: "OSX"`, `deviceClass: "Pen"`, `format: "PEN "`, `sizeInBits: 416`, `controls: 28`,
  `Pen.current != null`, `InputSystem.ListEnabledActions()` bindings on `<Pen>/*`), device IOCTLs
  (`RequestResetCommand` `'RSET'` returns `1`; `QENB`/`QRIB`/`SYNC`/`ENBL`/`DIMS`/`ZZZZ` return
  `-1`), all seven legacy pen APIs under `activeInputHandler == 1` (none throw
  `InvalidOperationException`, zero logs, all seven enforce the main thread; controls
  `Input.GetMouseButton(0)` and `Input.mousePosition` throw `InvalidOperationException` on the
  main thread and `UnityException` on worker threads), and live posted Cocoa tablet events
  (`NSEventTypeTabletProximity` enter/leave for pen and eraser, `NSEventSubtypeTabletPoint` tip,
  barrel1/barrel2, pressure, tilt with negated Y, rotation normalized by `/ 360.0` to `twist`,
  scaled `delta` `(dx * 0.25, dy * -0.25)` resetting to `[0, 0]` on the next frame, exact
  Retina-scaled position deltas across distinct target points `[30, 20]` and `[-16, -10]` pt,
  same-frame interleaved regular `MouseMoved` + pen-mode `TabletPoint` + eraser `TabletProximity`
  FIFO ordering, eraser routing, `'RSET'` clearing both state and eraser mode, and post-`'RSET'`
  tip routing).
- `batch-h1` (`Reference/unity-6000.0.71f1/macos-pen-batch-h1.jsonl`, `-batchmode`,
  `activeInputHandler == 1`), `legacy-only` (`macos-pen-legacy-only.jsonl`, `-batchmode`,
  `activeInputHandler == 0`), and `both-batch` (`macos-pen-both-batch.jsonl`, `-batchmode`,
  `activeInputHandler == 2`): confirm `Pen` is enumerated in `-batchmode` under
  `activeInputHandler == 1` and `2`, absent (`0` Input System devices, `Pen.current == null`)
  under `activeInputHandler == 0`, and that all seven legacy pen APIs behave identically across
  all three `activeInputHandler` settings while `Input.GetMouseButton(0)`/`Input.mousePosition`
  refuse only under `activeInputHandler == 1`.
