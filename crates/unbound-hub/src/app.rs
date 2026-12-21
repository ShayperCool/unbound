use crate::{
    Options,
    launch::{Decision, Event, PackageReview, Request, Session},
    settings::Settings,
    task::{Progress, Task},
    widgets::{
        self, ACTION, CONTROL, GAP, Icon, Kind, Style, WIDE_ACTION, bold, bytes, choice, click,
        columns, panel, right_action, text, title,
    },
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Id, Layout, Popup, Rect, RichText, ScrollArea,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use unbound_hub::{
    distribution::{self, Catalog, Engine, Release},
    modules, packages,
};
use unbound_project::{
    PackageProvider as Mode,
    launcher::{self, ProjectEntry, ProjectTemplate, ProjectsStore},
};

mod dialogs;
mod projects;
mod tabs;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Projects,
    Engines,
    Downloads,
    Settings,
}

#[derive(Clone)]
enum Job {
    Engine(Release),
    Hub(Release),
    Import(PathBuf),
    Remove(Engine),
}

impl Job {
    fn name(&self) -> String {
        match self {
            Self::Engine(r) => format!("Unbound {}", r.version),
            Self::Hub(r) => format!("Unbound Hub {}", r.version),
            Self::Import(p) => format!("Locate engine · {}", p.display()),
            Self::Remove(e) => format!("Remove Unbound {}", e.version),
        }
    }

    fn start(&self) -> Task<()> {
        let job = self.clone();
        Task::start("Preparing", move |status| {
            let report = |s: &str, n, t| status.report(s, n, t);
            match job {
                Self::Engine(r) => {
                    distribution::install(&r, &report, &status.cancelled)?;
                }
                Self::Hub(r) => distribution::stage_hub(&r, &report, &status.cancelled)?,
                Self::Import(p) => {
                    distribution::import(&p)?;
                }
                Self::Remove(e) => distribution::remove(&e)?,
            }
            Ok(())
        })
    }
}

struct History {
    label: String,
    result: String,
    retry: Option<Job>,
    failed: bool,
}

struct Form {
    create: bool,
    relocate: Option<PathBuf>,
    chosen: bool,
    name: String,
    folder: String,
    version: Option<String>,
    template: ProjectTemplate,
    error: Option<String>,
    focus: bool,
}

struct AndroidLicenseConsent {
    target: String,
    display_name: String,
    accepted: bool,
}

struct ModulesDialog {
    engine: Engine,
    report: Option<modules::ModulesStatusReport>,
    loading: Option<Task<modules::ModulesStatusReport>>,
    operation: Option<(String, Task<()>)>,
    error: Option<String>,
    consent: Option<AndroidLicenseConsent>,
}

impl ModulesDialog {
    fn open(engine: Engine) -> Self {
        let mut dialog = Self {
            engine,
            report: None,
            loading: None,
            operation: None,
            error: None,
            consent: None,
        };
        dialog.refresh();
        dialog
    }

    fn refresh(&mut self) {
        self.error = None;
        self.refresh_keeping_error();
    }

    fn refresh_keeping_error(&mut self) {
        if self.loading.is_some() || self.operation.is_some() {
            return;
        }
        let engine = self.engine.clone();
        self.loading = Some(Task::start("Checking modules", move |_| {
            modules::list(&engine)
        }));
    }

    fn start_install(
        &mut self,
        target: String,
        display_name: String,
        accept_android_license: bool,
    ) {
        if self.operation.is_some() {
            return;
        }
        self.error = None;
        let engine = self.engine.clone();
        let label = format!("Install {display_name}");
        let target_arg = target.clone();
        self.operation = Some((
            label,
            Task::start(&format!("Installing {display_name}"), move |status| {
                modules::install(
                    &engine,
                    &target_arg,
                    accept_android_license,
                    &mut |ev| {
                        let stage = if ev.message.trim().is_empty() {
                            format!("{} · {}", ev.target, ev.stage)
                        } else {
                            ev.message.clone()
                        };
                        status.report(
                            &stage,
                            ev.bytes_downloaded.unwrap_or(0),
                            ev.total_bytes.unwrap_or(0),
                        );
                    },
                    &status.cancelled,
                )
            }),
        ));
    }

