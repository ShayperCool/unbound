//! Populates the local cache with a Unity release's canonical Linux Editor API reference
//! (`Managed/UnityEngine` + `AndroidPlayer`, `LinuxStandaloneSupport`, `iOSSupport` modules) so
//! build-time stub generation can run on machines without Unity Hub (such as CI runners).
use anyhow::{Result, bail};
use std::path::Path;
use unbound_compat::{MeasuredFamily, UnityVersion};
use unbound_project::{UnityInstall, editor_archive, install};

fn resolve_release(arg: &str) -> Result<UnityVersion> {
    if arg == "6000.0" {
        return Ok(MeasuredFamily::Unity6000_0.release());
    }
    arg.parse::<UnityVersion>()
        .map_err(|e| anyhow::anyhow!("invalid Unity release or family '{arg}': {e}"))
}

fn has_reference_platforms(data: &Path) -> bool {
    data.ends_with("Editor/Data")
        && install::API_REFERENCE_PLATFORMS
            .iter()
            .all(|platform| data.join("PlaybackEngines").join(platform).is_dir())
}

fn main() -> Result<()> {
    let arg = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "6000.0".to_string());
    let release = resolve_release(&arg)?;

    if let Ok(explicit) = std::env::var("UNBOUND_UNITY")
        && !explicit.is_empty()
    {
        let Some(data) = install::data_dir(Path::new(&explicit)) else {
            bail!("UNBOUND_UNITY ('{explicit}') is not a Unity installation");
        };
        if has_reference_platforms(&data) {
            println!("{}", data.display());
            return Ok(());
        }
        let install = UnityInstall {
            data,
            version: release,
        };
        let reference = install.api_reference()?;
        println!(
            "{}",
            reference
                .managed_engine_dir
                .parent()
                .and_then(Path::parent)
                .unwrap_or(&reference.managed_engine_dir)
                .display()
        );
        return Ok(());
    }

    if cfg!(target_os = "linux")
        && let Some(data) = install::installed_data(&release.to_string())
        && has_reference_platforms(&data)
    {
        println!("{}", data.display());
        return Ok(());
    }

    let data = editor_archive::fetch_api_reference(release)?;
    println!("{}", data.display());
    Ok(())
}
