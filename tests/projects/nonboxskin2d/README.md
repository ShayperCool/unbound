# nonboxskin2d

Measures Unity 6000.0.71f1 2D collider contact-skin and query contact-feature behavior across non-Box collider types (`PolygonCollider2D`, `EdgeCollider2D`, `CompositeCollider2D`, `TilemapCollider2D`, `CircleCollider2D`, `CapsuleCollider2D`) and `BoxCollider2D.edgeRadius > 0` controls, extending `tests/projects/colliderskin2d`.

## Documented Unity 6000.0 API contracts

- [Physics2D.defaultContactOffset](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Physics2D-defaultContactOffset.html): sets the default contact offset (polygon/edge collision skin) applied to newly created 2D polygon and edge shapes; values are clamped to `[0.0001, 1.0]`.
- [Collider2D.offset](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Collider2D-offset.html), [Collider2D.GetShapeBounds](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Collider2D.GetShapeBounds.html), [Collider2D.bounds](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Collider2D-bounds.html): `bounds` excludes the contact skin; `GetShapeBounds(..., useRadii: true, ...)` includes the effective radius beyond `defaultContactOffset` (or the whole fixture radius when it does not exceed `defaultContactOffset`).
- [Collider2D.Cast](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Collider2D.Cast.html) and [Physics2D.queriesStartInColliders](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Physics2D-queriesStartInColliders.html): casts ignore sibling colliders on the same physics body when `ignoreSiblingColliders` is true (including unattached static colliders on the shared static scene body).
- [EdgeCollider2D.edgeRadius](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/EdgeCollider2D-edgeRadius.html) and [CompositeCollider2D](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/CompositeCollider2D.html): `EdgeCollider2D` and `CompositeCollider2D` (`Outlines`) add `edgeRadius` to their captured contact skin; `CompositeCollider2D` (`Polygons`) ignores `edgeRadius` and `Manual` generation retains existing geometry and skin until `GenerateGeometry()`.
- [TilemapCollider2D.ProcessTilemapChanges](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Tilemaps.TilemapCollider2D.ProcessTilemapChanges.html): incremental tile updates recreate only modified/added tiles' shapes while unchanged tiles keep their previously captured contact skin.

## Measured scenarios and controls (1533 observations)

1. **`clamp/defaultContactOffset`**: clamping behavior from negative/zero through `10.0` (control verifying upper clamp `1.0`).
2. **`poly/*` and `polyConcave/*`**: `PolygonCollider2D` skin capture, retention, and refresh across `0.001` and `0.1` for lifecycle/setter/transform transitions (no-op setters, `useDelaunayMesh`, `points`/`SetPath`/`pathCount`/`CreatePrimitive`, concave multi-path rotated/non-uniformly scaled polygons, attached body moves vs unattached static moves).
3. **`edge/r0/*` and `edge/r0.05/*`**: `EdgeCollider2D` with `edgeRadius == 0` and `0.05`, including controls showing `useAdjacentStartPoint`/`useAdjacentEndPoint`/`adjacentStartPoint`/`adjacentEndPoint` update ghost vertices in place without refreshing skin, while `points`/`SetPoints` and changed `edgeRadius` refresh skin.
4. **`comp/Outlines/*`, `comp/Polygons/*`, `compManual/*`**: `CompositeCollider2D` across `Outlines` and `Polygons`, `Synchronous` and `Manual` generation modes, setting edits vs no-op writes, `offset`, `enabled` toggle (retains) vs GameObject `SetActive` (refreshes), and `GenerateGeometry()` controls.
5. **`tilemap/*`**: `TilemapCollider2D` retained identical-tile no-op, incremental `ProcessTilemapChanges()` (unchanged tile retains `0.01`, re-added and newly added tiles capture the new offset), and full rebuild via `extrusionFactor` edit.
6. **`round/*`**: `CircleCollider2D` (normal and `radius = 0.04` smaller than `defaultContactOffset = 0.1`) and `CapsuleCollider2D` (`Vertical` and `Horizontal`) controls verifying they carry no polygon skin and casts report actual-radius surface contacts.
7. **`boundary/*` and `pair/*`**: `OverlapPoint`, `Raycast`, `ClosestPoint`, `Physics2D.Distance`, `Collider2D.Overlap`, and `Collider2D.Cast` (`queriesStartInColliders` true and false) across exact skin-band boundaries (just outside skin, inside skin/outside core, deep core overlap) for rounded `BoxCollider2D`, stale-skin `PolygonCollider2D`/`BoxCollider2D`/`EdgeCollider2D`, `CircleCollider2D`, `CapsuleCollider2D`, `CompositeCollider2D`, and `TilemapCollider2D`.
8. **`dyn/*`**: dynamic `OnCollisionEnter2D` and settled `GetContacts` (`point`, `normal`, `separation`, `normalImpulse`, `tangentImpulse`, settled pose) across shapes and `defaultContactOffset` values (`0.01`, `0.1`, mixed stale/fresh), verifying Box2D linear slop remains constant (`0.005`) while skin changes.

## Reference and gate

- Reference: `Reference/unity-6000.0.71f1/values.jsonl` (1533 observations, verified from two byte-identical independent Linux Unity 6000.0.71f1 Editor captures).
- Tolerance: `1e-4` (from `tests/value_probe.py`).
- Run: `python3 tests/projects/nonboxskin2d/run.py gate`
