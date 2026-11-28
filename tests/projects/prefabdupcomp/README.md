# prefabdupcomp

Measures how Unity 6000.0 resolves duplicate `[DisallowMultipleComponent]` scripts (direct,
inherited, and stacked) and unique native components (`Camera`) when added to a `PrefabInstance`
via `m_AddedComponents` (at `insertIndex: -1`, `0`, and mid-list `3`, once or twice, with and
without `m_RemovedComponents`, on root and child objects, in nested Prefab Variants including
outer `m_RemovedComponents` removing a variant's replacing component, and standalone Prefab
Variant asset loads), scene reload log capture, as well as serialized duplicates directly on a
plain scene `GameObject`.
