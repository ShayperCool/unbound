//! End-to-end checks on the fixture project (tests/projects/hello): the game runs, and a code
//! edit made while it runs is patched in. They start the managed runtime, so they run only with
//! `UNBOUND_INTEGRATION=1`.
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn enabled() -> bool {
    std::env::var_os("UNBOUND_INTEGRATION").is_some()
}

/// A fresh copy of the fixture (tests never edit the repository's).
fn fixture_copy(name: &str) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/hello");
    let target =
        std::env::temp_dir().join(format!("unbound-fixture-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&target);
    copy_dir(&source, &target);
    target
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path
            .file_name()
            .is_some_and(|n| n == "Library" || n == "LibraryUnbound")
        {
            continue;
        }
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &dest);
        } else {
            std::fs::copy(&path, &dest).unwrap();
        }
    }
}

fn unbound() -> Command {
    Command::new(env!("CARGO_BIN_EXE_unbound"))
}

#[test]
fn the_fixture_runs_its_script() {
    if !enabled() {
        return;
    }
    let project = fixture_copy("run");
    let output = unbound()
        .args(["run", "--headless", "100", "-p"])
        .arg(&project)
        // GuiChecks: a click on its button, a click into its text field, then typing.
        .args([
            "--tap",
            "20:30,30",
            "--tap",
            "40:50,75",
            "--type",
            "50:hi\\bx!",
            "--fixed-fps",
            "20",
        ])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr).to_string()
        + &String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{log}");
    assert_eq!(log.matches("hello one").count(), 3, "{log}");
    // UnityGUI: the click, the typed text (Backspace took the "i") and the automatic layout of
    // a 200-pixel area: a stretching button across it, and a flexible space pushing the last
    // button to its right edge.
    assert!(
        log.contains("gui clicks 1 text 'hx!' wide 0 200 right 200 50"),
        "{log}"
    );
    assert!(!log.contains("GUI Error"), "{log}");
    // --fixed-fps 20: 79 frames of 1/20 s each before frame 80 (the first frame has no delta).
    assert!(log.contains("fixed time 3.9500 delta 0.0500"), "{log}");
    // RuntimeChecks: a texture through PNG bytes and back (the native image codec), and an OBJ
    // model loaded as its prefab with its mesh. LoadImage selects ARGB32 for this PNG, as
    // measured by the texture CPU probe in the 6000.0.71f1 Editor.
    assert!(
        log.contains("image True 3x2 RGBA(1.000, 0.000, 0.000, 1.000) RGBA(0.000, 0.000, 1.000, 1.000) ARGB32"),
        "{log}"
    );
    assert!(
        log.contains("model Quad 4 vertices 2 triangles (1.00, 1.00, 0.00)"),
        "{log}"
    );
    // TextCore's font engine on the built-in font (Liberation Sans): FreeType's metrics, the
    // glyph packed after padding plus gutter, the SDF clear at the padding's corner, and kerning
    // in font units.
    assert!(
        log.contains("fontengine Success Liberation Sans Regular 90 ascent 81.475 cap 62 glyph 36 advance 60.03125 rect 60x62"),
        "{log}"
    );
    assert!(
        log.contains("atlas True at 10,10 used 1 corner 0.00"),
        "{log}"
    );
    assert!(log.contains("kern AV -152"), "{log}");
    // Floats as Unity's Mono prints them, whatever the call: 7 or 15 significant digits, and
    // other formats rounding those digits again.
    assert!(
        log.contains("format 1850 1850 1.01 0.3333333 1.01 0.3 0.3 0.3333333 0.30000000000000004"),
        "{log}"
    );
}

