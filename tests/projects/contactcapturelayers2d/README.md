# contactcapturelayers2d

`Collider2D.contactCaptureLayers`, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/ContactCaptureLayers2DProbe.cs`; two byte-identical Linux batch Editor captures in
`Reference/unity-6000.0.71f1/`). `Physics2D.Simulate(0.02)` 40 times; at steps 0, 5, 10, 15, 20, 30,
40 (plus immediate post-setter snapshots for live mutations), each scenario records the dynamic body's position and velocity, both colliders' collision and
trigger callback counts, `IsTouching` both ways, `IsTouchingLayers`, `GetContacts` counts
(`ContactPoint2D` and `Collider2D` via `Collider2D` and `Rigidbody2D`), and the first contact
point's `point` and `normalImpulse`. Tolerance `1e-4`.

* `solid/*`: dynamic circle (layer 9) dropped onto static ground (layer 8): all layers, circle
  excluding ground, ground excluding circle, both excluding, exact single-bit positive masks.
* `trigger/*`: dynamic circle falling through a static trigger box (layer 8): all layers, circle
  excluding trigger, trigger excluding circle.
* `child/*`: `Rigidbody2D` on layer 9 with child `CircleCollider2D` on layer 10 against ground
  excluding layer 10 vs excluding layer 9.
* `live/*`: mutating `contactCaptureLayers` at runtime while already touching (solid and trigger):
  disabling, enabling, and re-assigning the same value.
* `forceAndCapture/noForceNoCapture`: `contactCaptureLayers` excluding ground combined with
  `ground.forceSendLayers` excluding circle.
* `callbackVsCapture/callbackExcluded`: `callbackLayers` excluding ground with default
  `contactCaptureLayers` as a contrast control.
* `effector/*`: all five `Effector2D` types (`PlatformEffector2D` one-way, `SurfaceEffector2D`,
  `AreaEffector2D`, `PointEffector2D`, `BuoyancyEffector2D`) with `contactCaptureLayers` all vs
  excluding the effector collider's layer.
* `layerChange/*`: changing `gameObject.layer` while touching (`moveOutOfCapture` resting,
  `slideOutOfCapture` sliding out of capture, and `slideIntoCapture` sliding into capture).

    python3 tests/projects/contactcapturelayers2d/run.py record --label L   # twice, then publish
    python3 tests/projects/contactcapturelayers2d/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/contactcapturelayers2d/run.py gate
