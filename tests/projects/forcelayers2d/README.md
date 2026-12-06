# forcelayers2d

`Collider2D.forceSendLayers` and `forceReceiveLayers`, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/ForceLayers2DProbe.cs`; two byte-identical Linux batch Editor captures in
`Reference/unity-6000.0.71f1/`). `Physics2D.Simulate(0.02)` runs across phase 1 (50 steps) and
phase 2 (extended scenarios and sleep/runtime mutation controls). Tolerance 1e-4.

Phase 1 (every fifth step, positions, velocities, collision message counts, touching, contact count
and impulse sums):

* `drop/*`: a circle (radius 0.5, layer 9) dropped from 0.2 above static ground (a 4 x 1 box,
  layer 8): every layer in; the circle receiving nothing from the ground's layer; the ground
  sending nothing to the circle's; the circle sending nothing to the ground; the ground receiving
  nothing from the circle.
* `drop/childLayerNotSent`, `drop/bodyLayerNotSent`: the circle's collider on a child of
  another layer (10) than its body's (9), the ground sending nothing to the child's layer or to
  the body's; `drop/continuous`: a continuous body the ground sends nothing to.
* `push/*`: a circle at 3 m/s along +x hits one at rest (no gravity, equal masses): every layer
  in; A sending nothing to B; B receiving nothing from A; B sending nothing to A; A receiving
  nothing from B; both A and B sending nothing to each other.

Phase 2 (positions, rotations, linear/angular velocities, collision message counts,
`Collision2D.relativeVelocity`, contact normals, touching, contact counts and impulse sums):

* `offcentre/*`: two 1 x 1 boxes with friction 0.6 colliding off-centre (y offset 0.35, no
  gravity): `all`, `aSendsNotB`, `bReceivesNotA`, `bSendsNotA`, `aReceivesNotB`, `both`.
* `friction/slideGround/*`: a box sliding along static ground with friction 0.6 (`all`,
  `groundSendsNotA`, `boxReceivesNotG`).
* `friction/stack/*`: a 1 x 1 box resting on top of a sliding 2 x 1 box over a frictionless floor
  with 0.6 box-box friction (`all`, `bSendsNotA`, `aSendsNotB`, `both`).
* `kinematic/kinMoves/*` and `kinematic/dynHitsKin/*`: kinematic-vs-dynamic circle collisions
  (`all`, `kinSendsNotDyn`, `dynReceivesNotKin`, `dynSendsNotKin`).
* `composite/*`: a circle dropped onto a static `CompositeCollider2D` (Outlines, layer 8) merging
  a child `BoxCollider2D` on layer 11 (`all`, `compSendsNotA`, `subSendsNotA`,
  `circleReceivesNotComp`, `circleReceivesNotSub`).
* `multicollider/*`: a dynamic `Rigidbody2D` carrying front (layer 9) and rear (layer 10) child
  boxes into a static wall (`all`, `wallBlocksFrontOnly`, `wallBlocksRearOnly`, `wallBlocksBoth`).
* `runtime/*`: `awakeMidContact` (disabling and re-enabling ground's `forceSendLayers` mid-contact);
  `sleepOwnReceive` (changing `forceReceiveLayers` on a sleeping dynamic collider wakes it and lets
  it fall through); `sleepGroundSend` (changing `forceSendLayers` on static ground does not wake a
  sleeping dynamic body resting on it, and when a third body wakes it the contact solver applies
  the updated ground mask immediately); `overridePrioritySleepWake` (lowering
  `layerOverridePriority` on a sleeping dynamic collider wakes it); `callbackSleepNoWake` (changing
  `callbackLayers` does not wake a sleeping dynamic body).
* `interact/*`: `overridePriorityUnrelated` and `overridePriorityTie` (non-zero unrelated
  `includeLayers` participates in `layerOverridePriority`, with higher priority winning and equal
  priority producing no contact, combined with `forceSendLayers`); `captureExcludedWithForce`
  (`contactCaptureLayers` excluding ground still applies `forceSendLayers`);
  `callbackExcludedWithForce` (`callbackLayers` suppressing callbacks on one side while force
  layers and `IsTouching` still apply).

Measured: a body takes a contact's linear and angular impulses (normal and tangent/friction) only
when the other collider sends to its collider's layer and its own collider receives from the
other's. The contact is still made, touching and sending its messages, and is solved with both
bodies' masses and inertias; the body that takes no force is not moved or spun by it. Masks read
the collider's own layer (for `CompositeCollider2D`, the composite's own layer and masks, not its
merged children's; its outline edges are two-sided). Assigning `forceSendLayers`,
`forceReceiveLayers`, `includeLayers`, `excludeLayers` or `layerOverridePriority` wakes an attached
non-static body immediately while leaving static bodies' resting neighbours asleep; assigning
`callbackLayers` does not wake the body. Contact impulses reported by `ContactPoint2D` are the
solver's impulses rather than the unmasked impulses described in the Scripting API.

    python3 tests/projects/forcelayers2d/run.py record --label L     # twice, then publish
    python3 tests/projects/forcelayers2d/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/forcelayers2d/run.py gate
