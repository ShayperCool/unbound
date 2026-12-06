# GPU `GraphicsFence` Parity Probe

Measures and verifies Unity 6000.0.71f1 `GraphicsFence` behavior across `Graphics`, `CommandBuffer`,
`SystemInfo`, and GPU command-stream synchronization:

- `SystemInfo.supportsGraphicsFence` (`True`) and `SystemInfo.supportsAsyncCompute` (`False`) on Metal.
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
- CPU fence completion timing across frames (`False` during execution frame even after readback and
  `GL.Flush()`, `True` from frame +1 on macOS Metal), struct-copy state sharing, unexecuted and
  `Clear()`ed buffers remaining `False`, deferred execution on frame +1 completing on frame +2,
  re-executed command buffers, camera-attached `CommandBuffer`s, and 600-fence batches.
- Real GPU ordering controls: compute (`WritePattern`) -> async fence -> fragment (`FenceSampleBuf`)
  -> async fence -> compute (`ReadAndTransform`) -> CPU fence + readback across two distinct seeds.
- Circular dependency detection (`InvalidOperationException`) and end-of-frame hang diagnostics
  (`Debug.LogError`) when waiting on unexecuted or cleared async fences.

## Running

```bash
# Record two independent macOS Metal Editor captures and publish the canonical reference:
python3 tests/projects/graphicsfences/run.py native --label metal-ref --device metal
python3 tests/projects/graphicsfences/run.py publish metal-ref-1 metal-ref-2 --device metal

# Verify Unbound against the canonical reference:
python3 tests/projects/graphicsfences/run.py check
```

Linux OpenGL Core and Vulkan references are not yet captured; `run.py check` gates the macOS Metal
reference on macOS arm64 and exits cleanly (`0/0 records match`) on Linux until Linux references are
published.
