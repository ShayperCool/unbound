# embreegpubvh

Measures `UnityEditor.Embree.GpuBvh`, `GpuBvhBuildOptions`, and
`GpuBvhPrimitiveDescriptor` against Unity 6000.0.71f1:

- Struct default values and property round-tripping for `GpuBvhBuildOptions` and `GpuBvhPrimitiveDescriptor`
- `GpuBvh.Build` BVH2 GPU word buffer layout on 1 primitive (unit & non-unit bounds, BLAS & TLAS), 2 primitives (BLAS, TLAS, multi-prim leaf), 4 primitives (`maxLeafSize=1`, TLAS, `leaf2`, `leaf4`, Low/Medium/High quality), 6 primitives (`leaf3`), 8 primitives (`leaf4`, `maxLeafSize=8`), and 3 coincident zero-area primitives (note: Unity 6000.0.71f1 crashes with SIGSEGV on an empty primitive span or zero leaf sizes; Unbound throws `ArgumentException` on empty span and clamps zero leaf sizes to 1 instead of crashing)
