# shadersubselection

Parity probe for Unity 6000.0.71f1 Shader SubShader selection, tag queries, negative LOD selection, backend/device-excluded SubShaders, mixed-pass rejection, and pass-lookup APIs.

## What it records

Recorded in two independent windowed NVIDIA GPU Unity 6000.0.71f1 Editor runs (OpenGL Core; byte-identical `values.jsonl` across both runs, 1254 value keys plus completion marker) via `ProbeRunner.Record` (`SHADER_SUBSEL_OUT`). All renderer exclusions use device-independent pragmas (`only_renderers d3d11` or `exclude_renderers glcore vulkan metal`) so the same exclusions apply across OpenGL Core, Vulkan, and Metal:

1. **Tag ordering and `Material.GetTag` (`tagOrder.*`)**:
   - `SubTagOrder.shader`: SubShader 0 (LOD 300, untagged for `LaterTag` / `FallOnly`), SubShader 1 (`RenderPipeline=Alpha`, LOD 200, carries `LaterTag`), SubShader 2 (LOD 100, carries `LowTag` and `LaterTag`), plus `Fallback "Probe/SubSel/FallbackBase"` (LOD 50, carries `FallOnly` and `LaterTag`).
   - Queries `Material.GetTag(tag, searchFallbacks, "def")` across default, LOD 150, LOD 75, and `Alpha` + LOD 250 for missing-first-then-later tags (`LaterTag`, `FallOnly`, `LowTag`), exact and case-insensitive tag names (`onlyfirst`, `latertag`), `SetOverrideTag` case-insensitive override matching and clearing, `FindPass`, `GetPassName`, `FindPassTagValue`, `FindSubshaderTagValue`, `passCount`, `renderQueue`, and explicit-pass draw (`CommandBuffer.DrawMesh(..., pass: 0)`).

2. **`Shader.globalRenderPipeline` / SRP SubShader selection (`pipeline.*`)**:
   - `SubPipeline.shader` (SubShader 0 `RenderPipeline="Alpha,Beta"`, SubShader 1 `RenderPipeline="Gamma"`, SubShader 2 `RenderPipeline=""`, `Fallback "Probe/SubSel/FallbackBase"` with untagged SubShader) and `SubPipelineNoFallback.shader` (SubShader 0 `Alpha`, SubShader 1 `Beta`, `Fallback Off`).
   - Sweeps `Shader.globalRenderPipeline` across `""`, `"Alpha"`, `"Beta"`, `"Gamma"`, `"Alpha,Beta"`, `"Beta,Gamma"`, `",Alpha,"`, `" Alpha"`, `"Unmatched"`, `"alpha"`, plus `"Alpha"` with `maximumLOD` 25 and 75.
   - Verifies `passCount`, `renderQueue`, `GetTag(..., false/true)`, `FindPass` (including empty pass name), `GetPassName(0)`, `FindPassTagValue`, and explicit-pass draw (including fallback to SubShader 0 when no SubShader matches pipeline or LOD).

3. **Negative `maximumLOD` / `globalMaximumLOD` (`negLod.*`)**:
   - `SubNegLod.shader` (SubShader 0 LOD 200, SubShader 1 LOD 0, `Fallback Off`).
   - Exercises `maximumLOD = -1, 100, 0, -2, -100` with `globalMaximumLOD = int.MaxValue, -5, -1, 0`, plus `globalMaximumLOD = -5` overridden by per-shader `maximumLOD = 0` and `250`.
   - Verifies that only `maximumLOD == -1` delegates to `globalMaximumLOD`, any negative effective LOD matches no SubShader and answers queries and explicit-pass draws from SubShader 0, while `0` selects LOD 0.

