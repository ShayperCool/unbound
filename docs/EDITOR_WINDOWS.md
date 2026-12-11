# Editor window queue

The baseline is Unity 6000.0.71f1 on Linux, in a new project with an empty package manifest.
Two calls to `Unsupported.GetSubmenus("Window")` in separate batch sessions gave the same
42 entries before shutdown (both processes crashed during shutdown). Next Window and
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
| EW04 | General / Progress | Open. Show real tasks, errors, output and completion. |
| EW05 | General / Services, Asset Store, My Assets | Open. Account and service integration required. |
| EW06 | Animation / Animator, Animator Parameter | Partial graph, separate parameter view open. Check controller switching, layers, graph edges, parameter types, edit, save and reopen. |
| EW07 | Animation / Animation | Partial. Check clip binding, curve and dope sheet keys, preview and recording. |
| EW08 | Audio / Audio Mixer, Audio Random Container | Mixer tab pending routing verification. Container open. Test playback, groups, effects and persistence. |
| EW09 | Rendering / Lighting, Light Explorer, Occlusion Culling | Partial first two. Verify light edits and baking. Occlusion bake and visualization open. |
| EW10 | Analysis / Profiler, Profiler (Standalone Process), Frame Debugger | Partial integrated panels. Verify captured events, timings, frame selection and remote targets. Standalone open. |
| EW11 | Analysis / IMGUI Debugger, Import Activity, Performance Markers, Physics Debugger | Open. Require event, import, timing and collider data respectively. |
| EW12 | Accessibility / Hierarchy Viewer | Open. Inspect live accessibility nodes and focus. |
| EW13 | Asset Management / Version Control | Open. Provider status, pending changes, conflicts and checkout. |
| EW14 | Package Manager | Partial. Verify package source, dependencies, version changes and failure recovery. |
| EW15 | Search / New Window, Asset Database, Scene, Find Files, Asset Store, Index Manager | Partial local search. Verify provider scoping, saved queries, file search, indexing and remote sources. |
| EW16 | Text / Font Asset Creator, Sprite Importer | Open. Check generated assets against the selected release. |
| EW17 | UI Toolkit / Debugger, Samples, UI Builder | Open. Inspect live tree, matching styles and events. Verify UXML and USS round trips. |

## Entry points outside Window

| ID | Entry | State and next acceptance check |
|---|---|---|
| EW18 | File / Build Profiles, Build And Run | Partial scene list. Implement platform options, real builds and diagnostics. Named profile assets, per-profile scene overrides, active-target switching, device install and launch require separate checks. |
| EW19 | Edit / Project Settings | Partial Tags and Layers, Physics, Physics 2D, Quality, Graphics, Player, Time, Audio, Editor and Script Execution Order. Verify actual values after reload. Cover Input Manager, Memory, Package Manager, Preset Manager, Scene Templates, Services, Text, VFX, Version Control, XR and installed providers where available. |
| EW20 | Edit / Preferences, Shortcuts | Theme only. Add editor, external tool and navigation preferences. Verify shortcut conflicts, profiles, saving and restoring. |
| EW21 | File / New Scene, Save As Scene Template, Assets / Import Package, Export Package | Open dialogs and previews. Check cancellation and project writes. |
| EW22 | Inspector and asset-specific windows | Partial object picker and component menu. Verify importer tabs, preview, material, texture, model, avatar, curve, gradient, color, preset and layer pickers. |
| EW23 | Layout, overlays and global navigation | Partial dock, float, maximize, presets and persistence. Check next/previous, saved workspaces and grid/snap presets. |
| EW24 | Custom editors | Partial CustomEditor, PropertyDrawer, EditorWindow and UI Toolkit command streams. Share controls and focus behavior. Test disabled groups, Undo, repaint, style and arbitrary drawing. |
| EW25 | Optional packages | Extension. Test Timeline, Cinemachine, Sprite Editor, Tile Palette, 2D Animation, Shader Graph, VFX Graph, Render Pipeline tools, Navigation, Input Actions, Test Runner, Addressables, Localization, Visual Scripting and Package Manager extensions with installed package versions. |

For each row check the actual command path, empty and failed loads, narrow docks and HiDPI.
For writes, use an isolated project, compare persisted values after reopening and verify
Undo where supported. Use the shared authoring commands for changes and cached native
data for drawing. Never report a platform active solely because its options are selected.

Unity 6 references include the [window reference](https://docs.unity.com/en-us/engine/6000.0/manual/unity-editor/editor-windows-views-reference),
[Build Profiles](https://docs.unity3d.com/6000.0/Documentation/Manual/build-profiles-reference.html)
and [Player settings](https://docs.unity3d.com/6000.0/Documentation/Manual/class-PlayerSettings.html).
