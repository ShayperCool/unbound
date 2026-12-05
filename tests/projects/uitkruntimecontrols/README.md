# UI Toolkit Runtime Controls Parity Probe (`uitkruntimecontrols`)

Records and compares Unity 6000.0.71f1 Play-mode and Editor-panel behaviour for:

- `EnumField`: constructors, USS classes, child elements and `pickingMode`, `Init` (including
  `includeObsoleteValues`, `[InspectorName]`, `[InspectorOrder]`, duplicate values, undeclared and
  combined `[Flags]` values, null validation), `SetValueWithoutNotify` and `value` setter on untyped
  fields and mismatched enum types, `showMixedValue` classes and text, pointer/navigation menu
  opening and item/checked state, and UXML instantiation.
- `MinMaxSlider`: constructors, USS classes, child element names and `pickingMode`, `lowLimit` /
  `highLimit` cross-limit `ArgumentException` checks, `ClampValues` (`value`, `minValue`, `maxValue`,
  and limit changes with `ChangeEvent<Vector2>`), `showMixedValue`, laid-out dragger/thumb geometry,
  pointer clicks and drags on min thumb, max thumb, middle bar, and tracker outside the dragger,
  `FocusInEvent`/`BlurEvent`/`NavigationSubmitEvent`/`NavigationMoveEvent` cycling and snapping, and
  UXML instantiation.
- `ContextualMenuManipulator`, `DropdownMenu`, and `ContextualMenuManager`: `DropdownMenu` item and
  separator manipulation, `PrepareForDisplay` status updates and trailing separator removal,
  `DropdownMenuEventInfo`, runtime panel (`contextualMenuManager == null`) vs `EditorWindow` panel
  (`contextualMenuManager != null`) triggers (`PointerDownEvent`, `PointerUpEvent`, `KeyUpEvent`),
  bubbling and `StopPropagation`, `DisplayMenuIfEventMatches`, and custom `ContextualMenuManager`
  `DisplayMenu` / `DoDisplayMenu` dispatch (populated and empty menus).

Numeric tolerance: `1e-4`.
