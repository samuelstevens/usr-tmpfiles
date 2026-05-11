use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_usr-tmpfiles")
}

#[test]
fn help_prints_usage() {
    let output = Command::new(bin()).arg("--help").output().unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Usage: usr-tmpfiles [--clean] [--help]"));
    assert!(stdout.contains("--clean"));
    assert!(stdout.contains("--help"));
    assert!(output.stderr.is_empty());
}

#[test]
fn unknown_flag_prints_usage_and_fails() {
    let output = Command::new(bin()).arg("--nope").output().unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: usr-tmpfiles [--clean] [--help]"));
    assert!(output.stdout.is_empty());
}
