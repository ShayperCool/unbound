# Built-in, hidden, editor-only, and project shaders in `Shader.Find`

`Assets/Scripts/ShaderFindProbe.cs` calls `Shader.Find` in Play mode on a representative set of
built-in public shaders, built-in `Hidden/` shaders, Editor-only shaders (`Hidden/Preview*`,
`Hidden/Editor Gizmo*`, `Hidden/OpaqueSelection`, ...), non-existent names (including
`Hidden/DoesNotExist` and `""`), non-shader built-in assets (`Cube`, `Default-Material`,
`GameSkin`, ...), and a project-authored `Hidden/` shader (`Assets/Shaders/CustomHidden.shader`),
recording whether each resolves and its `shader.name` into `SHADER_FIND_OUT/values.jsonl`.

Measured in the Unity 6000.0.71f1 Editor (batch mode, two identical captures).

    python3 tests/projects/shaderfind/run.py record --label A   # Editor capture
    python3 tests/projects/shaderfind/run.py publish A B       # two identical captures
    python3 tests/projects/shaderfind/run.py gate              # engine vs Reference/
