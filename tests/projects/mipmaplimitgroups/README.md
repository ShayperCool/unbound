# Texture mipmap limit groups probe

Measures `TextureMipmapLimitGroups`, `QualitySettings.GetTextureMipmapLimitSettings`,
`QualitySettings.SetTextureMipmapLimitSettings`, `MipmapLimitDescriptor` constructors on
`Texture2D` and `Texture2DArray`, and per-group GPU mip sampling against Unity 6000.0.71f1
(agreeing batch Linux GPU Editor captures in `Reference/unity-6000.0.71f1/` and macOS arm64 Metal
Editor captures in `Reference/unity-6000.0.71f1/metal/`, identical 77/77 values). Exact match
(tolerance `0`).

Uses `ProjectSettings/QualitySettings.asset` with serialized groups `UI` and `Env` across two
quality levels (`High` global=1, `Low` global=2), plus runtime `CreateGroup`, `RemoveGroup`,
`OffsetGlobalLimit` (positive and negative clamp-to-0), `OverrideGlobalLimit`, frozen
unreadable textures (`Apply(false, true)`), unknown group fallback, `Texture2DArray`, an imported
PNG (`Assets/Resources/pngUI.png` with `.meta` `mipmapLimitGroupName: UI`), and a serialized
Texture2D asset (`Assets/Resources/assetEnv.asset` with `m_MipmapLimitGroupName: Env`).

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/mipmaplimitgroups/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/mipmaplimitgroups/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/mipmaplimitgroups/run.py publish native-a native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/mipmaplimitgroups/run.py gate
```
