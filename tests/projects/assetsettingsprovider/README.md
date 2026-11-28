# Asset-backed settings providers

Unity 6000.0.71f1 Play mode in Linux batch mode. Two independent Editor captures
agree on 38 values. The recorder covers project scope, normalized paths, cloned
keywords, lazy creation, disposal and replacement of existing editors, and
handler order. The deactivation controls distinguish the destroyed editor from the
cleared property. Separate calls record construction with a null getter and
activation that invokes it. The asset-path factory includes subassets. The resource factory
resolves the main resource. Both lookups are created before the asset exists.
The probe also uses `SettingsService.Exists` to exercise a registered provider.

The scope is programmatic creation, activation and deactivation.
Settings-window drawing uses the existing unsupported diagnostics.

The scene and Play mode launcher come from `imguiskin`. Project settings
come from `analyticssession`. Capture and gate use private project copies.
Values compare exactly.

```sh
export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
python3 tests/projects/assetsettingsprovider/run.py record --label a
python3 tests/projects/assetsettingsprovider/run.py record --label b
python3 tests/projects/assetsettingsprovider/run.py publish a b
python3 tests/projects/assetsettingsprovider/run.py gate
```
