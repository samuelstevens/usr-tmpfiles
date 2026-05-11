#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_usr-tmpfiles")
}

#[test]
fn help_prints_usage() {
    let output = Command::new(bin()).arg("--help").output().unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Usage: usr-tmpfiles [--clean] [--dry-run] [--help] [--version]"));
    assert!(stdout.contains("--clean"));
    assert!(stdout.contains("--dry-run"));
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
    assert!(stderr.contains("Usage: usr-tmpfiles [--clean] [--dry-run] [--help] [--version]"));
    assert!(output.stdout.is_empty());
}

#[test]
fn clean_uses_state_dir_override_for_stamp() {
    let case = TestCase::new("state-dir-override");
    let state_dir = case.base.join("state");
    fs::create_dir_all(&state_dir).unwrap();

    let output = case
        .command()
        .env("USR_TMPFILES_STATE_DIR", &state_dir)
        .arg("--clean")
        .output()
        .unwrap();

    assert_success_empty(output);
    assert!(state_dir.join("last-attempt").exists());
    assert!(!case.cache.join("usr-tmpfiles-clean/last-attempt").exists());
}

#[test]
fn invalid_ttl_env_falls_back_to_default() {
    let case = TestCase::new("invalid-ttl");
    let old_file = case.root.join("old-file");
    fs::write(&old_file, "old\n").unwrap();
    old_touch(&old_file);

    let output = case
        .command()
        .env("USR_TMPFILES_TTL_SEC", "not-a-number")
        .arg("--clean")
        .output()
        .unwrap();

    assert_success_empty(output);
    assert!(!old_file.exists());
}

#[test]
fn clean_refuses_root_outside_home() {
    let case = TestCase::new("outside-home");
    let outside = case.base.join("outside");
    let old_file = outside.join("old-file");
    fs::create_dir_all(&outside).unwrap();
    fs::write(&old_file, "old\n").unwrap();
    old_touch(&old_file);

    let output = case
        .command()
        .env("USR_TMPFILES_ROOT", &outside)
        .arg("--clean")
        .output()
        .unwrap();

    assert_success_empty(output);
    assert!(old_file.exists());
}

#[test]
fn clean_refuses_symlinked_root() {
    let case = TestCase::new("root-symlink");
    let target = case.home.join("real-tmp");
    let link = case.home.join("tmp-link");
    let old_file = target.join("old-file");

    fs::create_dir_all(&target).unwrap();
    fs::write(&old_file, "old\n").unwrap();
    old_touch(&old_file);
    symlink(&target, &link).unwrap();

    let output = case
        .command()
        .env("USR_TMPFILES_ROOT", &link)
        .arg("--clean")
        .output()
        .unwrap();

    assert_success_empty(output);
    assert!(link.exists());
    assert!(old_file.exists());
}

#[test]
fn concurrent_direct_clean_succeeds_silently() {
    let case = TestCase::new("direct-clean-concurrent");
    let mut old_files = Vec::new();
    for index in 0..20 {
        let path = case.root.join(format!("old-file-{index}"));
        fs::write(&path, "old\n").unwrap();
        old_touch(&path);
        old_files.push(path);
    }

    let mut children = Vec::new();
    for _ in 0..20 {
        children.push(case.command().arg("--clean").spawn().unwrap());
    }

    for child in children {
        assert_success_empty(child.wait_with_output().unwrap());
    }

    for path in old_files {
        assert!(!path.exists(), "old file remained: {}", path.display());
    }
}

#[test]
fn dry_run_prints_candidates_without_deleting() {
    let case = TestCase::new("dry-run");
    let old_file = case.root.join("old-file");
    let recent_file = case.root.join("recent-file");

    fs::write(&old_file, "old\n").unwrap();
    fs::write(&recent_file, "recent\n").unwrap();
    old_touch(&old_file);

    let output = case.command().arg("--dry-run").output().unwrap();

    assert!(output.status.success(), "status: {:?}", output.status);
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&old_file.display().to_string()));
    assert!(!stdout.contains(&recent_file.display().to_string()));
    assert!(old_file.exists());
    assert!(recent_file.exists());
    assert!(!case.cache.join("usr-tmpfiles-clean/last-attempt").exists());
}

#[test]
fn dry_run_reports_unsafe_root_on_stderr_without_debug() {
    let case = TestCase::new("dry-run-unsafe");

    let output = case
        .command()
        .env("USR_TMPFILES_ROOT", &case.home)
        .arg("--dry-run")
        .output()
        .unwrap();

    assert!(output.status.success(), "status: {:?}", output.status);
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("skipping cleanup"), "stderr: {stderr}");
    assert!(stderr.contains("HOME"), "stderr: {stderr}");
}

struct TestCase {
    base: std::path::PathBuf,
    home: std::path::PathBuf,
    cache: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl TestCase {
    fn new(name: &str) -> Self {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "usr-tmpfiles-cli-{name}-{}-{id}",
            std::process::id()
        ));
        let home = base.join("home");
        let cache = base.join("cache");
        let root = home.join(".local/tmp");

        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(cache.join("usr-tmpfiles-clean")).unwrap();

        Self {
            base,
            home,
            cache,
            root,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(bin());
        command
            .env("HOME", &self.home)
            .env("XDG_CACHE_HOME", &self.cache)
            .env("USR_TMPFILES_ROOT", &self.root)
            .env("USR_TMPFILES_CLEAN_INTERVAL_SEC", "3600")
            .env("USR_TMPFILES_TTL_SEC", "86400")
            .env_remove("USR_TMPFILES_STATE_DIR")
            .env_remove("USR_TMPFILES_DEBUG")
            .env_remove("USR_TMPFILES_LOCK_FD");
        command
    }
}

impl Drop for TestCase {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn assert_success_empty(output: Output) {
    assert!(output.status.success(), "status: {:?}", output.status);
    assert!(
        output.stdout.is_empty(),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn old_touch(path: &Path) {
    let output = Command::new("touch")
        .arg("-t")
        .arg("200001010000")
        .arg(path)
        .output()
        .unwrap();
    assert_success_empty(output);
}
