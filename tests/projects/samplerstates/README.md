# samplerstates

Which sampler state a graphics program samples a texture through.

Each case is a shader `Probe/SamplerStates/<case>` drawn into one float texel with
`Graphics.Blit`. `_A`, `_C`, the cube and the volume are point filtered, `_B` is bilinear, and
every sample lies between two texels, so its value tells the state it was sampled through.

| Case | What it samples |
| --- | --- |
| One | each texture through its own sampler (control) |
| Two | `_A` through `sampler_B` and `_B` through `sampler_A` |
| Foreign | `_C`, which the program samples through other textures' samplers only |
| Main | `_MainTex` through another texture's sampler |
| Load | beside a `Load` of the texture |
| Legacy | beside a `sampler2D` |
| Shapes | a cube and a volume through a 2D texture's sampler |
| Vertex | in the vertex stage |
| CmpOnly | a comparison (control) |
| CmpTwo | one depth texture through two comparison samplers |
| CmpOwn, CmpInline, CmpOther | one texture with and without comparisons |
| Inline | textures through inline samplers of another filter and wrap mode |
| DepthPlain | a depth texture without comparisons: its own, an inline and another texture's sampler |
| DepthChannels | the four channels of a depth texture's sample |
| InlineAxes | inline samplers with wrap modes of one axis (`ClampU_RepeatV`, `RepeatU_ClampV`, `Repeat_ClampU`) and `Mirror` |
| InlineMirrorOnce | an inline `MirrorOnce` sampler, outside 0..1 on both sides |
| InlineVolume | a volume of two slices through inline samplers, outside 0..1 along W |
| InlineAniso | a texture of constant mip levels through `Trilinear`, `Aniso8` and `Aniso2` inline samplers, with gradients eight times longer along U |
| UsedLoad, UsedVertex | a sampler whose texture the program only loads, or uses in the vertex stage only |
| InlineV | a texture of four texels through `ClampU_RepeatV` outside 0..1 along V and along U, through `ClampUV`, and through `MirrorOnceU` along V |
| InlineWords | whole-sampler words together: `MirrorOnceRepeat`, and `Mirror_RepeatU` |
| BadFilters, BadClampRepeat, BadClampMirror, BadAniso, BadAnisoTail, BadBare | wrongly spelt inline samplers: two filters, `Clamp` with `Repeat` or with `Mirror`, the levels `Aniso3` and `Aniso8_2`, and one whose name does not start with `sampler` |
| Lenient* (`.pointRepeat`, `.bilinearClamp`, `.pointMirror`) | recorded last: a texture of two texels (0.25, 0.75) of three own states through wrongly spelt inline names (`sampler_PointLinearClamp`, `sampler_LinearPointClamp`, `sampler_TrilinearPointClamp`, `sampler_PointClampRepeat`, `sampler_PointClampMirror`, `sampler_PointMirrorClamp`, `sampler_PointClampAniso3`, `my_point_clamp_aniso3_sampler`) at u 0.4, 1.4, -0.4 and 1.9, where the texture's state and the state a name spells differ |
| Packed.&lt;format&gt;.* | recorded last: 4444, 5-6-5 and 1-5-5-5 targets (a float target as the control) of two texels: (0.25, 0.5, 0.3, 0.7) drawn and cleared, point sampled; 0.2 and 0.6 side by side sampled between them through a bilinear state; 0.25 then 0.04 added by a blended draw; mip level 1 of a 2x2 target with mips cleared, drawn, and generated from level 0 (`.mip.*`); the target as the second color of a two-color binding cleared by a command buffer (`.mrt.clear`, the float first color `.mrt.clear.first`) |

