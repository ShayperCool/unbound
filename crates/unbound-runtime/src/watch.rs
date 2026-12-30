//! Watching the project's sources while the game runs: changed scripts are recompiled and patched
//! into the running game, changed content is reloaded.
use anyhow::Result;
use notify::{RecursiveMode, Watcher as _};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

/// What changed since the last poll, by kind.
#[derive(Debug, Default)]
pub struct Changes {
    pub scripts: BTreeSet<PathBuf>,
    /// Script files added or removed, or assembly definitions changed: the graph changes.
    pub graph: bool,
    pub content: BTreeSet<PathBuf>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty() && !self.graph && self.content.is_empty()
    }
}

/// Monotonic dirty-generation counters for each independent source/asset change category.
///
/// Compilation and asset refresh snapshot these generations *before* running work and
/// acknowledge only up to that snapshot on completion. Any edit or script reload request that
/// arrives mid-compile bumps the corresponding dirty counter past the snapshot and remains
/// pending for the next cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeGenerations {
    /// Script graph structural changes (`.cs` created/removed/renamed, `.asmdef`/`.asmref`/`.rsp`,
    /// plugin `.dll`/`.dll.meta`, or directory rename/removal).
    pub graph: u64,
    /// `.cs` script source modifications.
    pub scripts: u64,
    /// Asset / content / `.meta` changes.
    pub assets: u64,
    /// Explicit script compilation requests (`CompilationPipeline.RequestScriptCompilation`).
    pub compile_request: u64,
    /// Explicit domain/script reload requests (`EditorUtility.RequestScriptReload`).
    pub reload_request: u64,
}

/// Actions derived from a [`PendingChangeAccumulator`] for an Edit-mode poll tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PendingEditActions {
    pub refresh_assets: bool,
    pub compile: bool,
    pub force_reload: bool,
    pub snapshot: ChangeGenerations,
}

/// Single generation-tracked pending-change accumulator shared between watcher events,
/// script compilation/reload requests, Play/Pause deferral, and mid-compile edit preservation.
#[derive(Clone, Debug, Default)]
pub struct PendingChangeAccumulator {
    dirty: ChangeGenerations,
    acked: ChangeGenerations,
}

