//! Operating system dialogs available even when the application cannot initialize a GPU.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use anyhow::Context;
use anyhow::Result;
use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Command;

/// Opens the system directory chooser. Only user cancellation returns an empty selection.
#[cfg(windows)]
pub fn pick_folder_native(prompt: &str) -> Result<Option<PathBuf>> {
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, RPC_E_CHANGED_MODE},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            UI::Shell::{
                FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
                IFileOpenDialog, SIGDN_FILESYSPATH,
            },
        },
        core::HSTRING,
    };
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    // Keep all COM objects on this thread and drop them before CoUninitialize.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr != RPC_E_CHANGED_MODE {
            hr.ok()?;
        }
        let _guard = ComGuard(hr.is_ok());
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        )?;
        dialog.SetTitle(&HSTRING::from(prompt))?;
        if let Err(e) = dialog.Show(None) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(e.into());
        }
        let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        anyhow::ensure!(!raw.is_null(), "The system folder picker returned no path");
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
        Ok(Some(super::strip_windows_verbatim(std::path::Path::new(
            &path?,
        ))))
    }
}

#[cfg(target_os = "macos")]
pub fn pick_folder_native(prompt: &str) -> Result<Option<PathBuf>> {
    let script = r#"on run argv
        try
            return POSIX path of (choose folder with prompt (item 1 of argv))
        on error number -128
            return ""
        end try
    end run"#;
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", script, "--", prompt])
        .output()
        .context("Opening Finder's folder picker")?;
    if out.status.success() && out.stdout == b"\n" {
        return Ok(None);
    }
    selected_folder(out)
}

#[cfg(target_os = "linux")]
pub fn pick_folder_native(prompt: &str) -> Result<Option<PathBuf>> {
    let out = Command::new("zenity")
        .args(["--file-selection", "--directory", "--title", prompt])
        .output()
        .or_else(|e| {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e);
            }
            Command::new("kdialog")
                .arg("--getexistingdirectory")
                .arg(crate::install::home())
                .args(["--title", prompt])
                .output()
        })
        .context(
            "Cannot open the folder picker. Install zenity or kdialog, or enter the path manually",
        )?;
    selected_folder(out)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn selected_folder(out: std::process::Output) -> Result<Option<PathBuf>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    // Both Linux choosers return 1 on cancellation. GTK may also emit driver warnings.
    #[cfg(target_os = "linux")]
    if out.status.code() == Some(1) {
        return Ok(None);
    }
    anyhow::ensure!(
        out.status.success(),
        "The system folder picker failed ({}). {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim(),
    );
    // Only the final newline belongs to the dialog. Preserve spaces and arbitrary path bytes.
    let path = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    anyhow::ensure!(
        !path.is_empty(),
        "The system folder picker returned no path"
    );
    Ok(Some(PathBuf::from(OsStr::from_bytes(path))))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn pick_folder_native(_: &str) -> Result<Option<PathBuf>> {
    anyhow::bail!("The system folder picker is unavailable. Enter the path manually.")
}

/// Last resort for failures before the Hub can create its own window.
pub fn show_startup_error(message: &str) {
    eprintln!("Unbound Hub: {message}");
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::HSTRING,
        };
        unsafe {
            let _ = MessageBoxW(
                None,
                &HSTRING::from(message),
                &HSTRING::from("Unbound Hub"),
                MB_ICONERROR | MB_OK,
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                r#"on run argv
                display alert "Unbound Hub" message (item 1 of argv) as critical
            end run"#,
                "--",
                message,
            ])
            .status();
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        for (program, args) in [
            (
                "zenity",
                &[
                    "--error",
                    "--title=Unbound Hub",
                    "--no-markup",
                    "--text",
                    message,
                ][..],
            ),
            ("kdialog", &["--title", "Unbound Hub", "--error", message]),
            ("xmessage", &["-center", "-title", "Unbound Hub", message]),
        ] {
            if Command::new(program)
                .args(args)
                .status()
                .is_ok_and(|s| matches!(s.code(), Some(0 | 1)))
            {
                break;
            }
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn cancelling_a_chooser_that_printed_graphics_warnings_is_still_cancellation() {
        use std::os::unix::process::ExitStatusExt;
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: b"libEGL warning: DRI3 error: Could not get DRI3 device".to_vec(),
        };
        assert_eq!(selected_folder(output).unwrap(), None);
    }

    #[test]
    fn folder_picker_preserves_spaces_and_reports_failures() {
        use std::os::unix::process::ExitStatusExt;
        let output = |code| std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: b"/tmp/Project with spaces \n".to_vec(),
            stderr: b"invalid display".to_vec(),
        };
        assert_eq!(
            selected_folder(output(0)).unwrap(),
            Some(PathBuf::from("/tmp/Project with spaces "))
        );
        assert!(
            selected_folder(output(2))
                .unwrap_err()
                .to_string()
                .contains("invalid display")
        );
    }
}
