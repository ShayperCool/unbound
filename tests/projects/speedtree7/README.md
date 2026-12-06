# speedtree7

Measures importing SpeedTree 7 (`.spm`, gzipped XML + `SRT 07.0.0` binary trailer) trees against
the Unity 6000.0.71f1 Editor across three profiles: self-contained authored fixtures (`synthetic`),
shipped-`.meta` external samples (`default`), and first-import external samples (`fresh`).

The `synthetic` profile builds clean authored `.spm` trees and `.tga` textures at run time inside a
private project copy, so `gate --profile synthetic` runs in clean checkouts without external
samples. The external sample `.spm` trees and their textures are never committed to Git: `run.py`
stages them from `$UNBOUND_SPEEDTREE_SAMPLES/v7` (default `~/.cache/unbound/speedtree-samples/v7`)
into a private project copy per run, and `gate.json` uses `gate --if-staged` for `default` and
`fresh` so environments without the external samples report `SKIPPED` for those two profiles while
still running `synthetic`.

## Coverage

- **Synthetic profile** (standalone, no external samples):
  - `SynthTree.spm`: authored 2-mesh-LOD + vertical billboard `.spm` tree with all 5 geometry kinds (`Branch`, `Frond`, `Leaf`, `FacingLeaf`, `Mesh`), `HasDetailLayer == 0` suppression of `_DetailTex`/UV2, unconditional `EFFECT_BUMP` on `enableBump`, capsule + sphere colliders, and `SRT 07.0.0` wind.
  - `Fresh/SynthFresh.spm`: first-import `.spm.meta` generation (`motionVectorModeEnumValue: -1`, `hasBillboard`, `bestWindQuality`, `lODSettings`) and 32-bit TGA `alphaIsTransparency`/`mipMapsPreserveCoverage` reimport pass while leaving 24-bit bark unchanged.
  - `SynthPreEdited.spm` & `SynthPostEdited.spm`: `OnPreprocessSpeedTree` `SpeedTreeImporter` property edits persisted to `.meta` and applied to the imported tree, and `OnPostprocessSpeedTree` hierarchy/component edits (`AAA_AddedChild` + `BoxCollider`, `root.tag`).
  - `SynthReimport.spm`: `SpeedTreeImporter` tree-wide and per-LOD array setters, `ArgumentException("Array size mismatch.")` validation on null/wrong-length arrays, and `SaveAndReimport()`.
  - `CorruptEmpty.spm`, `CorruptText.spm`, `CorruptChecksum.spm`, `CorruptTruncated.spm`: corrupt `.spm.meta` generation (`bestWindQuality: 4`, `selectedWindQuality: -1`, `hasBillboard: 0`, `lODSettings: []`), preprocessor execution without `OnPostprocessSpeedTree`, and `DefaultAsset` (`fileID: 102900000`, `NotEditable`) fallback.
- **Default profile**:
  - Shipped `Broadleaf_Desktop_OptionsOn.spm` / `Broadleaf_Desktop_OptionsOff.spm` (`serializedVersion: 6`, `fileIDType: 0`, `External` materials) and `EU_Beech/EuropeanBeech_Desktop.spm` (`fileIDType: 2`, missing textures).
  - Synthesized variants: `Broadleaf_Embedded` (embedded materials, non-animated cross-fading widths, hue variation, custom cutoff/wind quality), `Broadleaf_FileId1` (`fileIDType: 1`, smooth LOD off, bump off, `motionVectorModeEnumValue: 0`, no colliders/rigidbody, custom scale), `Broadleaf_Inches` (`unitConversionEnumValue: 3`, `motionVectorModeEnumValue: 1`), `Broadleaf_Dangling` (dangling external material remaps), `Broadleaf_NoBillboard` (stripped vertical billboard), `Broadleaf_GeomMesh` (`GeometryKind.Mesh` render state, `Meshes_0`, `GEOM_TYPE_MESH`, zero UV1/UV2/UV3), `Broadleaf_Lod2` (1 mesh LOD + billboard `lodCount == 2` cross-fade width control), `Broadleaf_Fid0Embedded` (`fileIDType: 0` with embedded materials), and `EU_Beech_Detail/Beech_WithDetail` (`Branches_0._DetailTex` vs `Branches_1._DetailTex`).
  - Scene `PrefabInstance` expansion for both `Broadleaf_Desktop_OptionsOn` (`fileIDType: 0`) and `EuropeanBeech_Desktop` (`fileIDType: 2`), including `BillboardRenderer` serialization.
- **Fresh profile**:
  - First-import `.spm.meta` generation (`motionVectorModeEnumValue: -1`, `hasBillboard`, `bestWindQuality` across all 6 qualities 0..5 plus level-2/directional/computed and non-global controls, `lODSettings`), texture `.meta` updates (`alphaIsTransparency` + `mipMapsPreserveCoverage` on 32-bit colour maps only, leaving 24-bit bark unchanged), and `AssetPostprocessor` SpeedTree callbacks.
