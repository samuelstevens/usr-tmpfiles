use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_usr-tmpfiles")
}

#[test]
fn help_prints_usage() {
    let output = Command::new(bin()).arg("--help").output().unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Usage: usr-tmpfiles [--clean] [--help] [--version]"));
    assert!(stdout.contains("--clean"));
    assert!(stdout.contains("--help"));
    assert!(stdout.contains("--version"));
    assert!(output.stderr.is_empty());
}

#[test]
fn version_prints_package_version() {
    let output = Command::new(bin()).arg("--version").output().unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("usr-tmpfiles {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn unknown_flag_prints_usage_and_fails() {
    let output = Command::new(bin()).arg("--nope").output().unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: usr-tmpfiles [--clean] [--help] [--version]"));
    assert!(output.stdout.is_empty());
}
