# particlecollisioncache

3D Particle World collision voxel-cache scheduling, budget sharing, newborn chunking, staleness,
and `voxelSize` controls, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/ParticleCollisionCacheProbe.cs`; two byte-identical Editor captures in
`Reference/unity-6000.0.71f1/`). Tolerance `1e-4`.

## Official Unity 6000.0 documentation references

- [Particle System Collision module](https://docs.unity3d.com/6000.0/Documentation/Manual/PartSysCollisionModule.html)
- [ParticleSystem.CollisionModule.quality](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystem.CollisionModule-quality.html)
- [ParticleSystem.CollisionModule.voxelSize](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystem.CollisionModule-voxelSize.html)
- [QualitySettings.particleRaycastBudget](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/QualitySettings-particleRaycastBudget.html)
- [ParticlePhysicsExtensions.GetCollisionEvents](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticlePhysicsExtensions.GetCollisionEvents.html)

## Coverage

1. **`budget_round/*`**: `QualitySettings.particleRaycastBudget` values `0, 1, 2, 3, 4, 5, 8, 9` on
   12 spread particles at `Medium` quality, verifying that each system's per-frame ray budget rounds
   up to a multiple of four (`0 -> 0`, `1..4 -> 4`, `5..8 -> 8`, `9 -> 12`).
2. **`budget_share/*`**: Two playing `Low` systems sharing `particleRaycastBudget = 2` alongside no
   extra system, a stopped-empty `Medium` system, a paused `Medium` system, or a playing `Medium`
   system, verifying that only active playing/live non-paused systems participate in budget sharing.
3. **`newborn_chunks/*`**: `Low` systems emitting bursts of `1, 4, 5, 6, 8, 9, 10` spread particles
   versus `SetParticles(6)` before `Play()`, verifying that newborn collision passes run in
   four-particle chunks and advance the rolling ray offset across chunks.
4. **`simulate_zero/*`**: `ParticleSystem.Simulate()` immediately after a played frame with a
   non-zero budget, confirming `Simulate()` passes a zero ray budget and collides only against
   planes already cached.
5. **`stale_collider/*`**: A cached `Low` collider moved away, disabled (`Collider.enabled = false`),
   deactivated (`SetActive(false)`), or destroyed mid-flight, verifying cached bounces plus
   `GetCollisionEvents` and `OnParticleCollision` delivery.
6. **`moved_refresh/*` and `rolling_budget/*`**: A collider moved down within the four-voxel sweep
   reach refreshing the cached plane on the next query frame (`High`, `Medium`, `Low`), and
   multi-frame rolling budget pressure (`budget = 4` across two frames on 12 spread particles).
7. **`voxel_size/*`**: `CollisionModule.voxelSize` clamping to `>= 1e-4`, mid-flight `voxelSize`
   change preserving existing cached entries at the origin voxel, and four-voxel sweep reach
   (`0.25` vs `0.5`).

## Usage

```bash
python3 tests/projects/particlecollisioncache/run.py record --label L1
python3 tests/projects/particlecollisioncache/run.py record --label L2
python3 tests/projects/particlecollisioncache/run.py publish L1 L2
UNBOUND_CLI=<binary> python3 tests/projects/particlecollisioncache/run.py gate
```