    fn start_remove(&mut self, target: String, display_name: String) {
        if self.operation.is_some() {
            return;
        }
        self.error = None;
        let engine = self.engine.clone();
        let label = format!("Remove {display_name}");
        let target_arg = target.clone();
        self.operation = Some((
            label,
            Task::start(&format!("Removing {display_name}"), move |status| {
                modules::remove(
                    &engine,
                    &target_arg,
                    &mut |ev| {
                        let stage = if ev.message.trim().is_empty() {
                            format!("{} · {}", ev.target, ev.stage)
                        } else {
                            ev.message.clone()
                        };
                        status.report(
                            &stage,
                            ev.bytes_downloaded.unwrap_or(0),
                            ev.total_bytes.unwrap_or(0),
                        );
                    },
                    &status.cancelled,
                )
            }),
        ));
    }
}

enum Dialog {
    Form(Form),
    RemoveProject(ProjectEntry),
    RemoveEngine(Engine),
    Modules(ModulesDialog),
    Opening,
    Gate(Event),
    Error {
        title: String,
        message: String,
        project: Option<PathBuf>,
    },
}

enum Picker {
    Project,
    Engine,
    References,
    Settings,
}

struct Hub {
    instance: Option<crate::instance::Instance>,
    assets: widgets::Assets,
    style: Style,
    store: ProjectsStore,
    prefs: Settings,
    selected: Option<PathBuf>,
    reveal_selection: bool,
    search: String,
    page: Page,
    dialog: Option<Dialog>,
    errors: VecDeque<Dialog>,
    picker: Option<(Picker, Task<Option<PathBuf>>)>,
    query: Option<Task<Vec<Engine>>>,
    engines: Vec<Engine>,
    catalog: Catalog,
    check: Option<Task<Catalog>>,
    package_check: Option<Task<()>>,
    checked: Instant,
    catalog_error: Option<String>,
    package_error: Option<String>,
    staged: Option<String>,
    queue: VecDeque<Job>,
    active: Option<(Job, Task<()>)>,
    history: VecDeque<History>,
    opening: Option<Session>,
    editors: Vec<Session>,
    failures: BTreeMap<PathBuf, String>,
    log: bool,
    remember: bool,
    options: Options,
    frames: u32,
    waiting_capture: bool,
    scanned: bool,
    missing: BTreeMap<PathBuf, bool>,
    refreshed: Instant,
}

fn name(mode: Mode) -> &'static str {
    match mode {
        Mode::Unbound => "Unbound",
        Mode::Hybrid => "Hybrid",
        Mode::Unity => "Unity",
    }
}

fn providers(ui: &mut Ui, mode: Mode) -> Option<Mode> {
    [Mode::Unbound, Mode::Hybrid, Mode::Unity]
        .into_iter()
        .find(|m| choice(ui, *m == mode, name(*m)))
}

impl Hub {
    fn new(
        ctx: &egui::Context,
        options: Options,
        warning: Option<String>,
        instance: crate::instance::Instance,
        prefs: Settings,
        recovery: Option<String>,
    ) -> Self {
        let mut hub = Self::from_settings(ctx, options, prefs, ProjectsStore::load_default());
        hub.instance = Some(instance);
        if let Some(message) = recovery {
            hub.error("Recovered Hub settings", message);
        }
        hub.catalog = distribution::catalog(false).unwrap_or_default();
        hub.staged = distribution::staged_version();
        if let Some(message) = warning {
            hub.error("Hub update rolled back", message);
        }
        hub.refresh_paths();
        hub.scan();
        hub.refresh();
        hub
    }

