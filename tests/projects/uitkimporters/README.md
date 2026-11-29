# Built-in UI Toolkit ScriptedImporters

Measures Unity's built-in UI Toolkit `ScriptedImporter` classes (`StyleSheetImporter` for `.uss`,
`ThemeStyleSheetImporter` for `.tss`, and `UIElementsViewImporter` for `.uxml`) on Unity
6000.0.71f1 (recorded twice independently on Linux GPU Editor; both repeats agreed byte-for-byte).

## What it records (`Assets/Scripts/UitkImportersProbe.cs`, `UITKIMPORTERS_OUT`)

* **GUID-only `.meta` files** (`GuidStyle.uss`, `GuidTheme.tss`, `GuidView.uxml`): untouched on
  project open; `AssetImporter.GetAtPath`, `AssetDatabase.GetImporterType`, `GetDefaultImporter`,
  `GetAvailableImporters`, `GetImporterOverride`, `LoadMainAssetAtPath`; `AssetDatabase.SetLabels`
  writes the built-in `ScriptedImporter` section (`fileID: 12385` / `12388` / `13804`, `type: 0`,
  with `disableValidation: 0` on `.uss`/`.tss`).
* **Full `.meta` files and `disableValidation`** (`FullStyle.uss` with `disableValidation: 0` vs
  `NoValidateStyle.uss` with `disableValidation: 1`, `FullTheme.tss`, `FullView.uxml`):
  `disableValidation` reads from `.meta`, and `disableValidation: 1` suppresses USS property
  validation warnings on reimport (`ForceUpdate`).
* **`SerializedObject` editing & `SaveAndReimport`** (`EditStyle.uss`): setting
  `disableValidation` via `SerializedObject` and `userData` via `AssetImporter.userData` persists
  both into `.meta`.
* **Mismatched `.meta` files** (`WrongDefault.uss` with `DefaultImporter:`, `WrongScripted.uss`
  with a project `ScriptedImporter` without `importerOverride:`): `WrongDefault.uss` keeps its
  `.meta` on open and gets `StyleSheetImporter`'s section on `SetLabels`; `WrongScripted.uss` is
  rewritten to `StyleSheetImporter`'s section on project open.
* **Importer overrides on `.uss`** (`OverrideStyle.uss` with `ScriptedImporter:`, `GuidOvrStyle.uss`
  with GUID-only `.meta`, `DefaultOvrStyle.uss` with `DefaultImporter:`, and `UssOverrideImporter`
  declaring `overrideFileExtensions: ["uss"]`): `GetAvailableImporters` lists
  `[StyleSheetImporter, UssOverrideImporter]`; `SetImporterOverride<UssOverrideImporter>` switches
  the asset and writes `UssOverrideImporter`'s `.meta` section in all three starting states, and
  `ClearImporterOverride` restores `StyleSheetImporter` and its `.meta` section.
* **Special default-imported folder** (`Assets/StreamingAssets/StreamStyle.uss`): imports as
  `DefaultAsset` with `AssetImporter` (`DefaultImporter:` preserved on `SetLabels`), while
  `GetDefaultImporter` / `GetAvailableImporters` still report the extension's `StyleSheetImporter`
  and override candidate.
* **In-place reimport** (`ReloadStyle.uss`, `ReloadTheme.tss`): modifying a loaded `.uss` or `.tss`
  on disk and calling `AssetDatabase.ImportAsset(..., ForceUpdate)` updates the loaded `StyleSheet` /
  `ThemeStyleSheet` in place (same instance ID, equality preserved, warnings cleared).
