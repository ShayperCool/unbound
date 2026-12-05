# SpeedTree 7 wind

The wind constants and billboard vertex parameters SpeedTree 7 (`.spm`) trees draw with, frame by
frame, in the built-in render pipeline across standalone mesh LODs, standalone `BillboardRenderer`
components, and Terrain SpeedTree 7 mesh and billboard tree instances.

The sample trees (`Broadleaf_Desktop_OptionsOn.spm`, `Broadleaf_Desktop_OptionsOff.spm`, and
`EU_Beech/EuropeanBeech_Desktop.spm`) are not part of the repository: `run.py` stages `v7/` from
`$UNBOUND_SPEEDTREE_SAMPLES`, else `$XDG_CACHE_HOME/unbound/speedtree-samples` (`~/.cache` by
default), into each run's private project copy, and stops when they are not there
(`gate --if-staged` prints a SKIPPED line instead).

`Assets/Scripts/SpeedTree7WindProbe.cs` plays at a captured 30 frames per second.
- Standalone mesh LODs (`BroadA` Camera motion vectors, `BroadB` Object motion vectors rotated and
  scaled, `BroadNear` reached by a spherical `WindZone`, `BeechA` second `.spm` asset, and
  `BroadLate` spawned at frame 1000) draw a quad with `Assets/Shaders/Wind8Dump.shader`, writing
  the 15 current and 15 history `_ST_Wind*` vectors into a float render target.
- Standalone `BillboardRenderer` targets (`BroadBbLod` in a `LODGroup` with `lastLODBillboard = true`,
  `BroadBbNoFlag` with `lastLODBillboard = false`, `BroadBbNeg` under a rotated and scaled parent
  with negative local yaw, and `BroadBbSolo` standalone outside a `LODGroup`) draw with
  `Assets/Shaders/Wind7BillboardDump.shader`, recording `_ST_WindVector`, `_ST_WindGlobal`,
  `_ST_WindBranch` (tested against a global sentinel), `_ST_WindBranchAdherences` (plus history
  where Object motion vectors are set), and vertex `texcoord1` (width scale, height scale, wrapped
  yaw in radians, and `0`).
- Terrain SpeedTree 7 instances (`TerrainBroad` directional mesh, `TerrainNear` spherical mesh,
  `TerrainNoWind` mesh with `_WindQuality = 0`, and `TerrainBroadBb` billboard LOD) draw with
  `Assets/Shaders/Wind7TerrainDump.shader` and `Assets/Shaders/Wind7BillboardDump.shader`.
- Profile `first` (`--profile first`) plays `Assets/Scenes/FirstWind.unity`, whose directional
  `WindZone` blows from frame 1.

Measured in the Unity 6000.0.71f1 Editor (two identical captures per profile, OpenGL Core, NVIDIA
driver):
- SpeedTree 7 mesh LODs run the same 15-constant wind model as SpeedTree 8 trees, with each `.spm`
  wind asset keeping its own easing state, phases, history constants (for `MotionVectorGenerationMode.Object`),
  and per-tree local winds under spherical `WindZone`s.
- Standalone `BillboardRenderer` components populate `texcoord1 = (lossyScale.x, lossyScale.y, wrappedYawRad, 0)`
  with `wrappedYawRad` wrapped into `[0, 2*pi)`, and do not bind SpeedTree wind constants (leaving
  the global sentinel on `_ST_WindBranch` untouched).
- Terrain SpeedTree 7 mesh LODs bind their 15 wind constants whenever `_WindQuality != 0` on their
  material (immediately from frame 1 even before any `WindZone` exists, and creating a per-instance
  local wind immediately on the frame a spherical `WindZone` reaches the tree's world bounds);
  setting `_WindQuality = 0` (`TerrainNoWind`) skips binding wind constants.
- Terrain SpeedTree 7 billboard LODs (`TerrainBroadBb`) draw with
  `texcoord1 = (widthScale, heightScale, tree.rotation, 0)` and do not bind SpeedTree wind
  constants.
- All `_ST_Wind*` constants are recorded as exact IEEE-754 hex strings and compare bit-for-bit;
  billboard `tc1.*` components are recorded as numeric floats and compare with tolerance `1e-5`.

    python3 tests/projects/speedtree7wind/run.py record --label A   # Editor capture (Linux, GPU)
    python3 tests/projects/speedtree7wind/run.py publish A B        # two identical captures (--profile first for FirstWind)
    python3 tests/projects/speedtree7wind/run.py gate               # the engine against Reference/
    python3 tests/projects/speedtree7wind/run.py gate --if-staged   # SKIPPED without the samples

Not measured: Terrain SpeedTree trees with per-object motion vectors enabled, SpeedTree 9 trees
placed on Terrain, and Unity release families other than 6000.0 (which retain the unmeasured
fallback and emit a one-time notice when a Terrain SpeedTree tree is drawn).