/// Editor code finds a `Library/` as in the Editor, which always has one: Unbound's own
/// `Library/Unbound/Library`, kept from run to run. Unity's `Library/` stays out of the game's
/// view and untouched outside `Library/Unbound/`.
#[test]
fn editor_code_has_a_library_of_its_own() {
    if !enabled() {
        return;
    }
    let project = fixture_copy("view-library");
    let run = || {
        let status = unbound()
            .args(["run", "--headless", "3", "--no-watch", "-p"])
            .arg(&project)
            .status()
            .unwrap();
        assert!(status.success());
    };
    run();
    let data = project.join("Library/Unbound");
    let library = data.join("ProjectView/Library");
    assert!(std::fs::symlink_metadata(&library).unwrap().is_symlink());
    assert_eq!(
        library.canonicalize().unwrap(),
        data.join("Library").canonicalize().unwrap()
    );
    assert!(!library.join("Unbound").exists());
    assert!(!project.join("LibraryUnbound").exists());
    std::fs::write(library.join("written-by-editor-code.txt"), "kept").unwrap();
    let fresh_library: Vec<_> = std::fs::read_dir(project.join("Library"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(fresh_library, ["Unbound"]);

    // A project the Editor has opened: its Library/ is not what the game sees, and its own files
    // in Library/ stay untouched.
    std::fs::write(project.join("Library/unity.txt"), "Unity's").unwrap();
    run();
    assert!(!library.join("unity.txt").exists());
    assert!(!library.join("Unbound").exists());
    assert_eq!(
        std::fs::read_to_string(library.join("written-by-editor-code.txt")).unwrap(),
        "kept"
    );
    let mut unity: Vec<_> = std::fs::read_dir(project.join("Library"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    unity.sort();
    assert_eq!(unity, ["Unbound", "unity.txt"]);
    assert_eq!(
        std::fs::read_to_string(project.join("Library/unity.txt")).unwrap(),
        "Unity's"
    );
}

/// Whatever a run makes for itself goes to Unbound's directory (`Library/Unbound` by default,
/// isolated from Unity's files in `Library/`, and never `LibraryUnbound`), or where
/// `--project-data` says when given, outside the project too.
#[test]
fn a_run_keeps_nothing_in_library_and_follows_the_place_asked_for() {
    if !enabled() {
        return;
    }
    let project = fixture_copy("data-default");
    let status = unbound()
        .args(["run", "--headless", "3", "--no-watch", "-p"])
        .arg(&project)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!project.join(unbound_project::FORMER_UNBOUND_DIR).exists());
    let data = project.join("Library/Unbound");
    assert!(data.join("ProjectView/Assets").exists());
    assert_eq!(
        std::fs::read_to_string(data.join(".gitignore")).unwrap(),
        "*\n"
    );
    assert!(data.join("Editor.log").is_file());
    // The view shows the project without Unbound's directory and without a nested Library/Unbound.
    assert!(!data.join("ProjectView/Library/Unbound").exists());
    assert!(!data.join("ProjectView/LibraryUnbound").exists());

    let project = fixture_copy("data-outside");
    let outside = std::env::temp_dir().join(format!("unbound-fixture-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    let status = unbound()
        .args(["run", "--headless", "3", "--no-watch", "--project-data"])
        .arg(&outside)
        .arg("-p")
        .arg(&project)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!project.join(unbound_project::FORMER_UNBOUND_DIR).exists());
    assert!(!project.join("Library").exists());
    assert!(outside.join("ProjectView/Assets").exists());
    assert!(outside.join("Editor.log").is_file());
    assert!(!outside.join(".gitignore").exists());

    // A place in an authored folder or Unity's Library/ root is refused before anything is written.
    for refused in ["Assets/Data", "Library", "Library/Other"] {
        let project = fixture_copy("data-refused");
        let output = unbound()
            .args([
                "run",
                "--headless",
                "3",
                "--no-watch",
                "--project-data",
                refused,
                "-p",
            ])
            .arg(&project)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{refused}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("--project-data"),
            "{refused}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!project.join(refused).exists(), "{refused}");
        assert!(!project.join("Library/Unbound").exists(), "{refused}");
        assert!(!project.join("LibraryUnbound").exists(), "{refused}");
    }
}

/// A watched headless run whose output lines arrive on a channel; `edit` runs once `ready`
/// shows up in the log. Returns the whole log and whether the run succeeded.
fn run_with_edit(name: &str, ready: &str, edit: impl FnOnce(&Path)) -> (String, bool) {
    run_with_edits(name, Some("debug"), vec![(ready, Box::new(edit))])
}

type Edit<'a> = Box<dyn FnOnce(&Path) + 'a>;

/// Runs the fixture with hot reload, and once the log has each step's text, makes its edit.
/// `optimization` is the Code Optimization mode to start in (the Editor's default when `None`).
fn run_with_edits(
    name: &str,
    optimization: Option<&str>,
    steps: Vec<(&str, Edit)>,
) -> (String, bool) {
    let project = fixture_copy(name);
    let mut command = unbound();
    command.env_remove("UNBOUND_CODE_OPTIMIZATION");
    if let Some(mode) = optimization {
        command.env("UNBOUND_CODE_OPTIMIZATION", mode);
    }
    let mut child = command
        .args(["run", "--headless", "420", "--watch", "-p"])
        .arg(&project)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Both streams, line by line, into one channel.
    let (lines, received) = std::sync::mpsc::channel::<String>();
    let readers: Vec<_> = [
        Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>,
        Box::new(child.stderr.take().unwrap()),
    ]
    .into_iter()
    .map(|stream| {
        let lines = lines.clone();
        std::thread::spawn(move || {
            for line in
                std::io::BufRead::lines(std::io::BufReader::new(stream)).map_while(Result::ok)
            {
                let _ = lines.send(line);
            }
        })
    })
    .collect();
    drop(lines);
    // Edit once the game runs the original code (compiling may take a while on a cold cache).
    let mut log = String::new();
    for (ready, edit) in steps {
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        let start = log.len();
        while !log[start..].contains(ready) {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match received.recv_timeout(wait) {
                Ok(line) => {
                    log.push_str(&line);
                    log.push('\n');
                }
                Err(_) => panic!("the game never logged {ready:?}:\n{log}"),
            }
        }
        edit(&project);
    }
    for line in received {
        log.push_str(&line);
        log.push('\n');
    }
    for reader in readers {
        reader.join().unwrap();
    }
    let status = child.wait().unwrap();
    (log, status.success())
}

fn edit_script(project: &Path, edit: impl FnOnce(String) -> String) {
    let script = project.join("Assets/Scripts/Hello.cs");
    let text = edit(std::fs::read_to_string(&script).unwrap());
    std::fs::write(&script, text).unwrap();
}

#[test]
fn a_code_edit_is_patched_into_the_running_game() {
    if !enabled() {
        return;
    }
    // The edited method formats floats: its new IL is redirected like the loaded code's.
    let (log, ok) = run_with_edit("hot", "hello one", |project| {
        edit_script(project, |text| {
            text.replace(
                "=> \"one\"",
                "=> \"two \" + 1849.9999f.ToString() + \" \" + string.Format(\"{0:F2}\", 1.005)",
            )
        })
    });
    assert!(ok, "{log}");
    assert!(
        log.contains("hello two 1850 1.01"),
        "the edit was not applied (or formats floats as .NET does):\n{log}"
    );
    assert!(
        !log.contains("restarting"),
        "a patchable edit restarted the game:\n{log}"
    );
}

#[test]
fn an_edit_that_cannot_be_patched_restarts_the_game() {
    if !enabled() {
        return;
    }
    // A field's type changes: Edit and Continue cannot apply that to live objects.
    let (log, ok) = run_with_edit("restart", "hello one", |project| {
        edit_script(project, |text| {
            text.replace("public int every = 30;", "public long every = 30;")
                .replace("=> \"one\"", "=> \"three\"")
        })
    });
    assert!(ok, "{log}");
    assert!(log.contains("restarting it"), "{log}");
    assert!(
        log.contains("hello three"),
        "the restarted game did not run the edit:\n{log}"
    );
}

#[test]
fn an_edit_to_release_code_restarts_in_debug_and_later_edits_patch() {
    if !enabled() {
        return;
    }
    // The Editor's default is Release: optimized code cannot be patched, so the first edit
    // restarts the game, which then compiles in Debug and patches the second edit in place.
    let edit = |to: &'static str| -> Edit<'static> {
        Box::new(move |project: &Path| {
            edit_script(project, |text| {
                let at = text.find("=> \"").unwrap();
                let end = at + 4 + text[at + 4..].find('"').unwrap();
                format!("{}=> \"{to}{}", &text[..at], &text[end..])
            })
        })
    };
    let (log, ok) = run_with_edits(
        "release",
        None,
        vec![("hello one", edit("two")), ("hello two", edit("three"))],
    );
    assert!(ok, "{log}");
    assert!(log.contains("compiled with optimizations"), "{log}");
    assert!(log.contains("compiled in Debug from now on"), "{log}");
    assert!(
        log.contains("code patched"),
        "the second edit was not patched in:\n{log}"
    );
    assert!(log.contains("hello three"), "{log}");
}