    fn from_settings(
        ctx: &egui::Context,
        options: Options,
        mut prefs: Settings,
        mut store: ProjectsStore,
    ) -> Self {
        let assets = widgets::Assets::new(ctx);
        if let Some(theme) = &options.theme {
            prefs.light = theme.eq_ignore_ascii_case("light");
        }
        let style = Style::new(ctx, &assets, prefs.light);

        if prefs.alphabetical {
            store.sort_by_name();
        } else {
            store.sort_by_recent();
        }
        let selected = store.projects.first().map(|p| p.path.clone());
        Self {
            instance: None,
            assets,
            style,
            store,
            prefs,
            selected,
            reveal_selection: true,
            search: String::new(),
            page: Page::Projects,
            dialog: None,
            errors: VecDeque::new(),
            picker: None,
            query: None,
            engines: vec![],
            catalog: Catalog::default(),
            check: None,
            package_check: None,
            checked: Instant::now(),
            catalog_error: None,
            package_error: None,
            staged: None,
            queue: VecDeque::new(),
            active: None,
            history: VecDeque::new(),
            opening: None,
            editors: vec![],
            failures: BTreeMap::new(),
            log: false,
            remember: false,
            options,
            frames: 0,
            waiting_capture: false,
            scanned: false,
            missing: BTreeMap::new(),
            refreshed: Instant::now(),
        }
    }

    fn refresh_paths(&mut self) {
        self.missing = self
            .store
            .projects
            .iter()
            .map(|p| (p.path.clone(), !p.exists_on_disk()))
            .collect();
        self.refreshed = Instant::now();
    }

    fn save(&mut self) {
        if let Err(e) = self.prefs.save(&Settings::path()) {
            self.error("Could not save preferences", format!("{e:#}"));
        }
    }
    fn save_store(&mut self) {
        if self.prefs.alphabetical {
            self.store.sort_by_name();
        } else {
            self.store.sort_by_recent();
        }
        if let Err(e) = self.store.save_default() {
            self.error("Could not save projects", format!("{e:#}"));
        }
    }
    fn error(&mut self, title: &str, message: String) {
        self.errors.push_back(Dialog::Error {
            title: title.into(),
            message,
            project: None,
        });
    }

    fn scan(&mut self) {
        self.query = Some(Task::start("Looking for installed engines", |_| {
            distribution::engines()
        }));
    }

    fn refresh(&mut self) {
        self.checked = Instant::now();
        if self.check.is_none() {
            self.check = Some(Task::start("Checking for updates", |_| {
                distribution::catalog(true)
            }));
        }
        if self.package_check.is_none() {
            self.package_check = Some(Task::start("Checking package catalog", |_| {
                packages::refresh_index()
            }));
        }
    }

    fn default_version(&self) -> Option<String> {
        self.prefs
            .default_engine
            .as_ref()
            .filter(|v| {
                self.engines
                    .iter()
                    .any(|e| e.protocol == 1 && &e.version == *v)
            })
            .cloned()
            .or_else(|| {
                self.engines
                    .iter()
                    .find(|e| e.protocol == 1)
                    .map(|e| e.version.clone())
            })
    }

    fn enqueue(&mut self, job: Job) {
        let key = job.name();
        if !self.queue.iter().any(|j| j.name() == key)
            && !self.active.as_ref().is_some_and(|(j, _)| j.name() == key)
        {
            self.queue.push_back(job);
        }
    }

    fn open(&mut self, path: &Path) {
        if self.opening.is_some() || self.editors.iter().any(|e| e.request.path == path) {
            return;
        }
        let prefs = self.prefs.preferences(path);
        let Some(engine) = self
            .engines
            .iter()
            .find(|e| Some(&e.version) == prefs.version.as_ref() && e.protocol == 1)
        else {
            self.page = Page::Engines;
            return;
        };
        let request = Request {
            path: path.to_owned(),
            engine: engine.clone(),
            mode: prefs.provider.unwrap_or(self.prefs.provider),
            approval: prefs.approval,
            unity: self.store.custom_unity_path.clone(),
            theme: self.options.theme.clone(),
        };
        self.selected = Some(path.to_owned());
        self.failures.remove(path);
        self.log = false;
        self.remember = false;
        self.opening = Some(Session::start(request));
        self.dialog = Some(Dialog::Opening);
    }

