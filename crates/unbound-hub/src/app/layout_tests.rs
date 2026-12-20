use super::*;

fn fixture() -> (Hub, egui::Context) {
    let ctx = egui::Context::default();
    let mut hub = Hub::from_settings(
        &ctx,
        Options::default(),
        Settings::default(),
        ProjectsStore::default(),
    );
    hub.engines.push(Engine {
        version: "1.2.3".into(),
        executable: "engine".into(),
        managed: false,
        protocol: 1,
    });
    hub.scanned = true;
    (hub, ctx)
}

struct Screen(Vec<egui::epaint::ClippedShape>);

impl Screen {
    fn draw(ctx: &egui::Context, size: Vec2, hub: &mut Hub) -> Self {
        for _ in 0..3 {
            Self::frame(ctx, size, hub, vec![]);
        }
        Self::frame(ctx, size, hub, vec![])
    }

    fn frame(ctx: &egui::Context, size: Vec2, hub: &mut Hub, events: Vec<egui::Event>) -> Self {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                hub.draw(ui);
                hub.show_dialog(ctx);
            },
        );
        output.textures_delta.clear();
        Self(output.shapes)
    }

    fn boxes(&self) -> impl DoubleEndedIterator<Item = Rect> + '_ {
        self.0.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r)
                if (r.fill != Color32::TRANSPARENT || !r.stroke.is_empty())
                    && r.rect.height() >= 30.
                    && r.rect.height() <= 50. =>
            {
                Some(r.rect)
            }
            _ => None,
        })
    }

    fn assert_no_compatibility_field(&self) {
        for shape in &self.0 {
            if let egui::Shape::Text(t) = &shape.shape {
                assert_ne!(t.galley.text(), "Unity version");
                assert_ne!(t.galley.text(), unbound_compat::DEFAULT_RELEASE);
            }
        }
    }

    fn control(&self, label: &str) -> Rect {
        let text = self
            .0
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing label {label}"));
        let rect = self
            .boxes()
            .rev()
            .find(|r| r.contains(text.center()))
            .unwrap_or_else(|| panic!("missing control {label} at {text:?}"));
        assert!(
            rect.shrink(5.).contains_rect(text),
            "{label} {text:?} overflows {rect:?}"
        );
        rect
    }

    fn row(&self, labels: &[&str]) -> Rect {
        let first = self.control(labels[0]);
        let mut bounds = first;
        for label in &labels[1..] {
            let button = self.control(label);
            assert!(
                (button.size() - first.size()).length() <= 1.,
                "unequal buttons {labels:?}: {first:?} and {button:?}"
            );
            assert!((button.top() - first.top()).abs() <= 0.5);
            assert!(
                (button.left() - bounds.right() - 10.).abs() <= 1.,
                "gap before {label}"
            );
            bounds.extend_with(button.max);
        }
        bounds
    }
}

#[test]
fn folder_picker_and_engine_share_edges_and_control_height() {
    let (mut hub, ctx) = fixture();
    for create in [false, true] {
        hub.form(create);
        let screen = Screen::draw(&ctx, vec2(1160., 760.), &mut hub);
        let path = screen.control("Select a folder or paste a path");
        let picker = screen
            .boxes()
            .find(|r| r.left() > path.right() && (r.center().y - path.center().y).abs() < 2.)
            .expect("folder picker");
        let engine = screen.control("Unbound 1.2.3");
        assert!(
            (picker.right() - engine.right()).abs() <= 0.5,
            "picker {picker:?} and engine {engine:?}"
        );
        assert_eq!(path.left(), engine.left());
        for r in [path, picker, engine] {
            assert!((r.height() - 40.).abs() <= 0.5, "height of {r:?}");
        }
        if create {
            assert_eq!(screen.control("Project name").width(), engine.width());
        }
    }
}

