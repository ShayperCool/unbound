# Linux X11 IME parity

Unity 6000.0.71f1, Linux x86_64 Editor, Play mode (windowed X11 OpenGL Core on private Xvfb
with VirtualGL, and `-batchmode -nographics`), Input System 1.19.0, both input backends.

`Reference/unity-6000.0.71f1/windowed.jsonl` and `Reference/unity-6000.0.71f1/batch.jsonl`
are each published from two independent byte-identical Linux Editor captures.

```
python3 tests/projects/linuxime/run.py record --release 6000.0.71f1 --label L
python3 tests/projects/linuxime/run.py publish --release 6000.0.71f1 --label L
python3 tests/projects/linuxime/run.py record --release 6000.0.71f1 --label L --batch
python3 tests/projects/linuxime/run.py publish --release 6000.0.71f1 --label L --batch
UNBOUND=/path/to/unbound python3 tests/projects/linuxime/run.py check --release 6000.0.71f1
```

## Coverage

- **Defaults, round-trips, and main-thread enforcement** (windowed and batch/headless):
  - `Input.imeCompositionMode` (default `Auto`), `Input.compositionString` (`""`),
    `Input.compositionCursorPos` (`(0,0)`), `Input.imeIsSelected` (`false`), and
    `GUIUtility` mirrors (`imeCompositionMode`, `compositionString`, `compositionCursorPos`,
    `textFieldInput`).
  - `On` / `Off` / `Auto` mode, cursor position, and `GUIUtility.textFieldInput` round-trips
    across `Input` and `GUIUtility`.
  - All six `Input` IME accessors and all seven `GUIUtility` IME/`textFieldInput` accessors
    throw `UnityException` off the main thread.
  - Zero IME warnings or errors logged (batchmode logs 0 warnings total; windowed logs only
    the `PanelSettings` theme warning matching the Editor).
- **Linux X11 IME state and Input System `Keyboard` commands** (windowed):
  - `Input.imeIsSelected`, `Keyboard.current.imeSelected.isPressed`, and
    `Input.compositionString` remain `false` / `""` across `Auto`, `On`, and `Off`, and
    `Keyboard.current.onIMECompositionChange` does not fire (confirmed both with default X11
    and with configured GTK input methods such as `cyrillic_translit` and `multipress`).
  - `EnableIMECompositionCommand` (`Keyboard.current.SetIMEEnabled`) and
    `SetIMECursorPositionCommand` (`Keyboard.current.SetIMECursorPosition`) return `-1`
    and leave `Input.imeCompositionMode`, `GUIUtility.textFieldInput`, and
    `Input.compositionCursorPos` unchanged.
  - X11 ASCII and US-International dead-key (`dead_acute` + `e`) typing deliver text without
    populating `Input.compositionString` or flipping `Input.imeIsSelected`.
- **IMGUI text-field integration** (windowed):
  - `GUI.TextField` under `IMECompositionMode.Auto`: sets `GUIUtility.textFieldInput` while
    focused, keeps `Auto` mode, updates `Input.compositionCursorPos` inside the field rect,
    replaces active selection with typed and dead-key-composed text, clears
    `GUIUtility.textFieldInput` on blur, and clears `GUIUtility.textFieldInput` on the next
    Repaint when hidden without clearing `GUIUtility.keyboardControl`.
  - `GUI.TextArea` and `GUI.PasswordField` under `Auto` mode set `GUIUtility.textFieldInput`
    and update `Input.compositionCursorPos` while focused.
- **UI Toolkit `TextField` integration** (windowed):
  - Editable single-line and multiline `TextField`: set `Input.imeCompositionMode = On` on
    focus and restore `Auto` on blur; replace selection and insert typed and dead-key-composed
    text with updated `text`, `value`, `cursorIndex`, and `selectIndex`.
  - Read-only `TextField` leaves prior `Input.imeCompositionMode` unchanged on focus and blur.

`run.py check` runs both windowed (private X11 Xvfb + VirtualGL) and headless profiles on Linux
and reports not applicable (0/0, exit 0) on other operating systems. Wayland and other Unity
release families remain unmeasured.
