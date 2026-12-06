# particlecollision2d

2D Particle World collision parity for system-wide `maxCollisionShapes` and `TilemapCollider2D`,
measured in the Unity 6000.0.71f1 Editor (`Assets/Scripts/ParticleCollision2DProbe.cs`; two
byte-identical Linux GPU Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `1e-4`.

## Official Unity 6000.0 documentation references

- [ParticleSystem.CollisionModule.maxCollisionShapes](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystem.CollisionModule-maxCollisionShapes.html)
- [Particle System Collision module](https://docs.unity3d.com/6000.0/Documentation/Manual/PartSysCollisionModule.html)
- [TilemapCollider2D.ProcessTilemapChanges](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Tilemaps.TilemapCollider2D.ProcessTilemapChanges.html)
- [ParticlePhysicsExtensions.GetCollisionEvents](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticlePhysicsExtensions.GetCollisionEvents.html)

## Coverage

1. **`maxshapes/boxes/*`**: Three static `BoxCollider2D`s hit by 3 particles in one step with
   `maxCollisionShapes = 0, 1, 2, 3`, verifying system-wide shape selection order and
   `GetCollisionEvents`.
2. **`maxshapes/combined_aabb/*`**: Two particles at `x = -4` and `x = +4` with a third box at
   `x = 0` between them (outside either particle's own AABB, inside the system's combined AABB)
   in two creation orders (`left_first`, `mid_first`), confirming the intermediate box consumes
   from the system-wide shape cap.
3. **`maxshapes/radius_expand/*`**: Two particles with different sizes (`radiusScale = 1` vs `0.5`)
   confirming the largest particle radius expands the system-wide query AABB.
4. **`maxshapes/filtered/*`**: Triggers, other-layer colliders, and Dynamic `Rigidbody2D`s when
   `enableDynamicColliders = false` do not consume `maxCollisionShapes` budget; enabling
   `enableDynamicColliders = true` includes the dynamic box in the budget.
5. **`maxshapes/poly/*` and `maxshapes/composite/*`**: Multi-path `PolygonCollider2D` and
   `CompositeCollider2D` (`Polygons` and `Outlines`, where each outline edge counts as one shape)
   against `maxCollisionShapes`.
6. **`maxshapes/response/*`**: `bounce`, `dampen`, `lifetimeLoss`, `radiusScale`, `minKillSpeed`,
   and `maxKillSpeed`.
7. **`tilemap/standalone/*`**: Standalone `TilemapCollider2D` (`Tile.ColliderType.Grid` and
   45-degree `Tile.ColliderType.Sprite` ramp), per-tile shape counting against
   `maxCollisionShapes = 0..4`, top/side faces, bounce/dampen/lifetimeLoss/kill speeds, and
   `GetCollisionEvents`.
8. **`tilemap/rigidbody/*`**: `TilemapCollider2D` on a child GameObject under a Kinematic or
   Dynamic parent `Rigidbody2D` (`enableDynamicColliders` on/off, receiver routing to the body's
   GameObject while `colliderComponent` remains the `TilemapCollider2D`).
9. **`tilemap/composite/*`**: 4 adjacent `Grid` tiles merged into `CompositeCollider2D`
   (`Polygons` collapsing 4 tiles into 1 shape so `maxCollisionShapes = 1` catches all 6 top and
   side particles; `Outlines` counting outline edges across `cap1`/`cap2`/`cap4`).
10. **`tilemap/live_explicit/*`**: Live `Tilemap.SetTile` removal and addition followed by
    `ProcessTilemapChanges()` on both standalone and `CompositeCollider2D`-merged
    (`GenerationType.Synchronous`) tilemaps.
11. **`play/*`**: Played-frame (`Time.captureDeltaTime = 0.02`) scenarios covering
    `OnParticleCollision` delivery to collider/body/particle-system receivers, Medium quality voxel
    cache under `maxCollisionShapes = 1` vs `2`, automatic PlayerLoop tilemap updates after live
    `SetTile` without `ProcessTilemapChanges()` (including same-frame timing where particle updates
    run before `TilemapCollider2D` change processing), and `colliderForce` pushing a Dynamic
    `Rigidbody2D` carrying a `TilemapCollider2D`.

## Usage

```bash
python3 tests/projects/particlecollision2d/run.py record --label L1
python3 tests/projects/particlecollision2d/run.py record --label L2
python3 tests/projects/particlecollision2d/run.py publish L1 L2
UNBOUND=<binary> python3 tests/projects/particlecollision2d/run.py gate
```
