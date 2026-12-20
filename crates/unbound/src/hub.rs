//! Compatibility entry points for installations where the engine is still the desktop shortcut.
use anyhow::{Context, Result, bail};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};
use unbound_project::launcher::{canonical_clean, show_startup_error};

fn find_hub(engine: &Path, home: &Path, path: &[PathBuf], cwd: Option<&Path>) -> Result<PathBuf> {
    let name = format!("unbound-hub{}", env::consts::EXE_SUFFIX);
    let directory = engine.parent().context("Cannot locate the engine folder")?;
    let search = [
        directory.to_path_buf(),
        home.join(".unbound/bin"),
        home.join(".local/bin"),
    ];
    // A project may contain a program named unbound-hub. Never resolve PATH relative to it.
    let from_path = path
        .iter()
        .filter(|dir| dir.is_absolute() && cwd.is_none_or(|cwd| cwd != canonical_clean(dir)));
    for dir in search.iter().chain(from_path) {
        let executable = dir.join(&name);
        if executable.is_file() && canonical_clean(&executable) != engine {
            return Ok(executable);
        }
    }
    bail!(
        "Cannot find {name} beside {} or in your installation.\n\
         Install Unbound Hub from https://github.com/ShayperCool/unbound/releases or build it with cargo build -p unbound-hub.",
        engine.display()
    )
}

fn command(
    engine: &Path,
    hub: &Path,
    theme: Option<&str>,
    screenshot: Option<&Path>,
    frames: Option<u32>,
) -> Command {
    let mut cmd = Command::new(hub);
    cmd.env("UNBOUND_HUB_ENGINE", engine);
    if let Some(theme) = theme {
        cmd.arg("--theme").arg(theme);
    }
    if let Some(screenshot) = screenshot {
        cmd.arg("--screenshot").arg(screenshot);
    }
    if let Some(frames) = frames {
        cmd.arg("--frames").arg(frames.to_string());
    }
    cmd
}

pub fn launch(
    theme: Option<String>,
    screenshot: Option<PathBuf>,
    frames: Option<u32>,
) -> Result<()> {
    let _child = (|| -> Result<_> {
        let engine =
            canonical_clean(&env::current_exe().context("Cannot locate the engine executable")?);
        let path = env::var_os("PATH")
            .map(|s| env::split_paths(&s).collect::<Vec<_>>())
            .unwrap_or_default();
        let cwd = env::current_dir().ok().map(|dir| canonical_clean(&dir));
        let hub = find_hub(
            &engine,
            &unbound_project::install::home(),
            &path,
            cwd.as_deref(),
        )?;
        let mut cmd = command(
            &engine,
            &hub,
            theme.as_deref(),
            screenshot.as_deref(),
            frames,
        );
        // Replace the old process on Unix so reopening the Hub via File > Open Project
        // releases the Editor's memory, graphics device and shared installation lock.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            Err::<(), _>(cmd.exec()).with_context(|| format!("Cannot start {}", hub.display()))
        }
        #[cfg(not(unix))]
        {
            cmd.spawn()
                .with_context(|| format!("Cannot start {}", hub.display()))
        }
    })()
    .inspect_err(|error| {
        if screenshot.is_none() && frames.is_none() {
            show_startup_error(&format!("{error:#}"));
        }
    })?;
    #[cfg(not(unix))]
    if frames.is_some() || screenshot.is_some() {
        let mut child = _child;
        let status = child.wait()?;
        anyhow::ensure!(status.success(), "Unbound Hub exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_lookup_prefers_adjacent_then_installed_and_excludes_working_directory() {
        let home = env::temp_dir().join(format!("unbound-hub-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let engine = home.join("engine/unbound");
        let cwd = home.join("project");
        let name = format!("unbound-hub{}", env::consts::EXE_SUFFIX);
        let adjacent = engine.with_file_name(&name);
        let installed = home.join(".unbound/bin").join(&name);
        let on_path = home.join("path").join(&name);
        let path = [
            PathBuf::from("."),
            cwd.clone(),
            on_path.parent().unwrap().to_owned(),
        ];
        let stub = |p: &Path| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"stub").unwrap();
        };
        stub(&cwd.join(&name));
        let cwd = canonical_clean(&cwd);
        let locate = || find_hub(&engine, &home, &path, Some(&cwd));
        assert!(locate().is_err());
        stub(&on_path);
        assert_eq!(locate().unwrap(), on_path);
        stub(&installed);
        assert_eq!(locate().unwrap(), installed);
        stub(&adjacent);
        assert_eq!(locate().unwrap(), adjacent);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn hub_arguments_and_engine_location_are_passed_as_separate_values() {
        let engine = Path::new("folder with spaces/unbound");
        let cmd = command(
            engine,
            Path::new("unbound-hub"),
            Some("classic"),
            Some(Path::new("a b.png")),
            Some(2),
        );
        assert_eq!(cmd.get_program(), "unbound-hub");
        assert_eq!(
            cmd.get_envs().next().unwrap(),
            ("UNBOUND_HUB_ENGINE".as_ref(), Some(engine.as_os_str()))
        );
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "--theme",
                "classic",
                "--screenshot",
                "a b.png",
                "--frames",
                "2"
            ]
        );
    }
}
