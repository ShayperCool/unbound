# prefabdupcomp

Measures how Unity 6000.0 resolves duplicate `[DisallowMultipleComponent]` scripts (direct and
inherited) and unique native components (`Camera`) when added to a `PrefabInstance` via
`m_AddedComponents` (at `insertIndex: -1` and `0`, once or twice, with and without
`m_RemovedComponents`, on root and child objects) as well as serialized directly on a plain
scene `GameObject`.
