use super::*;

fn project_folder(raw: &str) -> anyhow::Result<PathBuf> {
    let input = launcher::sanitize_user_path(raw);
    let Ok(suffix) = input.strip_prefix("~") else {
        return Ok(input);
    };
    let home = std::env::home_dir()
        .ok_or_else(|| anyhow::anyhow!("Home folder unavailable. Enter an absolute path."))?;
    Ok(home.join(suffix))
}

fn failure_summary(message: &str, project: &Path) -> String {
    let details = message.split_once("\n\n").map_or(message, |(_, rest)| rest);
    let diagnostic = details
        .lines()
        .find(|line| line.contains(": CS") || line.contains("error CS"))
        .or_else(|| {
            details.lines().find(|line| {
                line.starts_with("Error:")
                    || line.contains("panicked at")
                    || line.contains(" ERROR ")
            })
        })
        .unwrap_or_else(|| details.lines().next().unwrap_or("Editor failed to start."));
    diagnostic.trim().replace(
        &format!("{}{}", project.display(), std::path::MAIN_SEPARATOR),
        "",
    )
}

fn footer(ui: &mut Ui, body: impl FnOnce(&mut Ui, f32)) {
    ui.add_space(6.);
    ui.separator();
    ui.add_space(2.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), CONTROL),
        Layout::right_to_left(Align::Center),
        |ui| {
            let width = columns(ui.available_width(), 3);
            body(ui, width);
        },
    );
}

fn select(ui: &mut Ui, t: Style, key: &str, value: &str, items: impl FnOnce(&mut Ui)) {
    ui.label(title(key, 15.));
    let (_, r) = ui.allocate_space(vec2(ui.available_width(), CONTROL));
    t.dropdown(ui, r, key, value, items);
}

fn scroll(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .auto_shrink([false, true])
        .max_height((ui.ctx().content_rect().height() - 240.).clamp(120., 390.))
        .show(ui, body);
}

fn update_library(
    store: &mut ProjectsStore,
    settings: &mut Settings,
    path: &Path,
    relocate: Option<&Path>,
    version: Option<String>,
    chosen: bool,
) -> anyhow::Result<()> {
    let mut incoming = launcher::inspect_unity_project(path).map_err(anyhow::Error::msg)?;
    if let Some(old) = relocate
        && old != path
    {
        anyhow::ensure!(
            !store.projects.iter().any(|p| p.path == path),
            "This project is already in the list."
        );
        let row = store
            .projects
            .iter_mut()
            .find(|p| p.path == old)
            .ok_or_else(|| anyhow::anyhow!("The original entry was removed."))?;
        incoming.last_opened_unix = row.last_opened_unix;
        incoming.pinned = row.pinned;
        *row = incoming;
        let mut preferences = settings.projects.remove(old).unwrap_or_default();
        preferences.approval = None;
        settings.projects.insert(path.to_path_buf(), preferences);
    } else if let Some(row) = store.projects.iter_mut().find(|p| p.path == path) {
        incoming.last_opened_unix = row.last_opened_unix;
        incoming.pinned = row.pinned;
        *row = incoming;
    } else {
        incoming.last_opened_unix = 0;
        store.projects.push(incoming);
    }
    let pref = settings.project(path);
    if (chosen || pref.version.is_none())
        && let Some(version) = version
    {
        pref.set_engine(version);
    }
    Ok(())
}

impl Hub {
    pub(super) fn locate(&mut self, project: &ProjectEntry) {
        self.form(false);
        if let Some(Dialog::Form(f)) = &mut self.dialog {
            f.relocate = Some(project.path.clone());
            f.version = self
                .prefs
                .preferences(&project.path)
                .version
                .or_else(|| f.version.clone());
        }
    }

    pub(super) fn form(&mut self, create: bool) {
        self.dialog = Some(Dialog::Form(Form {
            create,
            relocate: None,
            chosen: false,
            name: String::new(),
            folder: String::new(),
            version: self.default_version(),
            template: ProjectTemplate::default(),
            error: None,
            focus: true,
        }));
    }

    fn add(&mut self, f: &Form, open: bool) -> anyhow::Result<()> {
        let mut path = project_folder(&f.folder)?;
        anyhow::ensure!(!path.as_os_str().is_empty(), "Choose a folder first.");
        if f.create {
            path = launcher::scaffold_project(
                &path,
                &f.name,
                unbound_compat::DEFAULT_RELEASE,
                f.template,
            )?;
        }
        let path = launcher::canonical_clean(&path);
        let mut next = self.store.clone();
        let mut prefs = self.prefs.clone();
        update_library(
            &mut next,
            &mut prefs,
            &path,
            f.relocate.as_deref(),
            f.version.clone().or_else(|| self.default_version()),
            f.chosen,
        )?;
        if prefs.alphabetical {
            next.sort_by_name();
        } else {
            next.sort_by_recent();
        }
        next.save_default()?;
        self.store = next;
        self.prefs = prefs;
        self.save();
        if let Some(previous) = &f.relocate {
            self.failures.remove(previous);
        }
        self.refresh_paths();
        self.selected = Some(path.clone());
        self.reveal_selection = true;
        self.search.clear();
        self.page = Page::Projects;
        if open {
            self.open(&path);
        }
        Ok(())
    }