impl PendingChangeAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records settled file-watcher changes without discarding previously unacknowledged state.
    pub fn record_changes(&mut self, changes: &Changes) {
        if changes.graph {
            self.dirty.graph = self.dirty.graph.saturating_add(1);
        }
        if !changes.scripts.is_empty() {
            self.dirty.scripts = self.dirty.scripts.saturating_add(1);
        }
        if !changes.content.is_empty() {
            self.dirty.assets = self.dirty.assets.saturating_add(1);
        }
    }

    /// Records explicit compilation (`CompilationPipeline.RequestScriptCompilation`) and/or
    /// script reload (`EditorUtility.RequestScriptReload`) requests.
    pub fn record_requests(&mut self, compile_requested: bool, reload_requested: bool) {
        if compile_requested {
            self.dirty.compile_request = self.dirty.compile_request.saturating_add(1);
        }
        if reload_requested {
            self.dirty.reload_request = self.dirty.reload_request.saturating_add(1);
        }
    }

    pub fn dirty_generations(&self) -> ChangeGenerations {
        self.dirty
    }

    pub fn acked_generations(&self) -> ChangeGenerations {
        self.acked
    }

    /// Captures the current dirty generation watermark before starting compilation or refresh.
    pub fn snapshot(&self) -> ChangeGenerations {
        self.dirty
    }

    pub fn has_pending_graph(&self) -> bool {
        self.dirty.graph > self.acked.graph
    }

    pub fn has_pending_scripts(&self) -> bool {
        self.dirty.scripts > self.acked.scripts
    }

    pub fn has_pending_assets(&self) -> bool {
        self.dirty.assets > self.acked.assets
    }

    pub fn has_pending_compile_request(&self) -> bool {
        self.dirty.compile_request > self.acked.compile_request
    }

    pub fn has_pending_reload_request(&self) -> bool {
        self.dirty.reload_request > self.acked.reload_request
    }

    pub fn needs_compile(&self) -> bool {
        self.has_pending_graph()
            || self.has_pending_scripts()
            || self.has_pending_compile_request()
            || self.has_pending_reload_request()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_pending_assets() && !self.needs_compile()
    }

    /// Plans the Edit-mode actions for the current tick. When `can_apply` is `false` (e.g. during
    /// `Play`, `Paused`, `EnteringPlay`, `ExitingPlay`, `Compiling`, or `ShuttingDown`), returns
    /// empty actions while retaining all accumulated dirty generations until returning to Edit.
    pub fn plan_edit_actions(&self, can_apply: bool) -> PendingEditActions {
        let snapshot = self.snapshot();
        if !can_apply {
            return PendingEditActions {
                refresh_assets: false,
                compile: false,
                force_reload: false,
                snapshot,
            };
        }
        PendingEditActions {
            refresh_assets: self.has_pending_assets(),
            compile: self.needs_compile(),
            force_reload: self.has_pending_reload_request() || self.has_pending_compile_request(),
            snapshot,
        }
    }

    /// Acknowledges asset refresh only up to `up_to`. Asset edits arriving mid-refresh remain pending.
    pub fn ack_assets(&mut self, up_to: ChangeGenerations) {
        self.acked.assets = self.acked.assets.max(up_to.assets.min(self.dirty.assets));
    }

    /// Acknowledges script/graph/compile generations up to `up_to`. Explicit reload requests are
    /// acknowledged only when `ack_reload` is `true` (so a `reload: false` compile or a Play-mode
    /// deferred reload retains the pending reload request until domain reload actually runs).
    pub fn ack_compile(&mut self, up_to: ChangeGenerations, ack_reload: bool) {
        self.acked.graph = self.acked.graph.max(up_to.graph.min(self.dirty.graph));
        self.acked.scripts = self
            .acked
            .scripts
            .max(up_to.scripts.min(self.dirty.scripts));
        self.acked.compile_request = self
            .acked
            .compile_request
            .max(up_to.compile_request.min(self.dirty.compile_request));
        if ack_reload {
            self.acked.reload_request = self
                .acked
                .reload_request
                .max(up_to.reload_request.min(self.dirty.reload_request));
        }
    }

    /// Acknowledges only explicit reload requests up to `up_to`.
    pub fn ack_reload_request(&mut self, up_to: ChangeGenerations) {
        self.acked.reload_request = self
            .acked
            .reload_request
            .max(up_to.reload_request.min(self.dirty.reload_request));
    }
}

pub struct ProjectWatcher {
    roots: Vec<PathBuf>,
    _watcher: notify::RecommendedWatcher,
    events: Receiver<notify::Result<notify::Event>>,
    pending: Changes,
    last_event: Option<Instant>,
}

/// Saves arrive as several events (write, rename, chmod); wait this long after the last one.
const SETTLE: Duration = Duration::from_millis(60);

impl ProjectWatcher {
    pub fn new(roots: &[PathBuf]) -> Result<Self> {
        let (sender, events) = channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        })?;
        for root in roots {
            if root.exists() {
                watcher.watch(root, RecursiveMode::Recursive)?;
            }
        }
        Ok(Self {
            roots: roots.to_vec(),
            _watcher: watcher,
            events,
            pending: Changes::default(),
            last_event: None,
        })
    }

    /// The changes that settled since the last call (empty while files are still being written).
    pub fn poll(&mut self) -> Changes {
        while let Ok(event) = self.events.try_recv() {
            let Ok(event) = event else { continue };
            if matches!(event.kind, notify::EventKind::Access(_)) {
                continue;
            }
            for path in event.paths {
                // Only what lies below a watched root decides whether a path is hidden.
                let relative = self
                    .roots
                    .iter()
                    .find_map(|root| path.strip_prefix(root).ok())
                    .unwrap_or(&path)
                    .to_path_buf();
                if hidden(&relative) {
                    continue;
                }
                if classify(&path, &event.kind, &mut self.pending) {
                    self.last_event = Some(Instant::now());
                }
            }
        }
        match self.last_event {
            Some(at) if at.elapsed() >= SETTLE => {
                self.last_event = None;
                std::mem::take(&mut self.pending)
            }
            _ => Changes::default(),
        }
    }
}