`_Shadow` is a point filtered `RenderTextureFormat.Depth` target cleared to the far plane. The
cases that sample it are drawn again with four depth targets of two texels, 0.25 and 0.75
(`Fill` writes `SV_Depth`): `<case>.split` and `.splitLinear` are `RenderTextureFormat.Depth`,
point and bilinear; `.map` and `.mapLinear` are `RenderTextureFormat.Shadowmap`. Their values
are recorded in twentieths (`Twentieths` rounds them), so that the bits a depth buffer stores do
not tell: 5 is the first texel, 8 both texels filtered, 0 and 20 a comparison with 0.5, 6 and
14 a filtered one. `DepthChannels.<target>.raw` is each target as sampled.

The programs that fill the depth targets are also drawn where there is no depth buffer:
`Fill.color` is the color of the program that writes a color and the depth, `DepthOnly.color` a
cleared target after the program that writes only the depth, and `DepthOnly.depth` a depth target
that program filled.

Reference, the Unity 6000.0.71f1 Editor on NVIDIA, two identical captures for each device.

OpenGL Core (`Reference/unity-6000.0.71f1.jsonl`): a texture is sampled through its own sampler
state whatever sampler the program names, an inline one or another texture's, in either stage,
for every texture shape, and with comparisons too. A texture's own state compares when the
texture is a `Shadowmap` (less or equal, through the texture's filter): a comparison of a `Depth`
target reads the stored depth instead, as its other samples do.

Vulkan (`Reference/unity-6000.0.71f1/vulkan.jsonl`, `--device vulkan`): a texture is sampled
through the sampler the program names: an inline sampler is the state its name spells, another
texture's sampler that texture's state, with comparisons too. An inline name spells one filter,
wrap modes for the whole sampler or for the axes their `U`, `V`, `W` letters name, along a
volume's W too, and an anisotropic level; a wrongly spelt one is an error ("Unrecognized inline
sampler name ...") and the program draws with the error shader. An inline `...Compare` sampler
compares (greater or equal: depth is reversed, and the far plane is stored as 0); a texture's
own sampler compares when the texture is a `Shadowmap`, and reads the stored depth when it is a
`Depth` target. A program with a sampler of a texture it does not use (`Shapes`: `sampler_B`
without `_B`) is an error there ("Unrecognized sampler 'sampler_b' - does not match any texture
and is not a recognized inline name") and draws with the error shader; a texture the program
loads, or uses in the other stage, is used.

On both devices a program's depth output is the depth stored; without a depth buffer its colors
are drawn alone, and a program without colors leaves the target as it was.

Wrongly spelt names (`Lenient*`): OpenGL Core samples the texture's own state, as with every
name; Vulkan refuses each such program and draws the error shader. Packed targets (`Packed.*`,
both devices): a 4444 target samples as 8-bit values (Vulkan cannot render 4444: its
`new RenderTexture(..., RenderTextureFormat.ARGB4444)` warns "'B4G4R4A4_UNormPack16' is not
supported. RenderTexture::GetTemporary fallbacks to R8G8B8A8_UNorm format on this platform. ..."
and makes an RGBA8 target); a 5-6-5 or 1-5-5-5 target keeps each drawn 8-bit value's top bits,
repeated below them when sampled (0.5, stored as 127, reads 125/255 in a 6-bit channel; 0.2, 51,
reads 48/255), its missing alpha reads 1 and a one-bit alpha 0 or 1; bilinear filtering and
blending read those values. A clear keeps the top bits on OpenGL Core and rounds on Vulkan (0.5
clears to 130/255 in 6 bits, 132/255 in 5), a further color's too (`.mrt.clear`, the packed target
as the second of two colors), but not at mip level 1 (`.mip.clear`, a command buffer's clear of
that level, keeps the top bits as a draw does); mips GenerateMips makes from a packed level read
its packed values (`.mip.generated`). A RenderTextureDescriptor of ARGB4444 falls back on Vulkan
as the RenderTexture constructor does, with the same warning.

Unbound: `run.py check` compares an Unbound capture (`--force-glcore`, or `--force-vulkan` with
`--device vulkan`, or Metal on macOS with `--device metal`) with the device's reference.
`residuals.json`, `residuals-vulkan.json` and `residuals-metal.json` list any remaining cases and
their causes. Texture-owned non-comparing depth state now reads stored depth on the measured NVIDIA
devices. Vulkan and Metal have no remaining scalar residuals (Metal uses native 16-bit packed render
targets and coalesces consecutive draws in the same packed pass, matching 665/665 records); OpenGL
Core retains six comparison-lane residuals across comparison-only and comparison-plus-Load kernels.
The mixed compute kernels now compile and their raw Load lanes match in all four cases;
the mapLinear mixed case matches completely. Current scalar results are OpenGL Core
639/645 with six declared residuals, Vulkan 645/645, and Metal 665/665.
D16 uses a normalized 16-bit color copy so its linear filtering keeps the measured depth
precision. OpenGL Core and Vulkan use native mirror-clamp-to-edge where the device enables it. A depth buffer of 16 bits is stored as 16 bits
without stencil, as in the Editor.

`Stencil.<target>.*`: a target of two texels cleared, its left texel drawn with stencil 1,
then drawn red where the stencil is 1: with 16 depth bits both texels are red (no stencil
buffer), with 24 bits and with `D16_UNorm_S8_UInt` only the left one; `.format` is the
target's `depthStencilFormat` after Create (the latter reads `D24_UNorm_S8_UInt` on both
devices).

