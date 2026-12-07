# particleforcefieldscene

Verifies scene and prefab YAML deserialization, `PrefabInstance` property overrides, `Object.Instantiate`
cloning, `ParticleSystemForceField.FindAll`, `ParticleSystem.ExternalForcesModule` influence resolution,
and particle simulation driven by scene-loaded `ParticleSystemForceField` components (class ID 330)
against Unity `6000.0.71f1`.

## Commands

    python3 tests/projects/particleforcefieldscene/run.py create --label author1 --release 6000.0.71f1
    python3 tests/projects/particleforcefieldscene/run.py native --label native1 --release 6000.0.71f1
    python3 tests/projects/particleforcefieldscene/run.py native --label native2 --release 6000.0.71f1
    python3 tests/projects/particleforcefieldscene/run.py publish native1 native2 --release 6000.0.71f1
    python3 tests/projects/particleforcefieldscene/run.py check --release 6000.0.71f1

Run artifacts go under `$XDG_CACHE_HOME/unbound/validation/runs/particleforcefieldscene/`.

## Unity contracts and measured behaviour (Unity 6000.0.71f1)

- [ParticleSystemForceField (Unity 6000.0 Scripting API)](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystemForceField.html):
  `shape`, `startRange`, `endRange`, `length`, `gravityFocus`, `rotationRandomness`,
  `directionX/Y/Z`, `gravity`, `rotationSpeed`, `rotationAttraction`, `drag`,
  `multiplyDragByParticleSize`, `multiplyDragByParticleVelocity`, `vectorField`,
  `vectorFieldSpeed`, `vectorFieldAttraction`, and `FindAll()`.
- [ParticleSystem.ExternalForcesModule (Unity 6000.0 Scripting API)](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystem.ExternalForcesModule.html)
  and [IsAffectedBy](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ParticleSystem.ExternalForcesModule.IsAffectedBy.html):
  `influenceList` preserves serialized null entries at their indices (`influences/nullslot`), and
  `IsAffectedBy` returns `false` when the force field is disabled (`influences/dir`; inactive
  GameObject also covered in `ParticleForceFieldSerializationTests`).
- Observed in the Unity `6000.0.71f1` reference (`yaml/outofrange_high`, `yaml/outofrange_neg`):
  deserialized `m_Parameters` clamp `m_EndRange >= 0`, `m_StartRange` to `[0, m_EndRange]`,
  `m_Length >= 0`, `m_GravityFocus` and `m_RotationRandomness` to `[0, 1]`, `m_DragCurve` scalars
  to `>= 0`, and `m_RotationAttractionCurve` / `m_VectorFieldAttractionCurve` scalars to `[0, 1]`,
  while runtime scripting setters remain unclamped (controlled in `tests/projects/particlecurves`).
- Controls covered: default/disabled/inactive scene force fields, all four `MinMaxCurve` modes
  across all nine curves, `Texture3D` `m_VectorField` asset references, unmodified/overridden/disabled
  `PrefabInstance` force fields, `Object.Instantiate` mutation isolation, missing/partial `m_Parameters`
  YAML, `FindAll()` before and after active/enabled toggles, and particle simulation driven by
  scene-loaded direction, layer-filtered, gravity+rotation, drag, vector-field, and prefab-overridden
  force fields.
- Unmeasured: non-6000.0 Unity release families, animated `ParticleSystemForceField` properties, and
  binary AssetBundle force-field documents.
