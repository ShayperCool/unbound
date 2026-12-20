//! Exercise the Hub protocol with a real engine process. No display, network, or Unity needed.
use std::{fs, process::Command};

#[test]
fn protocol_probe_is_machine_readable_and_does_not_open_the_hub() {
    let output = Command::new(env!("CARGO_BIN_EXE_unbound"))
        .arg("--hub-protocol")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"1\n");
}

#[test]
fn hub_reports_failed_editor_stage_and_error_without_sending_ready() {
    let root = std::env::temp_dir().join(format!("unbound-hub-failed-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let status = root.join("status");
    fs::write(&status, b"").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unbound"))
        .args(["edit", "--project"])
        .arg(&root)
        .env("UNBOUND_HUB_STATUS", &status)
        .env_remove("UNBOUND_HUB_ENGINE_LEASE")
        .env_remove("UNBOUND_HUB_PACKAGE_GRANTS")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(&status).unwrap(),
        "Read project settings\n"
    );
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("ProjectVersion.txt is missing"),
        "{message}"
    );
    fs::remove_dir_all(root).unwrap();
}