    fn pick(&mut self, kind: Picker) {
        if self.picker.is_some() {
            return;
        }
        let prompt = match kind {
            Picker::Project => "Choose project folder",
            Picker::Engine => "Choose Unbound engine folder",
            _ => "Choose Unity installation",
        };
        self.picker = Some((
            kind,
            Task::start("Choose folder", move |_| {
                launcher::pick_folder_native(prompt)
            }),
        ));
    }

    fn answer(&mut self, answer: Decision) {
        if let Some(session) = &self.opening {
            self.dialog = Some(Dialog::Opening);
            self.remember = false;
            session.answer(answer);
        }
    }

    fn poll_picker(&mut self) {
        let Some(result) = self.picker.as_ref().and_then(|(_, t)| t.poll()) else {
            return;
        };
        let (kind, _) = self.picker.take().unwrap();
        let path = match result {
            Ok(Some(p)) => p,
            Ok(None) => return,
            Err(e) => {
                if let Some(Dialog::Form(form)) = &mut self.dialog {
                    form.error = Some(format!("{e:#}"));
                } else if let Some(Dialog::Gate(Event::References { plan, .. })) = &mut self.dialog
                {
                    *plan = Err(e);
                } else {
                    self.error("Could not open the folder picker", format!("{e:#}"));
                }
                return;
            }
        };
        match kind {
            Picker::Project => {
                if let Some(Dialog::Form(f)) = &mut self.dialog {
                    f.folder = path.to_string_lossy().into_owned();
                    f.error = None;
                }
            }
            Picker::Engine => {
                self.enqueue(Job::Import(path));
                self.page = Page::Downloads;
            }
            Picker::References => self.answer(Decision::Locate(path)),
            Picker::Settings => {
                match unbound_project::UnityInstall::at(
                    &path,
                    unbound_compat::DEFAULT_RELEASE.parse().unwrap(),
                ) {
                    Ok(_) => {
                        self.store.custom_unity_path = Some(launcher::canonical_clean(&path));
                        self.save_store();
                    }
                    Err(e) => self.error("Invalid Unity installation", format!("{e:#}")),
                }
            }
        }
    }

    fn poll_launch(&mut self) {
        let mut i = 0;
        while i < self.editors.len() {
            if let Some(result) = self.editors[i].task.poll() {
                let editor = self.editors.remove(i);
                if let Err(e) = result {
                    self.failure(&editor, format!("{e:#}"));
                }
            } else {
                i += 1;
            }
        }
        let Some(mut session) = self.opening.take() else {
            return;
        };
        let path = session.request.path.clone();
        while let Ok(event) = session.events.try_recv() {
            match event {
                Event::Ready => {
                    session.ready = true;
                    self.dialog = None;
                    if let Err(message) = self.store.record_opened(&path) {
                        self.error("Could not update recent projects", message);
                    }
                    self.save_store();
                    self.reveal_selection = true;
                    self.history.push_front(History {
                        label: format!("{} · Launch", file_name(&path)),
                        result: "Editor ready".into(),
                        failed: false,
                        retry: None,
                    });
                }
                Event::Located(folder) => {
                    self.store.custom_unity_path = Some(folder);
                    self.save_store();
                }
                Event::Remember(mode, fingerprint) => {
                    let p = self.prefs.project(&path);
                    p.provider = Some(mode);
                    p.approval = Some(fingerprint);
                    self.save();
                }
                Event::Forget => {
                    self.prefs.project(&path).approval = None;
                    self.save();
                }
                other => {
                    if !session.task.cancelling() {
                        self.dialog = Some(Dialog::Gate(other));
                    }
                }
            }
        }
        if session.ready {
            self.editors.push(session);
        } else if let Some(result) = session.task.poll() {
            self.dialog = None;
            if let Err(e) = result
                && !session.task.cancelling()
            {
                self.failure(&session, format!("{e:#}"));
            }
        } else {
            self.opening = Some(session);
        }
    }

