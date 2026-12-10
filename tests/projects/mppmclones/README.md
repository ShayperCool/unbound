# mppmclones

End-to-end check for Multiplayer Play Mode (`com.unity.multiplayer.playmode` 1.5.0) virtual
project clones and `--virtual-player` activation in Unbound:

* Main runs with `--virtual-player 2`, which invokes MPPM's own `UnityPlayer.Activate` path.
* MPPM creates `Library/VP/mppm<hash>` inside Unbound's project view's `Library/`
  (`Library/Unbound/Library/VP/`, leaving Unity's `Library/` untouched) with symlinked `Assets/`
  and `ProjectSettings/` and an empty `Packages/` folder, then launches the clone via `Process.Start`.
* Unbound intercepts the launch (`editor_launch.rs`), opens the clone with `-library-redirect ../..`
  and `-readonly` (resolving packages from the main project without writing to shared folders),
  and exposes sibling `VP/` metadata (`SystemData.json`) so the clone reads its arguments via
  `Environment.GetCommandLineArgs()`, sees `CurrentPlayer.IsMainEditor == false`, reads
  `CurrentPlayer.ReadOnlyTags()`, and connects to Main's `ChannelService`.
* When Main exits, MPPM's `EditorApplication.quitting` handler closes the clone.
* A follow-up run without `--virtual-player` verifies that saved state in `SystemData.json` does
  not auto-launch clones, and `--virtual-player 1` fails loudly.

Linux only until macOS launch interposition (Q831) is implemented.

```sh
python3 tests/projects/mppmclones/run.py check
```

## Editor play-state controls

`Assets/Editor/PlayControlProbe.cs` records Edit and Play mode controls in the
Unity 6000.0.71f1 Linux GPU Editor. Two independent captures agree byte for
byte. Changing pause in Edit mode sends the pause event, repeating the same
value sends no event, and Step in Edit mode leaves pause off. From a settled,
paused Play mode, Step advances one frame before returning and stays paused.
Stopping clears pause before `EnteredEditMode`. The unpause subscriber already
sees the restored Edit scene after Play mode makes a different scene active.

```sh
python3 tests/projects/mppmclones/playstate.py record --label controls-a
python3 tests/projects/mppmclones/playstate.py record --label controls-b
```

## Multiplayer Play Mode workflow

The main uses the package's normal Play, Pause, Step, Resume and Stop messages
with the virtual player. The engine check waits for each player to acknowledge
the transition. Both players change to a different active scene before Stop,
return to the saved Edit scene and complete another Play and Stop cycle.
The step check observes the frame count after the package has received the
transition. Unbound services a Step on the next update, so this check uses the
settled frame count measured in the standalone Editor controls.

```sh
python3 tests/projects/mppmclones/playstate.py check-workflow --label playstate
```

This check uses two Unbound processes and the Editor controls above. The
package lists Windows and macOS as supported Editor platforms. The paired
Editor recording mode is available for supported hosts.

The lifecycle controls cover a fresh `Awake` on entry to Play and an additive
scene opened from `ExitingEditMode` that returns after Stop. The paired check
also samples the pipeline tag before the scene loads, using the URP assets
and the `early` reference row from [graphqueue](../graphqueue/README.md).
It reads the unpause callback before `EnteredEditMode` in both processes.
The ordinary Edit-start check exercises pause reset with `unbound test`.

```sh
python3 tests/projects/mppmclones/playstate.py record-lifecycle --label lifecycle-a
python3 tests/projects/mppmclones/playstate.py record-lifecycle --label lifecycle-b
python3 tests/projects/mppmclones/playstate.py check-ordinary-stop --label ordinary-stop
```
