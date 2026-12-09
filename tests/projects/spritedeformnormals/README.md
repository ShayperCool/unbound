# Sprite Deformed & Custom Vertex Frame Normal-Map Probe

Measures Unity 6000.0.71f1 URP 17 2D normal-mapped lighting (`Light2D` with `NormalMapQuality.Accurate`)
on undeformed and `SetDeformableBuffer`-deformed `SpriteRenderer`s with a `+Y`-tilted tangent-space
`_NormalMap`:

- `undeformed.default`: plain sprite without custom `Normal`/`Tangent` channels (baseline control).
- `undeformed.custom_tangent_rot90`: undeformed sprite with `VertexAttribute.Tangent` rotated 90 degrees CCW `(0, 1, 0, -1)`.
- `undeformed.custom_normal_tilt`: undeformed sprite with `VertexAttribute.Normal` tilted toward `+X`.
- `deformed.pos_only`: sprite without `Normal`/`Tangent` channels deformed with `NativeArray<Vector3>` (must retain sprite default normal `(0, 0, -1)` and tangent `(1, 0, 0, -1)`).
- `deformed.pos_tan_identity`: sprite with `VertexAttribute.Tangent` (28-byte stream, matching 2D Animation `SpriteSkin`) deformed with identity tangent `(1, 0, 0, -1)`.
- `deformed.pos_tan_rot90`: same 28-byte stream deformed with 90-degree rotated tangent `(0, 1, 0, -1)` (control: `+Y` normal map rotates to `-X`).
- `deformed.pos_tan_rot180`: same 28-byte stream deformed with 180-degree rotated tangent `(-1, 0, 0, -1)` (control: `+Y` normal map rotates to `-Y`).
- `deformed.pos_norm_tan`: sprite with both `VertexAttribute.Normal` and `VertexAttribute.Tangent` (40-byte stream) deformed with tilted normal and rotated tangent.
- `deformed.pos_tan_flipX`: deformed 28-byte stream sprite with `SpriteRenderer.flipX = true` and a `(+X, +Y)` normal map.

Numeric RGB values are compared with tolerance `1` (`run.py`); string and boolean keys match exactly.

## Usage

```bash
python3 tests/projects/spritedeformnormals/run.py record --label run-a
python3 tests/projects/spritedeformnormals/run.py record --label run-b
python3 tests/projects/spritedeformnormals/run.py publish run-a run-b
python3 tests/projects/spritedeformnormals/run.py gate
```
