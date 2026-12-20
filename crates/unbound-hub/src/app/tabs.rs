use super::*;

const ROW_INSET: f32 = 18.;
const ROW_ACTION: f32 = 120.;

fn row(
    ui: &mut Ui,
    t: Style,
    icon: Icon,
    label: &str,
    subtitle: &str,
    highlight: bool,
    actions: f32,
) -> Rect {
    let (_, r) = ui.allocate_space(vec2(ui.available_width(), 76.));
    ui.painter()
        .rect(r, 9., t.base, Stroke::new(1., t.line), StrokeKind::Inside);
    let square = Rect::from_center_size(r.left_center() + vec2(40., 0.), Vec2::splat(42.));
    ui.painter()
        .rect_filled(square, 8., if highlight { t.selected } else { t.field });
    t.icon(
        ui,
        square.center(),
        icon,
        22.,
        if highlight { t.accent } else { t.text },
    );
    let at = r.left_center() + vec2(74., -10.);
    let width = r.right() - at.x - 2. * ROW_INSET - actions;
    text(ui, at, width, label, bold(16.), t.text);
    text(
        ui,
        at + vec2(0., 23.),
        width,
        subtitle,
        FontId::proportional(14.),
        if highlight { t.accent } else { t.dim },
    );
    r
}

pub(super) fn progress(ui: &mut Ui, t: Style, p: &Progress) {
    let (_, r) = ui.allocate_space(vec2(ui.available_width(), 82.));
    t.card(ui, r);
    text(
        ui,
        r.min + vec2(16., 22.),
        r.width() - 98.,
        &p.stage,
        bold(15.),
        t.text,
    );
    let bar = Rect::from_min_size(r.min + vec2(16., 42.), vec2(r.width() - 32., 5.));
    ui.painter().rect_filled(bar, 3., t.edge);
    let detail = if p.total > 0 {
        let value = (p.done as f32 / p.total as f32).clamp(0., 1.);
        ui.painter().rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * value, 5.)),
            3.,
            t.accent,
        );
        ui.painter().text(
            r.right_top() + vec2(-16., 22.),
            Align2::RIGHT_CENTER,
            format!("{:.0}%", value * 100.),
            bold(14.),
            t.accent,
        );
        format!("{} of {}", bytes(p.done), bytes(p.total))
    } else {
        let phase = ui.input(|i| (i.time * 3.).sin() as f32 * 0.5 + 0.5);
        ui.painter().rect_filled(
            Rect::from_min_size(
                bar.min + vec2(phase * bar.width() * 0.74, 0.),
                vec2(bar.width() * 0.26, 5.),
            ),
            3.,
            t.accent,
        );
        if p.done == 0 {
            "In progress".into()
        } else {
            bytes(p.done)
        }
    };
    text(
        ui,
        r.left_bottom() + vec2(16., -19.),
        r.width() - 32.,
        &detail,
        FontId::proportional(13.),
        t.soft,
    );
}

