# Editor UI API without editor windows

Unbound plays as the interactive Editor (`Application.isBatchMode` is false). `EditorUIProbe`
(an editor script, run when Play mode starts) calls the Editor UI API the packages use most — the
IMGUI editor state (indent, change checks, disabled and mixed-value scopes), metrics and content
(EditorGUIUtility), EditorStyles, the editor field functions outside OnGUI, property heights (with
property and decorator drawers, attributes, arrays as reorderable lists), editors (CreateEditor,
custom and built-in inspectors), generic menus and dialogs, tree views and multi-column headers,
drag and drop, handles and scene views, curve bindings and AnimationUtility — and records each
call's result, exception and logs.

Measured (see `managed/UnityEngine/Editor/EditorGUIState.cs`, `Editors.cs`, `TreeView/`,
`AnimationUtility.cs`): the state and the measurements work anywhere; drawing outside OnGUI throws
(a NullReferenceException; IMGUI's own controls an ArgumentException), and so do EditorStyles in Play
mode in the batch-mode Editor (not in the windowed one Unbound models); dialogs are cancelled; a TreeView's rows, expansion, search and selection live in its state;
editors get their targets before OnEnable; a non-legacy clip keeps a Transform's vector curves
whole. `Editor/Data/editor-icons-6000.0.txt` is the Editor's icon names (the textures of
`Editor/Data/Resources/unity editor resources`, listed by `tools/builtin-resources/names.py`).

The reference was recorded in the batch-mode Editor, a context Unbound does not model. Rows
re-recorded in the windowed Editor (two identical captures, the `EditorUtility.DisplayDialog*`
calls left out with `EDITORUI_PROBE_SKIP`, since the windowed Editor waits for a click on a dialog;
every other row of those captures was compared with the batch reference, and these are all that
differ): `TreeView.metrics` and the `EditorStyles.*` rows (the interactive Editor's styles exist
before any GUI has run: foldout width 11, no log, the Editor skin's styles), `EditorGUI.PrefixLabel`
(a label for the next control waits for it, also outside OnGUI), `EditorGUI.GetPropertyHeight.area`,
`.noChildren.area` (a text area's height reads the context width, which needs a GUI pass:
ArgumentException), `.afterHeader`, `.noChildren.afterHeader` (the header's style answers), and
the logs of `Handles.PositionHandle` and `Handles.Button` (each control id they take logs the
pending prefix label's NullReferenceException). The dialog rows stay batch-mode answers
(unmeasured in the windowed Editor).

    EDITORUI_PROBE_OUT=<dir> EDITORUI_PROBE_SKIP=EditorUtility.DisplayDialog,EditorUtility.DisplayDialog.cancel,EditorUtility.DisplayDialogComplex \
        python3 tests/private_display.py --gpu -- ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity \
        -projectPath <private copy of tests/projects/editorui> -executeMethod ProbeRunner.Record -logFile <log>

Make the probe scene (once; it is committed):

    ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -batchmode -quit -nographics -projectPath tests/projects/editorui \
        -executeMethod ProbeRunner.Create -logFile ~/.cache/editorui-create.log

Record Unity's reference on Linux (the Editor needs a display; a private one, whose clipboard is
empty as `EditorGUIUtility.systemCopyBuffer` records it, with the GPU through VirtualGL):

    EDITORUI_PROBE_OUT=$PWD/tests/projects/editorui/Reference python3 tests/private_display.py --gpu -- \
        ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -batchmode -projectPath tests/projects/editorui \
        -executeMethod ProbeRunner.Record -logFile ~/.cache/editorui.log

Run Unbound and compare (on Linux on a private display too, so that nothing on the desktop's
clipboard reaches `systemCopyBuffer`; the suite's recipe does the same; on macOS, run `unbound`
directly with an empty pasteboard):

    EDITORUI_PROBE_OUT=/tmp/editorui python3 tests/private_display.py -- \
        unbound run -p tests/projects/editorui --headless 300000 --fixed-fps 60
    python3 tests/projects/editorui/compare.py tests/projects/editorui/Reference /tmp/editorui

`ClipLength.*` (the last calls, recorded with the macOS Editor, two identical captures; the other
rows are the Linux reference's, unchanged) records a clip's length, stop time and bindings while
AnimationClip.SetCurve and AnimationUtility.SetEditorCurve set, shorten and remove Transform vector
and other curves on legacy and non-legacy clips, the key times SetCurve leaves on a vector's
components, and how a clip of one position component plays.

`SetCurveKeys.*` (after them, recorded with the Linux Editor, two identical captures whose other
rows equal the reference's) records every key (time, value, tangents, weighted mode) of a
Transform vector's components after AnimationClip.SetCurve keys one component at times the others
lack: inside and outside each curve's keys, on a Hermite segment with unequal tangents, on stepped
segments (with a key 5e-7 s after another), and on a rotation, for legacy and non-legacy clips;
then key times about 1.9e-6 s and 2.1e-6 s apart and at 100 s, a component set alone with keys
5e-7 s apart, curves without keys, and the clip settings' range after the Euler angles' removal
and a later SetCurve. The scale and rotation cases among them (`emptyScale`, `aloneScale`,
`emptyScaleAfter` and the same for Rotation: a component without keys set before and after a keyed
one, and a keyed component alone, sampled) were added from two identical captures of the macOS
Editor, whose other records equal the reference's but for one log of
`EditorUtility.DisplayDialogComplex` that the macOS Editor writes (`Reference/unity-6000.0.71f1/macos-dialog.jsonl`,
applied by `compare.py` on macOS). After them, also from the macOS
Editor: `SetCurveKeys.*.zeroRotation` (a rotation keyed by x alone from 0, sampled at 0, 0.5 and
0 again) and `EnsureQuaternionContinuity.*` (keys in the other hemisphere with their own tangents
and a stepped one, components keyed at different times, and a continuous rotation beside an Euler
curve as the control). On the macOS Editor `EditorGUIUtility.systemCopyBuffer` reads the system
clipboard, so captures there differ in it.
Infinite tangents are recorded as "+inf"/"-inf".

Every call matches but one expected difference: Unity's reorderable list keeps its elements'
heights from its first layout, so an element expanded after the list was measured once does not
count yet. After SetCurve removes a clip's Euler angles by m_LocalEuler, the clip settings keep
the removed curves' range (stop time 2, with a length of 1); Unbound matches it.