4. **Backend/device-excluded SubShaders, mixed-pass rejection, and `Shader.isSupported` (`excluded.*`)**:
   - `SubExclNoFall.shader` (`#pragma only_renderers d3d11`, `Fallback Off`): `isSupported = false`, falls back to `Hidden/InternalErrorShader` (1 SubShader, 3 passes, `<Unnamed Pass 0>`, `DepthNormalsOnly`, `DepthOnly`, magenta draw).
   - `SubExclWithFall.shader` (`#pragma only_renderers d3d11`, `Fallback "Probe/SubSel/FallbackBase"`): `isSupported = true`, exposes only the Fallback's supported SubShader; excluded own tags are not seen even with `searchFallbacks: true`.
   - `SubExclDeadFall.shader` (`#pragma only_renderers d3d11`, `Fallback "Probe/SubSel/ExclNoFall"`): `isSupported = true`, inherits the Fallback's error-shader SubShader (1 SubShader, 3 passes, `<Unnamed Pass 0>`, magenta draw).
   - `SubExclFirstTagged.shader` (SubShader 0 excluded with `ExclOnlyTag`, SubShader 1 supported): `isSupported = true`, `subshaderCount = 1`, `ExclOnlyTag` absent even with `searchFallbacks: true`.
   - `SubMixedUntagged.shader`: excluded pass without `LightMode` rejects its entire SubShader 0, selecting SubShader 1.
   - `SubMixedForward.shader`: excluded `ForwardAdd` pass drops sibling `ForwardBase` pass in the same render path, rejecting SubShader 0 and selecting SubShader 1.
   - `SubMixedShadow.shader`: excluded `ShadowCaster` pass drops only `ShadowCaster`, keeping `ForwardBase` in SubShader 0 (`subshaderCount = 2`, `passCount = 1`).
   - `SubMixedShadowSibling.shader`: excluded `ShadowCaster` pass drops a second runnable `ShadowCaster` sibling while keeping `ForwardBase` (`subshaderCount = 1`, `passCount = 1`).
   - `SubMixedVertex.shader`, `SubMixedVertexLM.shader`, `SubMixedVertexLMRGBM.shader`: excluded `Vertex`, `VertexLM`, or `VertexLMRGBM` pass rejects its entire SubShader 0 (including a runnable custom pass), selecting SubShader 1.
   - `SubMixedAlways.shader`, `SubMixedDeferred.shader`, `SubMixedMeta.shader`, `SubMixedMotionVectors.shader`, `SubMixedPrepass.shader`, `SubMixedPrepassUsePass.shader` (with `SubUsePassDonor.shader`, whose SubShader 0 has an unrelated pass and SubShader 1 carries `DonorPreBase`), `SubMixedPrepassUsePassInherit.shader` (donor `SubUsePassInheritDonor.shader` inherits `LightMode="PrepassBase"` from its SubShader), `SubMixedPrepassFinal.shader`: excluded pass drops a second runnable pass sharing the same `LightMode` (including one imported via `UsePass` from a later supported SubShader or inheriting its `LightMode` from its donor SubShader) while keeping other modes (e.g. `PrepassFinal`/`PrepassBase`) and runnable custom siblings.
   - `SubUsePassDupUser.shader` (`SubUsePassDupDonor.shader`) and `SubUsePassChainUser.shader` (`SubUsePassChainDonor.shader` / `SubUsePassChainLeaf.shader`): `UsePass` expands all matching passes in declaration order from the first supported SubShader that contains a match, resolving chained `UsePass` entries in SubShader 0 ahead of a direct pass in SubShader 1.
   - `SubMixedSrpDefaultUnlit.shader`, `SubMixedSrp.shader`: excluded pass drops only itself, keeping remaining `SRPDefaultUnlit`, same-mode custom SRP, and other custom passes.
   - `SubMixedSubTagConflict.shader`: SubShader-level `Tags { "LightMode"="Meta" }` is inherited by an untagged excluded pass, keeping the runnable custom sibling in SubShader 0 (`subshaderCount = 2`, `passCounts = 1,1`).
   - `SubMixedGrabLone.shader`: excluding the only non-grab pass leaves a lone `GrabPass`, rejecting SubShader 0 and selecting SubShader 1.
   - `SubPipeDeadFall.shader` and `SubPipeDeadMissingFall.shader`: runnable SubShader 0 tagged `RenderPipeline="Alpha"` (LOD 200) with a device-excluded Fallback (`SubExclNoFall.shader` with `Fallback Off`, and `SubExclMissingFall.shader` with a missing `Fallback` target; `subshaderCount = 2`, `passCounts = 1,3`); under built-in RP at default LOD the Fallback's error SubShader matches for both queries and draws (`queue = 2000`, `passCount = 3`, magenta), under `"Alpha"` SubShader 0 matches, and under `maximumLOD = -2` neither matches so both queries and explicit-pass draws answer from SubShader 0. Every excluded-shader case also checks `FindPass(GetPassName(0)) == 0`, including `<Unnamed Pass 0>`.

## Running

```bash
python3 tests/projects/shadersubselection/run.py gate
```

Tolerance: `0` (exact match across all 1254 keys).