#[test]
fn project_actions_fill_equal_columns_even_when_disabled() {
    let (mut hub, ctx) = fixture();
    for size in [vec2(1160., 760.), vec2(700., 480.)] {
        hub.form(false);
        for folder in ["", "Folder with spaces"] {
            let Some(Dialog::Form(f)) = &mut hub.dialog else {
                panic!()
            };
            f.folder = folder.into();
            let screen = Screen::draw(&ctx, size, &mut hub);
            let actions = screen.row(&["Cancel", "Add", "Add & open"]);
            let engine = screen.control("Unbound 1.2.3");
            assert!(
                (actions.left() - engine.left()).abs() <= 1.
                    && (actions.right() - engine.right()).abs() <= 1.
            );
            assert_eq!(actions.height(), engine.height());
        }
    }
}

#[test]
fn sidebar_actions_and_download_history_use_consistent_rows() {
    let (mut hub, ctx) = fixture();
    hub.history.push_front(History {
        label: "Could not download".into(),
        result: "Connection lost".into(),
        failed: true,
        retry: Some(Job::Import(PathBuf::new())),
    });
    for size in [vec2(1160., 760.), vec2(700., 480.)] {
        hub.page = Page::Projects;
        let screen = Screen::draw(&ctx, size, &mut hub);
        let actions = screen.row(&["Add", "New project"]);
        assert_eq!(actions.left(), screen.control("Search projects").left());
        hub.page = Page::Downloads;
        let screen = Screen::draw(&ctx, size, &mut hub);
        let history = screen.row(&["Details", "Retry"]);
        assert_eq!(actions.height(), history.height());
        assert_eq!(history.height(), screen.control("Clear history").height());
    }
}

#[test]
fn error_recovery_and_package_choices_keep_the_same_geometry() {
    let (mut hub, ctx) = fixture();
    for size in [vec2(1160., 760.), vec2(700., 480.)] {
        hub.dialog = Some(Dialog::Error {
            title: "Could not open project".into(),
            message: "Project\nCompile\n\nCompile failed".into(),
            project: Some("project".into()),
        });
        let recovery =
            Screen::draw(&ctx, size, &mut hub).row(&["Copy details", "Change engine", "Retry"]);
        for mode in [Mode::Unbound, Mode::Hybrid, Mode::Unity] {
            hub.dialog = Some(Dialog::Gate(Event::Packages(PackageReview {
                mode,
                unity: vec![],
                fingerprint: String::new(),
            })));
            let screen = Screen::draw(&ctx, size, &mut hub);
            let choices = screen.row(&["Hybrid", "Unity"]);
            assert_eq!(choices.width(), recovery.width());
            let confirm = match mode {
                Mode::Hybrid => "Continue with Hybrid",
                Mode::Unity => "Continue with Unity",
                Mode::Unbound => "Continue",
            };
            let actions = screen.row(&["Cancel", confirm]);
            assert_eq!(actions.right(), choices.right());
            assert_eq!(actions.height(), recovery.height());
        }
        hub.dialog = Some(Dialog::Gate(Event::References {
            release: unbound_compat::DEFAULT_RELEASE.parse().unwrap(),
            plan: Ok(unbound_project::editor_archive::DownloadPlan {
                release: unbound_compat::DEFAULT_RELEASE.parse().unwrap(),
                target_dir: PathBuf::new(),
                parts: vec![],
                total_bytes: Some(12 << 30),
            }),
        }));
        Screen::draw(&ctx, size, &mut hub).row(&["Cancel", "Locate Unity", "Download"]);
    }
}

#[test]
fn creation_fields_stay_visible_above_the_footer_at_minimum_height() {
    let (mut hub, ctx) = fixture();
    hub.form(true);
    for size in [vec2(700., 480.), vec2(880., 610.), vec2(1160., 760.)] {
        let screen = Screen::draw(&ctx, size, &mut hub);
        screen.assert_no_compatibility_field();
        let fields = screen.control("Unbound 1.2.3");
        let actions = screen.row(&["Cancel", "Create project"]);
        assert!(fields.bottom() + 10. <= actions.top());
        assert_eq!(actions.right(), fields.right());
        assert!(actions.bottom() < size.y);
        assert_eq!(screen.control("Project name").x_range(), fields.x_range());
        assert!(screen.control("Select a folder or paste a path").bottom() < fields.top());
    }
}

