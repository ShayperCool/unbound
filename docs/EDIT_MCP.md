# Interactive Edit Mode & MCP Server (`unbound edit`)

`unbound edit` runs a Unity project in **Interactive Edit Mode** with a built-in **Rust-hosted MCP (Model Context Protocol) server** so humans and AI coding agents can inspect and edit scenes, GameObjects, components, serialized properties, prefabs, assets, importers, project settings, cameras, screenshots, Play mode, compilation, and Unity Test Framework suites directly from project sources—without running the Unity Editor.

## Architecture

```text
AI Client / Automation (MCP JSON-RPC 2.0)
   ├── --mcp-stdio   (newline-delimited JSON-RPC over stdin/stdout; fd 1 redirected to stderr)
   └── --mcp-http    (Streamable HTTP POST /mcp, GET /mcp SSE, DELETE /mcp, GET /health)
          │
          ▼
  crates/unbound-mcp  (Rust-owned transport, SessionPhase, ConsoleBuffer, CompileState)
          │  ordered FIFO command channel
          ▼
  EditSession (Main Thread — windowed winit FrameDriver OR headless GPU loop)
          │  Unbound.Host.Entry.Call("mcp-exec" / "mcp-status" / "mcp-compile-reload")
          ▼
  CoreCLR Managed Engine (collectible GameDomain, EditMcpBridge, EditModeView, EditorSession)
```

Key guarantees:

- **Connection survives Play mode & domain reloads**: the MCP server lives in Rust (`crates/unbound-mcp`), outside CoreCLR. Entering/exiting Play mode, recompiling C# scripts, and performing in-process collectible `AssemblyLoadContext` domain reloads never drop `--mcp-stdio` or `--mcp-http` connections.
- **Strict stdout purity in `--mcp-stdio`**: before the project, GPU, or CoreCLR start, OS file descriptor `1` is duplicated into a private handle for MCP responses and `fd 1` is redirected to `stderr`. Tracing, CoreCLR `Console.WriteLine`, and native plugins cannot corrupt JSON-RPC frames.
- **Ordered, race-free execution**: mutating and scene commands execute sequentially on the engine's main frame loop. `session_status`, `console_read`, and `console_clear` answer immediately from Rust state—even during `Starting`, `EnteringPlay`, `ExitingPlay`, `Compiling`, or `ReloadingDomain`.
- **Zero project pollution**: Play-mode scene snapshots and domain-reload snapshots are stored strictly under `<project>/Library/Unbound/EditSession/` (or `--project-data`), never touching `Assets/`, `Packages/`, `ProjectSettings/`, or Unity's own `Library/` files.
- **Generation-checked object handles**: scene GameObject and Component handles carry the session generation (`go:<gen>:<id>`, `comp:<gen>:<id>`). Handles from destroyed objects, closed scenes, previous Play sessions, or pre-domain-reload phases return a structured `stale_object_handle` error rather than mutating the wrong object.

## CLI Usage

```sh
# Live interactive window + Streamable HTTP MCP server
unbound edit -p <project> --mcp-http 127.0.0.1:7842

# Headless background agent session over stdio (full offscreen GPU rendering & screenshots)
unbound edit -p <project> --headless --mcp-stdio

# Both transports simultaneously (ephemeral HTTP port printed to stderr)
unbound edit -p <project> --headless --mcp-stdio --mcp-http 127.0.0.1:0

# Explicit start scene, viewport size, deterministic Play FPS, and file watcher toggle
unbound edit -p <project> --scene Assets/Scenes/Main.unity --size 1280x720 --fixed-fps 60 --watch
```

### Flags

| Flag | Description |
| --- | --- |
| `-p, --project <DIR>` | Unity project directory (default `.`) |
| `--scene <PATH>` | Scene to open at startup (`Assets/...`; first build scene by default) |
| `--size <WxH>` | Window or headless viewport size |
| `--headless` | Run without a window while keeping full offscreen GPU rendering and PNG screenshots |
| `--mcp-stdio` | Serve newline-delimited MCP JSON-RPC 2.0 over stdin/stdout |
| `--mcp-http [ADDR:PORT]` | Serve Streamable HTTP MCP JSON-RPC (default `127.0.0.1:7842`; supports `127.0.0.1:0`) |
| `--watch` / `--no-watch` | Auto-recompile scripts and refresh assets on disk changes (default: on) |
| `--fixed-fps <FPS>` | Fixed frame delta (`1/FPS`) for deterministic Play-mode stepping |
| `--project-data <DIR>` | Override `<project>/Library/Unbound` location |
| `--player-prefs <FILE>` / `--persistent-data-path <DIR>` | Isolate runtime saves and PlayerPrefs |
| `--force-vulkan` / `--force-glcore` / `--force-gfx-mt` | Graphics device and threading overrides |

## MCP Client Configuration

### Stdio (Claude Desktop, Cursor, Codex, T3 Code, generic MCP clients)

```json
{
  "mcpServers": {
    "unbound-edit": {
      "command": "unbound",
      "args": [
        "edit",
        "-p",
        "/path/to/your-unity-project",
        "--headless",
        "--mcp-stdio"
      ]
    }
  }
}
```

Remove `--headless` if you want a live interactive viewport window open while the agent edits and plays the project.

### Streamable HTTP (shared live window + external agents)

Start Unbound with `--mcp-http`:

```sh
unbound edit -p /path/to/your-unity-project --mcp-http 127.0.0.1:7842
```

Then connect your MCP client to `http://127.0.0.1:7842/mcp` (health check at `http://127.0.0.1:7842/health`).

## MCP Tools Reference

All main-thread tools also accept optional `wait` (boolean, default `true`) and `timeoutMs` (integer, default `30000`) to control behavior when a transition (`EnteringPlay`, `ExitingPlay`, `Compiling`, `ReloadingDomain`) is in progress.