impl Hub {
    pub(super) fn tab(&mut self, ui: &mut Ui, body: Rect) {
        let margin = ((body.width() - 900.) / 2.).max(30.);
        panel(ui, body.shrink2(vec2(margin, 0.)), "page", |ui| {
            ScrollArea::vertical()
                .id_salt(self.page as u8)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(24.);
                    let (_, r) = ui.allocate_space(vec2(ui.available_width(), 46.));
                    let title = match self.page {
                        Page::Engines => "Engines",
                        Page::Downloads => "Downloads",
                        _ => "Settings",
                    };
                    text(ui, r.left_center(), 210., title, bold(30.), self.style.text);
                    match self.page {
                        Page::Engines => self.engine_tab(ui, r),
                        Page::Downloads => self.download_tab(ui, r),
                        _ => self.settings_tab(ui),
                    }
                    ui.add_space(32.);
                });
        });
    }

    fn engine_tab(&mut self, ui: &mut Ui, header: Rect) {
        let t = self.style;
        let r = right_action(header, 0., ACTION);
        if t.button(
            ui,
            r,
            "Locate engine",
            Some(Icon::FolderOpen),
            Kind::Secondary,
        )
        .clicked()
        {
            self.pick(Picker::Engine);
        }
        if t.icon_button(
            ui,
            right_action(header, ACTION + GAP, CONTROL),
            "Refresh engines",
            Icon::RefreshCw,
            Kind::Plain,
        )
        .clicked()
        {
            self.scan();
            self.refresh();
        }
        ui.add_space(12.);
        ui.label(title("Installed", 19.));
        if self.engines.is_empty() {
            ui.label(
                RichText::new(if self.query.is_some() {
                    "Looking for engines…"
                } else {
                    "Install an engine below or locate an existing installation."
                })
                .color(t.soft),
            );
        }
        let default = self.default_version();
        for engine in self.engines.clone() {
            let version = &engine.version;
            let current = default.as_ref() == Some(version);
            let count = self
                .prefs
                .projects
                .values()
                .filter(|p| p.version.as_ref() == Some(version))
                .count();
            let subtitle = if engine.protocol != 1 {
                "Legacy version · Update required for package controls".into()
            } else {
                format!(
                    "{}{} project{} · {}",
                    if current { "Default · " } else { "" },
                    count,
                    if count == 1 { "" } else { "s" },
                    if engine.managed { "Installed" } else { "Local" }
                )
            };
            let can_set_default = !current && engine.protocol == 1;
            let show_modules = engine.supports_modules;
            let inline_set_default =
                can_set_default && (!show_modules || ui.available_width() >= 580.);
            let actions_width = CONTROL
                + if show_modules { GAP + ROW_ACTION } else { 0. }
                + if inline_set_default {
                    GAP + ROW_ACTION
                } else {
                    0.
                };
            let row = row(
                ui,
                t,
                Icon::Box,
                &format!("Unbound {version}"),
                &subtitle,
                current,
                actions_width,
            );
            let mut inset = ROW_INSET + CONTROL + GAP;
            if show_modules {
                if t.button(
                    ui,
                    right_action(row, inset, ROW_ACTION),
                    "Modules",
                    Some(Icon::Package),
                    Kind::Secondary,
                )
                .clicked()
                {
                    self.open_modules(engine.clone());
                }
                inset += ROW_ACTION + GAP;
            }
            if inline_set_default
                && t.button(
                    ui,
                    right_action(row, inset, ROW_ACTION),
                    "Set default",
                    None,
                    Kind::Quiet,
                )
                .clicked()
            {
                self.prefs.default_engine = Some(version.clone());
                self.save();
            }
            let more = t.icon_button(
                ui,
                right_action(row, ROW_INSET, CONTROL),
                "Engine actions",
                Icon::Ellipsis,
                Kind::Plain,
            );
            Popup::from_toggle_button_response(&more).show(|ui| {
                if can_set_default && !inline_set_default && choice(ui, false, "Set default") {
                    self.prefs.default_engine = Some(version.clone());
                    self.save();
                }
                if choice(ui, false, "Show in folder")
                    && let Some(folder) = engine.executable.parent()
                {
                    self.reveal(folder);
                }
                if let Some(release) = self
                    .catalog
                    .engines
                    .iter()
                    .find(|r| r.version == *version)
                    .cloned()
                    && choice(
                        ui,
                        false,
                        if engine.managed {
                            "Repair"
                        } else {
                            "Install managed copy"
                        },
                    )
                {
                    self.enqueue(Job::Engine(release));
                    self.page = Page::Downloads;
                }
                if choice(
                    ui,
                    false,
                    if engine.managed {
                        "Uninstall…"
                    } else {
                        "Forget location…"
                    },
                ) {
                    self.dialog = Some(Dialog::RemoveEngine(engine.clone()));
                }
            });
        }
        ui.add_space(14.);
        ui.label(title("Available versions", 19.));
        let mut any = false;
        for release in self.catalog.engines.clone() {
            if self
                .engines
                .iter()
                .any(|e| e.version == release.version && e.protocol == 1)
            {
                continue;
            }
            let r = row(
                ui,
                t,
                Icon::Box,
                &format!("Unbound {}", release.version),
                &bytes(release.artifact.size),
                false,
                ROW_ACTION,
            );
            if t.button(
                ui,
                right_action(r, ROW_INSET, ROW_ACTION),
                "Install",
                Some(Icon::Download),
                if any { Kind::Secondary } else { Kind::Primary },
            )
            .clicked()
            {
                self.enqueue(Job::Engine(release));
                self.page = Page::Downloads;
            }
            any = true;
        }
        if let Some(error) = &self.catalog_error {
            ui.label(
                RichText::new(
                    "Could not refresh available versions. Installed engines remain available.",
                )
                .color(t.error),
            );
            ui.label(RichText::new(error).size(14.).color(t.dim));
            if t.action(ui, ACTION, "Retry", Some(Icon::RefreshCw), Kind::Secondary) {
                self.refresh();
            }
        } else if !any {
            ui.label(if self.check.is_some() {
                "Checking GitHub for releases…"
            } else {
                "All available versions are installed."
            });
        }
        ui.label(
            RichText::new("Installing a version keeps existing projects on their current engine.")
                .size(14.)
                .color(t.dim),
        );
    }

    fn download_tab(&mut self, ui: &mut Ui, header: Rect) {
        let t = self.style;
        if !self.history.is_empty()
            && t.button(
                ui,
                right_action(header, 0., ACTION),
                "Clear history",
                None,
                Kind::Quiet,
            )
            .clicked()
        {
            self.history.clear();
        }
        if let Some((job, task)) = &self.active {
            ui.label(title(job.name(), 18.));
            progress(ui, t, &task.reporter.snapshot());
            if t.action(
                ui,
                ACTION,
                if task.cancelling() {
                    "Cancelling…"
                } else {
                    "Cancel"
                },
                None,
                Kind::Secondary,
            ) {
                task.cancel();
            }
        }
        let mut cancel = None;
        for (i, job) in self.queue.iter().enumerate() {
            let r = row(ui, t, Icon::Clock3, &job.name(), "Queued", false, CONTROL);
            if t.icon_button(
                ui,
                right_action(r, ROW_INSET, CONTROL),
                "Cancel download",
                Icon::X,
                Kind::Plain,
            )
            .clicked()
            {
                cancel = Some(i);
            }
        }
        if let Some(i) = cancel {
            self.queue.remove(i);
        }
        if self.history.is_empty() && self.active.is_none() && self.queue.is_empty() {
            ui.add_space(85.);
            ui.vertical_centered(|ui| {
                let (_, r) = ui.allocate_space(Vec2::splat(48.));
                t.icon(ui, r.center(), Icon::Download, 36., t.dim);
                ui.label(title("No downloads yet", 21.));
                ui.label(
                    RichText::new(
                        "Engine installs, Hub updates and project launches will appear here.",
                    )
                    .color(t.soft),
                );
                ui.add_space(10.);
                if t.action(
                    ui,
                    ACTION,
                    "Browse engines",
                    Some(Icon::Box),
                    Kind::Secondary,
                ) {
                    self.page = Page::Engines;
                }
            });
        }
        let mut retry = None;
        if !self.history.is_empty() {
            ui.add_space(16.);
            ui.label(title("History", 18.));
        }
        for (i, h) in self.history.iter().enumerate() {
            let actions = match (h.failed, h.retry.is_some()) {
                (true, true) => 2. * ROW_ACTION + GAP,
                (false, false) => 0.,
                _ => ROW_ACTION,
            };
            let r = row(
                ui,
                t,
                if h.failed {
                    Icon::CircleAlert
                } else {
                    Icon::CircleCheck
                },
                &h.label,
                h.result.lines().next().unwrap_or_default(),
                false,
                actions,
            );
            if h.failed
                && t.button(
                    ui,
                    right_action(r, ROW_INSET + actions - ROW_ACTION, ROW_ACTION),
                    "Details",
                    None,
                    Kind::Quiet,
                )
                .clicked()
            {
                self.dialog = Some(Dialog::Error {
                    title: h.label.clone(),
                    message: h.result.clone(),
                    project: None,
                });
            }
            if h.retry.is_some()
                && t.button(
                    ui,
                    right_action(r, ROW_INSET, ROW_ACTION),
                    "Retry",
                    None,
                    Kind::Secondary,
                )
                .clicked()
            {
                retry = Some(i);
            }
        }
        if let Some(i) = retry
            && let Some(job) = self.history[i].retry.take()
        {
            self.enqueue(job);
        }
    }

    fn settings_tab(&mut self, ui: &mut Ui) {
        let t = self.style;
        ui.add_space(12.);
        ui.label(title("Default packages", 19.));
        ui.label(
            RichText::new("Applies to projects without an individual package setting.")
                .color(t.soft),
        );
        for (mode, description) in [
            (
                Mode::Unbound,
                "Use compatible Unbound replacements. Ask before using any Unity package.",
            ),
            (
                Mode::Hybrid,
                "Prefer Unbound. Use Unity only where no replacement exists.",
            ),
            (
                Mode::Unity,
                "Use original packages from Unity for supported dependencies.",
            ),
        ] {
            let selected = mode == self.prefs.provider;
            let (_, r) = ui.allocate_space(vec2(ui.available_width(), 60.));
            let response = click(ui, r, name(mode));
            ui.painter().rect(
                r,
                8.,
                if selected {
                    t.selected
                } else if response.hovered() {
                    t.hover
                } else {
                    t.field
                },
                Stroke::new(
                    1.,
                    if selected || response.has_focus() {
                        t.accent
                    } else {
                        t.line
                    },
                ),
                StrokeKind::Inside,
            );
            t.icon(
                ui,
                r.left_center() + vec2(25., 0.),
                if selected {
                    Icon::CircleCheck
                } else {
                    Icon::Circle
                },
                17.,
                if selected { t.accent } else { t.soft },
            );
            text(
                ui,
                r.left_center() + vec2(48., -10.),
                150.,
                name(mode),
                bold(16.),
                t.text,
            );
            text(
                ui,
                r.left_center() + vec2(48., 12.),
                r.width() - 60.,
                description,
                FontId::proportional(14.),
                t.soft,
            );
            if response.clicked() && !selected {
                self.prefs.provider = mode;
                self.save();
            }
        }
        ui.label(RichText::new("Using Unity packages requires approval for each project. You can revoke it from the project menu.").color(t.dim).size(14.));
        ui.add_space(12.);
        ui.label(title("Updates", 19.));
        if ui
            .checkbox(
                &mut self.prefs.auto_hub,
                "Download Hub updates automatically and apply on next launch",
            )
            .changed()
        {
            self.save();
        }
        if ui
            .checkbox(
                &mut self.prefs.auto_engine,
                "Install new engine versions alongside existing versions",
            )
            .changed()
        {
            self.save();
        }
        ui.horizontal(|ui| {
            if t.action(
                ui,
                WIDE_ACTION,
                "Check for updates",
                Some(Icon::RefreshCw),
                Kind::Secondary,
            ) {
                self.refresh();
                self.scan();
            }
            ui.label(
                RichText::new(format!("Unbound Hub {}", env!("CARGO_PKG_VERSION"))).color(t.dim),
            );
            if let Some(version) = &self.staged {
                ui.label(RichText::new(format!("Restart Hub to use {version}")).color(t.success));
            } else if self.check.is_some() || self.package_check.is_some() {
                ui.spinner();
            } else if self.catalog_error.is_none() && self.catalog.hub.is_none() {
                ui.label(RichText::new("Up to date").color(t.success));
            }
        });
        for (source, error) in [
            ("Releases", &self.catalog_error),
            ("Packages", &self.package_error),
        ] {
            if let Some(err) = error {
                ui.label(
                    RichText::new(format!("{source} · {err}"))
                        .color(t.error)
                        .size(14.),
                );
            }
        }
        ui.add_space(12.);
        ui.label(title("Unity reference files", 19.));
        ui.label(RichText::new("The engine needs Unity reference assemblies and resources even when using Unbound packages.").color(t.soft));
        ui.horizontal(|ui| {
            if t.action(
                ui,
                WIDE_ACTION,
                "Locate Unity",
                Some(Icon::FolderOpen),
                Kind::Secondary,
            ) {
                self.pick(Picker::Settings);
            }
            if self.store.custom_unity_path.is_some() {
                if t.action(ui, WIDE_ACTION, "Reset", None, Kind::Quiet) {
                    self.store.custom_unity_path = None;
                    self.save_store();
                }
            } else {
                ui.label(RichText::new("Detect automatically").color(t.dim));
            }
        });
        if let Some(path) = &self.store.custom_unity_path {
            ui.label(RichText::new(short_path(path)).color(t.dim));
        }
        ui.add_space(12.);
        ui.label(title("Appearance", 19.));
        if ui.checkbox(&mut self.prefs.light, "Light theme").changed() {
            self.style = Style::new(ui.ctx(), &self.assets, self.prefs.light);
            self.save();
        }
    }
}

fn short_path(path: &Path) -> String {
    path.display().to_string()
}
