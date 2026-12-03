# clothrandomaccel

Measures `Cloth.randomAcceleration` distribution, RNG isolation from `UnityEngine.Random`, and
per-particle acceleration application (`externalAcceleration + randomAcceleration`) against Unity
6000.0.71f1 (two byte-identical Linux GPU Editor captures in `Reference/unity-6000.0.71f1/`).
Tolerance `0.005`.

* `random_only.*`: hanging cloth with `useGravity = false`, `externalAcceleration = 0`,
  `randomAcceleration = (10, 5, 8)` sampled across frames 1, 2, 3, 5, 10, 20, plus a
  `UnityEngine.Random.value` check proving `Cloth` does not consume `UnityEngine.Random`.
* `random_plus_external.*`: `useGravity = true`, `externalAcceleration = (4, 0, -3)`,
  `randomAcceleration = (6, 2, 5)`.
* `rotated_frame.*`: cloth rotated 90 deg Y with `externalAcceleration` and `randomAcceleration`.
* `negative_random.*`: negative `randomAcceleration = (-8, -4, -6)`.
* `zero_clears.*`: switching `externalAcceleration` from `(0, 0, 10)` to zero clears particle
  accelerations.
* `zero_advances.*`: a zero-acceleration cloth advances the cloth RNG before a subsequent
  random-acceleration cloth steps.
* `two_cloths.*`: two simultaneously active cloths draw independently from the cloth RNG.
* `bones_rotated.*`: bone-skinned cloth with a rotated `rootBone` and unrotated cloth transform.
* `multi_step.*`: `Time.captureDeltaTime = 2 * Time.fixedDeltaTime` (two fixed steps per frame)
  verifying single accumulated-dt per-frame cloth update and acceleration sampling.

    python3 tests/projects/clothrandomaccel/run.py --label L record   # twice, then publish
    python3 tests/projects/clothrandomaccel/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/clothrandomaccel/run.py gate
