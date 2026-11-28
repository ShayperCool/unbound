# onguiimmediate

Measures built-in render pipeline `OnGUI` immediate draws (`GL.Begin`/`GL.End`,
`Graphics.DrawTexture`, `Graphics.DrawMeshNow`) interleaved with `GUI.DrawTexture`
against Unity 6000.0.71f1:

- No camera: undrawn pixel RGBA, cross-frame clear/persistence, call-order interleaving
  across `GUI.DrawTexture`, `Graphics.DrawTexture`, `GL.QUADS`, and `Graphics.DrawMeshNow`,
  and `GUI.depth` ordering across two behaviours.
- Full-screen camera + `ScreenSpaceOverlay` `Canvas` + `UIDocument`: z-order of `OnGUI`
  immediate draws relative to overlay canvases and UI Toolkit panels, plus camera clear alpha.
- Sub-rect camera (`0.25, 0.25, 0.5, 0.5`): `OnGUI` immediate draws outside and inside the
  camera rect use the full screen viewport.
- Offscreen-only camera (`targetTexture != null`): `OnGUI` immediate draws render to the
  screen, not the offscreen `RenderTexture`.

Tolerance: `1` (8-bit channel rounding).