`StencilFaces.<culling>.<draw>`: a two-texel target with a stencil buffer gets a
quad over its left texel and the same quad through a mirrored matrix (negative determinant) over
its right one, with a two-sided stencil state writing 1 for front faces and 255 for back faces,
then red where the stencil is 1 and green where it is 255; once plain, once with
`GL.invertCulling`; then culling back faces (`cullBack`), and both through a command buffer's
DrawMesh (`commandBuffer`, `commandBufferCullBack`). On both devices the plain quad takes the
front state and the mirrored one the back state, with inverted culling the other way round, and
culling back faces culls the mirrored quad: DrawMeshNow and CommandBuffer.DrawMesh draw a
mirrored matrix as it is (its faces turned round), while inverted culling turns which faces
count as front. Unbound retains this winding for both mesh-call paths. `RendererFaces.*` adds MeshRenderer,
SkinnedMeshRenderer and CommandBuffer.DrawRenderer, each under a reflected parent. Those paths
correct the model's determinant for both culling and stencil. Controls include X/Y/Z reflections,
two negative axes, a collapsed X axis, both culling modes and GL.invertCulling in both states,
and the same transforms through DrawMeshNow, CommandBuffer.DrawMesh and DrawMultipleMeshes.
Skinned controls cover both world-space CPU skinning and local-space vertex-buffer output,
for camera draws and CommandBuffer.DrawRenderer. A reflection baked into submitted vertices
retains its renderer winding separately from the submitted model matrix. The two independent
captures per device keep all earlier rows unchanged. These observations are for Unity
6000.0.71f1 on OpenGL Core and Vulkan, measured on the NVIDIA driver only.

