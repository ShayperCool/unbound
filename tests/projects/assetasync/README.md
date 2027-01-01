# Async asset requests, Linux Editor 6000.0.71f1

With `UNBOUND_CLI` set, run
`python3 tests/projects/assetasync/record.py 6000.0.71f1 --check` to compare
all events in order. The EditMode host invokes the same scene setup and
Play entry as the Editor. A mismatch prints the complete unified diff.

For independent Editor captures, run
`python3 tests/projects/assetasync/record.py 6000.0.71f1 run1` and repeat with
`run2`. Each run uses a private project and the LZ4 fixture from assetbundles.
Compare both event traces with `Reference/unity-6000.0.71f1.txt`. Polling avoids
interleaving a coroutine resumed by completion with the registered handlers.

* [Background loading](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Application-backgroundLoadingPriority.html)
  divides loading into background work and time-limited main-thread integration.
  [Resources.LoadAsync](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Resources.LoadAsync.html)
  describes retrieval after completion. An early read returned the object (or
  null) while isDone stayed false. The callback was deferred. The two original
  captures reported progress 1 at that read. A later Editor run reported 0
  for both the hit and the miss. The gate retains both exact progress checks
  from the published trace and reports any difference.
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
  In additional instrumented runs the high-priority callback sometimes preceded
  that unload. Both priorities still completed in high-to-low order.
* [Play mode transitions](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/PlayModeStateChange.html)
  delimit the return to Edit mode. The Editor sends
  [OnApplicationQuit](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MonoBehaviour.OnApplicationQuit.html)
  when Play stops. Neither page specifies where pending asset callbacks run.
  The trace places completion between ExitingPlayMode and EnteredEditMode.
  Additional 6000.0.71f1 controls with cold, missing and bundle requests
  observed completion after ExitingPlayMode and before OnApplicationQuit,
  including a request made by an ExitingPlayMode handler. A request made
  inside a completion handler did not deliver, including for a bundle asset. Unbound drains the queued
  asset prefix during graceful exit. Scene barriers stay in place, and a
  session reset still discards all remaining work without callbacks.

## Release measurements on Linux x86_64

Run the opt-in `AsyncAssetBenchmark` in the managed Release tests with
`UNBOUND_ASYNC_BENCH` set to a CSV path under the validation cache. For the
baseline, compile just the same benchmark source against the original tree
at `6184c3f8d0`. The two benchmark directories used identical test assemblies and
dependencies. Only UnityEngine.CoreModule and its debug symbols differed.
Both runs used the same deterministic material with
a 2 MiB scalar, read from a gzip file by the document provider and decoded
by the production YBinary reader. The provider isolates the scheduling and
integration cost from native import and graphics hardware. Cold means a new
bundle and cleared asset registry. Warm repeats the request against the live
object. The OS page cache was uncontrolled.

Each cell gives **median/p95 before → median/p95 after** for 24 pairs per
API after four warm-ups. The rows cover Resources.LoadAsync, then bundle
LoadAssetAsync, LoadAllAssetsAsync and LoadAssetWithSubAssetsAsync.

* Return measures main-thread time inside the API. Main total includes that
  call and every preloading pass. It excludes the 1 ms sleeps between polls.
* Decode includes the file read and decompression. Integration covers the
  cold baseline tail from decode to return, or the final preloading pass
  when integration was deferred or the object was already resident.
* Callback is wall time from API entry to the handler. Worker scheduling,
  polling granularity and other activity on the shared host affect it.
* Allocation counts come from GC.GetAllocatedBytesForCurrentThread. Completion
  includes handler registration and pumping. Worker bytes cover the decode
  provider only. Native allocations and thread pool internals are excluded.

### Elapsed time in microseconds