#[test]
fn settings_actions_align_even_with_a_long_custom_path() {
    let (mut hub, ctx) = fixture();
    hub.page = Page::Settings;
    hub.store.custom_unity_path = Some("long folder name/".repeat(40).into());
    let screen = Screen::draw(&ctx, vec2(700., 1100.), &mut hub);
    let updates = screen.control("Check for updates");
    let locate = screen.control("Locate Unity");
    screen.row(&["Locate Unity", "Reset"]);
    assert_eq!(updates.size(), locate.size());
    assert_eq!(updates.left(), locate.left());
}

#[test]
fn compact_form_shows_validation_message_without_clipping() {
    let (mut hub, ctx) = fixture();
    hub.form(true);
    let Some(Dialog::Form(form)) = &mut hub.dialog else {
        panic!()
    };
    form.folder = "TestFolder".into();
    let msg = "Target directory already exists.".to_string();
    form.error = Some(msg.clone());
    let screen = Screen::draw(&ctx, vec2(700., 480.), &mut hub);
    let (bounds, clip) = screen
        .0
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == msg => {
                Some((t.visual_bounding_rect(), s.clip_rect))
            }
            _ => None,
        })
        .expect("visible validation message");
    assert!(clip.contains_rect(bounds), "{bounds:?} clipped by {clip:?}");
    assert!(bounds.bottom() < screen.control("Create project").top());

    // The error disappearing while typing must not transfer focus to a different field.
    let pos = screen.control("TestFolder").right_center() - vec2(20., 0.);
    let size = vec2(700., 480.);
    for pressed in [true, false] {
        Screen::frame(
            &ctx,
            size,
            &mut hub,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    for ch in ["a", "b", "c"] {
        Screen::frame(&ctx, size, &mut hub, vec![egui::Event::Text(ch.into())]);
    }
    let Some(Dialog::Form(form)) = &hub.dialog else {
        panic!()
    };
    assert_eq!(form.folder, "TestFolderabc");
    assert!(form.error.is_none());
}

#[test]
fn library_shows_the_engine_and_both_project_details_at_minimum_size() {
    let (mut hub, ctx) = fixture();
    let path = PathBuf::from("project");
    hub.selected = Some(path.clone());
    hub.store.projects.push(ProjectEntry {
        path: path.clone(),
        name: "Test project".into(),
        unity_version: unbound_compat::DEFAULT_RELEASE.into(),
        render_pipeline: "Built-in".into(),
        last_opened_unix: 0,
        pinned: false,
    });
    hub.prefs.project(&path).set_engine("1.2.3".into());
    for size in [vec2(700., 480.), vec2(880., 480.), vec2(1160., 760.)] {
        let screen = Screen::draw(&ctx, size, &mut hub);
        screen.assert_no_compatibility_field();
        screen.control("Unbound 1.2.3");
        for label in [
            "Render pipeline",
            "Built-in",
            "Last opened",
            "Not opened yet",
        ] {
            assert!(screen.0.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t)
                if t.galley.text() == label && s.clip_rect.contains_rect(t.visual_bounding_rect()))), "{label} clipped at {size:?}");
        }
    }
}

#[test]
fn newly_selected_project_is_visible_below_the_fold() {
    let (mut hub, ctx) = fixture();
    for i in 0..12 {
        hub.store.projects.push(ProjectEntry {
            path: format!("project{i}").into(),
            name: format!("Project {i}"),
            unity_version: String::new(),
            render_pipeline: "Built-in".into(),
            last_opened_unix: 0,
            pinned: false,
        });
    }
    hub.selected = Some("project11".into());
    let screen = Screen::draw(&ctx, vec2(700., 480.), &mut hub);
    assert!(screen.0.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.text() == "Project 11" && t.pos.x < 260. && s.clip_rect.contains_rect(t.visual_bounding_rect()))));
}
