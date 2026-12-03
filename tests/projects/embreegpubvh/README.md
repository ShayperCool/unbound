# embreegpubvh

Measures `UnityEditor.Embree.GpuBvh`, `GpuBvhBuildOptions`, and
`GpuBvhPrimitiveDescriptor` against Unity 6000.0.71f1:

- Struct default values and property round-tripping for `GpuBvhBuildOptions` and `GpuBvhPrimitiveDescriptor`
- `GpuBvh.Build` BVH2 GPU word buffer layout on 1 primitive (unit & non-unit bounds, BLAS & TLAS), 2 primitives (BLAS, TLAS, multi-prim leaf), 4 primitives (`maxLeafSize=1`, TLAS, `leaf2`, `leaf4`, Low/Medium/High quality), 6 primitives (`leaf3`), and 8 primitives (`leaf4`)
