use super::*;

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
            unity: unbound_compat::DEFAULT_RELEASE.into(),
            error: None,
            focus: true,
        }));
    }

    fn add(&mut self, f: &Form, open: bool) -> anyhow::Result<()> {
        let mut path = launcher::sanitize_user_path(&f.folder);
        anyhow::ensure!(!path.as_os_str().is_empty(), "Choose a folder first.");
        if f.create {
            let _: unbound_compat::UnityVersion = f.unity.trim().parse().map_err(|_| {
                anyhow::anyhow!(
                    "Enter a Unity version such as {}.",
                    unbound_compat::DEFAULT_RELEASE
                )
            })?;
            path = launcher::scaffold_project(&path, &f.name, f.unity.trim(), f.template)?;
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
                    let input = launcher::sanitize_user_path(&f.folder);
                    f.version = self
                        .prefs
                        .preferences(&input)
                        .version
                        .or_else(|| self.default_version());
                }
                let mut engine = |ui: &mut Ui| {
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
                        if f.create {
                            ui.label(title("Engine", 15.));
                        }
                        ui.label(RichText::new("Choose an engine later in Projects.").color(t.dim));
                    }
                };
                if f.create {
                    ui.columns(2, |cols| {
                        let ui = &mut cols[0];
                        ui.label(title("Unity version", 15.));
                        if t.field(
                            ui,
                            &mut f.unity,
                            unbound_compat::DEFAULT_RELEASE,
                            ui.available_width(),
                        )
                        .changed()
                        {
                            f.error = None;
                        }
                        engine(&mut cols[1]);
                    });
                } else {
                    engine(ui);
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
        let progress = matches!(dialog, Dialog::Opening);
        let label = match &dialog {
            Dialog::Opening => "Opening project",
            Dialog::Gate(Event::Runtime(_)) => ".NET 10 Runtime required",
            Dialog::Gate(Event::References { .. }) => "Unity reference files required",
            Dialog::Gate(Event::Packages(p)) if p.mode == Mode::Unbound => {
                "Some Unbound replacements are unavailable"
            }
            Dialog::Gate(_) => "Review Unity packages",
            Dialog::Error { title, .. } => title,
            Dialog::RemoveProject(_) => "Remove from projects?",
            Dialog::RemoveEngine(e) => {
                if e.managed {
                    "Uninstall engine?"
                } else {
                    "Forget engine location?"
                }
            }
            Dialog::Form(f) => {
                if f.relocate.is_some() {
                    "Locate project"
                } else if f.create {
                    "New project"
                } else {
                    "Add project"
                }
            }
        }
        .to_string();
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
                let width: f32 = if matches!(
                    dialog,
                    Dialog::Gate(Event::Packages(_)) | Dialog::Error { .. }
                ) {
                    3. * WIDE_ACTION + 2. * GAP
                } else {
                    3. * ACTION + 2. * GAP
                };
                ui.set_width(width.min(ctx.content_rect().width() - 82.));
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
            self.cancel_open();
            close = true;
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
        }
        (close, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
