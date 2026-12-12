# Editor window queue

The baseline is Unity 6000.0.71f1 on Linux, in a new project with an empty package manifest.
Two fresh batch sessions with `-disableUnityAnalytics` exited cleanly and returned
identical lists of 42 entries from `Unsupported.GetSubmenus("Window")`. Next Window and
Previous Window are commands. The other 40 entries are grouped below. Availability also
depends on modules, packages, the host and the open asset. This is a work list, not a
claim of parity. Keep the IDs when adding evidence or splitting a row.

* **Partial** means a reachable native UI with at least one implemented action.
* **Open** means missing or awaiting verification. A tab alone does not qualify.
* **Extension** means first run the actual package with the generic editor host. Record
  the missing API or drawing operation before considering a dedicated implementation.

| ID | Window menu in the baseline | State and next acceptance check |
|---|---|---|
| EW01 | General / Hierarchy, Scene, Inspector, Project | Partial. Keep workspace capture, docking, picker, overrides, prefab isolation and multi-selection checks. |
| EW02 | General / Game, Console | Partial. Check pause/step, stats, filters, stack navigation and Play → Edit. |
| EW03 | General / Device Simulator | Open. Screen profiles, rotation, DPI, safe area, input conversion and device APIs. |
| EW04 | General / Progress | Partial. Shows compiler status and the current or latest mobile build with elapsed time, log tail and output. General task history and cancellation remain open. |
| EW05 | General / Services, Asset Store, My Assets | Open. Account and service integration required. |
| EW06 | Animation / Animator, Animator Parameter | Partial. Docked parameters and graph share the controller. Layer editing, state drag and typed defaults are wired. Verify nested state machines, blend trees, multiple conditions, transition timing and live playback. |
| EW07 | Animation / Animation | Partial. Check clip binding, curve and dope sheet keys, preview and recording. |
| EW08 | Audio / Audio Mixer, Audio Random Container | Mixer tab pending routing verification. Container open. Test playback, groups, effects and persistence. |
| EW09 | Rendering / Lighting, Light Explorer, Occlusion Culling | Partial first two. Verify light edits and baking. Occlusion bake and visualization open. |
| EW10 | Analysis / Profiler, Profiler (Standalone Process), Frame Debugger | Partial integrated panels. Verify captured events, timings, frame selection and remote targets. Standalone open. |
| EW11 | Analysis / IMGUI Debugger, Import Activity, Performance Markers, Physics Debugger | Open. Require event, import, timing and collider data respectively. |
| EW12 | Accessibility / Hierarchy Viewer | Open. Inspect live accessibility nodes and focus. |
| EW13 | Asset Management / Version Control | Open. Provider status, pending changes, conflicts and checkout. |
| EW14 | Package Manager | Partial. Verify package source, dependencies, version changes and failure recovery. |
| EW15 | Search / New Window, Asset Database, Scene, Find Files, Asset Store, Index Manager | Partial. Window entries scope local queries to scene, assets or indexed files. Saved queries, complete filesystem search, Index Manager and remote sources remain open. |
| EW16 | Text / Font Asset Creator, Sprite Importer | Open. Check generated assets against the selected release. |
| EW17 | UI Toolkit / Debugger, Samples, UI Builder | Open. Inspect live tree, matching styles and events. Verify UXML and USS round trips. |

## Entry points outside Window

| ID | Entry | State and next acceptance check |
|---|---|---|
| EW18 | File / Build Profiles, Build And Run | Partial. Edit the global scene list and five target groups. Launch Android APK/AAB and macOS-hosted iOS builds through the CLI. Build options are session-only. Verify packaged artifacts on configured hosts. Named profile assets, per-profile scene overrides, active-target switching, device install and launch require separate checks. |
| EW19 | Edit / Project Settings | Partial Tags and Layers, Physics, Physics 2D, Quality, Graphics, Player, Time, Audio, Editor and Script Execution Order. Also covers existing Input axes, Memory, Navigation areas, VFX and part of Version Control. Runtime behaviour order supports path search and numeric edits. Drag reordering remains open. Add remaining fields, Package Manager, Preset Manager, Scene Templates, Services, Text, XR and installed providers where available. |
| EW20 | Edit / Preferences, Shortcuts | Theme only. Add editor, external tool and navigation preferences. Verify shortcut conflicts, profiles, saving and restoring. |
| EW21 | File / New Scene, Save As Scene Template, Assets / Import Package, Export Package | Open dialogs and previews. Check cancellation and project writes. |
| EW22 | Inspector and asset-specific windows | Partial object picker and component menu. Verify importer tabs, preview, material, texture, model, avatar, curve, gradient, color, preset and layer pickers. |
| EW23 | Layout, overlays and global navigation | Partial dock, float, maximize, presets and persistence. Next and Previous Window cycle docked and floating tabs. Check workspace switching and grid/snap presets. |
| EW24 | Custom editors | Partial CustomEditor, PropertyDrawer, EditorWindow and UI Toolkit command streams. Inspector, streams and settings share field geometry, input styles and picker. Test disabled groups, Undo, repaint, style and arbitrary drawing. |
| EW25 | Optional packages | Extension. Test Timeline, Cinemachine, Sprite Editor, Tile Palette, 2D Animation, Shader Graph, VFX Graph, Render Pipeline tools, Navigation, Input Actions, Test Runner, Addressables, Localization, Visual Scripting and Package Manager extensions with installed package versions. |

For each row check the actual command path, empty and failed loads, narrow docks and HiDPI.
For writes, use an isolated project, compare persisted values after reopening and verify
Undo where supported. Use the shared authoring commands for changes and cached native
data for drawing. Never report a platform active solely because its options are selected.

Unity 6 references include the [window reference](https://docs.unity.com/en-us/engine/6000.0/manual/unity-editor/editor-windows-views-reference),
[Build Profiles](https://docs.unity3d.com/6000.0/Documentation/Manual/build-profiles-reference.html)
and [Player settings](https://docs.unity3d.com/6000.0/Documentation/Manual/class-PlayerSettings.html).

## Integration checks

Run the editor UI crate tests through the build wrapper. The visual tests exercise the
native renderer and command queue. Set `UNBOUND_UI_CAPTURE` to a PNG path in the run cache
to save the workspace and sibling captures for both mobile targets, Player, Progress,
Animator and Animator Parameter. These are fixtures, not evidence of successful packaging.

A separate two-scene Unity 6000.0.71f1 project was reopened in Unbound after changing scene
order and inclusion, all five define groups, Android version code, iOS deployment version,
Audio volume, rational timestep, editor reload flags and a memory allocator size. A controller
round trip checked a state move, a Float default and a transition between two new states on
the second layer. A separate script order check changed a runtime behaviour from -45 to -176 and read it
back after restarting. The [Unity 6 manual](https://docs.unity3d.com/6000.0/Documentation/Manual/class-MonoManager.html)
describes integer editing and relative order. The shared command reads and writes via
[GetExecutionOrder](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MonoImporter.GetExecutionOrder.html)
and [SetExecutionOrder](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MonoImporter.SetExecutionOrder.html).
The Edit MCP test also checks rejection of editor-only scripts and out-of-range input.

Two independent copies opened in Unity 6000.0.71f1 with `-disableUnityAnalytics` gave
identical readbacks and clean exits. Earlier runs with analytics enabled returned the same
data and crashed at shutdown. Readback covered script order (-176), both enabled scenes
in order, a Float parameter (2.75), two controller layers, Audio volume (0.375), Android
version code (33), iOS deployment version (16.0), all five define groups and editor reload
options. Mobile packaging remains unverified.
