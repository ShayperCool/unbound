# Editor tag addition

The `edit` and `play` profiles record tag addition in Unity 6000.0.71f1. The probe checks immediate tag assignment and lookup, a held `SerializedObject` before and after updating, and the settings dirty count after each call. It compares the settings file bytes before writing, after `SaveAssetIfDirty`, and after `SaveAssets`. The Edit reference includes ASCII, quoted, and escaped tag names around the line wrap boundary. Worker-thread calls record the exception, then read tag membership and the dirty count.

The `cycle` profile adds a tag in Edit mode and adds a second tag during Play mode. It edits a layer and a sorting layer through `SerializedObject`, writes the sorting layer ID through the per-target setter, and exercises rendering-layer addition, rename, and removal. On return to Edit mode, the pending Edit tag and its dirty count survive. The Play-mode edits disappear from the live settings and the next saved file.

The `reopen` profile saves a mix of literal and multiline tag names and opens the same private project in a fresh process. It checks the live tags, serialized tags, and exact `TagManager.asset` bytes at both checkpoints. Each profile uses the same exact comparison on Linux and macOS.

Embedded NUL and malformed UTF-16 tag names retain an unsupported diagnostic. Other release families use the corresponding compatibility fallback.

Unity 6.0 defines project tags, describes how rendering layers are edited, and documents when the Editor raises the mode change event. The exact save timing, dirty counts, and Play-mode restore behavior are observations from the probe. [Tags manual](https://docs.unity3d.com/6000.0/Documentation/Manual/Tags.html) · [Rendering layers](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.RenderPipelineEditorUtility.html) · [EditorApplication.playModeStateChanged](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/EditorApplication-playModeStateChanged.html) · [AssetDatabase.SaveAssets](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetDatabase.SaveAssets.html)
