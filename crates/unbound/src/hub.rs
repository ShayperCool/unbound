//! Compatibility entry points for installations where the engine is still the desktop shortcut.
use anyhow::{Context, Result, bail};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};
use unbound_project::launcher::{canonical_clean, show_startup_error};

fn acquire_engine_lease(path: &Path) -> Result<std::fs::File> {
    let lock = std::fs::File::open(path).context("Cannot open the Hub engine lease")?;
    lock.try_lock_shared()
        .context("The selected engine is being updated. Retry when the update is complete.")?;
    Ok(lock)
}

/// Consume the per-launch channel and keep the installation locked even if the Hub exits.
///
/// # Safety
/// Call only during single-threaded setup, before any other thread can read the environment.
pub unsafe fn attach() -> Result<Option<std::fs::File>> {
    let Some(status) = env::var_os("UNBOUND_HUB_STATUS") else {
        return Ok(None);
    };
    let lease = env::var_os("UNBOUND_HUB_ENGINE_LEASE");
    unsafe {
        env::remove_var("UNBOUND_HUB_STATUS");
        env::remove_var("UNBOUND_HUB_ENGINE_LEASE");
        unbound_project::packages::hub::attach()?;
    }
    unbound_project::launcher::attach_status(Path::new(&status))?;
    lease
        .as_deref()
        .map(|p| acquire_engine_lease(Path::new(p)))
        .transpose()
}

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

fn installed_command(
    theme: Option<&str>,
    screenshot: Option<&Path>,
    frames: Option<u32>,
) -> Result<Command> {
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
    Ok(command(&engine, &hub, theme, screenshot, frames))
}

pub fn launch(
    theme: Option<String>,
    screenshot: Option<PathBuf>,
    frames: Option<u32>,
) -> Result<()> {
    let display_error = |error: &anyhow::Error| {
        if screenshot.is_none() && frames.is_none() {
            show_startup_error(&format!("{error:#}"));
        }
    };
    let mut cmd = installed_command(theme.as_deref(), screenshot.as_deref(), frames)
        .inspect_err(display_error)?;
    let context = format!("Cannot start {}", cmd.get_program().display());
    // Preserve the process lifetime for terminal callers and screenshot automation.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec()).context(context).inspect_err(display_error)
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().context(context).inspect_err(display_error)?;
        anyhow::ensure!(status.success(), "Unbound Hub exited with {status}");
        Ok(())
    }
}

/// File > Open Project should release the old Editor and its installation lease.
pub fn reopen(theme: Option<String>) -> Result<()> {
    installed_command(theme.as_deref(), None, None)
        .and_then(|mut cmd| cmd.spawn().context("Cannot start Unbound Hub"))
        .inspect_err(|error| show_startup_error(&format!("{error:#}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_lease_survives_hub_shutdown_and_prevents_removal() {
        let path = env::temp_dir().join(format!("unbound-lease-test-{}", std::process::id()));
        let writer = std::fs::File::create(&path).unwrap();
        let hub = acquire_engine_lease(&path).unwrap();
        let editor = acquire_engine_lease(&path).unwrap();
        drop(hub);
        assert!(writer.try_lock().is_err());
        drop(editor);
        writer.try_lock().unwrap();
        assert!(acquire_engine_lease(&path).is_err());
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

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