    fn project_form(&mut self, ui: &mut Ui, f: &mut Form) -> bool {
        let t = self.style;
        let mut close = false;
        // Reserve the heading and footer, keeping validation messages scrollable.
        let height = ui.ctx().content_rect().height();
        let available = height - if height < 610. { 166. } else { 214. };
        ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(available)
            .stick_to_bottom(f.error.is_some())
            .show(ui, |ui| {
                if f.create {
                    ui.label(title("Project name", 15.));
                    let res = t.field(ui, &mut f.name, "Project name", ui.available_width());
                    if f.focus {
                        res.request_focus();
                        f.focus = false;
                    }
                    if res.changed() {
                        f.error = None;
                    }
                    select(ui, t, "Template", f.template.title(), |ui| {
                        for template in ProjectTemplate::ALL {
                            if choice(ui, f.template == template, template.title()) {
                                f.template = template;
                            }
                        }
                    });
                    if height >= 520. {
                        ui.label(
                            RichText::new(f.template.description())
                                .size(14.)
                                .color(t.dim),
                        );
                    }
                } else {
                    ui.label(
                        RichText::new(
                            "Choose the project folder containing Assets and ProjectSettings.",
                        )
                        .color(t.soft),
                    );
                    ui.add_space(3.);
                }
                ui.label(title(
                    if f.create {
                        "Location"
                    } else {
                        "Project folder"
                    },
                    15.,
                ));
                ui.horizontal(|ui| {
                    let w = ui.available_width();
                    let res = t.field(
                        ui,
                        &mut f.folder,
                        "Select a folder or paste a path",
                        w - CONTROL - GAP,
                    );
                    if f.focus {
                        res.request_focus();
                        f.focus = false;
                    }
                    if res.changed() {
                        f.error = None;
                    }
                    let (_, rect) = ui.allocate_space(Vec2::splat(CONTROL));
                    if t.icon_button(ui, rect, "Choose folder", Icon::FolderOpen, Kind::Secondary)
                        .clicked()
                    {
                        self.pick(Picker::Project);
                    }
                });
                if !f.chosen && f.relocate.is_none() {
                    f.version = project_folder(&f.folder)
                        .ok()
                        .and_then(|path| self.prefs.preferences(&path).version)
                        .or_else(|| self.default_version());
                }
                if self.engines.iter().any(|e| e.protocol == 1) {
                    let label = f
                        .version
                        .as_ref()
                        .map(|v| format!("Unbound {v}"))
                        .unwrap_or_else(|| "Select version".into());
                    select(ui, t, "Engine", &label, |ui| {
                        for engine in self.engines.iter().filter(|e| e.protocol == 1) {
                            if choice(
                                ui,
                                f.version.as_ref() == Some(&engine.version),
                                &format!("Unbound {}", engine.version),
                            ) {
                                f.version = Some(engine.version.clone());
                                f.chosen = true;
                            }
                        }
                    });
                } else {
                    ui.label(RichText::new("Choose an engine later in Projects.").color(t.dim));
                }
                if let Some(error) = &f.error {
                    ui.horizontal_top(|ui| {
                        let (_, r) = ui.allocate_space(Vec2::splat(18.));
                        t.icon(ui, r.center(), Icon::CircleAlert, 17., t.error);
                        ui.add(egui::Label::new(RichText::new(error).color(t.error)).wrap());
                    });
                }
            });
        let valid = !f.folder.trim().is_empty()
            && (!f.create || !f.name.trim().is_empty())
            && self.picker.is_none();
        let mut submit = None;
        footer(ui, |ui, width| {
            ui.add_enabled_ui(valid, |ui| {
                if !f.create
                    && f.relocate.is_none()
                    && f.version.is_some()
                    && t.action(ui, width, "Add & open", Some(Icon::Play), Kind::Primary)
                {
                    submit = Some(true);
                }
                if t.action(
                    ui,
                    width,
                    if f.create {
                        "Create project"
                    } else if f.relocate.is_some() {
                        "Update location"
                    } else {
                        "Add"
                    },
                    Some(Icon::Plus),
                    if f.create || f.relocate.is_some() || f.version.is_none() {
                        Kind::Primary
                    } else {
                        Kind::Secondary
                    },
                ) {
                    submit = Some(false);
                }
            });
            if t.action(ui, width, "Cancel", None, Kind::Quiet) {
                close = true;
            }
        });
        if let Some(open) = submit {
            match self.add(f, open) {
                Ok(()) => close = true,
                Err(e) => f.error = Some(format!("{e:#}")),
            }
        }
        close
    }

