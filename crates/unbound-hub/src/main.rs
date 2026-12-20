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

fn main() -> Result<()> {
    let _ = parse(std::env::args_os().skip(1))?;
    Ok(())
}
