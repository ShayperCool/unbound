# Lighting probe

Small scenes lit by the built-in pipeline's forward lighting, rendered into PNGs: a ground plane,
two spheres and a cube with the Standard, Legacy Diffuse and VertexLit shaders under point, spot
and directional lights as pixel lights (ForwardAdd), vertex lights and SH lights, light render
modes and the quality level's pixel light count, cookies; and the light textures themselves
(`textures_*`: `Probe/AttenuationView` shows the attenuation texture and the spot cookie a
ForwardAdd pass samples, seen from above). `ambient.txt` notes the ambient probe before and after
the probe sets a flat ambient.

Record Unity's reference (the Editor needs a display):

    LIGHTING_PROBE_OUT=$PWD/tests/projects/lighting/Reference/images \
        ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -batchmode -projectPath tests/projects/lighting \
        -executeMethod ProbeRunner.Record -logFile ~/.cache/lighting.log

The Vulkan Editor's capture (`Reference/unity-6000.0.71f1/vulkan`, two identical captures) is
recorded the same way with `-force-vulkan` on the GPU-backed display :0. Its images match the
OpenGL Core ones (mean difference at most 0.01); its shadow globals differ: the directional
`unity_LightShadowBias.x` is half the OpenGL Core one, negated (clip depth from 0 to 1, reversed),
as is a spot light's; a point light's is half of it; and the shadow matrices map depth reversed.

The macOS arm64 Metal Editor's capture (`Reference/unity-6000.0.71f1/metal`, two byte-identical
batchmode captures, all 33 PNGs and 13 text dumps) has byte-identical `shadow_globals*.txt` to
Vulkan and white `shadow_compare_eq` (both graphics and compute `SampleCmpLevelZero` at equal
depth `0.5` return `1.0`, confirming Metal reversed-Z `GreaterEqual` comparison). On macOS arm64
the suite gates against `Reference/unity-6000.0.71f1/metal` with `image-residuals-metal.json`
(14 of 33 images exact including `shadow_compare_eq`, `shadow_directional_hard`,
`shadow_directional_hard_mask`, `shadow_directional_soft_mask`, `shadow_two_sided`, and all 6
`vertexlit*` scenes; 18 within 1/255 rounding, `point_range` up to 3/255, worst mean 0.01).

Run Unbound (in a window: the images need a GPU) and compare:

    LIGHTING_PROBE_OUT=/tmp/lighting unbound run -p tests/projects/lighting --frames 10 --size 320x180 --no-watch
    python3 tests/projects/particles/compare_images.py tests/projects/lighting/Reference/images /tmp/lighting

Shadows: `shadow_*` scenes (directional hard, soft, cascades, two shadowed suns, spot, point)
and the shadow variables their passes see: `shadow_globals*.txt` (Probe/GlobalsDump, the forward
base pass with a shadowed sun, at the project's cascades and with one, two or four, hard or soft,
other biases) and `shadow_globals_spot_*` / `shadow_globals_point_*` (Probe/GlobalsDumpAdd, the
ForwardAdd pass of a shadowed spot or point light). One vector per pixel; Unbound's float targets
are half floats, so its dumps agree to about three digits.
The directional scenes also write their screen-space shadow masks (`*_mask.png`), taken by a
light command buffer at `AfterScreenspaceMask`. `shadow_shadows_only`: a `ShadowsOnly` cube casts
its shadow and is not drawn; `shadow_two_sided`: of two quads turned away from the sun, only the
`TwoSided` one shades the ground.

`five_points` follows the forward lights' ranking and fades (tests/projects/builtinrp
`light_rank_*`). Point/spot attenuation (`Attenuation`, 1024x1 16-bit normalized) and the default
spot cookie (`Soft.psd` from `unity default resources`) match the Editor within 1–2/255 (mean 0.00)
across `textures_point`, `textures_spot`, `point_range`, `spot`, `shadow_spot`, and `shadow_point`;
the gate below lists every remaining difference.

Suite gate (6000.0.71f1, Linux GPU, two identical runs of 2026-11-16; `vertexlit_always` and `shadow_compare_eq` controls added from two identical Linux GPU runs on OpenGL Core and Vulkan): both devices' images are gated by `compare_images.py --gate`, OpenGL Core with
`image-residuals.json` (23 of 33 images listed; 10 exact, worst mean 0.00) and Vulkan with `image-residuals-vulkan.json` (23 of
29; 6 exact, worst mean 0.00), each entry with its pixel count, largest difference and reason: directional shadows now match
exact on `shadow_directional_hard_mask` (both devices), `shadow_directional_hard` and `shadow_shadows_only` (OpenGL Core), `shadow_compare_eq` (equal-depth graphics and compute `SampleCmpLevelZero` control: white `LessEqual` on OpenGL Core, black strict `Greater` on Vulkan), and within 1–5 pixels of 1–2/255 on the remaining directional shadow scenes (`shadow_two_sided` 2 px up to 4/255 along the tilted quad edge) after switching built-in shadow maps to `D16_UNorm` (`DefaultFormat.Shadow`), using strict `Greater` comparison for Unity 6000.0 Vulkan reversed-Z comparison samplers, passing exact camera clip planes into `_ProjectionParams`/`_ZBufferParams`, and computing analytic far-plane rays for the screen-space shadow collector; 1–2/255 sRGB rounding pixels on
point/spot lighting (mean 0.00); and VertexLit silhouettes now match exact on `vertexlit_ambient`, `vertexlit_point`, `vertexlit_directional`, and the untagged `Always` `Lighting On` control `vertexlit_always` (`Probe/AlwaysLit`, both devices) and within 1 pixel of 1/255 on `vertexlit` and `vertexlit_no_pixel_lights` after keeping fixed-function fragment combiners and separate specular unclamped while saturating vertex lighting outputs. Any other difference fails.

VertexLit controls (`vertexlit_ambient`, `vertexlit_point`, `vertexlit_directional`,
`vertexlit_no_pixel_lights`: the ambient alone, one point light, one directional light, the two
point lights with no pixel lights allowed; OpenGL Core references only, two identical captures of
2026-11-16): the ambient alone is the flat ambient itself, so the fixed-function lighting takes the
ambient at half (the ambient color halved, times the material's) like each light, and
`Combine texture * primary DOUBLE` brings both back; `vertexlit_ambient` matches exactly. The
Editor's `vertexlit_no_pixel_lights` equals its `vertexlit` byte for byte: in this capture the
pixel light count does not change VertexLit (two point lights, OpenGL Core).
