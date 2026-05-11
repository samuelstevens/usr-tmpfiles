use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use nix::fcntl::{FcntlArg, FdFlag, FlockArg, fcntl};
use nix::unistd::setsid;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const DEFAULT_CLEAN_INTERVAL_SEC: u64 = 60 * 60;
const DEFAULT_TTL_SEC: u64 = 24 * 60 * 60;
const LOCK_FD_ENV: &str = "USR_TMPFILES_LOCK_FD";

struct Config {
    state_dir: PathBuf,
    stamp_path: PathBuf,
    lock_path: PathBuf,
}

enum CleanLock {
    File(File),
    Inherited(RawFd),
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

    let Some(lock) = inherited_lock().or_else(|| acquire_clean_lock(&config).map(CleanLock::File))
    else {
        return;
    };

    let _lock_fd = lock.fd();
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

impl CleanLock {
    fn fd(&self) -> RawFd {
        match self {
            Self::File(file) => file.as_raw_fd(),
            Self::Inherited(fd) => *fd,
        }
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
    // The RAII `Flock` wrapper unlocks on drop, but lock handoff to the cleaner
    // needs the parent to close its fd without explicitly unlocking the child.
    #[allow(deprecated)]
    nix::fcntl::flock(fd, FlockArg::LockExclusiveNonblock).map_err(nix_to_io)
}

fn spawn_cleaner(lock_file: File) -> io::Result<()> {
    clear_close_on_exec(&lock_file)?;

    let lock_fd = lock_file.as_raw_fd();
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("--clean")
        .env(LOCK_FD_ENV, lock_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        command.pre_exec(start_detached_session);
    }

    command.spawn()?;
    Ok(())
}

fn clear_close_on_exec(file: &File) -> io::Result<()> {
    let flags = fcntl(file, FcntlArg::F_GETFD).map_err(nix_to_io)?;
    let mut flags = FdFlag::from_bits_truncate(flags);
    flags.remove(FdFlag::FD_CLOEXEC);

    fcntl(file, FcntlArg::F_SETFD(flags))
        .map(drop)
        .map_err(nix_to_io)
}

fn start_detached_session() -> io::Result<()> {
    setsid().map(drop).map_err(nix_to_io)
}

fn inherited_lock() -> Option<CleanLock> {
    let fd = env::var(LOCK_FD_ENV).ok()?.parse::<RawFd>().ok()?;
    if fd < 0 || try_lock_exclusive(fd).is_err() {
        return None;
    }

    Some(CleanLock::Inherited(fd))
}

fn nix_to_io(errno: nix::errno::Errno) -> io::Error {
    io::Error::from_raw_os_error(errno as i32)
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
