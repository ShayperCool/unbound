# embreegpubvh

Measures `UnityEditor.Embree.GpuBvh`, `GpuBvhBuildOptions`, and
`GpuBvhPrimitiveDescriptor` against Unity 6000.0.71f1:

- Struct default values and property round-tripping for `GpuBvhBuildOptions` and `GpuBvhPrimitiveDescriptor`
- `GpuBvh.Build` BVH2 GPU word buffer layout on 1 primitive (unit & non-unit bounds, BLAS & TLAS), 2 primitives (BLAS, TLAS, multi-prim leaf, reversed/id-swapped/y-mixed single-leaf headers on Medium & Low), 4 primitives (`maxLeafSize=1`, TLAS `max1`/`leaf2`/`largePrimId`, `leaf2`, `leaf4`, Low/Medium/High quality, Low `minLeafSize=2`, reversed `primID` BLAS/TLAS/Low controls), 3 & 5 asymmetric primitives, overlapping 2-prim SAH threshold (`1.4` vs `1.6`), collinear zero-area points (scrambled `max1`/`max4` and asymmetric 3/4-point X & Y controls), clustered 20-prim X, 24 overlapping diagonal + small boxes (`Low` Morton vs `Medium`/`High` SAH), 32 non-uniform 3D boxes (`Low` Morton vs `Medium`/`High` SAH, `max1` & `max4`), 6 primitives (`leaf3` ascending & mixed `primID`), 8 primitives (`leaf4`, `maxLeafSize=8`), and 3 coincident zero-area primitives (ascending & reversed `primID`) (note: Unity 6000.0.71f1 crashes with SIGSEGV on an empty primitive span or zero leaf sizes; Unbound throws `ArgumentException` on empty span and clamps zero leaf sizes to 1; `allowPrimitiveSplits = true` and oversize leaves `> 4` emit `Stubs.Ignored`)
