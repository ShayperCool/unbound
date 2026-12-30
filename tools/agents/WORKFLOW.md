# Agent workflow

There are four roles: one orchestrator, several workers, a reviewer per worker and a periodic sheriff.
Workers build, test, compare with the Unity Editor, get reviewed and land on `main` themselves.
Nobody waits for permission, a budget or a second approval layer.

Machine-local state lives in `~/.cache/unbound/agents/` (not in Git):

| Path | Contents |
|---|---|
| `QUEUE.md` | the orchestrator's task queue |
| `landed.jsonl` | one line per landed branch, including its train ID, gate log and automatic checks |
| `postland/` | the post-land checker's state, lock, one JSON file per finding and `passed-alone.jsonl` |
| `land-queue.json` | queued callers, requested probes, and recoverable results |
| `land-publications.json` | durable publication receipts, retained until the push is queued |
| `logs/` | gate logs, with start and finish times of every gate step |
| `land-lock.jsonl` | one line per land-lock hold: request, acquisition and release times |
| `suite/<label>/` | `summary.json` of each `tools/agents/suite.py` run |
| `baseline/` | the sheriff's last full-suite results (a promoted `summary.json`) |

## Orchestrator

Its full instructions are in [ORCHESTRATOR.md](ORCHESTRATOR.md).