    fn package_prompt(&mut self, ui: &mut Ui, plan: &PackageReview) -> bool {
        let t = self.style;
        let mode = plan.mode;
        let missing = mode == Mode::Unbound;
        if ui.ctx().content_rect().height() >= 610. {
            let hint = if missing {
                "Choose which packages to use for this launch."
            } else {
                "Review the original Unity packages required for this launch."
            };
            ui.label(RichText::new(hint).color(t.soft));
        }
        let mut decided = false;
        ui.horizontal(|ui| {
            let width = columns(ui.available_width(), 2);
            for m in [Mode::Hybrid, Mode::Unity] {
                if t.action(
                    ui,
                    width,
                    name(m),
                    if mode == m { Some(Icon::Check) } else { None },
                    if mode == m {
                        Kind::Selected
                    } else {
                        Kind::Secondary
                    },
                ) && mode != m
                {
                    self.answer(Decision::Choose(m));
                    decided = true;
                }
            }
        });
        ui.label(
            RichText::new(match mode {
                Mode::Unbound => {
                    "Hybrid fills only the gaps. Unity uses originals for all replaceable packages."
                }
                Mode::Hybrid => "Keep compatible Unbound packages and use Unity for the rest.",
                Mode::Unity => "Use original Unity packages for all replaceable dependencies.",
            })
            .size(14.)
            .color(t.dim),
        );
        ScrollArea::vertical()
            .id_salt("package-list")
            .max_height(
                (ui.ctx().content_rect().height()
                    - (if ui.ctx().content_rect().height() < 610. {
                        375.
                    } else {
                        455.
                    }))
                .clamp(72., 244.),
            )
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for notice in &plan.unity {
                    Frame::new()
                        .fill(t.field)
                        .corner_radius(8.)
                        .inner_margin(12.)
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(title(format!("{}  {}", notice.name, notice.version), 15.));
                            ui.label(RichText::new(&notice.reason).color(t.soft).size(14.));
                            if !notice.source.is_empty() {
                                let size = notice
                                    .size
                                    .map(|size| format!(" · {}", bytes(size)))
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("{}{size}", notice.source))
                                        .color(t.dim)
                                        .size(13.),
                                );
                            }
                            if !notice.license_url.is_empty() {
                                ui.hyperlink_to(&notice.license, &notice.license_url);
                            }
                        });
                }
            });
        if !missing {
            ui.label("The listed Unity packages are subject to their own licenses and applicable Unity terms.");
            ui.horizontal(|ui| {
                ui.hyperlink_to(
                    "Review licenses",
                    "https://docs.unity.com/en-us/engine/6000.0/manual/packages-list/upm-ui-window/upm-ui-details",
                );
                ui.hyperlink_to(
                    "Unity Terms of Service",
                    "https://unity.com/legal/terms-of-service",
                );
            });
            ui.checkbox(&mut self.remember, "Remember for this project");
        }
        let mut cancel = false;
        footer(ui, |ui, width| {
            ui.add_enabled_ui(!missing, |ui| {
                let label = if missing {
                    "Continue".into()
                } else {
                    format!("Continue with {}", name(mode))
                };
                if t.action(ui, width, &label, None, Kind::Primary) && !missing && !decided {
                    self.answer(Decision::Approve {
                        fingerprint: plan.fingerprint.clone(),
                        remember: self.remember,
                    });
                    decided = true;
                }
            });
            cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
        });
        if cancel {
            self.cancel_open();
        }
        cancel || decided
    }

    fn cancel_open(&mut self) {
        if let Some(session) = &self.opening {
            session.task.cancel();
            self.dialog = Some(Dialog::Opening);
        }
    }

    pub(super) fn show_dialog(&mut self, ctx: &egui::Context) -> Option<Rect> {
        let mut dialog = self.dialog.take()?;
        let t = self.style;
        let mut close = false;
        let mut cancel = false;
        let progress = matches!(dialog, Dialog::Opening)
            || matches!(&dialog, Dialog::Modules(m) if m.operation.is_some());
        let label = match &dialog {
            Dialog::Opening => "Opening project".into(),
            Dialog::Modules(m) => {
                if m.consent.is_some() {
                    "Google Android SDK License".into()
                } else {
                    format!("Modules · Unbound {}", m.engine.version)
                }
            }
            Dialog::Gate(Event::Runtime(_)) => ".NET 10 Runtime required".into(),
            Dialog::Gate(Event::References { .. }) => "Unity reference files required".into(),
            Dialog::Gate(Event::Packages(p)) if p.mode == Mode::Unbound => {
                "Some Unbound replacements are unavailable".into()
            }
            Dialog::Gate(_) => "Review Unity packages".into(),
            Dialog::Error { title, .. } => title.clone(),
            Dialog::RemoveProject(_) => "Remove from projects?".into(),
            Dialog::RemoveEngine(e) => if e.managed {
                "Uninstall engine?"
            } else {
                "Forget engine location?"
            }
            .into(),
            Dialog::Form(f) => if f.relocate.is_some() {
                "Locate project"
            } else if f.create {
                "New project"
            } else {
                "Add project"
            }
            .into(),
        };
        let id = Id::unique(("Hub dialog", &label));
        let compact = ctx.content_rect().height() < 610.;
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).fade_in(false))
            .backdrop_color(Color32::from_black_alpha(160))
            .frame(
                Frame::new()
                    .fill(t.base)
                    .stroke(Stroke::new(1., t.edge))
                    .corner_radius(14.)
                    .inner_margin(if compact { 16. } else { 24. }),
            )
            .show(ctx, |ui| {
                if compact {
                    ui.spacing_mut().item_spacing.y = 5.;
                }
                let width: f32 = match &dialog {
                    Dialog::Modules(m) if m.consent.is_none() => {
                        if ctx.content_rect().width() >= 960. {
                            960.
                        } else {
                            640.
                        }
                    }
                    Dialog::Gate(Event::Packages(_)) | Dialog::Error { .. } => {
                        3. * WIDE_ACTION + 2. * GAP
                    }
                    _ => 3. * ACTION + 2. * GAP,
                };
                ui.set_width(width.min(ctx.content_rect().width() - 64.));
                let (_, r) = ui.allocate_space(vec2(ui.available_width(), 31.));
                let mut heading = r;
                if matches!(dialog, Dialog::Error { .. }) {
                    t.icon(
                        ui,
                        r.left_center() + vec2(11., 0.),
                        Icon::CircleAlert,
                        22.,
                        t.error,
                    );
                    heading.min.x += 32.;
                }
                text(
                    ui,
                    heading.left_center(),
                    heading.width() - 37.,
                    &label,
                    bold(21.),
                    t.text,
                );
                if !progress
                    && t.icon_button(
                        ui,
                        Rect::from_center_size(r.right_center() - vec2(12., 0.), Vec2::splat(30.)),
                        "Close",
                        Icon::X,
                        Kind::Plain,
                    )
                    .clicked()
                {
                    cancel = true;
                }
                ui.add_space(5.);
                let (dismiss, stop) = self.dialog_content(ui, &mut dialog);
                close = dismiss;
                cancel |= stop;
            });
        if !close
            && self.picker.is_none()
            && (cancel
                || (!progress && modal.should_close())
                || (progress && ctx.input(|i| i.key_pressed(egui::Key::Escape))))
        {
            if let Dialog::Modules(m) = &mut dialog {
                if m.consent.is_some() {
                    m.consent = None;
                } else if let Some((_, op)) = &m.operation {
                    op.cancel();
                } else {
                    close = true;
                }
            } else {
                self.cancel_open();
                close = true;
            }
        }
        if !close {
            self.dialog = Some(dialog);
        }
        Some(modal.response.rect)
    }

    fn dialog_content(&mut self, ui: &mut Ui, dialog: &mut Dialog) -> (bool, bool) {
        let ctx = ui.ctx().clone();
        let t = self.style;
        let mut cancel = false;
        let mut close = false;
        match dialog {
            Dialog::Form(f) => close = self.project_form(ui, f),
            Dialog::Opening => {
                if let Some(session) = &self.opening {
                    let req = &session.request;
                    ui.label(title(file_name(&req.path), 18.));
                    ui.label(
                        RichText::new(format!(
                            "Unbound {} · {}",
                            req.engine.version,
                            if session.task.cancelling() {
                                "Cancelling…"
                            } else {
                                "Preparing editor"
                            }
                        ))
                        .color(t.dim),
                    );
                    let p = session.task.reporter.snapshot();
                    tabs::progress(ui, t, &p);
                    if ui.selectable_label(self.log, "Launch log").clicked() {
                        self.log = !self.log;
                    }
                    if self.log {
                        ScrollArea::vertical()
                            .max_height((ctx.content_rect().height() - 380.).clamp(54., 220.))
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.monospace(p.history.join("\n"));
                            });
                    }
                    footer(ui, |ui, width| {
                        if !session.task.cancelling() {
                            cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
                        }
                    });
                } else {
                    close = true;
                }
            }
            Dialog::Gate(Event::Runtime(details)) => {
                ui.label(
                    "Install the .NET 10 Runtime to run the selected engine. Then choose Retry.",
                );
                scroll(ui, |ui| {
                    ui.label(RichText::new(details.as_str()).color(t.soft));
                });
                ui.hyperlink_to(
                    "Download .NET 10 from Microsoft",
                    launcher::DOTNET_DOWNLOAD_URL,
                );
                footer(ui, |ui, width| {
                    if t.action(ui, width, "Retry", Some(Icon::RefreshCw), Kind::Primary) {
                        self.answer(Decision::Retry);
                        close = true;
                    }
                    cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
                });
            }
            Dialog::Gate(Event::References { release, plan }) => {
                ui.label(format!("Unbound needs assemblies and resources from Unity {release}. These are separate from your project's packages."));
                ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 339.).clamp(80., 240.))
                    .show(ui, |ui| match plan {
                        Ok(plan) => {
                            for part in &plan.parts {
                                ui.label(title(
                                    format!(
                                        "{}   {}",
                                        part.label,
                                        part.size_bytes.map(bytes).unwrap_or_default()
                                    ),
                                    15.,
                                ));
                            }
                            if let Some(total) = plan.total_bytes {
                                ui.label(title(format!("Total download · {}", bytes(total)), 15.));
                            }
                            ui.label(
                                RichText::new(plan.target_dir.display().to_string())
                                    .size(13.)
                                    .color(t.dim),
                            );
                        }
                        Err(err) => {
                            ui.label(RichText::new(format!("{err:#}")).color(t.error));
                        }
                    });
                ui.hyperlink_to(
                    "Unity Terms of Service",
                    "https://unity.com/legal/terms-of-service",
                );
                footer(ui, |ui, width| {
                    if plan.is_ok() {
                        if t.action(ui, width, "Download", Some(Icon::Download), Kind::Primary) {
                            self.answer(Decision::Download);
                            close = true;
                        }
                    } else if t.action(ui, width, "Retry", None, Kind::Primary) {
                        self.answer(Decision::Retry);
                        close = true;
                    }
                    if t.action(
                        ui,
                        width,
                        "Locate Unity",
                        Some(Icon::FolderOpen),
                        Kind::Secondary,
                    ) {
                        self.pick(Picker::References);
                    }
                    cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
                });
            }
            Dialog::Gate(Event::Packages(p)) => close = self.package_prompt(ui, p),
            Dialog::Gate(_) => unreachable!(),
            Dialog::Error {
                message, project, ..
            } => {
                scroll(ui, |ui| {
                    if let Some(path) = project.as_ref() {
                        let mut lines = message.lines();
                        ui.label(title(lines.next().unwrap_or_default(), 17.));
                        ui.label(RichText::new(lines.next().unwrap_or_default()).color(t.dim));
                        let summary = failure_summary(message, path);
                        ui.add(
                            egui::Label::new(RichText::new(summary).color(t.error))
                                .wrap()
                                .selectable(true),
                        );
                        ui.collapsing("Launch log", |ui| {
                            ui.monospace(message.as_str());
                        });
                    } else {
                        ui.add(
                            egui::Label::new(RichText::new(message.as_str()).color(t.soft))
                                .wrap()
                                .selectable(true),
                        );
                    }
                });
                footer(ui, |ui, width| {
                    if let Some(path) = project {
                        if t.action(ui, width, "Retry", Some(Icon::RefreshCw), Kind::Primary) {
                            self.open(path);
                            close = true;
                        }
                        if t.action(ui, width, "Change engine", Some(Icon::Box), Kind::Secondary) {
                            self.selected = Some(path.clone());
                            self.reveal_selection = true;
                            self.page = Page::Projects;
                            close = true;
                        }
                    } else if t.action(ui, width, "Close", None, Kind::Secondary) {
                        close = true;
                    }
                    if t.action(ui, width, "Copy details", Some(Icon::Copy), Kind::Quiet) {
                        ui.ctx().copy_text(message.clone());
                    }
                });
            }
            Dialog::RemoveProject(p) => {
                ui.label(format!(
                    "Remove {} from this list? Your project files will stay on disk.",
                    p.name
                ));
                footer(ui, |ui, width| {
                    if t.action(ui, width, "Remove", None, Kind::Danger) {
                        self.store.remove_path(&p.path);
                        self.prefs.projects.remove(&p.path);
                        self.selected = self.store.projects.first().map(|p| p.path.clone());
                        self.reveal_selection = true;
                        self.save_store();
                        self.save();
                        close = true;
                    }
                    cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
                });
            }
            Dialog::RemoveEngine(engine) => {
                ui.label(format!(
                    "Projects pinned to Unbound {} will keep their version. {}",
                    engine.version,
                    if engine.managed {
                        "The installed engine will be removed from disk."
                    } else {
                        "The original files will stay on disk."
                    }
                ));
                footer(ui, |ui, width| {
                    if t.action(
                        ui,
                        width,
                        if engine.managed {
                            "Uninstall"
                        } else {
                            "Forget"
                        },
                        None,
                        Kind::Danger,
                    ) {
                        self.enqueue(Job::Remove(engine.clone()));
                        self.page = Page::Downloads;
                        close = true;
                    }
                    cancel = t.action(ui, width, "Cancel", None, Kind::Quiet);
                });
            }
            Dialog::Modules(m) => {
                let (d_close, d_cancel) = self.modules_dialog(ui, m);
                close = d_close;
                cancel = d_cancel;
            }
        }
        (close, cancel)
    }

    fn modules_dialog(&self, ui: &mut Ui, m: &mut ModulesDialog) -> (bool, bool) {
        let t = self.style;
        let ctx = ui.ctx().clone();
        let mut close = false;
        let mut cancel = false;

        if let Some(consent) = &mut m.consent {
            ui.label(
                RichText::new(format!(
                    "Installing {} downloads Google's Android SDK command-line tools and platform packages directly from Google.",
                    consent.display_name
                ))
                .color(t.text),
            );
            ui.label(
                RichText::new(
                    "Unbound does not redistribute Google SDK binaries. Review the agreement before continuing.",
                )
                .color(t.soft)
                .size(14.),
            );
            ui.add_space(4.);
            Frame::new()
                .fill(t.field)
                .stroke(Stroke::new(1., t.line))
                .corner_radius(8.)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.hyperlink_to(
                        RichText::new("Read Google Android SDK Terms and Conditions")
                            .underline()
                            .font(bold(14.)),
                        modules::ANDROID_SDK_LICENSE_URL,
                    );
                    ui.label(
                        RichText::new(modules::ANDROID_SDK_LICENSE_URL)
                            .color(t.dim)
                            .size(13.),
                    );
                });
            ui.add_space(4.);
            ui.checkbox(
                &mut consent.accepted,
                "I accept the Google Android SDK Terms and Conditions",
            );
            let mut confirmed = false;
            footer(ui, |ui, width| {
                ui.add_enabled_ui(consent.accepted, |ui| {
                    if t.action(
                        ui,
                        width,
                        "Accept & install",
                        Some(Icon::Download),
                        Kind::Primary,
                    ) {
                        confirmed = true;
                    }
                });
                if t.action(ui, width, "Cancel", None, Kind::Quiet) {
                    cancel = true;
                }
            });
            if confirmed {
                let consent = m.consent.take().unwrap();
                m.start_install(consent.target, consent.display_name, true);
            } else if cancel {
                m.consent = None;
                cancel = false;
            }
            return (false, cancel);
        }

        let busy = m.operation.is_some();
        let compact = ctx.content_rect().height() < 610.;
        let two_columns = ctx.content_rect().width() >= 960.;
        if !compact {
            ui.label(
                RichText::new(
                    "Install target playback engines and manage external build toolchains for this version.",
                )
                .color(t.soft)
                .size(14.),
            );
        }

        if let Some((_, task)) = &m.operation {
            tabs::progress(ui, t, &task.reporter.snapshot());
        }

        let err_scroll_max = if compact { 56. } else { 112. };
        if let Some(err) = m.error.clone() {
            Frame::new()
                .fill(t.field)
                .stroke(Stroke::new(1., t.edge))
                .corner_radius(8.)
                .inner_margin(10.)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        let (_, icon_r) = ui.allocate_space(Vec2::splat(18.));
                        t.icon(ui, icon_r.center(), Icon::CircleAlert, 16., t.error);
                        ui.vertical(|ui| {
                            ScrollArea::vertical()
                                .id_salt(("modules-error", &m.engine.version))
                                .auto_shrink([false, true])
                                .max_height(err_scroll_max)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&err).color(t.text).size(13.5),
                                        )
                                        .wrap()
                                        .selectable(true),
                                    );
                                });
                            ui.horizontal(|ui| {
                                if ui.small_button("Copy details").clicked() {
                                    ctx.copy_text(err.clone());
                                }
                                if ui.small_button("Dismiss").clicked() {
                                    m.error = None;
                                }
                            });
                        });
                    });
                });
        }

        enum PendingAction {
            Install {
                target: String,
                display_name: String,
                license_required: bool,
            },
            Remove {
                target: String,
                display_name: String,
            },
        }
        let mut pending: Option<PendingAction> = None;

        let reserved = if compact { 196. } else { 232. }
            + if m.operation.is_some() { 94. } else { 0. }
            + if m.error.is_some() {
                err_scroll_max + 68.
            } else {
                0.
            };
        let max_scroll = (ctx.content_rect().height() - reserved).clamp(90., 500.);

        ScrollArea::vertical()
            .id_salt(("modules-modal", &m.engine.version))
            .auto_shrink([false, true])
            .max_height(max_scroll)
            .show(ui, |ui| {
                if let Some(report) = &m.report {
                    let can_act = !busy && m.loading.is_none();
                    let render_modules = |ui: &mut Ui, pending: &mut Option<PendingAction>| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(30.);
                            ui.label(title("Playback engines", 16.));
                            let installed_count =
                                report.modules.iter().filter(|item| item.installed).count();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{installed_count} of {} installed",
                                        report.modules.len()
                                    ))
                                    .color(t.dim)
                                    .size(13.),
                                );
                            });
                        });
                        ui.spacing_mut().item_spacing.y = 8.;
                        for item in &report.modules {
                            let status_line = if item.installed {
                                let src = match item.source.as_deref() {
                                    Some("adjacent") => "Bundled",
                                    Some("override") => "Override",
                                    Some("cache") => "Installed",
                                    _ => "Installed",
                                };
                                let size = item
                                    .archive_size
                                    .map(|s| format!(" · {}", bytes(s)))
                                    .unwrap_or_default();
                                format!("{src}{size}")
                            } else if let Some(size) = item.archive_size {
                                format!("Not installed · {}", bytes(size))
                            } else {
                                "Not installed".to_string()
                            };
                            let detail = if let Some(path) = &item.path {
                                super::projects::short(path)
                            } else {
                                item.archive_filename.clone()
                            };
                            let full_detail = item
                                .path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| item.archive_url.clone());

                            let action_clicked = module_row_card(
                                ui,
                                t,
                                &item.display_name,
                                &status_line,
                                &detail,
                                &full_detail,
                                item.installed,
                                if !item.installed {
                                    RowAction::Button {
                                        label: "Install",
                                        icon: Some(Icon::Download),
                                        kind: Kind::Secondary,
                                        enabled: can_act,
                                    }
                                } else if modules::can_remove_module(item) {
                                    RowAction::Button {
                                        label: "Remove",
                                        icon: None,
                                        kind: Kind::Quiet,
                                        enabled: can_act,
                                    }
                                } else {
                                    RowAction::Badge(match item.source.as_deref() {
                                        Some("adjacent") => "Bundled",
                                        Some("override") => "Override",
                                        _ => "Installed",
                                    })
                                },
                            );
                            if action_clicked {
                                if !item.installed {
                                    *pending = Some(PendingAction::Install {
                                        target: item.id.clone(),
                                        display_name: item.display_name.clone(),
                                        license_required: false,
                                    });
                                } else if modules::can_remove_module(item) {
                                    *pending = Some(PendingAction::Remove {
                                        target: item.id.clone(),
                                        display_name: item.display_name.clone(),
                                    });
                                }
                            }
                        }
                    };

                    let render_toolchains = |ui: &mut Ui, pending: &mut Option<PendingAction>| {
                        let missing_android_tools = report.toolchains.iter().any(|tc| {
                            matches!(tc.id.as_str(), "jdk" | "android-sdk") && !tc.installed
                        });
                        ui.horizontal(|ui| {
                            ui.set_min_height(30.);
                            ui.label(title("External toolchains", 16.));
                            if missing_android_tools {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_enabled_ui(can_act, |ui| {
                                        let (_, r) = ui.allocate_space(vec2(196., 30.));
                                        if t.button(
                                            ui,
                                            r,
                                            "Install Android tools",
                                            Some(Icon::Download),
                                            Kind::Secondary,
                                        )
                                        .clicked()
                                        {
                                            *pending = Some(PendingAction::Install {
                                                target: "android-tools".into(),
                                                display_name:
                                                    "Android tools (OpenJDK + Android SDK)".into(),
                                                license_required: true,
                                            });
                                        }
                                    });
                                });
                            }
                        });
                        ui.spacing_mut().item_spacing.y = 8.;
                        for tc in &report.toolchains {
                            let status_line = if tc.installed {
                                let origin = if tc.managed { "Managed" } else { "Detected" };
                                match &tc.version {
                                    Some(ver) if !ver.trim().is_empty() => {
                                        format!("{origin} · {}", ver.trim())
                                    }
                                    _ => origin.to_string(),
                                }
                            } else {
                                "Not installed".to_string()
                            };
                            let detail = if let Some(path) = &tc.path {
                                super::projects::short(path)
                            } else {
                                tc.install_hint.clone()
                            };
                            let full_detail = tc
                                .path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| tc.install_hint.clone());

                            let row_action = if modules::is_managed_toolchain_target(&tc.id) {
                                if !tc.installed {
                                    RowAction::Button {
                                        label: "Install",
                                        icon: Some(Icon::Download),
                                        kind: Kind::Secondary,
                                        enabled: can_act,
                                    }
                                } else if modules::can_remove_toolchain(tc) {
                                    RowAction::Button {
                                        label: "Remove",
                                        icon: None,
                                        kind: Kind::Quiet,
                                        enabled: can_act,
                                    }
                                } else {
                                    RowAction::Badge("System")
                                }
                            } else if tc.id == "dotnet" && !tc.installed {
                                RowAction::Link {
                                    label: "Download",
                                    url: launcher::DOTNET_DOWNLOAD_URL,
                                }
                            } else if tc.installed {
                                RowAction::Badge("System")
                            } else {
                                RowAction::Badge("External")
                            };

                            let clicked = module_row_card(
                                ui,
                                t,
                                &tc.display_name,
                                &status_line,
                                &detail,
                                &full_detail,
                                tc.installed,
                                row_action,
                            );
                            if clicked {
                                if !tc.installed {
                                    *pending = Some(PendingAction::Install {
                                        target: tc.id.clone(),
                                        display_name: tc.display_name.clone(),
                                        license_required: tc.license_required
                                            || modules::requires_android_license(&tc.id),
                                    });
                                } else if modules::can_remove_toolchain(tc) {
                                    *pending = Some(PendingAction::Remove {
                                        target: tc.id.clone(),
                                        display_name: tc.display_name.clone(),
                                    });
                                }
                            }
                        }
                    };

                    if two_columns {
                        let col_gap = 18.;
                        let col_w = ((ui.available_width() - col_gap) * 0.5).floor();
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = col_gap;
                            ui.vertical(|ui| {
                                ui.set_width(col_w);
                                render_modules(ui, &mut pending);
                            });
                            ui.vertical(|ui| {
                                ui.set_width(col_w);
                                render_toolchains(ui, &mut pending);
                            });
                        });
                    } else {
                        render_modules(ui, &mut pending);
                        ui.add_space(10.);
                        render_toolchains(ui, &mut pending);
                    }
                } else if m.loading.is_some() {
                    ui.add_space(28.);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Checking installed modules…").color(t.soft));
                    });
                    ui.add_space(28.);
                } else {
                    ui.add_space(16.);
                    ui.label(
                        RichText::new("Could not load module status for this engine.")
                            .color(t.soft),
                    );
                }
            });

        if let Some(action) = pending {
            match action {
                PendingAction::Install {
                    target,
                    display_name,
                    license_required,
                } => {
                    if license_required || modules::requires_android_license(&target) {
                        m.consent = Some(AndroidLicenseConsent {
                            target,
                            display_name,
                            accepted: false,
                        });
                    } else {
                        m.start_install(target, display_name, false);
                    }
                }
                PendingAction::Remove {
                    target,
                    display_name,
                } => {
                    m.start_remove(target, display_name);
                }
            }
        }

        footer(ui, |ui, width| {
            if let Some((_, op)) = &m.operation {
                let cancelling = op.cancelling();
                let label = if cancelling {
                    "Cancelling…"
                } else {
                    "Cancel"
                };
                ui.add_enabled_ui(!cancelling, |ui| {
                    if t.action(ui, width, label, None, Kind::Secondary) {
                        op.cancel();
                    }
                });
            } else {
                if t.action(ui, width, "Close", None, Kind::Secondary) {
                    close = true;
                }
                ui.add_enabled_ui(m.loading.is_none(), |ui| {
                    if t.action(ui, width, "Refresh", Some(Icon::RefreshCw), Kind::Quiet) {
                        m.refresh();
                    }
                });
            }
        });

        (close, cancel)
    }
}

