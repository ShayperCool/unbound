# Legacy constraint active field and Animator-driven physics push

Unity 6000.0.71f1, Linux, recorded twice independently in batch mode via the shared GPU Editor
runner (`tests/editor_runner.py`); the two captures are byte-identical. The gate compares every
missing, extra, or unequal row exactly and checks that engine logs do not emit the PhysX
0-tolerance triangle-mesh welding debug warning.

## Coverage

- **Legacy version-1 constraint active field (`m_IsContraintActive`):** Authored scene objects
  for all six constraint types (`ParentConstraint`, `PositionConstraint`, `RotationConstraint`,
  `ScaleConstraint`, `AimConstraint`, `LookAtConstraint`) at version 1 (omitted `serializedVersion`)
  with `m_IsContraintActive: 1` and `0`, plus version-2 `ParentConstraint` controls (`m_Active: 0`
  with `m_IsContraintActive: 1` stays inactive; `m_Active: 1` is active) and `Instantiate` clones.
- **Animator + legacy `ParentConstraint` pushing a dynamic `Rigidbody`:** An `Animator`
  (`AnimatorUpdateMode.UnscaledTime`, `animatePhysics = false`) scales a child transform whose
  descendant `Pos` drives a kinematic `Rigidbody` box via a version-1 `ParentConstraint`
  (`m_IsContraintActive: 1`). Records `headMoved`, `collided` (`OnCollisionEnter`), and
  `ballPushed` against both an awake and an explicitly sleeping dynamic `Rigidbody` sphere, with
  `m_IsContraintActive: 0` and disabled-`Animator` controls.
- **Direct Animator pushes (`Normal` vs `Fixed`):** An `Animator` directly animating a kinematic
  `Rigidbody` or a collider-only `Transform` (no `Rigidbody`) into a sleeping dynamic `Rigidbody`
  sphere under both `AnimatorUpdateMode.Normal` and `AnimatorUpdateMode.Fixed`, plus a
  disabled-`Animator` control. In Unity 6000.0.71f1, the moving kinematic `Rigidbody` wakes,
  collides with, and launches the sleeping sphere, while the moving collider-only `Transform`
  moves without waking the sleeping sphere.
- **Default-options `MeshCollider` cooking:** Cooks a triangle mesh containing colocated vertices
  with default `MeshColliderCookingOptions`, verifies `Physics.Raycast` hits it, and checks zero
  Unity warning/error logs and zero PhysX 0-tolerance welding warnings in engine output.

| Unity 6000.0 documentation | Discriminating control |
| --- | --- |
| [IConstraint.constraintActive](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Animations.IConstraint-constraintActive.html) | `state.LegacyParentOn.active` vs `state.LegacyParentOff.active`, `state.V2ParentOffWithLegacyOn.active`, and `plunger.legacyActive` vs `plunger.legacyInactive`. |
| [Animator.updateMode](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Animator-updateMode.html) | `plunger.legacyActive` vs `plunger.animatorDisabled`, and `direct.kinematic.normal` / `direct.colliderOnly.normal` vs `direct.colliderOnly.disabled`. |
| [MeshCollider.cookingOptions](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MeshCollider-cookingOptions.html) | `mesh.cook.hit` and `mesh.cook.logs` plus the engine-log warning check. |

```sh
export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
python3 tests/projects/constraintpush/run.py native --label reference-a
python3 tests/projects/constraintpush/run.py native --label reference-b
python3 tests/projects/constraintpush/run.py publish reference-a reference-b
python3 tests/projects/constraintpush/run.py check
```

Captures, engine outputs, and comparison reports stay in the run cache.
