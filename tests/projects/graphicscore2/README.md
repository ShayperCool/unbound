# graphicscore2

Unity 6000.0.71f1 Linux GPU (RTX 4060, OpenGL Core) Editor parity probe for the final `graphics core` static stubs (Q820 Slice 15):

- `UnityEditor.UnwrapParam.SetDefaults` (public fields + internal `recollectVertices`)
- `UnityEditor.Unwrapping.GeneratePerTriangleUV` (default & custom `UnwrapParam`, null/empty/quad/welded cube/multi-submesh/degenerate/non-triangle/non-readable/unreferenced-vertex topologies, equal-sized mirror-symmetric chart packing order)
- `UnityEditor.MeshUtility.SetPerTriangleUV2` (seam splitting vs shared-UV2 preservation, submesh & vertex attribute preservation including HDR colors, UInt16 65535/65536 vertex limit vs UInt32, non-readable, null/length-mismatch error handling)
- `UnityEditor.Unwrapping.GenerateSecondaryUVSet` (default & custom `UnwrapParam`, non-readable)
- `UnityEngine.RenderTexture.ConvertToEquirect` (6-face color-coded cubemap + directional gradient orientation check on `+Z`, `Mono`/`Left`/`Right` eye placement including odd height, `RenderTexture.active` result, lazy source/dest creation, null/dimension error checks)
