use super::*;

const FOOTER_HEIGHT: f32 = 80.;

fn relative(timestamp: u64) -> String {
    if timestamp == 0 {
        return "Not opened yet".into();
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(timestamp);
    for (divisor, unit) in [(86400, "day"), (3600, "hour"), (60, "minute")] {
        let count = secs / divisor;
        if count > 0 {
            return format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
        }
    }
    "Just now".into()
}

pub(super) fn short(path: &Path) -> String {
    if let Some(home) = std::env::home_dir()
        && let Ok(suffix) = path.strip_prefix(home)
    {
        return format!("~/{}", suffix.display());
    }
    path.display().to_string()
}

impl Hub {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let t = self.style;
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0., t.base);
        let h = if r.width() < 880. { 58. } else { 66. };
        let header = Rect::from_min_size(r.min, vec2(r.width(), h));
        ui.painter().rect_filled(header, 0., t.panel);
        ui.painter().hline(
            header.x_range(),
            header.bottom() - 0.5,
            Stroke::new(1., t.line),
        );
        t.logo(ui, pos2(37., h / 2.));
        let compact = r.width() < 880.;
        if !compact {
            text(
                ui,
                pos2(62., h / 2.),
                164.,
                "Unbound Hub",
                bold(19.),
                t.text,
            );
        }
        let mut x = if compact {
            82.
        } else {
            (r.width() * 0.21).clamp(215., 266.)
        };
        for (page, icon, name, w) in [
            (Page::Projects, Icon::FolderClosed, "Projects", 86.),
            (Page::Engines, Icon::Box, "Engines", 84.),
            (Page::Downloads, Icon::Download, "Downloads", 107.),
        ] {
            let rect = Rect::from_min_size(pos2(x, 0.), vec2(w, h));
            let response = click(ui, rect, name);
            if response.clicked() {
                self.page = page;
            }
            let selected = self.page == page;
            let ink = if selected || response.hovered() || response.has_focus() {
                t.text
            } else {
                t.soft
            };
            t.icon(
                ui,
                pos2(x + 9., h / 2.),
                icon,
                18.,
                if selected { t.accent } else { ink },
            );
            text(ui, pos2(x + 27., h / 2.), w - 23., name, bold(15.), ink);
            if selected || response.has_focus() {
                ui.painter()
                    .hline(rect.x_range(), h - 1., Stroke::new(2., t.accent));
            }
            if page == Page::Downloads && (self.active.is_some() || self.opening.is_some()) {
                ui.painter()
                    .circle_filled(rect.right_center() + vec2(6., -6.), 3., t.accent);
            }
            x += w + if compact { 23. } else { 36. };
        }
        let gear = Rect::from_center_size(pos2(r.right() - 41., h / 2.), Vec2::splat(CONTROL));
        if t.icon_button(
            ui,
            gear,
            "Settings",
            Icon::Settings,
            if self.page == Page::Settings {
                Kind::Selected
            } else {
                Kind::Plain
            },
        )
        .clicked()
        {
            self.page = Page::Settings;
        }
        if let Some(release) = self.catalog.hub.clone() {
            let staged = self.staged.as_ref() == Some(&release.version);
            let label = if staged { "Update ready" } else { "Update Hub" };
            let rect = right_action(header, header.right() - gear.left() + GAP, ACTION);
            if t.button(ui, rect, label, Some(Icon::CircleArrowUp), Kind::Plain)
                .clicked()
            {
                if staged {
                    self.page = Page::Settings;
                } else {
                    self.enqueue(Job::Hub(release));
                    self.page = Page::Downloads;
                }
            }
        }
        let body = Rect::from_min_max(header.left_bottom(), r.max);
        if self.page == Page::Projects {
            self.projects(ui, body);
        } else {
            self.tab(ui, body);
        }
    }

    fn projects(&mut self, ui: &mut Ui, body: Rect) {
        let t = self.style;
        let w = (body.width() * 0.31).clamp(260., 390.).round();
        let side = Rect::from_min_size(body.min, vec2(w, body.height()));
        ui.painter().rect_filled(side, 0., t.panel);
        ui.painter()
            .vline(w - 0.5, side.y_range(), Stroke::new(1., t.line));
        let margin = if w < 300. { 12. } else { 20. };
        let inner = w - 2. * margin;
        let search = Rect::from_min_size(
            side.min + vec2(margin, 20.),
            vec2(inner - CONTROL - GAP, CONTROL),
        );
        ui.painter().rect(
            search,
            8.,
            t.field,
            Stroke::new(1., t.line),
            StrokeKind::Inside,
        );
        t.icon(
            ui,
            search.left_center() + vec2(21., 0.),
            Icon::Search,
            18.,
            t.dim,
        );
        let focus = self.dialog.is_none()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash));
        // Give the editor the full line, with room below the Plex baseline for descenders.
        let edit = Rect::from_min_max(search.min + vec2(40., 0.), search.max - vec2(31., 2.));
        let field = ui.put(
            edit,
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(RichText::new("Search projects").color(t.dim))
                .frame(Frame::NONE)
                .min_size(edit.size())
                .align(Align2::LEFT_CENTER),
        );
        if focus {
            field.request_focus();
        }
        if field.has_focus() {
            ui.painter()
                .rect_stroke(search, 8., Stroke::new(1., t.accent), StrokeKind::Inside);
        }
        if self.search.is_empty() {
            ui.painter().text(
                pos2(search.right() - 19., edit.center().y),
                Align2::CENTER_CENTER,
                "/",
                FontId::proportional(15.),
                t.dim,
            );
        } else if t
            .icon_button(
                ui,
                Rect::from_center_size(search.right_center() - vec2(17., 0.), Vec2::splat(28.)),
                "Clear search",
                Icon::X,
                Kind::Plain,
            )
            .clicked()
        {
            self.search.clear();
        }
        let button = t.icon_button(
            ui,
            Rect::from_center_size(
                search.right_center() + vec2(GAP + CONTROL * 0.5, 0.),
                Vec2::splat(CONTROL),
            ),
            "Sort projects",
            Icon::ListFilter,
            Kind::Plain,
        );
        Popup::from_toggle_button_response(&button).show(|ui| {
            for (alpha, name) in [(false, "Last opened"), (true, "Project name")] {
                if choice(ui, self.prefs.alphabetical == alpha, name) {
                    self.prefs.alphabetical = alpha;
                    self.reveal_selection = true;
                    self.save();
                    self.save_store();
                }
            }
        });
        let y = side.bottom() - FOOTER_HEIGHT;
        let list = Rect::from_min_max(pos2(12., search.bottom() + 13.), pos2(w - 13., y - 8.));
        let q = self.search.trim().to_lowercase();
        let visible: Vec<_> = self
            .store
            .projects
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.path.to_string_lossy().to_lowercase().contains(&q)
                    || self
                        .prefs
                        .preferences(&p.path)
                        .version
                        .is_some_and(|s| s.contains(&q))
            })
            .collect();
        let mut launch = None;
        panel(ui, list, "project-list", |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if visible.is_empty() {
                        ui.add_space(10.);
                        ui.label(
                            RichText::new(if q.is_empty() {
                                "No recent projects"
                            } else {
                                "No projects match your search."
                            })
                            .color(t.dim),
                        );
                    }
                    ui.spacing_mut().item_spacing.y = 2.;
                    let mut section = None;
                    for p in visible {
                        if section != Some(p.pinned) {
                            if section.is_some() {
                                ui.add_space(10.);
                            }
                            let (_, r) = ui.allocate_space(vec2(ui.available_width(), 35.));
                            text(
                                ui,
                                r.left_center() + vec2(12., 0.),
                                r.width() - 20.,
                                if p.pinned { "Favorites" } else { "Recent" },
                                FontId::proportional(14.),
                                t.dim,
                            );
                            section = Some(p.pinned);
                        }
                        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 64.));
                        let selected = Some(&p.path) == self.selected.as_ref();
                        if selected && std::mem::take(&mut self.reveal_selection) {
                            ui.scroll_to_rect_animation(
                                r,
                                None,
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                        let res = click(ui, r, &p.name).on_hover_text(p.path.display().to_string());
                        if selected || res.hovered() || res.has_focus() {
                            let edge = if selected || res.has_focus() {
                                t.accent.gamma_multiply(0.38)
                            } else {
                                t.line
                            };
                            ui.painter().rect(
                                r,
                                9.,
                                if selected { t.selected } else { t.field },
                                Stroke::new(1., edge),
                                StrokeKind::Inside,
                            );
                        }
                        if res.clicked() {
                            self.selected = Some(p.path.clone());
                        }
                        if res.double_clicked() {
                            launch = Some(p.path.clone());
                        }
                        let at = r.left_center() + vec2(12., -10.);
                        let text_width = r.width() - if p.pinned { 52. } else { 24. };
                        text(
                            ui,
                            at,
                            text_width,
                            &p.name,
                            bold(16.),
                            if selected { t.accent } else { t.text },
                        );
                        if p.pinned {
                            t.icon(
                                ui,
                                r.right_center() - vec2(23., 0.),
                                Icon::Favorite,
                                14.,
                                t.accent,
                            );
                        }
                        let v = self.prefs.preferences(&p.path).version;
                        let (label, color) = if self.missing.get(&p.path) == Some(&true) {
                            ("Folder missing".into(), t.error)
                        } else if let Some(reason) = self.failures.get(&p.path) {
                            (format!("Failed · {reason}"), t.error)
                        } else if self.editors.iter().any(|e| e.request.path == p.path) {
                            ("Editor running".into(), t.success)
                        } else if let Some(version) = v
                            && self.scanned
                            && !self
                                .engines
                                .iter()
                                .any(|e| e.version == version && e.protocol == 1)
                        {
                            (format!("Missing {version}"), t.accent)
                        } else {
                            (short(&p.path), t.dim)
                        };
                        text(
                            ui,
                            at + vec2(0., 21.),
                            text_width,
                            &label,
                            FontId::proportional(13.),
                            color,
                        );
                    }
                });
        });
        if let Some(path) = launch {
            self.open(&path);
        }
        ui.painter()
            .hline(side.x_range(), y, Stroke::new(1., t.line));
        let add_width = columns(inner, 2);
        let icons = add_width >= 135.;
        let add = Rect::from_min_size(
            pos2(margin, y + (FOOTER_HEIGHT - CONTROL) * 0.5),
            vec2(add_width, CONTROL),
        );
        if t.button(
            ui,
            add,
            "Add",
            icons.then_some(Icon::FolderPlus),
            Kind::Quiet,
        )
        .clicked()
        {
            self.form(false);
        }
        let new = add.translate(vec2(add_width + GAP, 0.));
        if t.button(
            ui,
            new,
            "New project",
            icons.then_some(Icon::Plus),
            Kind::Secondary,
        )
        .clicked()
        {
            self.form(true);
        }
        let content = Rect::from_min_max(side.right_top(), body.max);
        if let Some(p) = self
            .store
            .projects
            .iter()
            .find(|p| Some(&p.path) == self.selected.as_ref())
            .cloned()
        {
            self.details(ui, content, &p);
        } else {
            let center = content.center() - vec2(0., 30.);
            t.icon(ui, center - vec2(0., 60.), Icon::FolderOpen, 40., t.accent);
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                "Your projects",
                bold(27.),
                t.text,
            );
            ui.painter().text(
                center + vec2(0., 35.),
                Align2::CENTER_CENTER,
                "Choose an existing folder or start a new project.",
                FontId::proportional(15.),
                t.soft,
            );
            if t.button(
                ui,
                Rect::from_center_size(center + vec2(0., 96.), vec2(ACTION, CONTROL)),
                "Add project",
                Some(Icon::FolderPlus),
                Kind::Primary,
            )
            .clicked()
            {
                self.form(false);
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, body: Rect, p: &ProjectEntry) {
        let t = self.style;
        let path = &p.path;
        let margin = if body.width() > 650. { 34. } else { 21. };
        let r = body.shrink2(vec2(margin, 0.));
        let prefs = self.prefs.preferences(path);
        let y = body.bottom() - FOOTER_HEIGHT;
        let viewport = Rect::from_min_max(r.min, pos2(r.right(), y - 8.));
        panel(ui, viewport, "details", |ui| {
            ScrollArea::vertical()
                .id_salt(path)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let compact = body.height() < 600.;
                    let dy = if compact { 48. } else { 58. };
                    // On short windows both cards fit by omitting the second heading.
                    let tight = viewport.height() < 382.;
                    let launch_top = if compact { 120. } else { 155. };
                    let gap = if tight {
                        GAP
                    } else if compact {
                        51.
                    } else {
                        62.
                    };
                    let details_top = launch_top + dy * 2. + gap;
                    let (_, bounds) =
                        ui.allocate_space(vec2(ui.available_width(), details_top + dy * 2. + GAP));
                    let x = bounds.left();
                    let top = bounds.top();
                    let right = bounds.right();
                    let center = pos2(x, top + if compact { 31. } else { 44. });
                    text(
                        ui,
                        center,
                        bounds.width() - 100.,
                        &p.name,
                        bold(if compact { 25. } else { 30. }),
                        t.text,
                    );
                    let menu = Rect::from_center_size(
                        pos2(right - CONTROL / 2., center.y),
                        Vec2::splat(CONTROL),
                    );
                    if t.icon_button(
                        ui,
                        menu.translate(vec2(-CONTROL - GAP, 0.)),
                        if p.pinned {
                            "Remove favorite"
                        } else {
                            "Add to favorites"
                        },
                        if p.pinned { Icon::Favorite } else { Icon::Star },
                        if p.pinned {
                            Kind::Selected
                        } else {
                            Kind::Plain
                        },
                    )
                    .clicked()
                    {
                        self.store.toggle_pin(path);
                        self.reveal_selection = true;
                        self.save_store();
                    }
                    let more =
                        t.icon_button(ui, menu, "Project actions", Icon::Ellipsis, Kind::Plain);
                    Popup::from_toggle_button_response(&more).show(|ui| {
                        if choice(ui, false, "Show in folder") {
                            self.reveal(path);
                        }
                        if prefs.approval.is_some() && choice(ui, false, "Forget package approval")
                        {
                            self.prefs.project(path).set_provider(Some(Mode::Unbound));
                            self.save();
                        }
                        if choice(ui, false, "Remove from list") {
                            self.dialog = Some(Dialog::RemoveProject(p.clone()));
                        }
                    });
                    let at = center + vec2(0., 35.);
                    t.icon(ui, at + vec2(7., 0.), Icon::Folder, 15., t.dim);
                    let label = short(path);
                    let font = FontId::proportional(14.);
                    let w = ui
                        .painter()
                        .layout_no_wrap(label.clone(), font.clone(), t.dim)
                        .size()
                        .x
                        .min(bounds.width() - 65.);
                    text(ui, at + vec2(23., 0.), w + 2., &label, font, t.dim);
                    if t.icon_button(
                        ui,
                        Rect::from_center_size(at + vec2(w + 42., 0.), Vec2::splat(30.)),
                        "Copy project path",
                        Icon::Copy,
                        Kind::Plain,
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(path.display().to_string());
                    }
                    for (heading, y, first) in [
                        (Some("Launch settings"), launch_top, 0),
                        ((!tight).then_some("Project details"), details_top, 2),
                    ] {
                        if let Some(heading) = heading {
                            text(
                                ui,
                                pos2(x, top + y - 22.),
                                bounds.width(),
                                heading,
                                bold(17.),
                                t.text,
                            );
                        }
                        let card =
                            Rect::from_min_size(pos2(x, top + y), vec2(bounds.width(), dy * 2.));
                        t.card(ui, card);
                        for i in 0..2 {
                            let index = first + i;
                            let (icon, key) = [
                                (Icon::Box, "Engine"),
                                (Icon::Package, "Packages"),
                                (Icon::Scan, "Render pipeline"),
                                (Icon::Clock3, "Last opened"),
                            ][index];
                            let cy = card.top() + (i as f32 + 0.5) * dy;
                            if i > 0 {
                                ui.painter().hline(
                                    x + 18.0..=right - 18.,
                                    cy - dy * 0.5,
                                    Stroke::new(1., t.line),
                                );
                            }
                            t.icon(ui, pos2(x + 27., cy), icon, 17., t.dim);
                            text(
                                ui,
                                pos2(x + 48., cy),
                                138.,
                                key,
                                FontId::proportional(15.),
                                t.soft,
                            );
                            let select = Rect::from_center_size(
                                pos2(right - 18. - ACTION / 2., cy),
                                vec2(ACTION, CONTROL),
                            );
                            if index == 0 {
                                let label = prefs
                                    .version
                                    .as_ref()
                                    .map(|v| format!("Unbound {v}"))
                                    .unwrap_or_else(|| "Select engine".into());
                                t.dropdown(ui, select, key, &label, |ui| {
                                    for engine in self.engines.iter().filter(|e| e.protocol == 1) {
                                        if choice(
                                            ui,
                                            prefs.version.as_ref() == Some(&engine.version),
                                            &format!("Unbound {}", engine.version),
                                        ) {
                                            self.prefs
                                                .project(path)
                                                .set_engine(engine.version.clone());
                                            self.failures.remove(path);
                                        }
                                    }
                                    if choice(ui, false, "Manage engines…") {
                                        self.page = Page::Engines;
                                    }
                                });
                                if self.prefs.preferences(path).version != prefs.version {
                                    self.save();
                                }
                            } else if index == 1 {
                                let mode = prefs.provider.unwrap_or(self.prefs.provider);
                                t.dropdown(ui, select, key, name(mode), |ui| {
                                    if let Some(next) = providers(ui, mode) {
                                        self.prefs.project(path).set_provider(Some(next));
                                        self.save();
                                        self.failures.remove(path);
                                    }
                                    if choice(ui, prefs.provider.is_none(), "Use default") {
                                        self.prefs.project(path).set_provider(None);
                                        self.save();
                                    }
                                });
                            } else {
                                let value = match index {
                                    2 => p.render_pipeline.clone(),
                                    _ => relative(p.last_opened_unix),
                                };
                                let font = bold(15.);
                                let width = ui
                                    .painter()
                                    .layout_no_wrap(value.clone(), font.clone(), t.text)
                                    .size()
                                    .x
                                    .min(bounds.width() - 190.);
                                text(
                                    ui,
                                    pos2(right - width - 19., cy),
                                    width + 2.,
                                    &value,
                                    font,
                                    t.text,
                                );
                            }
                        }
                    }
                });
        });
        ui.painter().hline(r.x_range(), y, Stroke::new(1., t.line));
        let button = right_action(Rect::from_min_max(pos2(r.left(), y), r.max), 0., ACTION);
        let missing = self.missing.get(path) == Some(&true);
        let running = self.editors.iter().any(|e| e.request.path == *path);
        let installed = self
            .engines
            .iter()
            .any(|e| e.protocol == 1 && Some(&e.version) == prefs.version.as_ref());
        let release = self
            .catalog
            .engines
            .iter()
            .find(|r| Some(&r.version) == prefs.version.as_ref())
            .cloned();
        let (status, status_icon, action, icon) = if missing {
            (
                "Folder missing",
                Icon::CircleAlert,
                "Locate project",
                Icon::FolderOpen,
            )
        } else if running {
            ("Editor running", Icon::CircleCheck, "Running", Icon::Play)
        } else if !self.scanned {
            ("Checking engines", Icon::Clock3, "Open project", Icon::Play)
        } else if !installed {
            (
                "Engine required",
                Icon::CircleAlert,
                if release.is_some() {
                    "Install engine"
                } else {
                    "Select engine"
                },
                Icon::Download,
            )
        } else if self.failures.contains_key(path) {
            (
                "Last launch failed",
                Icon::CircleAlert,
                "Retry",
                Icon::RefreshCw,
            )
        } else {
            (
                "Ready to open",
                Icon::CircleCheck,
                "Open project",
                Icon::Play,
            )
        };
        t.icon(
            ui,
            pos2(r.left() + 9., button.center().y),
            status_icon,
            17.,
            t.text,
        );
        text(
            ui,
            pos2(r.left() + 27., button.center().y),
            r.width() - 202.,
            status,
            FontId::proportional(14.),
            t.soft,
        );
        if t.button(
            ui,
            button,
            action,
            Some(icon),
            if running || !self.scanned {
                Kind::Secondary
            } else {
                Kind::Primary
            },
        )
        .clicked()
            && self.scanned
            && !running
        {
            if missing {
                self.locate(p);
            } else if installed {
                self.open(path);
            } else if let Some(release) = release {
                self.enqueue(Job::Engine(release));
                self.page = Page::Downloads;
            } else {
                self.page = Page::Engines;
            }
        }
    }

    pub(super) fn reveal(&mut self, path: &Path) {
        let program = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        match std::process::Command::new(program).arg(path).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => self.error("Could not show folder", e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_search_centers_hint_shortcut_and_query_at_each_scale() {
        let ctx = egui::Context::default();
        let mut hub = Hub::from_settings(
            &ctx,
            Options::default(),
            Settings::default(),
            ProjectsStore::default(),
        );
        for scale in [1., 1.25, 2.] {
            for size in [vec2(1160., 760.), vec2(700., 480.)] {
                for query in ["", "Testing"] {
                    hub.search = query.to_owned();
                    let mut input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    };
                    input
                        .viewports
                        .get_mut(&egui::ViewportId::ROOT)
                        .unwrap()
                        .native_pixels_per_point = Some(scale);
                    let mut output = ctx.run_ui(input, |ui| hub.draw(ui));
                    output.textures_delta.clear();
                    let shapes = &output.shapes;
                    let field = shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Rect(r)
                                if r.fill == hub.style.field
                                    && r.rect.contains(pos2(40., 100.)) =>
                            {
                                Some(r.rect)
                            }
                            _ => None,
                        })
                        .expect("search field");
                    let check = |needle: &str| {
                        let text = shapes
                            .iter()
                            .find_map(|s| match &s.shape {
                                egui::Shape::Text(t) if t.galley.text() == needle => {
                                    Some(t.visual_bounding_rect())
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| panic!("missing {needle}"));
                        let offset = text.center().y - field.center().y;
                        assert!(
                            offset.abs() <= 1.5,
                            "{needle} off center by {offset} at {scale}x in {size:?}"
                        );
                    };
                    if query.is_empty() {
                        check("Search projects");
                        check("/");
                    } else {
                        check(query);
                    }
                }
            }
        }
    }
}
