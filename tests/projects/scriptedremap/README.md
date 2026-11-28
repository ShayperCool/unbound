# Scripted importer remap queries

The Unity 6000.0.71f1 Edit Mode probe calls the virtual method through a
`ScriptedImporter` reference and checks the default result, override dispatch,
an explicit base call, exception propagation, and logging. The default is
queried on an unattached importer and on a worker thread. The SpeedTree 9
override is queried with a material type, mesh type, and null.

Unity's published C# implementations agree between 6000.0.71f1 and 6000.3.0f1.
The separate `AssetImporter` binding is outside the scope of this probe.

- [ScriptedImporter API](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetImporters.ScriptedImporter.SupportsRemappedAssetType.html)
- [Scripted importer manual](https://docs.unity3d.com/6000.0/Documentation/Manual/ScriptedImporters.html)

The runner uses private project copies. Two independent Editor captures must
agree before publishing. The gate compares every value and log exactly.

```sh
export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
python3 tests/projects/scriptedremap/run.py record --label a
python3 tests/projects/scriptedremap/run.py record --label b
python3 tests/projects/scriptedremap/run.py publish a b
python3 tests/projects/scriptedremap/run.py gate
```