- Writes no engine code and does not re-review or re-run workers' work.
- Uses `tools/agents/dispatch.py` to place each wave by host pressure, build queue and warm
  slots, with one active worker per subsystem across all hosts. Only portable work may go
  to another machine. See [Placing work](ORCHESTRATOR.md#placing-work).
- Keeps `QUEUE.md`: one line per task with id, subsystem, goal (gap row or roadmap item), status
  (`todo`, `active`, `landed`, `blocked`), the worker thread link and the landed commit.
  Tasks come from:
  - open rows of `docs/COMPATIBILITY_GAPS.md` and `docs/ROADMAP.md`;
  - sheriff reports;
  - follow-ups that workers report.
- Task size: one gap row or one behaviour, landing at roughly 500 changed engine lines or less.
  Split bigger rows before assigning them.
- Gives each worker its own slot (see Slots below) and a branch name, with
  [WORKER_BRIEF.md](WORKER_BRIEF.md) filled in. When a worker reports, it updates the queue, runs
  `python3 tools/agents/slot.py reap` and refreshes placement. It acts only on
  blockers, failures and decisions that are the user's.
- Starts a sheriff after about every 8 landings or 3 hours, whichever comes first.
- Restarting: `QUEUE.md`, `landed.jsonl` and `git log main` are the whole state. A fresh
  orchestrator reads those, not old conversations.

## Slots

A slot is a persistent worktree, `slot-01` to `slot-10`, under `$UNBOUND_SLOT_ROOT` (default:
`slots/` next to the build root). Its path never changes, so its private build target and its
ignored caches (probe `Library/`, managed `obj/`) stay warm from task to task: the first build of
a task is incremental instead of cold. No target is shared or copied between checkouts (see
tools/validation/README.md for why that is unsafe).

- `python3 tools/agents/slot.py create` makes the missing slots; `slot.py list` shows each slot's
  branch, pending work, idle time, target warmth and last assigned subsystem.
- Start with `python3 tools/agents/slot.py prepare <slot> <branch> --subsystem <area> --expect '<expect>'`.
  Preparation checks the planned HEAD and branch under a lock. It refuses changed, locked
  or occupied slots, hidden index paths and existing branch names. Request a new assignment
  on failure. Success switches the slot to a new branch from `main` without an upstream (also
  from `--base origin/main`) and keeps ignored files. It also installs the repository's git hooks
  (`tools/agents/git_hooks.py install`; `.git/hooks` is outside Git).
- One slot holds one task at a time. A slot is free once its branch is on `main` and it is clean.
- A worker started by a tool that creates its own worktree works in its slot and leaves that
  worktree untouched. `slot.py reap` removes such worktrees, and any other finished worktree
  outside the slots, once it is clean and idle (default 6 h), together with its build target.
  Branches and their commits are retained even when not on `main`; an unreferenced detached
  commit gets a `reaped-worktree/<commit>` branch before removal. It keeps dirty and recently
  active worktrees, slots, the main checkout, worktrees with tracked paths hidden by index
  flags, and worktrees that a symlink under the run caches points into. Clear hidden-path flags
  only after preserving any work. Reaping prints the count kept with unmerged commits. Link discovery uses an incremental index of
  directory listings, revalidating directory identity and change times on every walk. The walk
  must validate the entire tree before deleting any worktree. Reap has no discovery time limit
  and prints progress every 10 s; a large historical cache may take more than 10 minutes even
  with warm listings. `slot.py index` warms listings with a printed 300 s limit, but each later
  invocation still validates directory metadata from the root. An interrupted or incomplete
  scan permits no worktree deletion; a directory that a live run changes while it is listed is
  read again in a new complete walk (at most three walks). Concurrent walkers wait for database writers, and
  completed batches release their write locks before further filesystem I/O. Completed task runtime links are retired
  when landing, reassigning a slot, or reaping its checkout.
- Before that walk, and independently of it, reap prunes git's records of worktrees whose
  directory or `.git` is gone and removes orphaned build targets: a target whose checkout is
  neither a registered worktree nor a directory holding `.git` (a clone elsewhere keeps its
  target), and that no live process uses (working directory, executable, open or mapped file
  inside it; the compiler cache's daemon does not count; when processes cannot be inspected,
  every orphan stays). So it
  frees orphaned targets even while busy workers keep the walk from completing.

## Worker

1. Prepare your assigned slot as above, then work only there. Read `AGENTS.md`, this section
   and the code involved. Check that the gap is still real. Otherwise report that and stop.
2. Check the Unity contract: read the Manual and Scripting API pages for the release, including
   their limitations. Keep three things apart: what is documented, what the reference capture
   shows, and your own hypotheses.
3. Probe: extend an existing `tests/projects/<probe>` or add one.
   - Exception for crash-class defects (see `AGENTS.md`, "Unity contracts and parity decisions"): a
     fix for an exception, crash, object or component Unbound fails to create, or API member that
     throws where Unity works, with Unity's behaviour unambiguous (documented for the release, or
     plainly no throw and no log in the Editor), skips the Editor probe. A managed or Rust test
     that fails before the fix and passes after it, plus a rerun of the project where the failure
     was seen (a debug check, not named in Git), replace it; the gap row and the report then name
     that test. Probe as below when the resulting values, objects, order, callbacks or log lines
     are in doubt, or whether Unity creates the object at all, and for every value, visual, timing
     or order difference.
   - Record the Unity Editor reference in `Reference/unity-<version>`.
   - Record it twice; publish one copy if both captures are identical, and keep the repeat outside
     Git.
   - Run the Editor on the GPU through `~/.cache/compat/with-heavy-job` (or `tests/editor_runner.py`).
   - A new probe declares its land-gate command (the one you pass to `land.py --probe`) in
     `tests/projects/<probe>/gate.json`, with the release as `$UNBOUND_PROBE_UNITY_VERSION`, so
     the sheriff's suite runs it (format: `tools/agents/suite.py`'s docstring); `suite.py --list` shows it.
     `land.py` sets that variable for each `--probe` command (the exported value, else the release
     of the probe named in the command, else `tests/probe_paths.py`'s default, 6000.0.71f1);
     `suite.py` uses the same project lookup per probe; `--release` overrides it for the run.
   - The gate command runs the engine only and compares it with `Reference/` as committed. The
     Editor is only for recording a reference. When the engine run needs files the Editor authors
     (mixer assets, scenes, GUIDs), commit them once with `tests/authored_project.py record` and
     assemble them in the gate. `suite.py` and `land.py --probe` share a process guard that stops
     a step starting the Editor or queueing an Editor job. Both export `UNBOUND_SUITE_NO_EDITOR`,
     which also makes `tests/editor_runner.py` refuse a launch. Guarded runs require Linux with
     `/proc` and pidfd support; other platforms fail explicitly before starting a probe.
4. Implement:
   - During development use `python3 tools/build.py -- test --locked -p <crate> --lib <filter>`
     or a `--profile dev` build. Compatible Linux hosts use Forge automatically for these
     iterations. For final verification build with
     `python3 tools/build.py -- build --release --locked -p unbound`.
   - Wrap Android gameplay detector runs with
     [visual_repro.py run](../validation/VISUAL_REPRO.md). Keep the private archive path and
     case ID with the finding. Iterate on the matching frame and region, then verify the fix
     with a permanent regression test and the complete two-sided interactive run.
   - Run the managed tests and the probe against the reference. Iterate until it matches.
   - Engine-only probes use immutable matching runtimes. `suite.py` and `land.py` capture them
     automatically. For a manual replay, capture the completed build with
     `tools/agents/runtime_snapshot.py create --cli <build-cli> --destination <run>/runtime`,
     then use that reference's `unbound` and `managed/`. A rebuilt artifact gets a new run
     reference. Keep project `Library/Unbound`, captures and logs private to the run.
   - Unbound, like the Editor, writes a project's files, so every engine or Editor run of a probe
     uses a private copy of its project (`tests/probe_paths.py` `project_copy`; `suite.py` stages
     direct engine steps itself, and `editor_runner.py` refuses a project inside the checkout).
     `suite.py` and `land.py` fail a run that created, changed or removed a file of the checkout.
     See [Shared probe runtimes](../validation/README.md#shared-probe-runtimes).
   - Build, run the engine, run the Editor and run tests as often as you need. There are no budgets;
     the job pool bounds the machine.
5. Commit in small Conventional Commits. Update your gap row in `docs/COMPATIBILITY_GAPS.md`
   (`done` plus the probe name) in the same branch.
6. Review: start exactly one reviewer subagent (the Agent tool, foreground). Give it
   [REVIEWER.md](REVIEWER.md), the task statement, the diff range (`main...HEAD`) and the commands you
   ran with their results. Do not give it your reasoning.
7. Fix every P1/P2 finding in your own context and re-run the affected tests. If a fix changed
   behaviour, ask one more reviewer about that delta only. Stop after two rounds. P3 findings are
   optional.
   If you disagree with a finding, say why in your report.
8. Land: `python3 tools/agents/land.py --probe '<probe command>' ...`.
   - Before queueing, landing checks shell syntax, simple executable and script paths and
     explicit suite selections. It also runs affected standalone Python unit tests declared
     in `fast_commands`. Keep those tests independent of build outputs. See `logs/preflight-*.log`.
     If a second caller is already preparing a request, landing allows it up to five seconds
     to join the train outside the integration lock. The gate validates commands again on the
     candidate checkout. Post-land checks still run on main.
   - Run it in the background and wait for completion (`t3_background_wait`); it may queue
     behind another landing.
   - Exit 3 is a conflict: run `git rebase main`, resolve (see Conflicts), re-run the affected tests,
     land again.
   - Exit 5 is a failed gate: fix it, land again.
   - When `managed/` or `crates/unbound-compat/` changed, the gate also runs the build's
     `gen-stubs -p tests/projects/packages` (about 30 s plus a wait for a tool slot). It verifies
     the hand-written code builds without stubs, generates cleanly against the canonical API
     reference under `target/managed-build/generated-stubs/`, and leaves the checkout clean (with
     no tracked files under `managed/UnityEngine/Generated/`).
   - Automatic probe checks select a probe when its files or its `gate.json` `engine_paths`
     change (a `gate.json` edit of `engine_paths` alone selects only through those paths). A
     probe whose scripts use parts of other probes names them in `engine_paths`
     (`tools/agents/gate_paths.py --write`); land.py refuses a changed probe that does not. A landing records them and the post-land checker runs them on the new main (see
     Post-land checks); `--check` still runs them in its gate. Those paths are repository-relative files, directory prefixes or globs. A suite-only
     probe may declare just this metadata. `fast_commands` declares static/short checks to run on
     every code landing, without an Editor capture or long engine replay. Selected full recipes
     run through the suite against the current sheriff baseline when present, preserving its
     existing failures and regression rules. Without a baseline every check must pass.
     Recipe lookup uses the candidate checkout in a guarded process with a printed 10 s budget.
     Automatic checks run in bounded parallel groups with declared exclusivity barriers and share a printed 600 s wall-clock budget, at most 300 s each. When nothing else failed,
     every check stopped by its time limit or by the exhausted budget runs once more after the
     batch, at most the engine pool's slot count at a time and with nothing else of the gate
     beside it, again with at most 300 s; a load-induced timeout therefore does not fail a train.
     A check over its limit again, or any other failure, fails the gate. Supply a complete declared recipe as explicit `--probe`
     commands, or a suite `--only` command, for longer checks. Exact explicit commands are not
     repeated. A train selects checks for each branch, then unites them by command and release
     under the same total budget, retaining prefix checks during failure isolation. Suite output
     labels are fresh for every execution. Docs-only changes keep their existing exemption.
   - Never force-push and never bypass the gate.
9. Report to the orchestrator in at most 10 lines: the landed commit (or the blocker), what
   changed, the probe result, residuals, follow-ups.

Rules:
- Stay in your own slot. Never touch the main checkout, another worktree or shared refs.
  `git stash`, `git reset --hard` and `git push --force` are off-limits outside your own branch.
- Do not push your branch; `land.py` pushes `main`. The post-commit hook pushes a branch only
  to the same-named branch of its upstream remote (never a work branch into `main`); a work
  branch should have no upstream at all (`git branch --unset-upstream`).
- Never edit a Unity reference, a comparator tolerance or an existing assertion to make a probe
  pass. The oracle guard refuses it unless a commit carries `Oracle-Change: <why>` (for example,
  a re-recorded reference) or `Test-Removal: <why>`.
- A probe that already fails may not count more failures than the sheriff baseline. When a rise is
  decided (by the user, for an insignificant residual that comes with a fix), declare it in
  `tests/projects/<probe>/gate-accepted.json` as `[{"against": "<the baseline's label>",
  "baseline": <its count>, "accepted": <the new count>, "reason": "..."}]`, in a commit with the
  `Oracle-Change:` trailer, and record the residual in the gap table. The entry covers only that
  count's rise against that baseline run; the suite lists it as `accepted`. After the sheriff
  promotes a new baseline it lists the entry as `stale`: remove the file then (no trailer needed).
- No run output, evidence or environment dumps in Git or in files (they leak tokens). Run output goes
  to `Library/Unbound/` or `~/.cache/unbound/`. No test-game names anywhere.
- Unsupported behaviour fails loudly. Behaviour that differs between Unity releases goes through
  the compatibility profile.
- When you are blocked on something only the user or the orchestrator can decide, report it at once
  instead of guessing.
- Your final message is your report: do not end your turn before landing or a real blocker. Wait
  for background builds, tests and `land.py` with `t3_background_wait` (or run them in the
  foreground); an ended turn wakes the orchestrator with nothing to act on.

## Land trains

The worker command stays `python3 tools/agents/land.py --probe '<command>' ...`.
Each caller registers its branch, committed head, worktree and probe releases in the queue,
then waits for its own result. Keep that worktree unchanged until the command finishes.
Use the current tooling: processes started before a tooling update retain their loaded code.
Rebase and restart a waiting caller to adopt a new queue protocol.

The lock holder takes all queued branches for one repository in registration order. A train
with several branches rebases them in an integration checkout beside the slots and build
targets. Trains reuse one locked integration checkout at a stable path, so its build target stays
warm; it stays registered and locked between trains. When it is changed or a live process still
uses it (a child of an interrupted gate), or an interrupted rebase or merge is pending in it,
the train uses a transient checkout and removes it and
its build target when it finishes; the next train also removes clean, unused transient checkouts
that interrupted trains left behind, with their targets. A branch with a rebase conflict or a refused oracle change is rejected on its
own. Each branch gets its own oracle guard, so one branch's trailer cannot authorize another
branch's changes.

The combined tree gets one release build, one managed test run, Rust tests for the union of
touched crates, and the union of probe commands and their requested releases. Any `--full`
request makes the train run the full gate. Explicit probe commands run with at most 16 concurrent
drivers. Each driver still sends its own engine and build jobs through the heavy-job pool; do
not wrap a whole driver in another heavy-job lease. No worker command changes are needed.

Each explicit command gets a separate `<gate-log>.probes/NNN.log`; automatic commands use `<gate-log>.automatic/NNN.log`. Suite defaults include the process
ID and current nanosecond timestamp, so concurrent suites cannot share their default output
paths. Explicit labels keep their requested paths and must be unique. When a fixed
explicit label already has output, because a train's failure isolation or a repeated landing
runs the same command again, that run appends `--label <label>-retry-<ns>` and the gate log
names the new label. Probe commands name `python3`; when the first `python3` on PATH cannot
import PIL and numpy, which image comparators need, `land.py` and `suite.py` put a private
link to an interpreter that can (the suite's own choice for its recipes) first on PATH. The gate log lists the full command,
release, requesting branches and log path, then its exit code and the tail of any failed command.
All explicit commands finish even after a command exits unsuccessfully. An interruption or
driver-launch exception stops the other running process trees. Failures are reported in request order and
still fail with exit 5, so a train isolates the requesting branch by gating prefixes as before.
A stacked branch's inherited checks stay attributed to the branches carrying them too.

A probe that needs the machine alone declares `"exclusive": true` in its `gate.json`, including
metadata-only declarations for built-in suite recipes. Such a command waits for preceding drivers
and finishes before later drivers start. A suite selecting an exclusive probe is also a barrier;
within a suite, exclusive probes run alone between concurrent groups. These barriers apply to
commands in that gate or suite, not unrelated jobs already admitted by the heavy-job pool.
Commands must name their `tests/projects/<probe>` path, match a declared command verbatim, or use
a direct `suite.py` invocation so the gate can identify this metadata. Shell-wrapped suite
commands conservatively form a barrier whenever an exclusive recipe could be selected.

The initial resource audit marked the following recipes:

| Probes | Shared resource in their runners |
|---|---|
| `destroyphases`, `inputplatform` | Private X display and focus, clipboard or work-area controls |
| `cameramsaa`, `materialcolortransfer`, `terrainlightmaps` | Fixed project staging directories under `Library/Unbound` |
| `canvaslifecycle`, `uirectclipping` | Legacy shell runners with fixed output and managed paths |
| `navpath`, `navmesh`, `trigger2dtiming` | Default capture paths reused by distinct explicit commands |
| `physics2dmotion`, `physics2ddynamics`, `inactive3dloading`, `colliderskin2d`, `trigger2dlifecycle`, `query2dties`, `query2dcontinuation`, `query2dparity`, `querycontactfeatures` | Explicit setup and capture commands share default project and output roots |

Suite recipes that give these helpers private work roots retain the conservative marker, so
direct explicit setup and capture commands keep their order too. A shared parent directory is
not enough to require exclusivity when labels distinguish every output and existing paths are
refused, as in `contactevents3d`.

Other private X display helpers and the audio reference recorder's named PulseAudio sink belong
to reference recording. Gate commands cannot run those paths because the Editor guard refuses
them. Audio gate captures use private run directories and virtual engine device layouts.
Automatic checks use the same bounded driver pool and exclusivity barriers, with the same total 600 s wall-clock budget and 300 s limit
per check. A touched recipe exceeding 300 s still fails in `--check` (exit 5; after landing the
post-land checker's limits apply, see Post-land checks) unless every declared command is supplied explicitly, or an explicit suite invocation
covers it. Trains leave these checks to the post-land checker (see Post-land checks). A passing train fast-forwards main through each branch, records one `landed.jsonl`
line per branch and pushes once. Each caller then refreshes its own branch to its rebased tip.
A single queued branch uses its original worktree and warm target, as before. `--check` remains an independent gate that also runs the automatic checks; because trains no longer run them, a `--check` pass is not reused by a train for a code change.

A failed train is bisected by gating prefixes. Passing prefixes land; the first failing branch
receives its failed gate log. Remaining branches are rebased without that branch and tested
again. Checks from a landed prefix stay in subsequent gates. A stacked branch also retains
the declared probes of earlier queued commits it carries, even if their own request fails.

Caller locks identify live requests without depending on reusable process IDs. A caller that
changes its head or authored files while queued is rejected without discarding its work.
Prepared results and publication receipts are saved before main advances. Publication survives
completed caller results, so a later lock holder can recover the log and launch a missed push.
An interrupted push can be replayed safely. Integration checkouts are locked.
A changed or in-use integration checkout is retained, with its location reported. Inspect it before
unlocking or removing it; normal cleanup never forces removal. Old callers cannot join a new
train until restarted with the updated tooling.

## Reviewer

See [REVIEWER.md](REVIEWER.md). The reviewer is read-only: it may run tests, but it does not edit,
commit or land.

## Sheriff

A worker with this task, in its own slot on a branch from current `main`:

1. Run `python3 tools/agents/land.py --check --full` (build, all managed and Rust tests), then the
   full probe suite on that build, in the background:
   `python3 tools/agents/suite.py --label sheriff-$(date +%Y%m%d-%H%M%S) > ~/.cache/unbound/agents/logs/suite-$(date +%Y%m%d-%H%M).log 2>&1`.
   It runs every `tests/projects/<probe>` with a `Reference/` (this checkout's release build, or
   `--cli`/`$UNBOUND`) without starting the Unity Editor (a probe whose step starts one fails with
   `launched the Unity Editor`), prints one line per probe (`pass`, `fail`, `report` for comparators
   without a verdict, `no recipe` with the reason: neither a recipe in `suite.py` nor a valid
   `gate.json` in the probe) and writes
   `~/.cache/unbound/agents/suite/<label>/summary.json`; step logs are in the run's work directory.
2. The suite compares itself with `~/.cache/unbound/agents/baseline/` and lists every probe whose
   status or summary changed; it exits 1 on a new failure, when a failing probe got worse (an
   earlier failing step, fewer passing or more failing checks, more counted failures), or when an
   image measurement of any probe got worse (`images` lines). Image comparators (`report` probes,
   display's screenshot) have no verdict, so the rule is the baseline's own numbers with no
   tolerance: a higher mean as printed (two decimals) or more pixels over the comparator's bound
   of 8. Each is a regression; rerun it once with `--only <probe>` to rule out flakiness. A
   deliberate image change (an accepted residual, a fix that moves a mean up) is promoted with the
   next baseline and named in the report.
3. Find the landing that caused it: bisect within `landed.jsonl`. Then either land a `git revert`
   with the reason, or, if a small fix is obvious, land the fix. Add a queue item for the owner
   subsystem either way.
4. Use a `sheriff-` prefix for the suite label. Its runtime link stays available across task
   landing, slot preparation and automatic suite cleanup so fixes can land before promotion.
   Promote it with `python3 tools/agents/suite.py --promote <label>`. To discard an unpromoted
   candidate, explicitly run `python3 tools/agents/runtime_snapshot.py release <work>/runtime`;
   task completion alone does not discard it. Promoted runtime references keep their existing
   retention. Report in at most
   10 lines: suite counts, regressions, what was reverted or fixed.

## Conflicts

- ABI version numbers (NativeApi, PhysX shim) that both sides bumped: main's value + 1.
- `docs/COMPATIBILITY_GAPS.md`: keep both sides' row edits.
- `docs/PARITY_PROGRESS.md` is a historical log; do not add entries. Git history and the gap rows
  are the record.

## Insignificant residuals

User decision, 2026-11-01: a difference with no visible or other observable effect, which does not
change game logic, does not block landing. Examples: a few float ulps, or isolated pixels off by
about 1-3/255.

Still fixed:
- systematic biases;
- wrong API answers;
- changed counts, callbacks, order or lifetime;
- any real bug behind a small delta.

Record each accepted residual in
[Known insignificant residuals](../../docs/COMPATIBILITY_GAPS.md#known-insignificant-residuals)
with its key or region, size and suspected cause. Keep comparator tolerances unchanged. Do not
spend Editor captures or research just to close such a residual.

## Known pitfalls

- Tests that assert `Unbound:` diagnostics must capture through a `Debug.unityLogger.logHandler`
  wrapper; `Application.logMessageReceived` never sees them.
- Hand-written code must build without stubs (`-p:UnboundNoStubs=true`, which build-time stub
  generation and `gen-stubs` build first): declare by hand every type or member hand-written code
  names or overrides; stubs are generated automatically at build time under
  `target/managed-build/generated-stubs/` and are never committed.
- Run every build, Editor and engine through `tools/build.py` or `~/.cache/compat/with-heavy-job`;
  never nest the launcher around a driver that already uses it.
- Keep long outputs in log files and print only summaries; context fills up quickly.

## Post-land checks

Under the land lock a train runs only the release build, gen-stubs with the API checks and
tooling tests, the managed tests, the Rust tests of the touched crates (beside the API checks
and managed tests, log `<gate log>.rust-tests.log`), each branch's oracle guard and the
requested `--probe` commands. The automatic checks the train selects for each
branch (the same selection as above) are written to that branch's `landed.jsonl` line, and the
gate log names them. After main advances, `land.py` starts `tools/agents/postland.py` from the
main checkout in the background (`systemd-run`, Nice=15; its jobs never carry the gate marker).

One checker runs at a time and checks every landing between the last checked main and the
current main, so landings that arrive while it runs are checked in its next round. It builds main
in its own locked worktree beside the land trains and runs the union of those checks with the
gate's rules: the sheriff baseline frozen for suite checks (`--against`), one rerun of
time-limited checks, and unchanged comparators. A suite check gets twice its duration in the
sheriff baseline at its release (at least 300 s); other checks keep 300 s. A suite check that
would need more than an hour is not run there: it is reported as "longer than the post-land
limit", to be run as an explicit `--probe` or in a sheriff suite. It holds no lock, so it
has no shared 600 s budget, and it runs only as many checks at once as the machine's free
hardware threads allow (two per check, at least one, at most the engine pool's slots).

A failing check runs once more alone at the same commit; passing then is a flake or load
timeout, blames no landing and is only appended to `postland/passed-alone.jsonl`. A check that still fails runs at the range's base; when
it fails there too the failure predates the range. Otherwise the checker bisects the range's
landings. When one landing turns the check from passing to failing, it reverts that landing's
commits on a `postland/revert-*` branch and lands the revert through `land.py` with the reason,
if the revert applies cleanly and the landing was not reverted before; the range is then checked
again, and findings already written for the range are not written twice. Every finding,
reverted or not, is written to
`~/.cache/unbound/agents/postland/<time>-<probe>.json` with the probe, the commits and the logs,
and a checker that cannot build writes `<time>-checker.json`; the orchestrator turns them into
queue rows. Suite output uses fresh labels; sheriff suites and the baseline are only read.
When the range changes `managed/`, the checker also runs the managed unit tests built in Debug,
where `Debug.Assert` is compiled in (gates build them in Release); tests that fail there, are not
in `known-test-failures.txt` and did not fail at its previous Debug run are written as one
`managed-tests-debug` finding (no bisection or revert); a run that could not build or was
aborted (a crashed test host lists only the tests that finished) is reported as undecided.
`UNBOUND_POSTLAND=0` keeps a landing from starting the checker; the next landing's checker still
covers the skipped range. `slot.py reap` keeps locked worktrees, including the checker's.

## Main push delivery

A passing train advances local `main` before enqueueing one normal push to `origin/main`.
Landing returns without waiting for the network. The common Git directory holds `land-push.json`
and `auto-push.log`; `landed.jsonl` records each branch's push state as `pending`, `pushed`,
`failed` or `disabled`. A successful local landing does not imply that its push completed.
The background worker makes at most three attempts per batch, with a 30 s network timeout.
Newer trains coalesce into the latest target. Rejected pushes leave both main refs unchanged;
there is no force push, reset or implicit pull. Failed intent survives process exits and is
retried by the next landing, or manually with:

```bash
python3 tools/agents/land_push.py --repo <main-checkout>
```

`UNBOUND_LAND_NO_PUSH` keeps its existing opt-out. Network attempts never hold the land lock.
Receipt updates briefly share that lock so older coordinators' journal appends remain safe.

## Disk hygiene

Keep generated outputs in a project's `Library/Unbound/` or the Unbound cache, and remove your own stale runs after checking their references. Run `python3 tools/agents/janitor.py --dry-run` to inspect cleanup, then `--apply` to remove: validation run instances whose newest file is older than 24 hours (`--run-hours`): dated runs under `runs/`, and the numbered folders inside each `runs/<probe>/` and `runs/<probe>/runs/` except the newest of each (a probe may reuse it); folders without numbers there, such as `logs/` or a single run's `capture/`, stay; suite label folders under `suite/` whose newest file is older than 4 days (`--suite-days`); sheriff and baseline runs and labels (those names) never go; landed-task cache contents except `NOTES*.md`, orphan checkout targets and unreferenced runtimes (24 hours idle, `--idle-hours`). Workers write into the cache all the time, so the janitor needs no stable view of it. One walk lists every link in the cache, the volume and the checkouts (about 2.3 million directories, 2-3 minutes with the listing index warm): a directory that vanishes is skipped, one that changes while it is listed is listed directly, and the nearest listed place above a vanished directory is listed again afterwards (up to three times), so a folder a live Editor renames in place is walked under its new name; places still changing after that are logged with the walk (`unsettled`), and non-root directories that deny permission (such as a root-owned `lost+found`) are skipped and logged (`unreadable`). A candidate stays when a link outside it names something inside it (a link inside a directory removed in this run protects nothing; candidates holding such links are removed first), a live process holds a path inside it (read at most every 60 s), its name or task is protected, or anything inside it was written within its age. Paths protected by name: the promoted sheriff suite, its work directory and the paths its metadata, step commands and links name (read again with every walk and when the promotion changes); paths under `runs/` or `suite/` named by any `sheriff-*` suite's JSON or logs or by the agents' records (`baseline/`, `baseline-captures/`, `postland/`), read through links at any `runs/` or `suite/` on the way, each file read once and cached in `agents/janitor/suite-references.json` (until every file has been read, no run or label goes); active task directories; slots, checkouts and integration trains. Every candidate is checked again right before its removal, with fresh process, queue and promotion guards, and the walk is repeated when it is older than 15 minutes (and before the runtime collector, which holds the snapshot lock and runs on the walk taken before it, when it is older than 10); a link created into a day-old candidate after the walk, or a directory moved elsewhere during the walk, is the window these guards leave. A walk that does not finish in its budget removes nothing; a run budget (35 minutes by default; the installed hourly service passes 50 and allows 60, so reinstall it with `install_janitor.py` when these change) ends removals with `partial: true` (exit 3, accepted by the timer), and the rest is retried next hour; unreadable scan roots, metadata and other I/O errors remain errors. Every action and filesystem free-space change is logged under `~/.cache/unbound/agents/janitor/`. Install the hourly user timer with `python3 tools/agents/install_janitor.py`; landing requests that service asynchronously before a fresh gate when either filesystem has less than 20 GiB free, configurable with `UNBOUND_JANITOR_MIN_FREE_GIB`. The service request waits at most 2 seconds; landing never runs discovery or cleanup inline, including below the 10 GiB hard reserve. The timer runs from the main checkout, so later landings update its code. Kache 2.0 excludes bytes held by target hardlinks from its 30 GiB eviction budget. Its registered store may therefore exceed that limit without consuming that much additional disk space; the janitor runs `kache gc --json` after its removals (also after a partial run) to bypass automatic-GC backoff, preserving shared live outputs and recording GC's disk bytes reclaimed separately from store bytes.

On macOS (no `/proc`) the janitor and the runtime snapshot collector read live processes through `tools/agents/processes.py`: `lsof` gives each process's working directory, executable and open and mapped files, `sysctl(KERN_PROCARGS2)` its arguments and environment, `sysctl(KERN_PROC_PID)` its start time; a live process of the user that cannot be read is an error, as on Linux, and one that exits meanwhile is skipped. Runs are found in `$XDG_CACHE_HOME/unbound/validation` itself (a link to the build volume's `unbound-validation` on Linux, a plain directory on the Mac). Without the orchestrator's `agents/QUEUE.md` (it lives on the Linux machine) no task is known to have landed, so every task cache stays, and a task is active while a checkout of the repository (main or a worktree) is on a branch that names it: what such a task names stays, other runs keep their age, link and live-process guards. `python3 tools/agents/install_janitor.py --run-hours 12` installs it there as an hourly launchd user agent (`~/Library/LaunchAgents/com.unbound.janitor.plist`, low priority, its JSON log under `~/.cache/unbound/agents/janitor/` as on Linux, errors appended to `launchd.log` there), keeping validation runs 12 hours after their last write; run it again from the main checkout after these options change, and remove it with `launchctl bootout gui/$(id -u)/com.unbound.janitor`.