`FrontFaces.<shader>.<path>.<culling>` (recorded last): the face a two-sided program reads,
through `VFACE` (`FrontFaceVFace`, what URP's shader library declares on OpenGL Core) and
`SV_IsFrontFace` (`FrontFaceSystem`, its declaration on Vulkan), red for a front face and green
for a back one, for the plain quad (`normal`) and the mirrored one (`mirrored`) drawn by
DrawMeshNow (`immediate`), a command buffer's DrawMesh (`commandMesh`) and a camera's
MeshRenderers (`camera`, the mirrored one under a parent scaled -1 along x), each plain and with
GL.invertCulling (`SetInvertCulling` in the command buffer). On both devices the input follows
the faces the culling and the stencil see: DrawMeshNow and DrawMesh draw the mirrored matrix as
it is (a back face), the camera's renderer under the reflected parent keeps its front face, and
inverted culling turns every answer round. Unbound turns the pipeline's front-face winding for
such draws, so culling, the stencil's faces and this input follow one rule; before, it swapped
the culled faces and the stencil's face states only, and a two-sided URP Shader Graph whose
back faces mirror their normals (SpeedTree's backface normal mode) lit a mirrored renderer's
visible faces as back faces.

Unity 6000.0 contracts checked for these cases:

| Contract | Control |
|---|---|
| [DrawMeshNow](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Graphics.DrawMeshNow.html) uses the current material pass and supplied transform, without normal lighting/shadows | Immediate rows select the stencil pass and use the same transforms as renderer rows. Determinant handling is a measured detail, not a documented guarantee. |
| [CommandBuffer.DrawMesh](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.CommandBuffer.DrawMesh.html) records the supplied transform/pass; lighting data is undefined | Command mesh rows use an unlit shader. |
| [GL.invertCulling](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GL-invertCulling.html) reverses the culling direction | Each path is rendered with inversion off/on; Cull Back changes the visible texels. Its effect on two-sided stencil is measured. |
| [Cull](https://docs.unity3d.com/6000.0/Documentation/Manual/SL-Cull.html) Back discards back faces, Off retains both | Two-sided and Cull Back passes observe the same reflected geometry. |
| [VFACE](https://docs.unity3d.com/6000.0/Documentation/Manual/SL-ShaderSemantics.html) is positive on front faces and negative on back faces | `FrontFaces.*` read it (and SV_IsFrontFace) where the plain, mirrored and inverted draws disagree about the front face. Which face a flipped draw reports is measured, not documented. |

`Compute.<kernel>.<target>`: compute kernels (`DepthCompute.compute`) reading each
depth target: `Compare` compares both texels against 0.5 through the texture's own comparison
sampler, `CompareLoad` compares the first and loads both, `LoadOnly` loads both. On Vulkan a
`Shadowmap` target compares (greater or equal) and a `Depth` target reads its stored depth, as
in graphics programs; on OpenGL Core the comparison of the four targets follows no one rule
(recorded as residuals). Loads read the stored 16-bit depth on both devices; Unbound refuses a
kernel that compares and loads a texture on the OpenGL device.

    python3 tests/projects/samplerstates/run.py native --label a   # the Editor, twice (a-1, a-2)
    python3 tests/projects/samplerstates/run.py publish a-1 a-2
    python3 tests/projects/samplerstates/run.py check
    python3 tests/projects/samplerstates/run.py check --device vulkan

`MirrorWrap.*` samples a volume along U, V and W at positive and negative coordinates
inside and outside the mirrored interval. Texture-owned Clamp and Mirror controls distinguish
edge clamping from repeated reflection. The inline PointMirrorOnce sampler uses the same
coordinates with a texture whose own mode is Clamp. On Vulkan the inline and texture-owned
MirrorOnce states reflect around zero and clamp at either edge. OpenGL Core ignores the
inline state and uses the texture's own state. Its three texture-owned MirrorOnce rows now
match native mirror-clamp sampling on all axes. Both 489-row references preserve all 477 earlier rows,
from two identical captures per device on Unity 6000.0.71f1, NVIDIA RTX 4060 only.

Contract: [TextureWrapMode.MirrorOnce](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/TextureWrapMode.MirrorOnce.html)
defines reflection around zero followed by edge clamping and requires checking device support.
The Vulkan opt-in requires the enabled mirror-clamp extension. The OpenGL opt-in checks
version 4.4 or the ARB/EXT mirror-clamp extension once when the device starts. Unsupported
contexts reject the native option and retain the renderer's existing Mirror approximation. The zero-option
path and ordinary samplers retain their validation.

`D16Filter.*` compares D16 depth, R16 UNorm holding the same stored integers, and float
textures holding either the quantized endpoints or the original endpoints. Nine coordinates
include texel centers and seven interpolation positions. The normalized formats agree on both
measured devices; the float copies differ between the texel centers. A D16 color copy therefore
uses R16 UNorm where the device can render and filter it, with the existing float fallback and
a warning elsewhere. Depth-copy pipelines distinguish normalized storage and multisampling.
The 525-row references retain all 489 earlier records unchanged, with two matching captures
per device on Unity 6000.0.71f1, NVIDIA only. Other drivers remain unmeasured.

Metal (`Reference/unity-6000.0.71f1/metal.jsonl`, `--device metal`, the device every macOS run
uses): two identical captures of the macOS Editor in batch mode on an Apple M2 Pro. A program
samples through the sampler it names, as on Vulkan (the inline, wrap, volume and anisotropic rows
are Vulkan's), with these differences (70 rows differ from Vulkan's):

- the compiler resolves each stage's samplers against that stage's textures alone: `Vertex` (the
  vertex stage samples `_A` through `sampler_B`, only the fragment stage uses `_B`) and
  `UsedVertex` (the fragment stage samples a cube through `sampler_B`, only the vertex stage loads
  `_B`) are refused ("Unrecognized sampler 'sampler_B' - does not match any texture ... (on
  metal)") and draw with the error shader, where Vulkan draws them;
- a wrongly spelt inline name is no error: the name is read with the same words and precedence
  and nothing refused (of two filters the linear or trilinear one, `Clamp` with `Repeat` or
  `Mirror` clamps; an invalid anisotropic level is taken as none, unmeasured), whatever the
  texture's own state. Every `Bad*` program
  draws `_B`'s bilinear sample, which does not tell this from `_B`'s own state; a separate macOS
  Editor capture (two identical) of a two-texel texture of three own states through such names does
  (`InlineSampler::read_leniently`); rows of it here would need the Linux references recorded
  again, a follow-up;
- a depth texture's sample reads the depth in red, green and blue and 1 in alpha (`DepthChannels`,
  `DepthOnly.depth`), where OpenGL Core and Vulkan read it in red only;
- a `Depth` target sampled through its own state in a program that also compares it gives the
  comparison's result (`DepthState.*` first channel, whatever its shadowSamplingMode), where
  Vulkan reads the stored depth;
- a program that writes the depth drawn into a target without a depth buffer draws nothing (the
  Editor fails to make the pipeline: `Fill.color` keeps what the target held);
- the device's own values, recorded as they are: `MirrorOnce` (`MirrorWrap.*`,
  `InlineMirrorOnce`; Metal has no mirror-once mode), `Cmp*` and `Compute.Compare*`, and the
  16-bit depth with stencil made as `D32_SFloat_S8_UInt`.

`DepthReads.*` (recorded last) reads a depth-only target no draw has sampled yet: a kernel loads
both texels as four floats, a draw reads the first through an integer slot (`Texture2D<uint4>`,
the 16-bit halves of its four words in `.high` and `.low`), a draw samples it as floats, then the
kernel and the integer read again. The target is requested with 24 bits (Metal stores D32; D16 and
depth with stencil are not measured). The Metal Editor gives (d, d, d, 1) to the kernel and the
float draw, and the bits of (d, d, d, 1.0) to the integer slot, before and after the draw; OpenGL
Core and Vulkan give (d, 0, 0, 1) and the bits of (d, 0, 0, 1.0) (OpenGL Core reads 0.25 as
0x3E800001, 0.25000003). So what a kernel or an integer slot reads does not depend on whether a
draw sampled the target first.

Packed targets on Metal: the macOS Editor stores 4444, 5-6-5 and 1-5-5-5 targets in their own
formats; a draw or clear keeps each channel's nearest level (from about half precision: 0.7 clears
and draws to 11/15) and a program reads exactly level / (2^bits - 1) (8/31, 0.2580645, for 0.25 in a
5-bit channel); a blend of the second of two consecutive Blits reads the unrounded first draw.
Mip levels and further colors keep levels the same way, their clears included (`mip.*`, `mrt.*`).
Unbound on Metal keeps the nearest levels in its 8-bit store (`GraphicsDevice::packed_writes_round`,
4444 targets included, clears rounded at every level): 643/665; the 22 `Packed.*` rows declared in
`residuals-metal.json` differ because a 5- or 6-bit level has no exact 8-bit value (within 1/510),
Unbound's single-precision draw keeps 0.7 at 10/15, and Unbound packs between the two Blits of the
blend. Before the `Lenient*`, `Packed.*` and `DepthReads.*` rows were recorded on Metal: 588/588. The first two rules are the compiler's (`GraphicsDevice::named_samplers`),
the depth channels the depth copy's (four channels on Metal, `GraphicsDevice::depth_sample_fills_color`),
the pipeline failure the program's (`GraphicsDevice::draws_depth_output_without_depth_buffer`: the pass
is not drawn, with a warning).