| API | Cache | Return | Main total | Main decode | Worker decode | Integration | Callback |
|---|---|---:|---:|---:|---:|---:|---:|
| resources | cold | 14138.7/16878.9 → 42.6/73.2 | 14146.1/16890.4 → 403.7/482.5 | 13964.8/16563.8 → 0.0/0.0 | 0.0/0.0 → 16932.9/25058.6 | 246.9/341.1 → 239.9/325.7 | 14146.5/16891.7 → 18051.6/25689.6 |
| single | cold | 12117.3/15843.4 → 64.5/135.4 | 12126.4/15852.4 → 342.7/495.2 | 11877.1/15493.8 → 0.0/0.0 | 0.0/0.0 → 12910.4/18827.6 | 214.7/282.6 → 193.3/258.1 | 12126.9/15853.1 → 14389.0/19654.2 |
| all | cold | 13296.3/16141.3 → 51.5/63.7 | 13304.9/16148.4 → 321.1/429.5 | 13084.9/15929.8 → 0.0/0.0 | 0.0/0.0 → 14409.7/18771.0 | 195.8/216.2 → 184.2/325.6 | 13305.2/16149.1 → 15165.5/20022.0 |
| sub | cold | 13787.2/22539.4 → 67.7/86.0 | 13796.0/22553.8 → 430.5/570.5 | 13589.2/22255.8 → 0.0/0.0 | 0.0/0.0 → 21138.1/37591.8 | 188.8/267.4 → 204.1/244.5 | 13796.6/22554.4 → 22201.6/38794.7 |
| resources | warm | 9.0/17.3 → 21.0/43.8 | 10.1/20.3 → 28.1/48.5 | 0.0/0.0 → 0.0/0.0 | 0.0/0.0 → 0.0/0.0 | 1.3/3.5 → 6.6/10.0 | 10.2/20.6 → 28.7/49.0 |
| single | warm | 14.9/24.8 → 29.4/39.5 | 16.4/27.0 → 38.0/50.6 | 0.0/0.0 → 0.0/0.0 | 0.0/0.0 → 0.0/0.0 | 1.6/6.4 → 4.4/19.4 | 16.5/27.2 → 38.3/51.2 |
| all | warm | 5.5/10.4 → 20.2/26.1 | 6.8/12.5 → 26.8/52.0 | 0.0/0.0 → 0.0/0.0 | 0.0/0.0 → 0.0/0.0 | 1.3/2.5 → 6.5/16.9 | 6.8/12.6 → 27.1/52.5 |
| sub | warm | 16.3/25.0 → 31.0/41.3 | 18.1/28.8 → 36.8/54.1 | 0.0/0.0 → 0.0/0.0 | 0.0/0.0 → 0.0/0.0 | 2.0/4.7 → 5.9/13.5 | 18.2/28.9 → 37.2/54.5 |

### Managed allocation in bytes

| API | Cache | Return | Completion | Worker decode |
|---|---|---:|---:|---:|
| resources | cold | 6297664/6298888 → 576/576 | 0/0 → 3904/5912 | 0/0 → 6293400/6300000 |
| single | cold | 6298416/6299496 → 2008/2008 | 0/0 → 3392/3392 | 0/0 → 6293400/6293624 |
| all | cold | 6297664/6297984 → 1384/1384 | 0/0 → 3480/3480 | 0/0 → 6293400/6293624 |
| sub | cold | 6298504/6298960 → 2008/2008 | 0/0 → 3480/3480 | 0/0 → 6293400/6293624 |
| resources | warm | 392/392 → 576/576 | 0/0 → 32/32 | 0/0 → 0/0 |
| single | warm | 288/288 → 488/488 | 0/0 → 32/32 | 0/0 → 0/0 |
| all | warm | 368/368 → 816/816 | 0/0 → 216/216 | 0/0 → 0/0 |
| sub | warm | 712/712 → 816/816 | 0/0 → 216/216 | 0/0 → 0/0 |

For this input, median cold main-thread time fell by a factor of 32 to 41.
Cold callbacks arrived 1.9 to 8.4 ms later. Warm requests also took longer
and allocated more for the request, queue and result. The separate short-name
lookup control still allocates zero bytes at 100 and 10,000 entries.

One speculative batch can wait for main-thread integration. A forced getter
can run another while the caller waits. Multi-root bundle requests prepare up
to 64 roots per pass, keeping each dependency closure intact. Memory still
depends on the size of an individual closure and the requested results.
Importer callbacks, object creation, registration and GPU work remain on
the main thread. A provider that requires main-thread callbacks or lacks
selective reads can still require synchronous work during integration.