### Session & Play Mode
- `session_status` — Phase (`starting`, `edit`, `entering_play`, `play`, `paused`, `exiting_play`, `compiling`, `reloading_domain`, `shutting_down`), compile diagnostics summary, console counts, open scenes, undo/redo availability, editor camera state, live `selectedIds`/`activeSelectionId`, and active `editorTool`/`pivotSpace`.
- `session_close` — Safe exit policy: refuses with a list of dirty scenes unless `save: true` or `discard: true` is passed.
- `play_enter` — Snapshots all open scenes (including unsaved edits and `isDirty` flags) into private `Library/Unbound/EditSession/PlaySnapshots/`, honors `EditorSettings.enterPlayModeOptions` (with optional `disableDomainReload` / `disableSceneReload` overrides), and enters Play mode. Aborts cleanly without modifying the Edit scene if snapshotting fails.
- `play_stop` — Destroys runtime objects and restores every pre-Play scene with its exact unsaved edits, `PrefabInstance` overrides, and `isDirty` state.
- `play_pause`, `play_resume`, `play_step` (`frames`)

### Scenes
- `scene_new` (`setup`: `DefaultGameObjects` | `EmptyScene`, `mode`: `Single` | `Additive`)
- `scene_open` (`path`, `mode`: `Single` | `Additive` | `AdditiveWithoutLoading`)
- `scene_close` (`scene`, `remove`), `scene_set_active` (`scene`)
- `scene_save` (`scene`, `path`), `scene_save_as` (`scene`, `path`, `saveAsCopy`), `scene_save_all`
- `scene_hierarchy` (`scene`, `rootId`, `maxDepth`, `includeComponents`) — Returns `{ scenes: [...] }`, or `{ root: { ... } }` when `rootId` is specified.
- `scene_find` (`name`, `matchMode`: `substring` | `exact` | `regex`, `path`, `tag`, `layer`, `componentType`, `prefabAssetPath`, `scene`, `maxDepth`, `offset`, `limit`) — Returns `{ total, offset, limit, results: [...] }`.