The Unity 6000.0 [RenderTexture.depth contract](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/RenderTexture-depth.html)
lists 16-bit depth precision; the existing Stencil controls check the absence of stencil.
[Texture.filterMode](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Texture-filterMode.html)
selects the sampling filter. The interpolation precision above is a measured device result.

`DepthState.*` adds 24 controls per device, preserving every earlier 525 reference row. D16,
D24-with-stencil and D32 targets use point and bilinear filters. One material alternates
None, CompareDepths, the first None target again, and RawDepth. Its four channels read through
the target's own sampler, another target's comparing sampler, an inline comparing sampler,
and that other target's own sampler. The same bound texture therefore distinguishes stored
depth from a comparison, and changing bindings checks reused sampler and bind-group state.
All controls match: OpenGL Core 547/557 with ten declared residuals; Vulkan 557/557.

Unity 6000.0 documents [shadowSamplingMode](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/RenderTextureDescriptor-shadowSamplingMode.html),
[RawDepth](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.ShadowSamplingMode.RawDepth.html)
and [CompareDepths](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.ShadowSamplingMode.CompareDepths.html)
as selecting depth sampling or comparison sampling. The result of a comparison expression
through non-comparing state is observed behavior in these captures, not a portable shader
guarantee. The native sampler opt-in is limited to NVIDIA OpenGL and Vulkan; other drivers
are rejected. The release profile carries explicit texture state; unmeasured releases retain
the legacy comparison path. OpenGL compute histories remain separate and unresolved.

