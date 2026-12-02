# speedtree7

Measures importing SpeedTree 7 (`.spm`, gzipped XML + `SRT 07.0.0` binary trailer) trees against
the Unity 6000.0.71f1 Editor across both the shipped-`.meta` (`default`) and first-import (`fresh`)
profiles.

The sample `.spm` trees and their textures are never committed to Git: `run.py` stages them from
`$UNBOUND_SPEEDTREE_SAMPLES/v7` (default `~/.cache/unbound/speedtree-samples/v7`) into a private
project copy per run. `gate.json` uses `gate --if-staged` so environments without the samples report
`SKIPPED` and succeed.

## Coverage

- **Default profile**:
  - Shipped `Broadleaf_Desktop_OptionsOn.spm` / `Broadleaf_Desktop_OptionsOff.spm` (`serializedVersion: 6`, `fileIDType: 0`, `External` materials) and `EU_Beech/EuropeanBeech_Desktop.spm` (`fileIDType: 2`, missing textures).
  - Synthesized variants: `Broadleaf_Embedded` (embedded materials, non-animated cross-fading widths, hue variation, custom cutoff/wind quality), `Broadleaf_FileId1` (`fileIDType: 1`, smooth LOD off, bump off, `motionVectorModeEnumValue: 0`, no colliders/rigidbody, custom scale), `Broadleaf_Inches` (`unitConversionEnumValue: 3`, `motionVectorModeEnumValue: 1`), `Broadleaf_Dangling` (dangling external material remaps), `Broadleaf_NoBillboard` (stripped vertical billboard), `Broadleaf_GeomMesh` (`GeometryKind.Mesh` render state, `Meshes_0`, `GEOM_TYPE_MESH`, zero UV1/UV2/UV3), `Broadleaf_Lod2` (1 mesh LOD + billboard `lodCount == 2` cross-fade width control), `Broadleaf_Fid0Embedded` (`fileIDType: 0` with embedded materials), and `EU_Beech_Detail/Beech_WithDetail` (`Branches_0._DetailTex` vs `Branches_1._DetailTex`).
  - Scene `PrefabInstance` expansion for both `Broadleaf_Desktop_OptionsOn` (`fileIDType: 0`) and `EuropeanBeech_Desktop` (`fileIDType: 2`), including `BillboardRenderer` serialization.
- **Fresh profile**:
  - First-import `.spm.meta` generation (`motionVectorModeEnumValue: -1`, `hasBillboard`, `bestWindQuality` across all 6 qualities 0..5 plus level-2/directional/computed and non-global controls, `lODSettings`), texture `.meta` updates (`alphaIsTransparency` + `mipMapsPreserveCoverage` on 32-bit colour maps only, leaving 24-bit bark unchanged), and `AssetPostprocessor` SpeedTree callbacks.
