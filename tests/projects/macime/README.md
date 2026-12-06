# macOS IME parity

Unity 6000.0.71f1, macOS arm64 Editor, Play mode (windowed and `-batchmode -nographics`),
Input System 1.19.0, both input backends.

`Reference/unity-6000.0.71f1/windowed.jsonl` and `Reference/unity-6000.0.71f1/batch.jsonl`
are each published from two independent byte-identical macOS Editor captures.

```
python3 tests/projects/macime/run.py record --release 6000.0.71f1 --label L
python3 tests/projects/macime/run.py publish --release 6000.0.71f1 L-1 L-2
python3 tests/projects/macime/run.py record --release 6000.0.71f1 --label L --batch
python3 tests/projects/macime/run.py publish --release 6000.0.71f1 L-1 L-2 --batch
UNBOUND=/path/to/unbound python3 tests/projects/macime/run.py check --release 6000.0.71f1
```

## Coverage

- **Defaults, round-trips, and main-thread enforcement** (windowed and batch/headless):
  - `Input.imeCompositionMode` (default `Auto`), `Input.compositionString` (`""`),
    `Input.compositionCursorPos` (`(0,0)`), `Input.imeIsSelected` (`false`), and
    `GUIUtility` mirrors (`imeCompositionMode`, `compositionString`, `compositionCursorPos`,
    `textFieldInput`).
  - `On` / `Off` / `Auto` mode and cursor position round-trips across `Input` and `GUIUtility`.
  - All six `Input` IME accessors throw `UnityException` off the main thread.
  - Zero IME warnings or errors logged (batchmode logs 0 warnings total; windowed logs only
    the `PanelSettings` theme warning matching the Editor).
- **Configured macOS input source (`Carbon` TIS)**:
  - `ime_control.py` snapshots the active macOS keyboard input source and enabled state of
    `com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese`, switches between `com.apple.keylayout.ABC`
    and Japanese Romaji IME, and restores the prior state in `finally`.
  - Windowed: `Input.imeIsSelected` and `Keyboard.current.imeSelected.isPressed` are `false`
    under `ABC` and `true` under Japanese Romaji IME across `Auto`, `On`, and `Off`.
  - Batch/headless: `Input.imeIsSelected` remains `false` without warnings.
- **Input System `Keyboard` IME commands**:
  - `EnableIMECompositionCommand` (`Keyboard.current.SetIMEEnabled(true/false)`) returns `1`,
    updates `GUIUtility.textFieldInput`, and leaves `Input.imeCompositionMode` unchanged.
  - `SetIMECursorPositionCommand` (`Keyboard.current.SetIMECursorPosition(Vector2)`) returns `1`
    and updates `Input.compositionCursorPos`.
- **AppKit `NSTextInputClient` composition, commit, and cancel** (windowed):
  - `setMarkedText:selectedRange:replacementRange:` updates `Input.compositionString`, fires
    `Keyboard.current.onIMECompositionChange`, and delivers a zero-character IMGUI `KeyDown`
    event without populating `Input.inputString` or `Keyboard.current.onTextInput`.
  - `insertText:replacementRange:` clears `Input.compositionString`, fires
    `Keyboard.current.onTextInput` and `Keyboard.current.onIMECompositionChange("")`,
    and delivers IMGUI `KeyDown` character events; `Input.inputString` receives the committed
    text when an IME input source is selected (`nstext.commit.jp`) and stays empty under a
    plain keyboard layout (`nstext.commit`).
  - Clearing marked text (`setMarkedText:@""` / `unmarkText`) ends composition without committing text.
- **Text-field integration** (windowed):
  - IMGUI `GUI.TextField` under `IMECompositionMode.Auto`: sets `GUIUtility.textFieldInput`
    while focused, updates `Input.compositionCursorPos`, replaces active selection when
    composition begins, inserts committed text, and clears `GUIUtility.textFieldInput` on blur.
  - UI Toolkit `TextField`: sets `Input.imeCompositionMode = On` on focus and `Auto` on blur,
    updates `Input.compositionCursorPos`, replaces selection with live composition preview in
    `text` and `value` with cursor after preview, commits text, and reverts preview on cancel.

`run.py check` runs both windowed and headless profiles on macOS arm64 and reports not applicable
(0/0, exit 0) on other operating systems. Other Unity release families remain unmeasured.
