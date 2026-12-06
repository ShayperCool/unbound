# UI Toolkit macOS ContextualMenu & UXML Columns Probe (`uitkmacoscontext`)

Records and compares Unity 6000.0.71f1 Play-mode and Editor-panel behaviour for:

- `uxml` profile (cross-platform): UXML `<Columns>` / `<Column>` and `<SortColumnDescriptions>` /
  `<SortColumnDescription>` instantiation on `MultiColumnListView` and `MultiColumnTreeView`,
  including `primary-column-name`, `stretch-mode`, `reorderable`, `resizable`, `resize-preview`,
  `name`, `title`, `width`, `min-width`, `max-width` (pixel, percent, unitless, `auto`, `none`, and
  invalid values), `visible`, `sortable`, `stretchable`, `optional`, `binding-path`,
  `header-template` / `cell-template` (both `<Template>` alias and asset URL references),
  `column-name`, `column-index`, `direction`, `sorting-mode` vs deprecated `sorting-enabled`,
  duplicate UXML object children (first kept, import-time warning count and zero clone-time
  warnings, including `[UxmlElement]` alias subclasses even when shadowed by an unregistered
  `VisualElement` class), missing/empty/whitespace/wrong-type/self-referencing/dot-segment/
  percent-encoded/case-insensitive-scheme/interior-and-boundary-slash/hidden-file/root-query/
  stale-fileID/reference-type/unknown-GUID/ambiguous-moved-renamed-GUID/rooted-hint-GUID/
  path-only-fragment (`project://database/...`, root-relative `/...`, relative `../...`, and full
  asset-reference URLs) `header-template` and `cell-template` import-time vs clone-time diagnostics, mismatched children inside `<Columns>`, UXML objects
  under plain `VisualElement`, and runtime default sorting + cell creation from UXML.
- `macos` profile (macOS arm64): press-time `ContextualMenuManipulator` and
  `EditorContextualMenuManager` triggers on macOS (`Application.platform == RuntimePlatform.OSXEditor`):
  activators (`RightMouse` and `LeftMouse` + `Control`), right `PointerDownEvent` press trigger,
  button-state release after `DisplayMenu`, `displayMenuHandledOSX` suppressing the matching
  `PointerUpEvent`, unmatched `PointerUpEvent` firing after a plain left press resets the flag,
  Ctrl+left `PointerDownEvent` trigger and matching release suppression, negative modifier controls
  (`Shift`, `Control|Shift`, `Command`, right+`Shift`, middle button), `PointerMoveEvent` with
  `isPointerDown` / `isPointerUp`, `ContextualMenuPopulateEvent.StopPropagation`, `KeyUpEvent`
  (`KeyCode.Menu` vs `KeyCode.A`), direct `EditorContextualMenuManager.DisplayMenuIfEventMatches`
  on press/move-down/release/key, and runtime panel null-manager control.

Numeric tolerance: `1e-4`.
