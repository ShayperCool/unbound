# Activation order controls

The order of Awake, OnEnable and OnDisable when a hierarchy is activated or deactivated: an
already-awake hierarchy toggled with `GameObject.SetActive`, in cases that tell apart the orders
that fit tests/projects/activationorder's capture (where deactivation is post-order and
reactivation follows the order the recorders were added, confounded with other orders), and the
other activation paths (a first activation, scene loading, instantiation, `SetGameObjectsActive`,
reparenting). Unity 6000.0.71f1, recorded with the macOS Editor in batch mode (two identical
captures); the order depends on neither the OS nor the graphics device.

`Assets/Scripts/ActivationControlsProbe.cs` builds each case's tree P { C1 { G }, C2 } (from code,
a scene or a prefab), waits for every Start, then deactivates and reactivates P. `<case>.off` and
`<case>.on` list the callbacks in raw order: the recorder's label, `D` or `E`, and its GameObject's activeSelf and
activeInHierarchy (`+`/`-`) at that moment.

Runtime-built trees (`Tree()`), toggled with `SetActive` on P:

* `add`: recorders added C2, C1, P, G. `addHierarchy`: added in pre-order P, C1, G, C2.
* `reenabled`: as `add`, with C1's recorder disabled and enabled again before the toggle.
* `reactivated`: as `add`, with C2's GameObject deactivated and activated again before it.
* `two`: two recorders on P, one added first and one last (P.a, C2, C1, G, P.b).
* `late`: as `add`, with a second recorder added to C1 after every Start.
* `lateStarted`: as `late`, two frames later (the second recorder's Start has run).
* `orders`: a recorder of a class with an earlier script execution order (-10) on P, added after
  the default-order recorders of C2, C1 and G.
* `created`: GameObjects created G, C2, P, C1, recorders added in pre-order.

The other activation paths (`<case>.wake` is a first activation's Awake `A` and OnEnable):

* `firstActivation`: as `add` under a root made inactive before the recorders were added; the
  root activated, then toggled.
* `classes`: as `firstActivation` with two script classes of the default order, interleaved.
* `ordersWake`: as `firstActivation` with orders 10 (G, added first), 0 and -10 (P, added last).
* `inactiveChild`: as `add` with C2's GameObject inactive; `subtree`: C1 toggled instead of P.
* `reparent`: C1 moved under an inactive root (`detach`) and back under P (`attach`).
* `batch`: `GameObject.SetGameObjectsActive` with the roots of two trees, the later one first;
  `batchNested`: with C1 and then its root P.
* `cloneRuntime`: an awake `add` tree instantiated (`wake`), the copy toggled; `cloneSleeping`: a
  never-awake inactive source instantiated, the copy activated and toggled; `prefab`:
  `Resources/ActivationPrefab` (fileIDs ranked C1 < C2 < P < G) instantiated and toggled.
* `initial`: `Probe.unity`'s tree I (fileIDs ranked G < P < C2 < C1), woken by entering Play mode
  (`initial.load`), then toggled.
* `scene`: `Loaded.unity` loaded additively (`scene.load`): tree S (fileIDs ranked C2 < P < G < C1;
  a second recorder on SC2 with a fileID above the first one's and on SG with one below its
  GameObject's, each listed second; a prefab instance K of `ActivationPrefab` as SP's last child),
  tree Q with an inactive root (ranked G < C2 < C1 < P, `sceneSleeping`: activated, then toggled),
  a lone root X and a second instance J as a root (`sceneInstance`: toggled).
* `mixed`: X moved under a runtime tree made before the load, then that tree toggled.

The scene and the prefab are written in fileID order, as Unity writes its files (an unsorted copy
gave the same rows). `ids.txt` beside the values lists each case's recorders by instance id; it
is a diagnostic, not compared.

`<case>.offStates`, `<case>.onStates` (and `wakeStates`, ...) are the same callbacks sorted, so
their states are compared apart from their order.

What it shows, in these cases:

* OnDisable runs in hierarchy post-order (children before their parent, the first child's subtree
  before the next, a GameObject's components in their order), whatever the script execution order
  and however the hierarchy was made (`SetActive`, a reparenting, `SetGameObjectsActive`).
* Activating a hierarchy (`SetActive`, a reparenting, `SetGameObjectsActive`, a first activation
  too, with each script's Awake right before its OnEnable) runs the scripts in script execution
  order, then by descending instance id, across the hierarchy and across classes: runtime objects
  have negative ids, so among them the oldest comes first (neither enabling a behaviour again nor
  activating its GameObject again moves it; GameObject creation order does not count); objects
  read from a scene have positive ids in fileID order, so they come before runtime ones (`mixed`)
  and the one last in fileID order comes first.
* A loaded scene (`initial.load`, `scene.load`) wakes in ascending instance id: its own objects
  have positive ids in fileID order; its prefab instances' objects are copies with negative ids
  (`ids.txt`), made instance by instance in hierarchy pre-order, so they wake first (the last made
  first) and, in a later toggle, after the scene's own and in pre-order. J's objects were made
  before K's; why is not known.
* An instantiated copy wakes in hierarchy pre-order, which is also the order its objects are made
  (descending ids), so its later toggles go in pre-order too.
* `SetGameObjectsActive` handles its ids one after the other, each one's callbacks before the next.
* Each GameObject's own state during its callbacks is the new one (its OnDisable sees activeSelf
  false).

These are observations, not a documented contract: the 6000.0 Manual's Script Execution Order page
(https://docs.unity3d.com/6000.0/Documentation/Manual/script-execution-order.html) orders scripts of
different execution orders and leaves the order among scripts of the same order undefined ("you
should never rely on this behavior").

Limits: one tree shape, the macOS Editor in batch mode; an instantiation of several copies at once
(`InstantiateAsync` with a count, `InstantiateGameObjects`) keeps its own order (tests/projects/
instantiateasync); scenes loaded together, the order of the instances of one prefab, destruction
(tests/projects/destroyphases) and other releases are not measured here.

Record and gate:

    python3 tests/projects/activationcontrols/run.py record --label a   # twice, then
    python3 tests/projects/activationcontrols/run.py publish a b
    python3 tests/projects/activationcontrols/run.py gate
