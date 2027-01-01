# Async asset requests, Linux Editor 6000.0.71f1

Run `python3 tests/projects/assetasync/record.py 6000.0.71f1 run1` and repeat with
`run2`. Each run uses a private project and the LZ4 fixture from assetbundles.
Compare both event traces with `Reference/unity-6000.0.71f1.txt`. Polling avoids
interleaving a coroutine resumed by completion with the registered handlers.

* [Background loading](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Application-backgroundLoadingPriority.html)
  divides loading into background work and time-limited main-thread integration.
  [Resources.LoadAsync](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Resources.LoadAsync.html)
  describes retrieval after completion. In both runs an early read returned the
  object (or null) at progress 1 while isDone stayed false. The callback was deferred.
* [Bundle request results](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetBundleRequest-allAssets.html)
  can stall loading. Both getters forced completion and synchronous callback delivery
  here, including on a miss, despite the usual next-frame rule for
  [completed](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AsyncOperation-completed.html).
  Late subscriptions ran inline. Initial progress is timing-dependent.
* [Bundle lifetime](https://docs.unity3d.com/6000.0/Documentation/Manual/AssetBundles-Native.html)
  and [Unload](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetBundle.Unload.html)
  distinguish keeping objects from destroying them. Both modes drained pending
  requests while the object was live. Only true left an empty result afterwards.
* [Activation](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AsyncOperation-allowSceneActivation.html)
  held integration. [Priority](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AsyncOperation-priority.html)
  matters for queued work, without preempting started work. The order behind a
  held scene is an observation. The unused-asset unload provides a queued control.
* A pending callback ran during Play exit, before entering Edit mode. This is
  distinct from carrying pending work across a completed session reset, which
  Unbound discards. No cross-session delivery is inferred from this capture.
