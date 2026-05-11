use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const DEFAULT_CLEAN_INTERVAL_SEC: u64 = 60 * 60;
const DEFAULT_TTL_SEC: u64 = 24 * 60 * 60;
const LOCK_FD_ENV: &str = "USR_TMPFILES_LOCK_FD";

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const F_GETFD: i32 = 1;
const F_SETFD: i32 = 2;
const FD_CLOEXEC: i32 = 1;

unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

struct Config {
    state_dir: PathBuf,
    stamp_path: PathBuf,
    lock_path: PathBuf,
}

pub fn run_gate() {
    let Some(config) = Config::from_env() else {
        return;
    };

    let interval = env_duration(
        "USR_TMPFILES_CLEAN_INTERVAL_SEC",
        DEFAULT_CLEAN_INTERVAL_SEC,
    );
    if stamp_is_fresh(&config.stamp_path, interval) {
        return;
    }

    let Some(lock_file) = acquire_clean_lock(&config) else {
        return;
    };

    if stamp_is_fresh(&config.stamp_path, interval) {
        return;
    }

    let _ = spawn_cleaner(lock_file);
}

pub fn run_clean() {
    let Some(config) = Config::from_env() else {
        return;
    };

    let Some(lock_file) = inherited_lock().or_else(|| acquire_clean_lock(&config)) else {
        return;
    };

    let _lock_file = lock_file;
    touch_stamp(&config.stamp_path);
    clean_tmp_root();
}

pub fn help() -> &'static str {
    "Usage: usr-tmpfiles [--clean] [--help]\n\nOptions:\n  --clean    Run cleanup mode\n  --help     Print help\n"
}

impl Config {
    fn from_env() -> Option<Self> {
        let state_dir = state_dir_from_env()?;
        let stamp_path = state_dir.join("last-attempt");
        let lock_path = state_dir.join("lock");

        Some(Self {
            state_dir,
            stamp_path,
            lock_path,
        })
    }
}

fn state_dir_from_env() -> Option<PathBuf> {
    if let Some(path) = non_empty_env_path("USR_TMPFILES_STATE_DIR") {
        return Some(path);
    }

    if let Some(cache_home) = non_empty_env_path("XDG_CACHE_HOME") {
        return Some(cache_home.join("usr-tmpfiles-clean"));
    }

    let home = non_empty_env_path("HOME")?;
    Some(home.join(".cache").join("usr-tmpfiles-clean"))
}

fn tmp_root_from_env() -> Option<PathBuf> {
    if let Some(path) = non_empty_env_path("USR_TMPFILES_ROOT") {
        return Some(path);
    }

    let home = non_empty_env_path("HOME")?;
    Some(home.join(".local").join("tmp"))
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    let value = env::var_os(name)?;
    if value.is_empty() {
        return None;
    }
    Some(PathBuf::from(value))
}

fn env_duration(name: &str, default_secs: u64) -> Duration {
    let secs = env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default_secs);
    Duration::from_secs(secs)
}

fn stamp_is_fresh(path: &Path, interval: Duration) -> bool {
    let Ok(modified) = fs::metadata(path).and_then(|metadata| metadata.modified()) else {
        return false;
    };

    modified.elapsed().map_or(true, |age| age < interval)
}

fn acquire_clean_lock(config: &Config) -> Option<File> {
    fs::create_dir_all(&config.state_dir).ok()?;

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&config.lock_path)
        .ok()?;

    match try_lock_exclusive(file.as_raw_fd()) {
        Ok(()) => Some(file),
        Err(_) => None,
    }
}

fn try_lock_exclusive(fd: RawFd) -> io::Result<()> {
    let result = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn spawn_cleaner(lock_file: File) -> io::Result<()> {
    let lock_fd = lock_file.as_raw_fd();
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("--clean")
        .env(LOCK_FD_ENV, lock_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        command.pre_exec(move || clear_close_on_exec(lock_fd));
    }

    command.spawn()?;
    Ok(())
}

fn clear_close_on_exec(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { fcntl(fd, F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }

    let result = unsafe { fcntl(fd, F_SETFD, flags & !FD_CLOEXEC) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn inherited_lock() -> Option<File> {
    let fd = env::var(LOCK_FD_ENV).ok()?.parse::<RawFd>().ok()?;
    if fd < 0 || unsafe { fcntl(fd, F_GETFD) } < 0 {
        return None;
    }

    Some(unsafe { File::from_raw_fd(fd) })
}

fn touch_stamp(path: &Path) {
    if let Ok(mut file) = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
    {
        let _ = file.write_all(b"");
    }
}

fn clean_tmp_root() {
    let Some(root) = tmp_root_from_env() else {
        return;
    };

    if !root_is_safe(&root) {
        return;
    }

    let ttl = env_duration("USR_TMPFILES_TTL_SEC", DEFAULT_TTL_SEC);
    let now = SystemTime::now();
    let Ok(root_metadata) = fs::symlink_metadata(&root) else {
        return;
    };
    if !root_metadata.is_dir() {
        return;
    }

    let root_dev = root_metadata.dev();
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };

    for entry in entries.flatten() {
        clean_entry(&entry.path(), now, ttl, root_dev);
    }
}

fn root_is_safe(root: &Path) -> bool {
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return false;
    }

    let Ok(canonical_root) = fs::canonicalize(root) else {
        return false;
    };

    if is_known_unsafe_root(&canonical_root) {
        return false;
    }

    if let Some(home) = non_empty_env_path("HOME")
        && fs::canonicalize(home).is_ok_and(|canonical_home| canonical_root == canonical_home)
    {
        return false;
    }

    true
}

fn is_known_unsafe_root(path: &Path) -> bool {
    matches!(
        path.to_str(),
        Some("/") | Some("/tmp") | Some("/var/tmp") | Some("/home") | Some("/Users")
    )
}

fn clean_entry(path: &Path, now: SystemTime, ttl: Duration, root_dev: u64) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };

    if metadata.is_dir() {
        if metadata.dev() == root_dev
            && is_old(&metadata, now, ttl)
            && old_tree(path, now, ttl, root_dev)
        {
            let _ = fs::remove_dir_all(path);
        }
    } else if is_old(&metadata, now, ttl) {
        let _ = fs::remove_file(path);
    }
}

fn old_tree(path: &Path, now: SystemTime, ttl: Duration, root_dev: u64) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };

    for entry in entries.flatten() {
        let child_path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&child_path) else {
            return false;
        };

        if metadata.dev() != root_dev || !is_old(&metadata, now, ttl) {
            return false;
        }

        if metadata.is_dir() && !old_tree(&child_path, now, ttl, root_dev) {
            return false;
        }
    }

    true
}

fn is_old(metadata: &fs::Metadata, now: SystemTime, ttl: Duration) -> bool {
    let Ok(modified) = metadata.modified() else {
        return false;
    };

    now.duration_since(modified).is_ok_and(|age| age >= ttl)
}