### GameObjects, Transforms, Components, Properties & Undo
- `gameobject_create` (`name`, `primitive`: `Cube` | `Sphere` | `Capsule` | `Cylinder` | `Plane` | `Quad`, `parentId`, `scene`, transform, `active`, `tag`, `layer`) — Returns `{ id, name, path, components: [{ id, type, shortType, ... }], ... }` (so primitive components like `MeshRenderer` are immediately addressable without a separate `scene_hierarchy` call).
- `gameobject_duplicate`, `gameobject_delete`, `gameobject_modify` (`name`, `active`, `parentId`, `worldPositionStays`, `siblingIndex`, `tag`, `layer`, `select`)
- `transform_get`, `transform_set` (`space`: `local` | `world`, `position`, `rotation`, `eulerAngles`, `localScale`)
- `component_add` (`gameObjectId`, `type`), `component_remove` (`id`), `component_set_enabled` (`id`, `enabled`), `component_reorder` (`id`, `direction`: `up` | `down` or `targetIndex`)
- `property_get`, `property_set` — Universal `SerializedObject` / `SerializedProperty` reader and writer supporting MonoBehaviours, ScriptableObjects, and core built-in components (`Transform`, `RectTransform`, `Camera`, `Light`, `Rigidbody`, `BoxCollider`/`SphereCollider`/`CapsuleCollider`/`MeshCollider`, `MeshFilter`, `MeshRenderer`, `SpriteRenderer`, `Animator`, `AudioSource`, `Canvas`/`CanvasGroup`/`CanvasRenderer`) with numbers, `string`, `bool`, `enum` (by name or integer), `Vector2/3/4`, `Vector2Int/3Int`, `Quaternion`, `Color`, `Rect/RectInt`, `Bounds/BoundsInt`, `AnimationCurve`, `Gradient`, arrays/lists, nested structs/classes, and `ObjectReference` (by handle, component ID, GameObject handle auto-resolved to the field's required `Component` type, asset path, `Assets/...png:subAssetName`, `{ assetPath, subAssetName }`, or GUID). Strict validation ensures bad paths or type mismatches fail cleanly with `type_mismatch` and never leave partial mutations.
- `undo_begin_group`, `undo_end_group`, `undo`, `redo` (Note: `undo` reverts both property/transform edits and created objects; `redo` currently restores undone property/transform/RectTransform/Tilemap edits.)

### Prefabs
- `prefab_instantiate` (`assetPath`, `name`, `parentId`, `scene`, transform)
- `prefab_overrides_get` (`id`) — Returns `rootId`, `prefabAssetPath`, `prefabAssetGuid`, `isPrefabAssetMissing`, `hasOverrides`, `propertyModifications` (with `componentType`, `targetName`, `targetType`, `instanceObjectId`, `propertyPath`, `value`, `instanceValue`, `prefabValue`, `objectReference`), `objectOverrides`, `addedComponents`, `removedComponents`, and `addedGameObjects`.
- `prefab_override_apply` (`id`, `targetId?`, `propertyPath?`, `undoGroupName?`) — Applies overrides from a prefab instance (whole instance, one object, or one property) back to its source `.prefab` asset with Undo/Redo and dirty-asset save (rejects Play mode, read-only projects, and missing/immutable prefabs).
- `prefab_override_revert` (`id`, `targetId?`, `propertyPath?`, `undoGroupName?`) — Reverts overrides on a prefab instance (whole instance, one object, or one property) with Undo/Redo.
- `prefab_create` (`gameObjectId`, `assetPath`, `connect`), `prefab_unpack` (`id`, `mode?`: `OutermostRoot` | `Completely`, `completely?`: boolean shorthand, `undoGroupName?`) — Unpacks a prefab instance into plain scene GameObjects with Undo/Redo.
- `prefab_edit_open`, `prefab_edit_save`, `prefab_edit_close` — Edit prefab assets directly in an isolated preview stage using the standard GameObject/Component/Property tools.

### Assets, Importers & Project Settings
- `asset_list`, `asset_find`, `asset_info` (GUID, type, labels, importer, dependencies)
- `asset_create` (`kind`: `folder` | `material` | `scriptableObject` | `script` | `animationClip` | `prefab` | `text`)
- `asset_copy`, `asset_move`, `asset_delete`, `asset_refresh`, `asset_reimport`
- `asset_property_get`, `asset_property_set` (for `Material` assets, supports direct shader property names such as `_Color`, `_BaseColor`, `_Metallic`, `_Glossiness`, `_MainTex` in addition to raw `SerializedProperty` paths), `importer_get`, `importer_set`
- `project_settings_get`, `project_settings_set` (`buildScenes`, `tags`, `layers`, `player`, `editor`, or arbitrary `ProjectSettings/*.asset`)

### Camera, Selection, Transform Tools, Screenshots, Input & Wait
- `editor_camera_get`, `editor_camera_set` (`position`, `rotation`/`eulerAngles`, `fov`, `orthographic`, `orthographicSize`, `nearClip`, `farClip`, `backgroundColor`, `showGrid`, `showGizmos`, `tool`, `pivotSpace`), `editor_camera_focus`
- `editor_selection_get`, `editor_selection_set` (`id`, `ids`, `activeId`, `clear`) — Reads or updates the live Edit-viewport selection (`Selection.activeGameObject` / `Selection.objects`) shared with the interactive viewport.
- `editor_tool_set` (`tool`: `view` | `move` | `rotate` | `scale`, `pivotSpace`: `local` | `global`, `showGrid`, `showGizmos`) — Controls the active 3D transform gizmo tool and orientation.
- `screenshot` (`source`: `editor_camera` | `game_view` | `camera`, `cameraId`/`cameraPath`, `width`, `height`, `savePath`) — Returns MCP `image/png` content plus metadata. `game_view` composites both camera rendering and `ScreenSpaceOverlay` UI canvases.
- `input_mouse` (`move`, `down`, `up`, `click`, `drag`, `scroll`), `input_key` (`down`, `up`, `press` with `holdFrames`), `input_text` — In headless `--fixed-fps` Play mode, prefer `input_key(action: "press", holdFrames: N)` (or `play_pause` + `play_step`) for exact frame-count determinism instead of separate `down`/`wait_frames`/`up` calls, since the Play loop ticks between sequential RPC requests.
- `wait_frames` (`frames`), `wait_for` (`object_exists`, `object_missing`, `property`, `console_log`)

### Introspection, Spatial Reasoning & Live Runtime Telemetry
- `type_inspect` (`typeName`, `targetId`, `assetPath`, `includeHidden`) — Inspects any `Component`, `MonoBehaviour`, `ScriptableObject`, or live object/asset and returns `{ typeName, propertyCount, properties: [...] }` where each property entry contains `propertyPath`, `name`, `propertyType`, `typeName`, `isArray`/`elementType`, `objectReferenceType`, `enumNames` & `enumValues`, `[Range]`/`[Min]`/`[Tooltip]`/`[Header]`/`[TextArea]`/`[ColorUsage]` attributes, nested struct `children`, and `defaultValue` (plus `currentValue` for live targets).
- `shader_properties_list` (`shader`, `materialPath`, `materialId`, `includeHidden`) — Lists every declared property on a Shader or Material (`name`, `description`, `type`: `Color`/`Vector`/`Float`/`Range`/`Int`/`Texture`, `range` `[min, max]`, `defaultValue`, `textureDimension`, `hidden`, and `currentValue` when a material is provided) so agents never guess `_Color` vs `_BaseColor` vs `_MainTex`.
- `bounds_get` (`id`, `includeChildren`, `includeRenderers`, `includeColliders`, `includeInactive`) — Returns the combined world-space AABB (`center`, `size`, `extents`, `min`, `max`, `hasBounds`, `sourceCount`) for any GameObject hierarchy so props sit flush on floors without clipping or floating.
- `scene_raycast` (`origin` + `direction` OR `screenUv` `[u, v]` from `editor_camera`/`cameraId`/`cameraPath`; `maxDistance`, `layerMask`, `includeRenderers`, `includeColliders`, `includeInactive`, `ignoreIds`, `maxHits`) — Casts a ray against scene meshes (exact triangles with transformed surface normals) and colliders (`BoxCollider`, `SphereCollider`, `MeshCollider`, `Collider2D`) and returns hits sorted by distance (`objectId`, `name`, `path`, `point`, `normal`, `distance`, `exactMeshHit`, `hitSource`). Pass `ignoreIds: [propId]` to exclude a prop and its children while raycasting onto surfaces underneath.
- `runtime_stats` — Returns live frame and engine telemetry (`phase`: `"edit"` | `"play"` | `"paused"` | `"entering_play"`, `isPlaying`, `isPaused`, `fps`, `frameTimeMs`, `deltaTimeMs`, `fixedDeltaTimeMs`, `timeScale`, `time`, `frameCount`, `realtimeSinceStartup`, `activeCameraCount`, `activeAudioSourceCount`, `playingAudioSourceCount`, `rigidbodyCount`, `rigidbody2DCount`, `gameObjectCount`, `managedHeapMb`, GC counts, `screenWidth`, `screenHeight`).

### Animation & Animator Authoring (Standard Unity YAML)
- `animation_clip_get` (`path`) — Reads an `AnimationClip` (`.anim`) asset's curves, keyframes, `loopTime`/`loopBlend` (also under `settings`), `sampleRate`/`frameRate`, `wrapMode`, and events.
- `animation_clip_set_curve` (`path`, `createIfMissing`, `clearExisting`, single curve `relativePath` + `componentType` + `propertyName` + `keys` + `tangentMode` OR batch `curves: [...]`, plus `sampleRate`/`frameRate`, `loopTime`, `loopBlend`, `wrapMode`, `legacy`, `save`) — Creates or edits keyframes on `AnimationClip` assets (Transform `localPosition`/`m_LocalPosition`, `localEulerAnglesRaw`, `m_LocalRotation`, `m_LocalScale`, material `material._Color.r`, Light/MonoBehaviour float properties) persisted in standard Unity `.anim` YAML. Pass `keys: null` or `remove: true` to delete a curve.
- `animator_controller_create` (`path`, `overwrite`, optional `parameters`, `layers`, `states`, `defaultState`, `transitions`) — Creates a standard Unity `.controller` asset with layers, parameters (`Float`/`Int`/`Bool`/`Trigger`), states with `motionPath` clip assignment, and transitions with `conditions` (`If`/`IfNot`/`Greater`/`Less`/`Equals`/`NotEqual`), `hasExitTime`, `exitTime`, and `duration`. Attach to a GameObject by adding an `Animator` component and setting `m_Controller` to the `.controller` asset path via `property_set` (ensure `"com.unity.modules.animation": "1.0.0"` is listed in `Packages/manifest.json`).
- `animator_controller_inspect` (`path`) — Inspects an `AnimatorController` asset's parameters, layers, states, assigned motion paths, and state/AnyState/Entry transitions.
- `animator_controller_edit` (`path`, `operations: [...]` or single `op`, `save`) — Edits an existing `.controller` asset with operations: `add_parameter`, `remove_parameter`, `add_layer`, `remove_layer`, `add_state`, `edit_state`, `remove_state`, `set_default_state`, `add_transition`, `remove_transition`, saved back to standard Unity `.controller` YAML.

### Batch Execution
- `batch_execute` (`operations: [{ tool, arguments }]`, `undoGroupName`, `stopOnError` default `true`) — Executes an ordered array of main-thread MCP tool calls in a single round-trip. Pass `undoGroupName` to collapse all mutations into one Undo step. String argument values matching `$<index>.<field.path>` or `$prev.<field.path>` (e.g., `"$0.id"`, `"$prev.id"`, `"$0.components.1.id"`) automatically interpolate values from earlier step results. Rejects recursive `batch_execute`, undo-control tools while `undoGroupName` is active, and session/async/Rust-handled transitions (`session_close`, `play_enter`, `play_stop`, `play_step`, `scripts_compile`, `tests_run`, `wait_frames`, `wait_for`, `input_*`, `screenshot`, `session_status`, `console_*`) up front with MCP `isError: true` and zero partial mutations. Per-step runtime failures return a structured JSON result (`isError: false`, `{ ok: false, total, completed, succeeded, failed, stoppedOnError, failedIndex, undoGroupName?, results: [{ index, tool, ok, result | error }] }`) so callers can inspect completed steps alongside the failure.

### uGUI / Canvas & RectTransform Authoring
- `ui_create` (`kind`: `canvas` | `panel` | `image` | `button` | `text` | `slider` | `toggle` | `input_field` | `scroll_view` | `horizontal_layout` | `vertical_layout` | `grid_layout`, `name`, `parentId`, `scene`, `text`, `placeholder`, `fontSize`, `color`, `textColor`, `spritePath`, `useTmp`, `raycastTarget`, RectTransform `preset`/`anchorMin`/`anchorMax`/`pivot`/`anchoredPosition`/`sizeDelta`/`offsetMin`/`offsetMax`, Canvas `renderMode`/`worldCameraId`/`sortingOrder`/`scaleMode`/`referenceResolution`/`matchWidthOrHeight`/`ensureEventSystem`, Slider `minValue`/`maxValue`/`value`/`wholeNumbers`, Toggle `isOn`, Layout `spacing`/`padding`/`childAlignment`/`childControlWidth`/`childControlHeight`/`childForceExpandWidth`/`childForceExpandHeight`/`cellSize`/`constraint`/`constraintCount`, `undoGroupName`) — High-level uGUI element creator using standard Unity `DefaultControls` hierarchies and built-in UI Skin sprites, grouped Undo, and standard Unity scene YAML persistence. Creating a `canvas` adds `Canvas`, `CanvasScaler`, `GraphicRaycaster`, and ensures an `EventSystem` (with `InputSystemUIInputModule` or `StandaloneInputModule`) exists; creating other UI kinds without `parentId` attaches to an existing `Canvas` or creates one automatically. Text uses `TMPro.TextMeshProUGUI` only when `useTmp: true` or a valid `TMP_Settings.defaultFontAsset` is present, otherwise `UnityEngine.UI.Text` with Unity 6's built-in `LegacyRuntime.ttf`. Ensure `"com.unity.ugui": "2.0.0"` and `"com.unity.modules.ui": "1.0.0"` are in `Packages/manifest.json` for uGUI controls.
- `rect_transform_get` (`id`) — Reads `anchorMin`, `anchorMax`, `pivot`, `anchoredPosition`, `anchoredPosition3D`, `sizeDelta`, `offsetMin`, `offsetMax`, `rect`, and local transform values.
- `rect_transform_set` (`id`, `preset`: `stretch` | `stretch_all` | `center` | `top_left` | `top_center` | `top_right` | `middle_left` | `middle_center` | `middle_right` | `bottom_left` | `bottom_center` | `bottom_right` | `top_stretch` | `middle_stretch` | `bottom_stretch` | `stretch_left` | `stretch_center` | `stretch_right`, `anchorMin`, `anchorMax`, `pivot`, `anchoredPosition`, `anchoredPosition3D`, `sizeDelta`, `offsetMin`, `offsetMax`, `localScale`, `localEulerAngles`, `undoGroupName`) — Applies an optional anchor preset followed by any explicit overrides with Undo.

### Scene Lighting & RenderSettings
- `render_settings_get` — Reads the active scene's `RenderSettings` (`ambientMode`, `ambientLight`, `ambientSkyColor`, `ambientEquatorColor`, `ambientGroundColor`, `ambientIntensity`, `fog`, `fogMode`, `fogColor`, `fogDensity`, `fogStartDistance`, `fogEndDistance`, `skybox`, `sun`, `subtractiveShadowColor`, `reflectionIntensity`, `reflectionBounces`).
- `render_settings_set` (`ambientMode`: `Skybox` | `Trilight` | `Flat` | `Custom`, `ambientLight`, `ambientSkyColor`, `ambientEquatorColor`, `ambientGroundColor`, `ambientIntensity`, `fog`, `fogMode`: `Linear` | `Exponential` | `ExponentialSquared`, `fogColor`, `fogDensity`, `fogStartDistance`, `fogEndDistance`, `skybox` material asset path or `null`, `sun` Light/GameObject handle or `null`, `subtractiveShadowColor`, `reflectionIntensity`, `reflectionBounces`, `undoGroupName`) — Updates the active scene's `RenderSettings` with Undo/Redo support and marks the scene dirty so `scene_save` persists them (including `m_Sun` and `m_SkyboxMaterial`) in standard Unity `RenderSettings` YAML.

### 2D Sprite Slicing & Tilemap Authoring
- `sprite_slice_set` (`path`, `mode`: `Single` | `Multiple`, `pixelsPerUnit`, `filterMode`: `Point` | `Bilinear` | `Trilinear`, `pivot`, `border`, `grid`: `{ cellWidth, cellHeight, offsetX?, offsetY?, paddingX?, paddingY?, namePrefix?, pivot?, skipEmpty? }` OR `sprites`: `[{ name, rect, pivot?, border?, alignment? }]`) — Configures `TextureImporter` to Sprite mode (`Single` or `Multiple`), calls `SaveAndReimport`, and returns the resulting sprite sub-asset names, rects, pivots, and borders in slice order. Grid slices are named `<prefix>_0`, `<prefix>_1`, ... (trailing `_` in `namePrefix` is not doubled) and `skipEmpty: true` reads source PNG/JPG alpha directly even when `isReadable` is false. Reference individual slices in `ui_create`, `tilemap_set_tiles`, or `property_set` via `"Assets/...png:spriteName"`.
- `tilemap_create` (`name`, `gridName`, `gridId`, `parentId`, `scene`, `cellSize`, `cellGap`, `cellLayout`: `Rectangle` | `Hexagon` | `Isometric` | `IsometricZAsY`, `cellSwizzle`, `tileAnchor`, `sortingOrder`, `sortingLayerName`, `color`, `addCollider`, `undoGroupName`) — Creates (or reuses) a `Grid` with a child `Tilemap` + `TilemapRenderer` (and optional `TilemapCollider2D`) in one grouped Undo step, returning both `id` and `tilemapId` for the created `Tilemap` GameObject. Include `"com.unity.modules.tilemap": "1.0.0"` (and `"com.unity.modules.physics2d": "1.0.0"` if using colliders) in `Packages/manifest.json`.
- `tilemap_set_tiles` (`id`, `tiles`: `[{ position: [x, y, z?], tilePath?, spritePath?, tileAssetPath?, colliderType?, color?, rotationZ?, flipX?, flipY?, clear? }]`, `clearAll`, `compressBounds`, `undoGroupName`) — Paints or clears tiles on a `Tilemap`. Pass `tilePath` for existing `TileBase` assets, `spritePath` (`"Assets/...png"` or `"Assets/...png:subSprite"`) to automatically create/reuse persistent `Tile` `.asset` files, or `clear: true` / `tilePath: null` to erase cells. Persists cleanly in standard Unity `Tilemap` scene YAML.
- `tilemap_get_tiles` (`id`, `bounds`: `{ min, max }` or `{ x, y, width, height, z? }`, `offset`, `limit`) — Reads painted tiles, bounds (`origin`, `size`), and referenced Tile/Sprite asset paths.

### ParticleSystem Authoring & Edit-Mode Preview
Include `"com.unity.modules.particlesystem": "1.0.0"` in `Packages/manifest.json` when using `ParticleSystem` components (and include `"com.unity.modules.physics": "1.0.0"` / `"com.unity.modules.physics2d": "1.0.0"` for physics). Adding `ParticleSystem` via `component_add` (`type: "ParticleSystem"`) automatically attaches a companion `ParticleSystemRenderer`.
- `particle_system_get` (`id`) — Inspects a `ParticleSystem` (accepting a GameObject, `ParticleSystem`, or `ParticleSystemRenderer` handle), returning live playback `state`, `main`, `emission` (rate & bursts), `shape`, `colorOverLifetime`, `sizeOverLifetime`, and `renderer` settings.
- `particle_system_set` (`id`, `main?`, `emission?`, `shape?`, `colorOverLifetime?`, `sizeOverLifetime?`, `renderer?`, `undoGroupName?`) — Configures `ParticleSystem` modules and `ParticleSystemRenderer` in one atomic, Undo-tracked operation persisted in standard Unity `ParticleSystem` / `ParticleSystemRenderer` scene YAML:
  - `main`: `duration`, `loop`, `prewarm`, `startDelay`, `startLifetime`, `startSpeed`, `startSize`, `startSize3D`, `startSizeX`/`Y`/`Z`, `startColor`, `gravityModifier`, `maxParticles`, `simulationSpace` (`Local` | `World` | `Custom`), `simulationSpeed`, `scalingMode`, `playOnAwake`, `stopAction`.
  - `emission`: `enabled`, `rateOverTime`, `rateOverDistance`, `bursts: [{ time, count?, minCount?, maxCount?, cycleCount?, repeatInterval?, probability? }]`.
  - `shape`: `enabled`, `shapeType` (`Sphere`, `Hemisphere`, `Cone`, `ConeVolume`, `Box`, `BoxShell`, `BoxEdge`, `Circle`, `Donut`, `Rectangle`, `SingleSidedEdge`, `Mesh`, ...), `radius`, `radiusThickness`, `angle`, `length`, `arc`, `donutRadius`, `boxThickness`, `position`, `rotation`, `scale`, `alignToDirection`, `randomDirectionAmount`, `sphericalDirectionAmount`, `randomPositionAmount`.
  - `colorOverLifetime`: `enabled`, `gradient` (or `color`: `{ colorKeys: [{ color, time }], alphaKeys?: [{ alpha, time }], mode? }`, a color, or a `MinMaxGradient` object). If `alphaKeys` is omitted, alpha values are derived from `colorKeys`.
  - `sizeOverLifetime`: `enabled`, `separateAxes`, `curve` (or `size`: keyframe array `[{ time, value, inTangent?, outTangent? }]`, `{ keys: [...] }`, constant number, `[min, max]`, or `MinMaxCurve` object), `x`, `y`, `z`.
  - `renderer`: `enabled`, `renderMode` (`Billboard`, `Stretch`, `HorizontalBillboard`, `VerticalBillboard`, `Mesh`, `None`), `material` (`"Assets/...mat"`, `"Default-ParticleSystem.mat"`, `"Default-Particle.mat"`, or `null`), `trailMaterial`, `sortingOrder`, `sortingLayerName`, `sortMode`, `alignment`, `minParticleSize`, `maxParticleSize`, `lengthScale`, `velocityScale`, `mesh`.
  - Curve fields accept concise shorthands: a number (`Constant`), `[min, max]` (`TwoConstants`), a keyframe array `[{ time, value }]` (`Curve`), or an explicit `{ mode, ... }` object.
- `particle_system_preview` (`id`, `time` default `0.5`, `withChildren` default `true`, `restart` default `true`, `fixedTimeStep` default `true`, `clear` default `false`) — Steps/simulates the `ParticleSystem` in Edit mode (`Simulate(time, withChildren, restart, fixedTimeStep)`) without entering Play mode so VFX appearance can be verified via `screenshot` (pass `clear: true` to stop and clear preview particles). Does not mark the scene dirty.

### Physics & Physics2D Settings
- `physics_settings_get` (`mode`: `both` | `3d` | `2d` default `both`, `includeMatrix` default `true`, `includeUnnamedLayers` default `false`) — Reads 3D `Physics` (`DynamicsManager`) and 2D `Physics2D` (`Physics2DSettings`) settings (`gravity`, solver iterations, `defaultContactOffset`, thresholds, query flags, `simulationMode`, `ignoredLayerPairs`, and `layerCollisionMasks`) alongside named project layers.
- `physics_settings_set` (`physics3d?`, `physics2d?`) — Updates 3D and/or 2D physics settings and Layer Collision Matrices in Edit mode and persists them cleanly to `ProjectSettings/DynamicsManager.asset` and `ProjectSettings/Physics2DSettings.asset` in standard Unity YAML:
  - `physics3d`: `gravity` (`[x, y, z]`), `defaultSolverIterations` (alias `solverIterations`), `defaultSolverVelocityIterations` (alias `solverVelocityIterations`), `defaultContactOffset`, `bounceThreshold`, `sleepThreshold`, `defaultMaxAngularSpeed`, `defaultMaxDepenetrationVelocity`, `queriesHitTriggers`, `queriesHitBackfaces`, `autoSyncTransforms`, `reuseCollisionCallbacks`, `invokeCollisionCallbacks`, `simulationMode`, `layerCollisions: [{ layerA, layerB, collide }]` (layers by name or index `0..31`; define custom layers first with `project_settings_set` `section: "layers"`).
  - `physics2d`: `gravity` (`[x, y]`), `velocityIterations`, `positionIterations`, `defaultContactOffset`, `bounceThreshold`, `queriesHitTriggers`, `queriesStartInColliders`, `autoSyncTransforms`, `reuseCollisionCallbacks`, `callbacksOnDisable`, `simulationMode`, `layerCollisions: [{ layerA, layerB, collide }]`.

### Packages & Assembly Definitions
- `packages_list` (`includeBuiltInModules` default `true`, `includeIndirect` default `true`, `search`) — Reads `Packages/manifest.json` and merges resolved versions, sources, depths, registries, and dependencies from `Packages/packages-lock.json` and any embedded `Packages/<dir>/package.json`.
- `asmdef_list` (`includePackages` default `false`, `search`) — Lists `.asmdef` files in `Assets/` (and optionally `Packages/`) with `name`, `path`, `directory`, `guid`, `rootNamespace`, `references`, `includePlatforms`, `excludePlatforms`, `autoReferenced`, `isEditor`, and owned `.cs` `scriptCount`.
- `asmdef_create` (`path`, `name?`, `rootNamespace?`, `references?`, `includePlatforms?`, `excludePlatforms?`, `allowUnsafeCode?`, `overrideReferences?`, `precompiledReferences?`, `autoReferenced?` default `true`, `defineConstraints?`, `versionDefines?`, `noEngineReferences?`, `overwrite?` default `false`) — Creates a standard Unity `.asmdef` JSON file and its `AssemblyDefinitionImporter` `.meta` under `Assets/`. Enforces Unity's one-`.asmdef`/`.asmref`-per-folder rule and rejects setting both `includePlatforms` and `excludePlatforms`. Note: scripts inside a custom `.asmdef` must list package assemblies they use (such as `"UnityEngine.UI"` for uGUI) in `references`. Call `scripts_compile` after creating or updating `.asmdef` and `.cs` files.

### Tags, Layers, Sorting Layers, Build, Quality & Player Settings
All dedicated settings setters require Edit mode and a writable project (`ProjectInfo.ReadOnly == false`), validate arguments up front before mutating, and persist directly in standard Unity `ProjectSettings/*.asset` YAML.
- `tags_layers_get` (`includeUnnamed` default `false`) — Reads built-in and custom `tags` (`builtin`, `custom`, `all`), `layers` (`[{ index, name, builtin }]`), `sortingLayers` (`[{ index, name, id, uniqueId, value, locked, builtin }]`), and `renderingLayers` from `ProjectSettings/TagManager.asset`.
- `tags_layers_set` (`tags?`: `{ add?, rename?: [{ from, to }], remove? }`, `layers?`: `{ add?, set?: [{ index, name }], rename?: [{ from, to }], remove? }`, `sortingLayers?`: `{ add?: (string | { name, locked? })[], rename?: [{ from, to }], setLocked?: [{ name, locked }], remove?, reorder? }`) — Adds, renames, locks, reorders, or removes custom Tags, User Layers (`8..31`), and Sorting Layers in `ProjectSettings/TagManager.asset` (rejects modifying built-in tags, built-in layers `0..7`, or the `Default` sorting layer).
- `build_settings_get` — Reads `ProjectSettings/EditorBuildSettings.asset` (`count`, `enabledCount`, `scenes: [{ index, buildIndex, path, guid, enabled, exists }]`) alongside currently open scenes (`openScenes`).
- `build_settings_set` (`scenes?`: `(string | { path, enabled?, guid? })[]` OR incremental `add?`: `(string | { path, enabled?, guid?, index? })[]`, `remove?`, `setEnabled?: [{ path, enabled }]`, `reorder?`; `requireExisting` default `true`) — Updates `ProjectSettings/EditorBuildSettings.asset`, auto-resolves scene GUIDs, and refreshes open scene build indices so `SceneManager.LoadScene` works seamlessly in both Unbound and Unity Editor.
- `quality_settings_get` (`level?`: index or name) — Reads `ProjectSettings/QualitySettings.asset` (`currentLevelIndex`, `currentLevelName`, `selectedLevelIndex`, `selectedLevelName`, `levelCount`, `levelNames`, `settings`, `levels`).
- `quality_settings_set` (`currentLevel?`, `level?`, `vSyncCount?` `0..4`, `shadows?`: `Disable` | `HardOnly` | `All`, `shadowResolution?`: `Low` | `Medium` | `High` | `VeryHigh`, `shadowProjection?`: `CloseFit` | `StableFit`, `shadowDistance?`, `shadowCascades?`: `1` | `2` | `4`, `antiAliasing?`: `0` | `2` | `4` | `8`, `pixelLightCount?`, `anisotropicFiltering?`: `Disable` | `Enable` | `ForceEnable`, `lodBias?`, `maximumLODLevel?`, `softParticles?`, `softVegetation?`, `realtimeReflectionProbes?`, `globalTextureMipmapLimit?`) — Switches active quality level and/or patches level settings in `ProjectSettings/QualitySettings.asset` and syncs live `QualitySettings`.
- `player_settings_get` / `player_settings_set` (`productName?`, `companyName?`, `bundleVersion?`, `defaultScreenWidth?`, `defaultScreenHeight?`, `runInBackground?`, `fullScreenMode?`, `colorSpace?`: `Gamma` | `Linear`, `buildTarget?`, `scriptingDefineSymbols?`) — Reads/updates Player Settings persisted in `ProjectSettings/ProjectSettings.asset`.

### Audio Authoring & Inspection
Include `"com.unity.modules.audio": "1.0.0"` in `Packages/manifest.json` when using `AudioSource` / `AudioListener` components.
- `audio_source_get` (`id`) — Inspects an `AudioSource` (accepting a GameObject or `AudioSource` handle), returning `clip` metadata (`path`, `guid`, `name`, `length`, `frequency`, `channels`, `samples`, `loadType`, `preloadAudioData`), `volume`, `pitch`, `loop`, `playOnAwake`, `mute`, `spatialBlend`, `minDistance`, `maxDistance`, `rolloffMode`, `dopplerLevel`, `priority`, `panStereo`, bypass flags, and `isPlaying`.
- `audio_source_set` (`id`, `clip?` asset path / 32-char GUID / `null`, `volume?` `0..1`, `pitch?` `-3..3`, `loop?`, `playOnAwake?`, `mute?`, `spatialBlend?` `0..1`, `minDistance?`, `maxDistance?`, `rolloffMode?`: `Logarithmic` | `Linear` | `Custom`, `dopplerLevel?` `0..5`, `priority?` `0..256`, `panStereo?` `-1..1`, `bypassEffects?`, `bypassListenerEffects?`, `bypassReverbZones?`, `enabled?`, `undoGroupName?`) — Atomically configures an `AudioSource` with full Undo/Redo and standard Unity scene YAML persistence.
- `audio_import_get` (`path`) — Reads `AudioImporter` settings (`forceToMono`, `loadInBackground`, `ambisonic`, `defaultSampleSettings`: `loadType`, `compressionFormat`, `quality`, `sampleRateSetting`, `sampleRateOverride`, `preloadAudioData`, `conversionMode`) and clip metadata from an audio asset's `.meta`.
- `audio_import_set` (`path`, `forceToMono?`, `loadInBackground?`, `ambisonic?`, `loadType?`: `DecompressOnLoad` | `CompressedInMemory` | `Streaming`, `compressionFormat?`: `PCM` | `Vorbis` | `ADPCM` | `MP3` | `AAC` | ..., `quality?` `0..1`, `sampleRateSetting?`: `PreserveSampleRate` | `OptimizeSampleRate` | `OverrideSampleRate`, `sampleRateOverride?`, `preloadAudioData?`, `conversionMode?`, or nested `defaultSampleSettings: { ... }`, `reimport?` default `true`) — Updates `AudioImporter` settings in Unity `6000.0.71f1` `.meta` YAML format (Edit mode, writable project).

### Scene Validation & Asset Dependency Diagnostics
- `scene_validate` (`scene?`, `assetPath?` `.unity` or `.prefab`, `checkBuildSettings?`, `maxIssues?` default `500`) — Scans open scene(s) or a specific scene/prefab asset and returns `{ ok, errorCount, warningCount, totalIssues, truncated, checked, issues: [{ severity, code, gameObjectPath, component, field, message }] }`. Reports missing scripts (`missing_script`), broken asset GUID references (`missing_asset_reference`, `missing_prefab_asset`, `missing_shader`, `missing_material`, `missing_mesh`), duplicate active `EventSystem` or `AudioListener` (`duplicate_event_system`, `duplicate_audio_listener`), active scene missing/disabled in `EditorBuildSettings.asset` (`scene_not_in_build_settings`, `scene_disabled_in_build_settings`, `scene_unsaved`), and colliders with zero/negative scale (`invalid_collider_scale`) or missing `MeshCollider.sharedMesh` (`missing_mesh_collider_mesh`).
- `asset_dependencies` (`path`, `recursive?` default `true`, `includeReferencers?` default `false`, `maxResults?` default `500`, `maxScanAssets?` default `5000`) — Returns direct and optional recursive dependencies (`[{ guid, path, type, exists }]`, surfacing dangling GUIDs with `exists: false`) and optional bounded reverse `referencers` (assets/scenes under `Assets/` referencing this asset's GUID).

### NavMesh & Navigation
- `navmesh_bake` (`scene?`, `rootId?`, `collectGeometry?`: `RenderMeshes` | `PhysicsColliders` default `RenderMeshes`, `staticOnly?` default `false`, `layerMask?` default `-1`, `defaultArea?` default `0`, `agentTypeID?`, `agentTypeName?`, `agentRadius?`, `agentHeight?`, `agentSlope?`, `agentClimb?`/`stepHeight?`, `minRegionArea?`, `voxelSize?`, `tileSize?`, `buildHeightMesh?`, `bounds?`, `markups?`, `clearExisting?` default `true`, `saveAsset?`, `assetPath?`) — Bakes a scene NavMesh using Unbound's Recast/NavMesh builder, optionally persists `NavMesh.asset`, and returns tile, polygon, vertex, triangle, source, and bounds stats.
- `navmesh_clear` (`scene?`, `all?` default `true`, `deleteAsset?` default `false`, `assetPath?`) — Clears baked NavMesh data from the live world and optionally deletes the persisted `NavMesh.asset`.
- `navmesh_settings_get` (`includeUnnamedAreas?` default `false`) — Reads `ProjectSettings/NavMeshAreas.asset` (areas, costs, and agent types).
- `navmesh_settings_set` (`areas?`, `agents?`, `removeAgentTypeIDs?`, `includeUnnamedAreas?`) — Edits `ProjectSettings/NavMeshAreas.asset` in Unity YAML format and synchronizes live `NavMeshAreas` state (Edit mode, writable project).
- `navmesh_query` (`operation`: `sample_position` | `calculate_path` | `raycast` | `find_closest_edge`, `position?`, `sourcePosition?`, `targetPosition?`, `maxDistance?` default `2.0`, `areaMask?` default `-1`, `agentTypeID?`) — Queries the live NavMesh in Edit or Play Mode to verify walkability and paths (`status`, `corners`, `totalLength`).

### ScriptableObject Asset CRUD
- `scriptable_object_create` (`typeName`, `path`, `fields?`, `overwrite?` default `false`) — Instantiates any concrete `ScriptableObject` subclass (including user-compiled project scripts), optionally initializes serialized fields, writes `Assets/.../*.asset` in Unity YAML with `.meta`, and returns asset path, GUID, and fields.
- `scriptable_object_get` (`path?`, `guid?`, `field?`, `includeHidden?` default `false`) — Inspects serialized fields (primitives, enums, vectors, colors, arrays/lists, nested `[Serializable]` structs/classes, object references) of a `ScriptableObject` `.asset`.
- `scriptable_object_set` (`path?`, `guid?`, `fields`, `save?` default `true`, `undoGroupName?`) — Atomically patches serialized fields on a `ScriptableObject` asset with Undo, `EditorUtility.SetDirty`, and `AssetDatabase.SaveAssets`.

### Material & Shader Authoring
- `material_create` (`path`, `shader?` default `"Standard"`, `properties?`, `keywords?`, `renderQueue?`, `enableInstancing?`, `doubleSidedGI?`, `overwrite?` default `false`) — Creates a `.mat` asset under `Assets/` with Unity YAML + `.meta`.
- `material_get` (`path?`, `guid?`, `id?`, `includeHidden?` default `false`) — Inspects a Material's shader, `renderQueue`, `enableInstancing`, `doubleSidedGI`, enabled keywords, and all active shader properties (including texture refs, scale, and offset).
- `material_set` (`path?`, `guid?`, `id?`, `shader?`, `properties?`, `keywords?`, `enableKeywords?`, `disableKeywords?`, `renderQueue?`, `enableInstancing?`, `doubleSidedGI?`, `save?` default `true`, `undoGroupName?`) — Atomically updates Material shader, properties, keywords, and rendering flags with Undo + YAML persistence.
- `shader_list` (`filter?`, `includeHidden?` default `false`, `includeBuiltIn?` default `true`, `includeProject?` default `true`, `limit?` default `500`) — Lists available built-in and project shaders.

### Camera & Light Configuration + Undo / Redo Control
- `light_configure` (`id`, `type?`, `color?`, `intensity?`, `range?`, `spotAngle?`, `shadows?`, `shadowStrength?`, `shadowBias?`, `cullingMask?`, `lightmapBakeType?`, `enabled?`, `undoGroupName?`) — One-call read/write for `Light` components with Undo.
- `camera_configure` (`id`, `clearFlags?`, `backgroundColor?`, `fieldOfView?`, `orthographic?`, `orthographicSize?`, `nearClipPlane?`, `farClipPlane?`, `depth?`, `cullingMask?`, `rect?`, `allowHDR?`, `allowMSAA?`, `enabled?`, `undoGroupName?`) — One-call read/write for `Camera` components with Undo.
- `undo_redo` (`action`: `undo` | `redo`, `steps?` default `1`) — Performs 1..100 undo or redo steps and returns the updated undo stack summary.
- `undo_history_get` (`limit?` default `50`) — Inspects current Undo/Redo group names, stack depths, and active explicit group status.

## Interactive Viewport Controls (Edit Mode)

When running `unbound edit` in a window (without `--headless`), the viewport provides Unity-style Scene View controls in Edit mode without ever interfering with Play-mode game input:

| Control | Action |
| --- | --- |
| **RMB drag** | Free-look yaw/pitch rotation |
| **RMB + `W`/`A`/`S`/`D` / `Q`/`E` (+ `Shift`)** | Fly forward/back/strafe/down/up (hold `Shift` for 3× speed) |
| **Alt + LMB drag** | Orbit around the current pivot (selected object center or focus point) |
| **MMB drag** (or **`Q`** Hand tool + **LMB drag**) | Pan parallel to the view plane, scaled to pivot distance |
| **Scroll wheel** | Dolly zoom toward pivot (or adjust `orthographicSize` in orthographic mode) |
| **`F`** | Frame/focus the selected GameObject's bounds |
| **LMB click** | Raycast pick scene objects (exact mesh triangle hit with AABB broadphase); repeat clicks cycle overlapping hits; **Shift/Cmd/Ctrl + click** toggles multi-select; click empty space clears selection |
| **`Q` / `W` / `E` / `R`** (when RMB not held) | Switch transform tool: **View (Hand)**, **Move**, **Rotate**, **Scale** |
| **`X`** | Toggle **Local / Global** transform gizmo handle orientation |
| **Gizmo drag (LMB)** | Drag constant-screen-size 3D Move arrows/planar squares, Rotate circles, or Scale axes/center cube; records a single grouped Undo step and marks the scene dirty on release |
| **`Cmd/Ctrl+Z`** / **`Cmd/Ctrl+Shift+Z` / `Ctrl+Y`** | Undo / Redo |
| **`Cmd/Ctrl+S`** | Save open scenes and dirty assets |
| **`Cmd/Ctrl+D`** | Duplicate selected GameObject(s) (grouped Undo, selects duplicates) |
| **`Delete`** / **`Backspace`** (or **`Cmd+Backspace`**) | Delete selected GameObject(s) (grouped Undo) |
| **`Cmd/Ctrl+P`** | Toggle **Edit / Play** mode cleanly (works in both Edit and Play/Paused modes without leaking into game input; `Ctrl+Shift+P` remains Pause) |

### Console, Compilation, Tests & Editor Commands
- `console_read` (`levels`, `search`, `regex`, `offset`, `limit`), `console_clear`
- `scripts_compile` (`reload`, `force`) — Returns structured Roslyn diagnostics (`file`, `line`, `column`, `severity`, `code`, `message`) and performs in-process collectible domain reload while preserving open scenes.
- `tests_run` (`mode`: `EditMode` | `PlayMode`, `filter`, `category`, `assemblyNames`) — Runs Unity Test Framework tests and returns structured per-test pass/fail/skip results and logs.
- `menu_list`, `menu_execute`, `editor_invoke`

## MCP Resources

- `unbound://session/status` — Current session status JSON
- `unbound://scene/hierarchy` — Open scene hierarchy JSON
- `unbound://console/logs` — Console log buffer JSON

## Verification

Run the end-to-end suite (and optional Unity 6000.0.71f1 Editor round-trip verification):

```sh
python3 tests/test_edit_mcp.py --unbound target/release/unbound
python3 tests/test_edit_mcp.py --unbound target/release/unbound --unity-roundtrip
```
