# graphicscore2

Unity 6000.0.71f1 Linux GPU (RTX 4060, OpenGL Core) Editor parity probe for the final `graphics core` static stubs (Q820 Slice 15):

- `UnityEditor.UnwrapParam.SetDefaults` (public fields + internal `recollectVertices`)
- `UnityEditor.Unwrapping.GeneratePerTriangleUV` (default & custom `UnwrapParam`, null/empty/single-tri/quad/welded cube/split-normal cube/multi-submesh/degenerate/non-triangle topologies)
- `UnityEditor.MeshUtility.SetPerTriangleUV2` (seam splitting vs shared-UV2 preservation, submesh & vertex attribute preservation, null/length-mismatch error handling)
- `UnityEditor.Unwrapping.GenerateSecondaryUVSet` (default & custom `UnwrapParam`)
- `UnityEngine.RenderTexture.ConvertToEquirect` (6-face color-coded cubemap + directional gradient orientation check on `+Z`, `Mono`/`Left`/`Right` eye placement, `RenderTexture.active` preservation, null/dimension error checks)
