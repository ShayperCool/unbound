# GPU `GraphicsFence` Parity Probe

Measures and verifies Unity 6000.0.71f1 `GraphicsFence` behavior across `Graphics`, `CommandBuffer`,
`SystemInfo`, and GPU command-stream synchronization:

- `SystemInfo.supportsGraphicsFence` (`True`) and `SystemInfo.supportsAsyncCompute` (`False`) on OpenGL Core, Vulkan, and Metal.
- Default/uncreated `GraphicsFence` validation on `passed`, `Graphics.WaitOnAsyncGraphicsFence`, and
  `CommandBuffer.WaitOnAsyncGraphicsFence`.
- `SynchronisationStage` / `SynchronisationStageFlags` acceptance (including `0` and out-of-range
  values), `GraphicsFenceType.CPUSynchronisation` vs `AsyncQueueSynchronisation` wait errors
  (distinct messages on `Graphics` vs `CommandBuffer`), and `NotSupportedException` when querying
  `passed` on an `AsyncQueueSynchronisation` fence without async compute.
- Disposed `CommandBuffer` validation (`NullReferenceException`), `CommandBuffer.sizeInBytes`
  accounting (24 bytes per create/wait; 0 bytes when waiting on an already-completed async fence),
  and deprecated `GPUFence` no-op compatibility (`passed == true`, 0 bytes recorded).
- `Graphics.ExecuteCommandBufferAsync` validation (`ArgumentNullException` on null, `LogError` when
  `CommandBufferExecutionFlags.AsyncCompute` is missing, execution when set).
- CPU fence completion timing across frames:
  - OpenGL Core (Linux): `False` on execution frame and frame +1, `True` from frame +2; re-executing
    a `CommandBuffer` resets its CPU fence's frame timestamp so it becomes `False` again for 2 frames.
  - Vulkan (Linux): 0-frame delay driven by GPU submission/synchronization (`False` while buffered
    in the same frame before a GPU sync point such as `AsyncGPUReadback.WaitForCompletion()` or
    `ComputeBuffer.GetData()`, `True` once synced on the same frame or on subsequent frames);
    re-executing a `CommandBuffer` keeps an already-passed fence `True`.
  - Metal (macOS arm64): `False` during execution frame even after readback and `GL.Flush()`,
    `True` from frame +1; re-executing keeps an already-passed fence `True`.
  - Covers struct-copy state sharing, unexecuted and `Clear()`ed buffers remaining `False`,
    deferred execution on frame +1, re-executed command buffers, camera-attached `CommandBuffer`s,
    and 600-fence batches.
- Real GPU ordering controls: compute (`WritePattern`) -> async fence -> fragment (`FenceSampleBuf`)
  -> async fence -> compute (`ReadAndTransform`) -> CPU fence + readback across two distinct seeds.
- Circular dependency detection (`InvalidOperationException`) and end-of-frame hang diagnostics
  (`Debug.LogError`) when waiting on unexecuted or cleared async fences.

## Running

```bash
# Record two independent Editor captures and publish the canonical reference:
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/graphicsfences/run.py native --label gl-ref --device opengl
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/graphicsfences/run.py publish gl-ref-1 gl-ref-2 --device opengl
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/graphicsfences/run.py native --label vk-ref --device vulkan
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/graphicsfences/run.py publish vk-ref-1 vk-ref-2 --device vulkan

# Verify Unbound against the canonical references:
python3 tests/projects/graphicsfences/run.py check
python3 tests/projects/graphicsfences/run.py check --device vulkan
```

Canonical Unity 6000.0.71f1 references are published for Linux OpenGL Core (`Reference/unity-6000.0.71f1.jsonl`),
Linux Vulkan (`Reference/unity-6000.0.71f1/vulkan.jsonl`), and macOS arm64 Metal (`Reference/unity-6000.0.71f1/metal.jsonl`).
