# Render counters

`Assets/Scripts/RenderStatsProbe.cs` reads the render and frame-timing counters a script can record
through `ProfilerRecorder` ("Draw Calls Count", "Batches Count", "SetPass Calls Count",
"Triangles Count", "Vertices Count", "GPU Frame Time", category Render) and their
`ProfilerRecorderHandle` metadata (`Category`, `DataType`, `UnitType`, `Flags`) for frames in which
a disabled camera is rendered by hand into a 64x64 render texture: nothing in view; three cubes of
one unlit material; two unlit spheres of another material beside them; the camera rendered twice; a
skybox clear; the shapes lit by a directional light (Standard); a point light whose range reaches
four of them; a frame that renders nothing; one sphere of a shader with two untagged passes; meshes
with Lines, Points and Quads topologies; a sparse 100-vertex mesh with one triangle (testing the
`min(vertexCount * instances, triangles * 3)` clamp); five instanced cubes via
`CommandBuffer.DrawMeshInstanced`; a direct procedural draw (`CommandBuffer.DrawProcedural`, 9
vertices x 4 instances); an indirect procedural draw (`CommandBuffer.DrawProceduralIndirect`, 0
triangles/vertices added); and `"GPU Frame Time"` after several frames (checking a device-aware
invariant: positive on Metal, 0 on OpenGL Core). A frame's values are read in
the next frame (`LastValue`), and written into values.jsonl in `$RENDER_STATS_OUT`
(tests/value_probe.py).

Measured in the Unity 6000.0.71f1 Editor (built-in render pipeline, two identical Linux GPU
captures, NVIDIA driver). The Editor counts its own work: a render with nothing in view is one
draw (two triangles, a full-screen quad; what it draws was not measured), the three cubes are batched into one
draw (the point light ends that batching), each object within the point light's range gets a
forward-add draw, a two-pass shader draws twice, SetPass calls count material and pass changes,
each direct draw adds its primitive count to `Triangles Count` and `min(vertexCount * instances,
triangles * 3)` to `Vertices Count` (while GPU-driven indirect draws add none), and `"GPU Frame
Time"` is a `Double` `TimeNanoseconds` counter in category `Render` reporting 0 on Linux OpenGLCore
(and matured hardware GPU time from `FrameTimingManager` on macOS Metal).

Unbound counts the draw commands its renderer writes: each is one draw call and one batch per pass
it draws, a SetPass call when its material or pass differs from the draw before it, and its
triangles and vertices per pass using the same topology and clamp rule (0 for indirect draws). A
render with nothing in view is one draw in Unbound too (the copy of the camera's intermediate target
into the render texture; a clear is no draw). Unbound's choices, unmeasured: a run of one instancing
call's instances with the same material, pass and light counts once for draws/batches (while every
instance adds its triangles and vertices), and UI (Canvas, IMGUI, UI Toolkit) counts its own draw
commands. `residuals.json` lists where the work differs (the Editor's batching of small meshes, and
Unbound's skybox mesh sharing vertices across its 1680 triangles). Not covered: static batching,
automatic GPU instancing of renderers sharing a mesh and material (both lower the Editor's counts),
and URP's SRP Batcher. The Scripting API documents the counters' names
([ProfilerRecorder](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Unity.Profiling.ProfilerRecorder.html),
Manual "Rendering Profiler module"), not how a given scene is counted.

    export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
    python3 tests/projects/renderstats/run.py record --label A
    python3 tests/projects/renderstats/run.py record --label B
    python3 tests/projects/renderstats/run.py publish A B
    python3 tests/projects/renderstats/run.py gate
