# Canvas renderOrder and GraphicRaycaster inter-canvas ordering probe

Measures Unity 6000.0.71f1 behavior for `Canvas.renderOrder`, `EventSystem.RaycastAll`
ordering across multiple `GraphicRaycaster` canvases, and Screen Space - Overlay draw
order across equal/different sorting orders, sorting layers, nested/overriding canvases,
overriding canvases under disabled canvases, Screen Space - Camera / World Space /
inactive / Display 2 canvases, transform z / sibling reordering, and enable/disable cycles.
