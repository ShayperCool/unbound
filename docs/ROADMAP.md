# Roadmap: Unity 6000.0 packages running unmodified

Goal: any package a Unity 6000.0 project installs (Unity's own and third-party) runs under Unbound
as it is, because the engine API it calls behaves as Unity's. Packages are never patched; what they
need is implemented in the engine, and every behaviour is checked against the Unity Editor
(`tests/projects/*` probes record the Editor's reference, Unbound is compared with it).

The measure is `tests/projects/packages`: a Unity 6000.0.71f1 project with 86 packages (every
runtime-relevant package the Editor ships offline, URP, Shader Graph, VFX Graph and all built-in
modules). `unbound graph --compare-bee` checks the assembly graph against the Editor's record;
`unbound api-gaps -p tests/projects/packages` reports referenced API that remains stubbed or
absent.

What is still missing or only partly done, found by auditing the engine, is mapped in
`COMPATIBILITY_GAPS.md`.

## Where it stands (2026-11-17)

Measured on commit `7540e827f6beaae3c84ae263717965c5bae56440` with
`unbound api-gaps -p tests/projects/packages --json`.

* Compiling: the 188 script assemblies of the packages project match the Editor's graph exactly
  (references, defines, .NET Standard 2.1 and .NET Framework levels) and all compile.
* API members: 5322 of 5974 referenced satisfied, 652 stubbed (1031 on 2026-11-11);
  uses 74948 of 76289 satisfied (74051). Of the stubbed members 501 (1016 uses) are UnityEditor
  API, 139 (265 uses) runtime API, the rest UI Toolkit, text, input and VFX Graph API.
* API types: 1267 of 1406 referenced satisfied, 139 stubbed (220);
  uses 85122 of 86159 satisfied (84200).
* Works in a real game: core objects and lifecycle, scenes and prefabs, Unity
  serialization, uGUI, TextMeshPro, IMGUI, 2D physics (Box2D), 3D physics (PhysX 4.1), legacy and
  Animator animation, particles, audio and mixers, UnityWebRequest, Addressables in Play mode
  (AssetDatabase mode), Localization, shaders compiled from Unity's sources (built-in RP),
  ScriptedImporters, source generators, hot reload.

A stubbed member exists but does nothing. These are the tool's API-coverage
classifications; they do not establish behavior parity.

Missing API by package (stubbed members / reported uses):

Each row counts distinct stubbed member entries referenced by that package group's
assemblies. Uses are the JSON's total reported uses of those entries across the scan:
the JSON lists referencing assemblies but does not split uses between them. Shared
entries and their uses can appear in several rows, so the rows are not additive.

| Package | Stubbed members / reported uses | Types with most referenced stubbed members |
|---|---|---|
| Render Pipelines Core, URP/2D, Shader Graph, GPU Driven, Light Transport | 149 / 368 | `UnityEngine.XR.XRDisplaySubsystem`, `UnityEngine.XR.XRDisplaySubsystem/XRRenderPass`, `UnityEditor.SceneView` |
| Input System (+ ForUI) | 154 / 327 | `UnityEditor.EditorGUILayout`, `UnityEditor.SettingsProvider`, `UnityEditor.Search.SearchProvider` |
| Timeline, Sequences, Cinemachine, Animation Rigging | 16 / 53 | `UnityEditor.AnimationClipStats`, `UnityEditor.AnimationMode`, `UnityEditor.AnimationUtility` |
| VFX Graph | 4 / 12 | `UnityEngine.VFX.VFXManager`, `UnityEditor.AssetDatabase`, `UnityEditor.EditorUtility` |
| Post Processing v2 | 5 / 15 | `UnityEngine.Camera`, `UnityEngine.Rendering.GraphicsSettings` |
| Collections, Burst, Logging, Transport, Serialization | 40 / 84 | `Unity.TLS.LowLevel.Binding/unitytls_client_config`, `Unity.TLS.LowLevel.Binding`, `UnityEditor.Compilation.CompilationPipeline` |
| 2D Animation, IK, Pixel Perfect, SpriteShape, Tilemap Extras | 1 / 5 | `UnityEditor.AssetDatabase` |
| AI Navigation | 2 / 5 | `UnityEditor.SceneManagement.EditorSceneManager`, `UnityEditor.SceneManagement.PrefabStage` |
| Notifications, Ads, IAP, LevelPlay | 0 / 0 |  |
| Test Framework, UnityEditor.UI | 250 / 507 | `UnityEditor.EditorUserBuildSettings`, `UnityEditor.PlayerSettings`, `UnityEditor.IMGUI.Controls.TreeViewController` |
| Other scanned packages | 71 / 202 | `UnityEditor.AssetDatabase`, `UnityEditor.ConvertToPrefabInstanceSettings`, `UnityEditor.Animations.AnimatorTransitionBase` |

## Work list

In dependency order; each item ends with an Editor-reference probe.

### 0. Pipeline
- [x] Package compile parity: .NET Standard 2.1 level, CodeGen assemblies, repeated asmdef keys,
      runtime assemblies referencing Editor-only ones.
- [x] Run IL post-processors (`*.CodeGen`: Burst, Collections, Netcode, Entities) on compiled
      assemblies, as the Editor does after each compile. (Edit/Play mode; not yet in Player
      compiles, whose graph has no CodeGen assemblies.)
- [x] Resolve registry packages without an Editor-made `Library/PackageCache`: the tarballs the
      installation ships unpack into the Unbound package store (with or without a lock file);
      the rest download from their registry (the manifest's scoped registries, else Unity's).
- [x] No Unity installation needed: a release's files (reference assemblies, class libraries,
      built-in resources and packages, the Android and iOS modules' editor assemblies) unpack
      from its published downloads into the global cache; profiles per release family
      (`major.minor`; every patch of a family is one version); `--packages` directories.

### 1. Core runtime
- [x] Jobs: JobHandle, IJob/IJobFor/IJobParallelFor(Transform), JobsUtility (reflection data,
      scheduling on worker threads), dependencies and Complete. Probe: `tests/projects/jobs`.
- [x] Collections low level: AtomicSafetyHandle (Editor safety checks), UnsafeUtility complete,
      container attributes, Baselib bindings.
- [x] Burst in the Editor without native compilation: BurstCompiler runs code managed, as with
      Burst compilation off.
- [x] Profiling: ProfilerRecorder, Recorder, ProfilerMarkerData, ProfilerUnsafeUtility.
- [x] Playables: PlayableGraph, Playable/ScriptPlayable, outputs, PlayableDirector; animation
      playables (clip, mixer, layer mixer, controller), audio playables, animation jobs
      (AnimationScriptPlayable, stream handles). `tests/projects/playables` matches the Editor in
      every scenario (graph callbacks and timing, director, animation and audio playables, jobs,
      a Timeline with animation/activation/audio/signal/control tracks, Animation Rigging, a
      Cinemachine track), objects destroyed from Update included. Left: humanoid
      avatars (generic animation only), root motion applied to the Animator's transform,
      DataPlayable/PlayableSystems (Experimental Camera/Texture/Material playables and their
      drawing match the Editor: `tests/projects/texplayables`, `tests/projects/texplayablesdraw`).
- [x] AndroidJNI, iOS and platform APIs answering exactly as the Linux Editor does:
      AndroidJNI (defaults), the Java wrappers over it (AndroidJavaObject/Class/Proxy, field
      lookups failing with Unity's message), AndroidJNIHelper signatures and argument arrays,
      Android permissions and application, Handheld, iOS.Device, webcam and microphone without
      devices, Screen.orientation (Portrait, setting ignored). `tests/projects/platform` matches the
      Editor line for line (156 calls). A player's working platform APIs are out of scope: Unbound
      runs projects as the Editor does. Left: webcam and microphone capture on machines that have
      them (warns), Microphone.devices, Android asset packs and game mode APIs.
- [x] Unity.Properties (PropertiesModule): property bags (reflected and registered), visitors,
      PropertyContainer, PropertyPath; `tests/projects/properties` matches the Editor (117/117).

### 2. Input
- [x] Input System native backend (`NativeInputSystem`): the window's keyboard and mouse as the
      Linux Editor reports and feeds them (devices, state and text events, device commands,
      updates in the player loop), active input handling (defines, legacy `Input` refusing),
      InputForUI module, project-wide actions and settings assets, PlayerInput, uGUI through
      `InputSystemUIInputModule`; `tests/projects/input` matches the Editor record for record.
- [x] Gamepads and joysticks as the Linux Editor reads them: through SDL (the system's SDL2 with
      the Editor's own controller database), pads as Input System `Gamepad`s of the "SDL"
      interface (descriptions, `GPAD` state, hotplug), the legacy Input Manager's joystick names,
      buttons and axes; touches through the Input System's touch simulation (the Editor reads no
      touchscreen). `tests/projects/gamepad` plugs a virtual pad in through uinput and matches the
      Editor record for record (349/349) but for the Editor's SDL holding back a trigger's first
      move. Left: joysticks SDL does not map (legacy Input reads them; the Input System's SDL
      joystick layouts are not fed, a warning says so) and rumble. Legacy Input maps raw hats
      after the analog axes and uses the mapped D-pad events on the measured Linux release.

### 3. Rendering
- [x] Built-in RP extension points: CommandBuffer, camera command buffers, Graphics.Blit,
      DrawMesh/DrawMeshNow/DrawMeshInstanced/RenderMesh/RenderMeshInstanced/DrawProcedural/
      DrawTexture, GL, RenderTexture (descriptors, formats, MSAA, depth, temporaries), Mesh
      vertex/index buffers and MeshData, Texture2DArray/3D/Cubemap, AsyncGPUReadback, camera MSAA
      from the quality level; `tests/projects/graphics` matches the Editor (40/40).
- [x] Built-in RP forward lighting beyond the main directional light: additional pixel lights
      (ForwardAdd passes, light importance and pixelLightCount, attenuation textures, cookies),
      vertex and SH lights, and shadows (the camera depth texture, directional cascades through
      Unity's screen-space collector, spot maps, point cubes, other shadowed suns' own masks);
      `tests/projects/lighting` matches the Editor (shadows within 1/255 on average). Left: the
      default spot cookie is a fitted curve (the cone's edge, 2/255 on average, up to 57/255), and
      the open built-in lighting images of docs/COMPATIBILITY_GAPS.md.
- [x] LODGroup: the level each camera draws by the group's screen-relative height (LOD bias,
      maximumLODLevel, ForceLOD, orthographic cameras), shadows cast by the drawn level, read from
      scenes and prefabs; terrain trees of LOD prefabs (`tests/projects/lod`: transitions within a
      sample of the Editor's). Not planned: cross-fades (levels switch at once).
- [x] Left of the built-in RP: several colors at once (render buffers, RenderTargetSetup, command
      buffer arrays), RenderBuffer targets, CubemapArray, GPU instances and indirect draws (procedural
      and mesh, Now and command buffer forms); `tests/projects/graphics` matches the Editor (49/49).
      `GraphicsTexture`, `Texture.graphicsTexture`, and the `Graphics` `GraphicsTexture` and `BlitMultiTap`
      overloads match the Editor (`tests/projects/graphicstexture`); `RenderPrimitivesIndexed` /
      `RenderPrimitivesIndexedIndirect` and command-buffer indexed indirect draws are measured by `cmdbuffers`. (Light
      command buffers run around the built-in shadows: the shadow map, its passes and the
      screen-space mask.)
- [x] Built-in RP camera textures and per-object rules: depth, depth-normals (Unity's replacement
      shader) and motion vectors (Unity's shader) with every camera event in the Editor's order,
      [ImageEffectOpaque], camera matrices for TAA, disabled shader passes, transparency sort
      axes and sprite sort points, SubShader LOD, per-material property blocks, Graphics.DrawMesh
      lit and shadowed, per-object base lights and cookie suns, `.renderTexture` assets, baked
      reflection probes, Display 1 only (`tests/projects/builtinrp`, `baked`, `display`). Left:
      first-frame motion of objects made and moved that frame, skinned motion vectors.
- [x] Built-in RP features: projectors, replacement shaders, oblique mirror cameras with inverted
      culling and target buffers, cubemap renders, realtime reflection probes, camera skyboxes,
      Deferred Shading (Unity's deferred shaders) and Vertex Lit paths, material variants, raster
      states (AlphaToMask, ZClip, wireframe, sRGB writes), vertex streams, billboards, static
      batching (`tests/projects/builtinfx`); halos and lens flares (`tests/projects/flares`).
      Shadow mask mixing (`tests/projects/shadowmaskmix`), texture mipmap limit groups
      (`tests/projects/mipmaplimitgroups`). Left: the mipmap limit's remaining sampling corners and
      the halo/flare cases COMPATIBILITY_GAPS lists as unmeasured (they warn).
- [x] Compute: ComputeShader compiled from Unity's sources, ComputeBuffer, GraphicsBuffer
      (`tests/projects/graphics`, 25/25 cases match the Editor).
- [x] Scriptable Render Pipeline core: RenderPipelineAsset/RenderPipeline/RenderPipelineManager,
      GraphicsSettings and QualitySettings pipelines, global settings with their graphics
      settings, ScriptableRenderContext (culling, renderer lists, render passes, camera setup),
      SubShader selection by the pipeline tag, passes by LightMode, keywords, SystemInfo as the
      Linux Editor's OpenGLCore device (measured), SphericalHarmonicsL2 and the ambient probe.
- [x] URP 17 forward rendering through its render graph (native render pass compiler), unmodified:
      Lit and Unlit, the main light, the scene lighting data's ambient probe and default
      reflection cubemap; `tests/projects/urp` matches the Editor's image (mean difference
      0.01/255).
- [x] URP: shadows (main light cascades, spot and point lights), additional lights (per-object
      lists, Forward+ clusters), depth/opaque textures, post-processing (Volume stack), MSAA,
      render scale, camera stacking, RenderStateBlock overrides, structured buffers; every
      `tests/projects/urp` scenario within 0.21/255 of the Editor (deferred falls back to forward
      on the Editor's OpenGL device).
- [x] URP 2D renderer: sprites lit by 2D lights (global, point, spot, freeform, sprite), 2D
      shadows (ShadowCaster2D, on Clipper2D), the light textures and blend styles;
      `tests/projects/urp2d` matches the Editor within 0.01/255.
- [x] Directional shadow cascades with conservative and non-conservative enclosing spheres:
      each cascade's own slice out to the shadow distance, culled from the previous split;
      `shadows` and `lights_shadows` now match the Editor (1 pixel over 8/255), and both the
      conservative iterative sphere (Q393) and the non-conservative frustum-corner sphere
      (built-in pipeline, `tests/projects/lighting` `shadow_globals*.txt`) match the Editor.
      (Multiple render targets are in; URP's deferred path stays off as on the Editor's OpenGL
      device.)
- [x] Shader Graph assets: their ScriptedImporter runs unmodified and the ShaderLab it generates
      (`Library/Unbound/GeneratedShaders`) is compiled like any shader; `tests/projects/shadergraph`
      matches the Editor's image (mean difference 0.02/255).
- [ ] VFX Graph (back in scope since 2026-11-12), in slices. Done: graph files (`.vfx`,
      `.vfxoperator`, `.vfxblock`) import by running the package's own compiler, whose generated
      compute and output shaders go to `Library/Unbound/GeneratedShaders` like Shader Graph's; the
      asset and `VisualEffect` answer the API that needs no simulation (exposed properties and
      overrides, events and event attributes, system names, settings) as the Unity 6000.0.71f1
      Editor does, and effects simulate: the frame's steps per update mode, spawn contexts and
      their blocks, events, `Reinit`/`Simulate`/pause/play rate, culling flags, alive counts and
      system info, with the graph's initialize and update kernels dispatched on the GPU
      (`tests/projects/vfx`). Quad and mesh outputs that draw themselves, unlit or lit by
      URP in its forward and deferred renderers, are drawn, and effects cast shadows
      (`tests/projects/vfxlit`); unlit quads, triangles and octagons are also drawn through
      an indirect buffer, sorted or not (`tests/projects/vfxoutputs`), lit quads through
      one, sorted or not, and meshes through one, sorted or not, outputs of several meshes by
      each particle's mesh index (`tests/projects/vfxlit`); composed Shader Graph quad
      outputs, unlit and lit by 2D lights through the 2D renderer, also from unsorted lists,
      unlit through the forward renderer, and quads drawn by a graph of the older Visual
      Effect target (`tests/projects/vfxlit`). Not yet: meshes chosen by their size on
      screen, points, lines and cubes. Motion vectors of an opaque quad output are drawn
      (`tests/projects/vfxoutputs` `MovingVectors`).
      Systems spawned by GPU events run (`tests/projects/vfxevents`), and particle strips,
      drawn as quads joined along each strip, also sorted (`tests/projects/vfxstrips`);
      bounds set to Automatic are computed from the particles (`tests/projects/vfxbounds`),
      and an event wired straight to an Initialize context spawns (`tests/projects/vfxdirect`).
      Not yet either: part of the expression operations and a few system kinds (an effect
      using them does not simulate and says what); `unbound doctor` lists the effects.
- [x] Baked lighting: a scene's LightingData (read through its type tree): lightmaps and each
      renderer's lightmap placement, light probes (tetrahedral interpolation), baked lights out of
      the realtime ones, the skybox reflection; cubemap textures from images (strips, crosses,
      panoramas, glossy convolution). `tests/projects/baked` matches the Editor (mean difference
      0.64/255). Directional lightmaps and shadowmasks are read but untested; additive scenes'
      probes are not merged.
- [x] Skybox ambient without baked lighting data: a scene starts with the built-in lighting
      data's probe and reflection (the default sky's, as the Editor); DynamicGI.UpdateEnvironment
      projects the current sky (its shader, the scene's sun) onto the probe as Unity stores it
      (`tests/projects/ambient`: a six-colour cubemap sky within 3e-5, procedural skies within
      0.6 %); the reflection stays, as in the Editor.
- [x] QualitySettings levels from the project (shadows, AA, LOD, anisotropic filtering, ...).

### 4. Modules
- [x] UI Toolkit runtime: UIDocument, PanelSettings, UXML/USS, layout, TextCore text engine,
      events, controls, rendering with Unity's shader; `tests/projects/uitk` matches the Editor's
      trees and event steps, images within 0.06/255 (glyph edges: Unity's SDFAA atlas).
- [x] Tilemap (rule and animated tiles), TilemapCollider2D and CompositeCollider2D, SpriteShape,
      2D sprite data access and SpriteSkin deformation; `tests/projects/twod` matches the Editor
      but for 23 of 13297 values (composite outline edge cases, one concave tile's decomposition).
- [x] AI: NavMesh data, queries, runtime builds, NavMeshAgent and links on Recast/Detour
      (`tests/projects/navmesh`). Queries match the Editor but for edge ties (2 samples, a raycast
      normal at a vertex, one path round a cost-20 area); paths weigh area costs as Unity's do (A*
      nodes at the portal point nearest their parent, ranked by cost). Runtime builds give the
      Editor's polygons (unmerged monotone regions, Recast's 1.3-voxel contour error, ledges past
      the climb) but at one obstacle corner (13 of 211 values). Agents: Unity's avoidance, measured
      in `tests/projects/avoidance` (13 sets, 13202 of 13211 records, the other 9 a listed float tie at a tile corner):
      the neighbours (a proximity grid sized from all agents, the soonest reachable 8, not behind,
      by priority) and NavMesh edges (the nearest 8, none near the path's end) Unity's agents
      avoid, Detour's adaptive sampling with the desired velocity first and Unity's bias, offset,
      weights and responsibility shares, separation, overlap resolution, braking (v²/2d once the
      end is within two radii at speed), the update order, lying and tilted capsule obstacles
      (`tests/projects/navpath` obstacle-shapes). Left: grid cell boundaries in crowded scenes, the
      height Unity keeps or drops in a desired velocity on slopes (navmesh climber), box obstacles
      by their outline (measured, listed), and the long runs, where any difference carries on.
- [x] Particle System against an Editor probe (`tests/projects/particles`: 99 scenarios of
      particles per step, real frames and 17 images; all 1590 records match, two images within
      recorded residuals): stepping (Unity's equal sub-steps, emission timing and phase across loops, prewarm,
      lifetimes), every main and shape module setting tried, velocity/limit/drag/force/orbital,
      color/size/rotation modules, custom data, collisions with planes and the world, triggers,
      force fields and their rotation, trails and the order ribbons join particles in, the noise
      module (`tests/projects/particlenoise`), the lights module, the render modes, the job API
      (`tests/projects/particlejobs`), Death sub-emitters of particles whose trails outlive them,
      and Built-in RP particle lights & seeded `LightsModule` random draws
      (`tests/projects/particlelights`: 41/41).
- [ ] Terrain (leftovers back in scope 2026-11-12): TerrainData from the Editor's asset with its height, normal and steepness queries,
      the TerrainCollider (PhysX height field, holes, tree capsules), drawing with Unity's terrain
      shaders and trees (`tests/projects/terrain`: 214/216 records, two steepness values a float step
      apart; worst image mean 2.3/255);
      details: the detail database, where instances go as ComputeDetailInstanceTransforms (instance
      counts and coverage exact: `tests/projects/grass` 1205/1205 records), drawn with Unity's detail
      shaders as the Editor builds the meshes;
      layerless terrains' checker; coverage mode's rule, ground-aligned turns, detailObjectDensity,
      drawn placement and the quality level's terrain overrides, heightmap LOD by pixel error and
      the base map past basemapDistance, the per-patch height errors and ranges
      (`tests/projects/terrainlod`) (Q421); tree billboards for prototypes whose materials'
      shaders name a BillboardShader (`tests/projects/treebillboards`), the default reflection
      and layer metallic and smoothness (`tests/projects/defaultreflection`), URP terrains
      (`tests/projects/urpterrain`) and a realtime lightmap index without a realtime lightmap
      (`tests/projects/terrainlightmaps`) (Q442, Q455), Tree Creator trees, wide prototype assets
      and six lights as billboards, and render textures' anisotropic filtering, which brought the
      URP base map at a grazing angle to the Editor's (Q484, Q485). The rest is in the Terrain rows
      of COMPATIBILITY_GAPS.md (wind zones).
- [x] AssetBundles the Editor builds (UnityFS: uncompressed, LZ4, LZMA): LoadFromFile, Memory,
      Stream and their async forms, LoadAsset (by path or name, sub-assets), LoadAllAssets, Unload,
      the manifest, scenes through SceneManager; player data read by its type trees (references
      across bundles resolved when an asset loads, scripts by their MonoScripts, built shaders by
      name, block-compressed textures decoded, `.resS` streams, built scenes' ambient probe and
      reflection), meshes in Unity's serialization (bundles and `.asset` meshes);
      `tests/projects/assetbundles` matches the Editor. Clips in player form: muscle clips and
      compiled AnimatorControllers (`tests/projects/bundleanim`), AudioClips' FSB5 banks — PCM16,
      FMOD's IMA ADPCM, Vorbis with its setup header made again by vendored libvorbis 1.3.7
      (`tests/projects/bundleaudio`). Not supported (details a player build needs, not the Editor;
      maybe later): Vorbis below 32 kHz (FMOD's own setup headers), other FSB5 codecs (MP3 for iOS;
      the consoles' are not planned), Mesh Compression, CRC checks.
- [x] Blend shapes: the Mesh API, SkinnedMeshRenderer weights (blended before skinning, in
      BakeMesh too), serialized meshes' and models' shapes (normals calculated as the Editor does,
      MikkTSpace tangent deltas; imported models' "Calculate" tangents are MikkTSpace now), initial
      weights from DeformPercent, `blendShape.*` clip curves (`tests/projects/blendshapes`: all
      records match), `Mesh.GetBlendShapeBuffer`/`GetBlendShapeBufferRange`/`BlendShapeBufferRange`,
      and `PlayerSettings.legacyClampBlendShapeWeights` (`tests/projects/blendshapebuffers`).
      Left: GPU skinning.
- [x] Video: VideoClip import (properties from ffprobe) and the VideoPlayer decoding through the
      machine's ffmpeg, colours from Unity's VideoDecode shader, into a RenderTexture, a material
      property or a camera's far or near plane (built-in RP): prepare, play, pause, seek, step,
      loop, events and states as the Editor (`tests/projects/video`: every record and frame
      matches, camera planes within 0.6/255), and under URP (`tests/projects/videourp`,
      CameraFarPlane/CameraNearPlane with alpha, skybox, aspect ratios including NoScaling,
      orthographic cameras, cullingMask, and transparent sorting). Network URL sources prepare
      asynchronously with the Editor's errors
      (`tests/projects/videourl`, Q841). VP8 alpha decodes with the pictures
      (`tests/projects/videoalpha`, Q841). Audio output (AudioSource, Direct, and APIOnly via
      `VideoPlayerExtensions.GetAudioSampleProvider` and `AudioSampleProvider`) plays through ffmpeg
      and the mixer or ring buffer (`tests/projects/videoaudio`, `tests/projects/videoaudioapi`, Q841).
- [x] XR without a device: XRSettings, XRDevice, XRStats, input devices and tracking, usages and
      subsystems answer as the Editor with no XR provider (`tests/projects/xr`: all records match).
- [x] Wind zones: WindZone as the Editor has it and its wind on particles (External Forces):
      directional and spherical zones, the pulse, the influence filter (`tests/projects/wind`: all
      records match but two pulsing scenarios that depend on the frame times); Nature shaders'
      `_Wind` and `_TerrainEngineBendTree` on standalone `Tree` components and Terrain legacy trees
      (`tests/projects/treewind`: 48/48); SpeedTree 8 and 9 wind (`tests/projects/speedtree8wind`,
      `tests/projects/speedtree9wind`). Left: SpeedTree 7 wind.
- [x] Vehicles: WheelColliders on PhysX's own vehicle SDK (PxVehicleNoDrive) with Unity's tire
      model and set-up, the input-clearing quirk (`tests/projects/vehicles`: 36/53 records match;
      9 chaotic ones end within millimeters, 8 small known differences).
- [x] 3D physics on PhysX 4.1.2 (the release Unity runs; vendored, two small patches) instead of
      Box3D: the scene set up as Unity's, bodies and shapes in Unity's order, materials, filtering,
      events with PhysX's impulses, queries, ComputePenetration, the terrain height field; joints
      (hinge, fixed, spring, character, configurable) as Unity builds them (`tests/projects/joints`:
      26/27 records match); CharacterController on PhysX's character controller
      (`tests/projects/controller`: all records match). Physics probe: every 3D scenario but the
      resting stack matches; joint projection, configuredInWorldSpace and swapBodies
      (`tests/projects/jointprojection`). Left: the stack's resting jitter.
- [x] Cloth on NvCloth 1.1.6 (the solver Unity runs; vendored, unmodified), set up as Unity sets
      it up: welded particles, geodesic tethers, stiffness phases, inertia, max distance and
      collision sphere distance constraints, virtual particles, sphere, cone and capsule colliders,
      self collision, inter-collision between cloths (`tests/projects/clothintercollision`:
      `Physics.interCollisionSettingsToggle`, `interCollisionDistance`, `interCollisionStiffness`,
      `IgnoreLayerCollision` filtering, `SetSelfAndInterCollisionIndices`, rotated frames,
      `Physics.clothGravity` and `DynamicsManager.asset` settings), `randomAcceleration`
      distribution and per-particle acceleration (`tests/projects/clothrandomaccel`), fading,
      teleports, bone-skinned cloths in their root bone's frame (`tests/projects/cloth`: 37/40
      records match, most exactly; 3 that swing far end within 7 cm). Left: the editor's constraint
      painting.

### 5. Editor API in Play mode
- [x] Editor services packages call in Play mode, answering as the Editor: Undo (groups,
      object snapshots), Selection, EditorJsonUtility, serialized files and ScriptableSingleton,
      Progress, EditorAnalytics, GlobalObjectId, scene management (EditorSceneManager), Edit mode
      and Play mode transitions, script compilation queries, ShaderUtil (compute/ray tracing
      shaders created from generated sources). `tests/projects/editor` matches the Editor record
      (170/174, the 4 differences are batch mode answers).
- [x] Editor UI API without editor windows, as the batch-mode Editor runs it: IMGUI editor state,
      metrics, content and the Editor's icons, property heights (drawers, decorators, attributes,
      reorderable lists), editors and inspectors, generic menus and dialogs, TreeView and
      MultiColumnHeader models, drag and drop, handles and scene views, curve bindings and
      AnimationUtility; drawing outside OnGUI throws as the Editor's does
      (`tests/projects/editorui`: 242/243 calls match, 1 expected). Left: the editor controls'
      exact look inside a game's OnGUI (they draw as plain IMGUI controls), UI Toolkit inspectors.
- [x] Settings assets (`ProjectSettings/*.asset`) as the Editor's objects (AssetDatabase,
      `Unsupported.GetSerializedAssetInterfaceSingleton`) whose SerializedObjects iterate the
      classes' native type trees (dumped from the Editor) over the files' YAML; applied edits take
      effect at once (input axes, tags, layers, product name, physics, time), SaveAssets writes them
      as the Editor does, in Edit mode only (`tests/projects/settings`: all 4548 properties match,
      saved files byte for byte).
- [x] Test Framework: `unbound test` runs EditMode and PlayMode tests with com.unity.test-framework
      unmodified and writes its NUnit XML; `tests/projects/testrunner` matches the Editor's
      `-runTests` results (logged exception stack traces differ in format).
