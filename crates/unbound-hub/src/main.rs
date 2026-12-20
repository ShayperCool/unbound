use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(Default)]
struct Options {
    theme: Option<String>,
    screenshot: Option<PathBuf>,
    frames: Option<u32>,
}

fn parse(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Option<Options>> {
    let mut options = Options::default();
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("Missing value for {}", arg.display()))
        };
        match arg.to_str() {
            Some("--version" | "-V") => {
                println!("unbound-hub {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Some("--help" | "-h") => {
                println!("unbound-hub [--theme NAME] [--frames N] [--screenshot FILE]");
                return Ok(None);
            }
            Some("--theme") => {
                options.theme = Some(
                    value()?
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Invalid theme name"))?,
                )
            }
            Some("--screenshot") => options.screenshot = Some(value()?.into()),
            Some("--frames") => {
                options.frames = Some(
                    value()?
                        .to_string_lossy()
                        .parse()
                        .context("Invalid frame count")?,
                )
            }
            _ => anyhow::bail!("Unknown argument {}", arg.display()),
        }
    }
    Ok(Some(options))
}

mod app;
mod instance;
mod launch;
mod settings;
mod task;
mod widgets;

fn start() -> Result<()> {
    let Some(options) = parse(std::env::args_os().skip(1))? else {
        return Ok(());
    };
    let config = settings::Settings::path();
    // The launcher must release its probe lock before handing off to a staged Hub.
    if instance::Instance::acquire(&config)?.is_none() {
        return Ok(());
    }
    let warning = match unbound_hub::distribution::bootstrap() {
        Ok(true) => return Ok(()),
        Ok(false) => None,
        Err(e) => Some(format!("{e:#}")),
    };
    let Some(instance) = instance::Instance::acquire(&config)? else {
        return Ok(());
    };
    let (prefs, recovery) = settings::Settings::recover(&config)?;
    app::run(options, warning, instance, prefs, recovery)
}

fn main() {
    let message = match std::panic::catch_unwind(start) {
        Ok(Ok(())) => return,
        Ok(Err(error)) => format!("{error:#}"),
        Err(payload) => payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|e| e.to_string()))
            .unwrap_or_else(|| "Unexpected application failure.".into()),
    };
    let message = format!("Unbound Hub could not start.\n\n{message}");
    eprintln!("{message}");
    if std::env::var_os("UNBOUND_HUB_READY").is_none()
        && !std::env::args_os().any(|a| a == "--frames" || a == "--screenshot")
    {
        unbound_project::launcher::show_startup_error(&message);
    }
    std::process::exit(1);
}