enum RowAction<'a> {
    Button {
        label: &'a str,
        icon: Option<Icon>,
        kind: Kind,
        enabled: bool,
    },
    Badge(&'a str),
    Link {
        label: &'a str,
        url: &'a str,
    },
}

#[allow(clippy::too_many_arguments)]
fn module_row_card(
    ui: &mut Ui,
    t: Style,
    name: &str,
    status_line: &str,
    detail: &str,
    full_detail: &str,
    installed: bool,
    action: RowAction<'_>,
) -> bool {
    const CARD_H: f32 = 56.;
    const BTN_W: f32 = 96.;
    const BTN_H: f32 = 32.;
    const PAD_X: f32 = 12.;

    let (_, r) = ui.allocate_space(vec2(ui.available_width(), CARD_H));
    ui.painter()
        .rect(r, 8., t.field, Stroke::new(1., t.line), StrokeKind::Inside);
    let icon_center = r.left_center() + vec2(PAD_X + 10., 0.);
    t.icon(
        ui,
        icon_center,
        if installed {
            Icon::CircleCheck
        } else {
            Icon::Circle
        },
        16.,
        if installed { t.accent } else { t.dim },
    );

    let text_left = r.left() + PAD_X + 30.;
    let text_w = (r.right() - text_left - PAD_X - BTN_W - GAP).max(80.);
    let title_pos = pos2(text_left, r.center().y - 10.);
    text(ui, title_pos, text_w, name, bold(15.), t.text);

    let sub_pos = pos2(text_left, r.center().y + 11.);
    let sub_text = if detail.is_empty() {
        status_line.to_owned()
    } else {
        format!("{status_line} · {detail}")
    };
    text(
        ui,
        sub_pos,
        text_w,
        &sub_text,
        FontId::proportional(13.),
        if installed { t.soft } else { t.dim },
    );
    if !full_detail.is_empty() {
        let hover_rect = Rect::from_min_max(
            pos2(text_left, r.top()),
            pos2(text_left + text_w, r.bottom()),
        );
        let _ = ui
            .interact(hover_rect, ui.next_auto_id(), egui::Sense::hover())
            .on_hover_text(full_detail);
        ui.skip_ahead_auto_ids(1);
    }

    let action_rect = Rect::from_center_size(
        pos2(r.right() - PAD_X - BTN_W * 0.5, r.center().y),
        vec2(BTN_W, BTN_H),
    );
    match action {
        RowAction::Button {
            label,
            icon,
            kind,
            enabled,
        } => ui
            .add_enabled_ui(enabled, |ui| t.button(ui, action_rect, label, icon, kind))
            .inner
            .clicked(),
        RowAction::Badge(label) => {
            ui.painter().text(
                pos2(r.right() - PAD_X, r.center().y),
                Align2::RIGHT_CENTER,
                label,
                FontId::proportional(13.),
                t.dim,
            );
            false
        }
        RowAction::Link { label, url } => {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(action_rect)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    ui.hyperlink_to(label, url);
                },
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_home_paths_match_the_project_library() {
        let home = std::env::home_dir().unwrap();
        let expected = home.join("Projects").join("Demo Scene");
        let short = super::super::projects::short(&expected);
        assert_eq!(project_folder(&short).unwrap(), expected);
        assert_eq!(
            project_folder(r#"  "~/Projects/Demo Scene"  "#).unwrap(),
            expected
        );
        assert_eq!(project_folder("~").unwrap(), home);
        for literal in ["~studio/Scene", "Demo/~/Example", "./~/Scene", ""] {
            assert_eq!(project_folder(literal).unwrap(), Path::new(literal));
        }
    }

    #[test]
    fn actionable_csharp_error_precedes_driver_noise() {
        let path = Path::new("Project");
        let file = path.join("Assets").join("Bad.cs");
        let log = format!(
            "Project\nCompile\n\nExited with status 1\nGPU warning\nError: Did not compile\n {}(2,1): CS1519: Unexpected token",
            file.display()
        );
        assert_eq!(
            failure_summary(&log, path),
            format!(
                "{}(2,1): CS1519: Unexpected token",
                Path::new("Assets").join("Bad.cs").display()
            )
        );
    }

    #[test]
    fn readding_and_relocating_preserve_favorite_and_honor_engine_choice_without_moving_consent() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Old");
        let new = dir.path().join("New");
        std::fs::create_dir_all(old.join("Assets")).unwrap();
        std::fs::create_dir_all(old.join("ProjectSettings")).unwrap();
        let mut store = ProjectsStore::default();
        let mut config = Settings::default();
        let mut add = |path: &Path, version: &str, chosen| {
            update_library(
                &mut store,
                &mut config,
                path,
                None,
                Some(version.into()),
                chosen,
            )
            .unwrap()
        };
        add(&old, "1.0.0", false);
        add(&old, "2.0.0", true);
        add(&old, "1.0.0", false);
        assert_eq!(config.preferences(&old).version.as_deref(), Some("2.0.0"));
        store.projects[0].pinned = true;
        config.project(&old).approval = Some("approved".into());
        std::fs::rename(&old, &new).unwrap();
        update_library(
            &mut store,
            &mut config,
            &new,
            Some(&old),
            Some("1.0.0".into()),
            false,
        )
        .unwrap();
        assert_eq!(store.projects.len(), 1);
        assert_eq!(store.projects[0].path, new);
        assert!(store.projects[0].pinned);
        assert!(!config.projects.contains_key(&old));
        assert_eq!(config.preferences(&new).version.as_deref(), Some("2.0.0"));
        assert!(config.preferences(&new).approval.is_none());
    }

    fn measure(hub: &mut Hub, ctx: &egui::Context, size: Vec2) -> Rect {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut rect = Rect::NOTHING;
        for _ in 0..4 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    hub.draw(ui);
                    rect = hub.show_dialog(ctx).unwrap();
                },
            );
            output.textures_delta.clear();
        }
        rect
    }

    #[test]
    fn dialogs_keep_actions_inside_the_minimum_window() {
        let ctx = egui::Context::default();
        let mut hub = Hub::from_settings(
            &ctx,
            Options::default(),
            Settings::default(),
            ProjectsStore::default(),
        );
        for size in [vec2(1160., 760.), vec2(700., 480.)] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            for mode in [Mode::Unbound, Mode::Hybrid, Mode::Unity] {
                let root = tempfile::tempdir().unwrap();
                std::fs::create_dir(root.path().join("Packages")).unwrap();
                std::fs::write(
                    root.path().join("Packages/manifest.json"),
                    r#"{"dependencies":{"com.unity.example":"1.0.0"}}"#,
                )
                .unwrap();
                let version = unbound_compat::DEFAULT_RELEASE.parse().unwrap();
                let mut notice = unbound_project::packages::hub::preview(
                    root.path(),
                    &unbound_project::UnityInstall {
                        data: root.path().join("Data"),
                        version,
                    },
                    unbound_compat::PackageResolutionRules::for_version(version),
                    &unbound_project::PackagePolicy {
                        provider: Mode::Unbound,
                        ..Default::default()
                    },
                    &[],
                    &|_| Ok(()),
                )
                .unwrap()
                .unity
                .pop()
                .unwrap();
                notice.license = "See package license".into();
                notice.license_url = "https://unity.com/legal".into();
                hub.dialog = Some(Dialog::Gate(Event::Packages(PackageReview {
                    mode,
                    unity: vec![notice; 12],
                    fingerprint: "preview".into(),
                })));
                let rect = measure(&mut hub, &ctx, size);
                assert!(
                    screen.shrink(12.).contains_rect(rect),
                    "{mode} at {size:?} clips {rect:?}"
                );
                assert!(!hub.remember);
            }
            for create in [false, true] {
                hub.form(create);
                let rect = measure(&mut hub, &ctx, size);
                assert!(
                    screen.shrink(12.).contains_rect(rect),
                    "project form at {size:?} clips {rect:?}"
                );
            }
            for event in [
                Event::Runtime("Missing .NET\n".repeat(50)),
                Event::References {
                    release: unbound_compat::DEFAULT_RELEASE.parse().unwrap(),
                    plan: Err(anyhow::anyhow!("Missing reference files")),
                },
            ] {
                hub.dialog = Some(Dialog::Gate(event));
                let rect = measure(&mut hub, &ctx, size);
                assert!(
                    screen.shrink(12.).contains_rect(rect),
                    "setup at {size:?} clips {rect:?}"
                );
            }
        }
    }
}