    fn failure(&mut self, session: &Session, reason: String) {
        let path = &session.request.path;
        let progress = session.task.reporter.snapshot();
        let label = if session.ready {
            "Editor closed unexpectedly"
        } else {
            "Could not open project"
        };
        self.failures.insert(path.clone(), progress.stage.clone());
        let message = format!(
            "{} · Unbound {}\n{}\n\n{}\n\nLaunch log\n{}",
            file_name(path),
            session.request.engine.version,
            progress.stage,
            reason,
            progress.history.join("\n")
        );
        self.history.push_front(History {
            label: file_name(path),
            result: message.clone(),
            retry: None,
            failed: true,
        });
        self.errors.push_back(Dialog::Error {
            title: label.into(),
            message,
            project: Some(path.clone()),
        });
    }

    fn open_modules(&mut self, engine: Engine) {
        self.dialog = Some(Dialog::Modules(ModulesDialog::open(engine)));
    }

    fn poll_modules(&mut self) {
        let Some(Dialog::Modules(m)) = &mut self.dialog else {
            return;
        };
        if let Some(result) = m.loading.as_ref().and_then(Task::poll) {
            m.loading = None;
            match result {
                Ok(report) => {
                    m.report = Some(report);
                }
                Err(e) => {
                    m.error = Some(format!("{e:#}"));
                }
            }
        }
        if let Some(result) = m.operation.as_ref().and_then(|(_, t)| t.poll()) {
            let (label, task) = m.operation.take().unwrap();
            let engine_version = m.engine.version.clone();
            match result {
                Ok(()) => {
                    m.refresh();
                    self.history.push_front(History {
                        label: format!("Unbound {engine_version} · {label}"),
                        result: "Complete".into(),
                        retry: None,
                        failed: false,
                    });
                }
                Err(_) if task.cancelling() => {
                    m.refresh_keeping_error();
                    self.history.push_front(History {
                        label: format!("Unbound {engine_version} · {label}"),
                        result: "Cancelled".into(),
                        retry: None,
                        failed: false,
                    });
                }
                Err(e) => {
                    let message = format!("{e:#}");
                    m.error = Some(message.clone());
                    m.refresh_keeping_error();
                    self.history.push_front(History {
                        label: format!("Unbound {engine_version} · {label}"),
                        result: message,
                        retry: None,
                        failed: true,
                    });
                }
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_picker();
        self.poll_launch();
        self.poll_modules();
        if self.checked.elapsed() >= Duration::from_secs(12 * 3600) {
            self.refresh();
        }
        if self.refreshed.elapsed() >= Duration::from_secs(15) {
            self.refresh_paths();
        }
        if let Some(result) = self.query.as_ref().and_then(Task::poll) {
            self.query = None;
            self.scanned = true;
            match result {
                Ok(engines) => {
                    self.engines = engines;
                    if let Some(v) = self.default_version() {
                        let change = self.prefs.pin_unassigned(&self.store, &v);
                        if self.prefs.default_engine.as_ref() != Some(&v) || change {
                            self.prefs.default_engine = Some(v);
                            self.save();
                        }
                    }
                }
                Err(e) => self.error("Could not find installed engines", format!("{e:#}")),
            }
        }
        if let Some(result) = self.package_check.as_ref().and_then(Task::poll) {
            self.package_check = None;
            self.package_error = result.err().map(|e| format!("{e:#}"));
        }
        if self.query.is_none()
            && let Some(result) = self.check.as_ref().and_then(Task::poll)
        {
            self.check = None;
            match result {
                Ok(catalog) => {
                    self.catalog_error = None;
                    self.catalog = catalog;
                    if self.prefs.auto_hub
                        && let Some(r) = &self.catalog.hub
                        && self.staged.as_ref() != Some(&r.version)
                        && distribution::failed_version().as_ref() != Some(&r.version)
                    {
                        self.enqueue(Job::Hub(r.clone()));
                    }
                    if self.prefs.auto_engine
                        && let Some(r) = self.catalog.engines.first()
                        && self.engines.iter().all(|e| {
                            semver::Version::parse(&e.version).ok()
                                < semver::Version::parse(&r.version).ok()
                        })
                    {
                        self.enqueue(Job::Engine(r.clone()));
                    }
                }
                Err(e) => self.catalog_error = Some(format!("{e:#}")),
            }
        }
        if let Some(result) = self.active.as_ref().and_then(|(_, t)| t.poll()) {
            let (job, work) = self.active.take().unwrap();
            let label = job.name();
            let (result, retry, failed) = match result {
                Ok(()) => {
                    let result = if matches!(job, Job::Hub(_)) {
                        self.staged = distribution::staged_version();
                        "Ready on next launch"
                    } else {
                        self.scan();
                        "Complete"
                    };
                    (result.into(), None, false)
                }
                Err(_) if work.cancelling() => ("Cancelled".into(), Some(job), false),
                Err(e) => (format!("{e:#}"), Some(job), true),
            };
            self.history.push_front(History {
                label,
                result,
                retry,
                failed,
            });
        }
        if self.active.is_none()
            && let Some(job) = self.queue.pop_front()
        {
            let task = job.start();
            self.active = Some((job, task));
        }
        self.history.truncate(60);
        if self.dialog.is_none() {
            self.dialog = self.errors.pop_front();
        }
        let modules_busy = matches!(
            &self.dialog,
            Some(Dialog::Modules(m)) if m.loading.is_some() || m.operation.is_some()
        );
        let busy = self.query.is_some()
            || self.check.is_some()
            || self.package_check.is_some()
            || self.picker.is_some()
            || self.opening.is_some()
            || self.active.is_some()
            || modules_busy;
        ctx.request_repaint_after(Duration::from_millis(if busy {
            70
        } else if self.editors.is_empty() {
            10000
        } else {
            750
        }));
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl eframe::App for Hub {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self
            .instance
            .as_ref()
            .is_some_and(|instance| instance.activation_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.page = Page::Projects;
        }
        // The editor can cover the Hub as soon as its window opens. Launch events
        // and queued downloads must advance even when eframe skips painting.
        self.poll(ctx);
        ctx.request_repaint_after(Duration::from_millis(600));
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.draw(ui);
        self.show_dialog(&ctx);
        if ctx.will_discard() {
            return;
        }
        self.frames += 1;
        if self.frames == 1 {
            ctx.request_repaint();
        }
        if self.frames == 2
            && let Err(e) = distribution::ready()
        {
            self.error("Could not activate Hub update", format!("{e:#}"));
        }
        if self.options.frames.is_some() || self.options.screenshot.is_some() {
            if self.options.screenshot.is_some()
                && self.scanned
                && let Ok(view) = std::env::var("UNBOUND_HUB_SCREENSHOT_VIEW")
            {
                match view.as_str() {
                    "engines" => {
                        self.page = Page::Engines;
                    }
                    "modules" | "android-eula" => {
                        self.page = Page::Engines;
                        if self.dialog.is_none()
                            && let Some(engine) =
                                self.engines.iter().find(|e| e.supports_modules).cloned()
                        {
                            self.open_modules(engine);
                        }
                        if view == "android-eula"
                            && let Some(Dialog::Modules(m)) = &mut self.dialog
                            && m.report.is_some()
                            && m.consent.is_none()
                        {
                            m.consent = Some(AndroidLicenseConsent {
                                target: "android-sdk".into(),
                                display_name: "Android SDK".into(),
                                accepted: false,
                            });
                        }
                    }
                    _ => {}
                }
            }
            let modules_ready = !matches!(
                &self.dialog,
                Some(Dialog::Modules(m)) if m.loading.is_some()
            );
            if self.frames >= self.options.frames.unwrap_or(4).max(2)
                && self.scanned
                && modules_ready
            {
                if let Some(path) = self.options.screenshot.take() {
                    self.waiting_capture = true;
                    let ctx = ctx.clone();
                    ui.ctx().request_screenshot(move |image| {
                        let rgba: Vec<_> =
                            image.pixels().iter().flat_map(|c| c.to_array()).collect();
                        if let Err(err) = image::save_buffer(
                            &path,
                            &rgba,
                            image.width() as u32,
                            image.height() as u32,
                            image::ColorType::Rgba8,
                        ) {
                            eprintln!("Could not write {}: {err}", path.display());
                            std::process::exit(1);
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    });
                } else if !self.waiting_capture {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            ctx.request_repaint();
        }
    }
}

pub(super) fn run(
    options: Options,
    warning: Option<String>,
    instance: crate::instance::Instance,
    prefs: Settings,
    recovery: Option<String>,
) -> anyhow::Result<()> {
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Unbound Hub")
            .with_inner_size([1160., 760.])
            .with_min_inner_size([700., 480.])
            .with_icon(widgets::brand()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Unbound Hub",
        native,
        Box::new(|cc| {
            Ok(Box::new(Hub::new(
                &cc.egui_ctx,
                options,
                warning,
                instance,
                prefs,
                recovery,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
#[test]
fn hub_tabs_and_input_controls_are_monochrome_in_both_themes() {
    for light in [false, true] {
        let ctx = egui::Context::default();
        let mut hub = Hub::from_settings(
            &ctx,
            Options::default(),
            Settings {
                light,
                ..Default::default()
            },
            ProjectsStore::default(),
        );
        let accent = if light {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        assert_eq!(hub.style.accent, accent);
        assert_eq!(ctx.global_style().visuals.text_cursor.stroke.color, accent);
        for page in [
            Page::Projects,
            Page::Engines,
            Page::Downloads,
            Page::Settings,
        ] {
            hub.page = page;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1160., 760.))),
                    ..Default::default()
                },
                |ui| hub.draw(ui),
            );
            output.textures_delta.clear();
            for item in ctx.tessellate(output.shapes, output.pixels_per_point) {
                if let egui::epaint::Primitive::Mesh(mesh) = item.primitive {
                    for v in mesh.vertices {
                        let c = v.color;
                        assert!(
                            c.r() == c.g() && c.g() == c.b(),
                            "unexpected color {c:?} at {:?}",
                            v.pos
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn hidden_hub_processes_launch_results_without_a_paint_pass() {
    use eframe::App;
    let ctx = egui::Context::default();
    let mut hub = Hub::from_settings(
        &ctx,
        Options::default(),
        Settings::default(),
        ProjectsStore::default(),
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("missing-project");
    hub.opening = Some(Session::start(Request {
        path: path.clone(),
        engine: Engine {
            executable: temp.path().join("missing-engine"),
            version: "1.0.0".into(),
            managed: false,
            protocol: 1,
            supports_modules: false,
        },
        unity: None,
        mode: Mode::Unbound,
        theme: None,
        approval: None,
    }));
    hub.dialog = Some(Dialog::Opening);
    let mut frame = eframe::Frame::_new_kittest();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(true);
    let deadline = Instant::now() + Duration::from_secs(3);
    while hub.opening.is_some() && Instant::now() < deadline {
        let _ = ctx.run_logic(&input, |ctx| hub.logic(ctx, &mut frame));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(hub.opening.is_none());
    assert!(hub.failures.contains_key(&path));
    assert!(matches!(hub.dialog, Some(Dialog::Error { .. })));
}

#[cfg(test)]
mod layout_tests;