Eight `DepthState.pool.*` controls repeat the sampling-state changes through
[GetTemporary](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/RenderTexture.GetTemporary.html)
and ReleaseTemporary. Each depth lease is fully filled before sampling, so None and
CompareDepths give different results. The binding controls request false, true, false and
true for bindMS and record each returned descriptor. Temporary pool identity preserves both
settings. These controls extend each reference from 549 to 557 rows without changing earlier
rows; both devices have two identical NVIDIA captures.


OpenGL compute kernels that combine comparison sampling with integer-coordinate Load use
two bindings of the same texture property: its comparison view and a raw-value view.
This path supports non-array, single-sampled 2D fetches at constant mip zero; broader
shapes and mip accesses are refused explicitly because the raw depth copy has one mip.
This avoids a GLSL shadow-sampler fetch. Graphics programs with this combination remain
explicitly unsupported, and unresolved access patterns retain their existing diagnostics.
Shader cache format 46 invalidates older compiled kernels.

Compute.RawLoad.* records only the raw lanes from each mixed kernel, so an accepted
comparison mismatch cannot hide a broken fetch. Compute.RawSource.* clears two independent
sources to different depths, then selects first, second and first again with SetTexture.
Both devices retain all 557 previous reference rows byte-for-byte; seven new rows per
device come from two identical GPU Editor captures on NVIDIA. Source depth clear values
follow each device's conventions.

Contracts: the [Unity 6000.0 SetTexture documentation](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ComputeShader.SetTexture.html)
binds the specified texture per kernel. The [HLSL Load documentation](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/dx-graphics-hlsl-to-load)
defines integer texel coordinates and explicit mip selection without filtering.
The source-switch controls test differing stored data, and compiler controls reject arrays, nonzero mips and dynamic mips on OpenGL while
retaining them on Vulkan. A 2D fetch at different integer coordinates also compiles. Runtime GPU evidence here covers 2D inputs.