fn hidden(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        name.starts_with('.') || name.ends_with('~') || name == "Library" || name == "Temp"
    })
}

fn classify(path: &Path, kind: &notify::EventKind, into: &mut Changes) -> bool {
    // Directory renames/removals can move or delete nested `.cs`/`.asmdef` files even when the
    // folder name contains dots (e.g., `Assets/Plugins/com.vendor.pkg` or `Assets/Scripts.v2`).
    let is_dir_remove_or_rename = matches!(
        kind,
        notify::EventKind::Remove(notify::event::RemoveKind::Folder)
    ) || (matches!(
        kind,
        notify::EventKind::Remove(_)
            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
    ) && path.is_dir());
    if is_dir_remove_or_rename {
        into.content.insert(path.to_path_buf());
        into.graph = true;
        return true;
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let topology_changed = matches!(
        kind,
        notify::EventKind::Create(_)
            | notify::EventKind::Remove(_)
            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
    );
    match ext.as_str() {
        "cs" => {
            into.scripts.insert(path.to_path_buf());
            if topology_changed {
                into.graph = true;
            }
            true
        }
        "asmdef" | "asmref" | "rsp" => {
            into.graph = true;
            true
        }
        "dll" => {
            into.graph = true;
            into.content.insert(path.to_path_buf());
            true
        }
        "meta" => {
            // Unity reimports assets when their `.meta` changes (importer settings, GUIDs, plugin
            // platform constraints). Plugin and assembly-definition `.meta` edits also affect the
            // compilation graph.
            into.content.insert(path.to_path_buf());
            let inner_ext = path
                .file_stem()
                .and_then(|stem| Path::new(stem).extension())
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(inner_ext.as_str(), "dll" | "asmdef" | "asmref") {
                into.graph = true;
            }
            true
        }
        "tmp" | "swp" => false,
        "" => {
            if topology_changed {
                into.content.insert(path.to_path_buf());
                // Removing or renaming a directory may remove or relocate `.cs`/`.asmdef` files
                // (for example moving a folder into or out of `Editor/`) without per-file events.
                if !path.is_file()
                    && matches!(
                        kind,
                        notify::EventKind::Remove(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                    )
                {
                    into.graph = true;
                }
                true
            } else {
                false
            }
        }
        _ => {
            into.content.insert(path.to_path_buf());
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind, RenameMode};

    #[test]
    fn classify_handles_script_edits_renames_meta_plugins_and_directories() {
        // Plain .cs content edit -> scripts only, no graph rebuild.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Scripts/Player.cs"),
            &notify::EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            &mut c
        ));
        assert!(c.scripts.contains(Path::new("Assets/Scripts/Player.cs")));
        assert!(!c.graph);
        assert!(c.content.is_empty());

        // Renamed .cs file -> scripts AND graph rebuild.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Editor/Player.cs"),
            &notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            &mut c
        ));
        assert!(c.scripts.contains(Path::new("Assets/Editor/Player.cs")));
        assert!(c.graph);

        // Ordinary asset .meta edit -> content refresh (importer reload), not script compile.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Textures/Hero.png.meta"),
            &notify::EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            &mut c
        ));
        assert!(
            c.content
                .contains(Path::new("Assets/Textures/Hero.png.meta"))
        );
        assert!(c.scripts.is_empty());
        assert!(!c.graph);

        // Plugin .dll and .dll.meta edits -> graph AND content.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Plugins/Helper.dll.meta"),
            &notify::EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            &mut c
        ));
        assert!(c.graph);
        assert!(
            c.content
                .contains(Path::new("Assets/Plugins/Helper.dll.meta"))
        );

        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Plugins/Helper.dll"),
            &notify::EventKind::Create(CreateKind::File),
            &mut c
        ));
        assert!(c.graph);
        assert!(c.content.contains(Path::new("Assets/Plugins/Helper.dll")));

        // Temp/swap files remain ignored.
        let mut c = Changes::default();
        assert!(!classify(
            Path::new("Assets/Scripts/Player.cs.tmp"),
            &notify::EventKind::Create(CreateKind::File),
            &mut c
        ));
        assert!(!classify(
            Path::new("Assets/Scripts/Player.cs.swp"),
            &notify::EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            &mut c
        ));
        assert!(c.is_empty());

        // Directory rename/remove -> graph AND content; directory create -> content only.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/NewFolder"),
            &notify::EventKind::Create(CreateKind::Folder),
            &mut c
        ));
        assert!(!c.graph);
        assert!(c.content.contains(Path::new("Assets/NewFolder")));

        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/RenamedScriptsFolder"),
            &notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            &mut c
        ));
        assert!(c.graph);
        assert!(c.content.contains(Path::new("Assets/RenamedScriptsFolder")));

        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/RemovedScriptsFolder"),
            &notify::EventKind::Remove(RemoveKind::Folder),
            &mut c
        ));
        assert!(c.graph);
        assert!(c.content.contains(Path::new("Assets/RemovedScriptsFolder")));

        // Dot-named directories (e.g., `Assets/Plugins/com.vendor.pkg`) must also invalidate the
        // compilation graph on Remove(Folder) and on Rename when the directory exists on disk.
        let mut c = Changes::default();
        assert!(classify(
            Path::new("Assets/Plugins/com.vendor.pkg"),
            &notify::EventKind::Remove(RemoveKind::Folder),
            &mut c
        ));
        assert!(c.graph);
        assert!(
            c.content
                .contains(Path::new("Assets/Plugins/com.vendor.pkg"))
        );

        let tmp_dir =
            std::env::temp_dir().join(format!("unbound_watch_dotdir_{}", std::process::id()));
        let dot_dir = tmp_dir.join("com.vendor.pkg");
        std::fs::create_dir_all(&dot_dir).unwrap();
        let mut c = Changes::default();
        let classified = classify(
            &dot_dir,
            &notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            &mut c,
        );
        let _ = std::fs::remove_dir_all(&tmp_dir);
        assert!(classified);
        assert!(c.graph);
        assert!(c.content.contains(&dot_dir));
    }

    #[test]
    fn accumulator_retains_events_while_blocked_and_acks_only_compiled_snapshot() {
        let mut acc = PendingChangeAccumulator::new();
        assert!(acc.is_empty());

        let mut script_edit = Changes::default();
        script_edit.scripts.insert(PathBuf::from("Assets/A.cs"));
        let mut asset_edit = Changes::default();
        asset_edit.content.insert(PathBuf::from("Assets/Tex.png"));

        // Edits arrive while Play/Pause blocks application.
        acc.record_changes(&script_edit);
        acc.record_changes(&asset_edit);
        let blocked = acc.plan_edit_actions(false);
        assert!(!blocked.compile);
        assert!(!blocked.refresh_assets);
        assert!(acc.needs_compile());
        assert!(acc.has_pending_assets());

        // Exiting Play immediately exposes both without a second write.
        let ready = acc.plan_edit_actions(true);
        assert!(ready.compile);
        assert!(ready.refresh_assets);
        assert!(!ready.force_reload);

        // Mid-compile edit arrives before ack_compile(ready.snapshot, true).
        acc.record_changes(&script_edit);
        acc.ack_assets(ready.snapshot);
        acc.ack_compile(ready.snapshot, true);

        // Asset refresh is satisfied, but the mid-compile script edit MUST remain pending!
        assert!(!acc.has_pending_assets());
        assert!(acc.needs_compile());

        let second = acc.plan_edit_actions(true);
        assert!(second.compile);
        acc.ack_compile(second.snapshot, true);
        assert!(acc.is_empty());
    }
}
