use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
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
        debug(format_args!(
            "skipping gate: state directory is unavailable"
        ));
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

    if let Err(error) = spawn_cleaner(lock_file) {
        debug(format_args!("failed to spawn cleaner: {error}"));
    }
}

pub fn run_clean() {
    let Some(config) = Config::from_env() else {
        debug(format_args!(
            "skipping clean: state directory is unavailable"
        ));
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
    "Usage: usr-tmpfiles [--clean] [--help] [--version]\n\nOptions:\n  --clean      Run cleanup mode\n  --help       Print help\n  --version    Print version\n"
}

pub fn version() -> &'static str {
    VERSION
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
    if let Err(error) = fs::create_dir_all(&config.state_dir) {
        debug(format_args!(
            "failed to create state directory {}: {error}",
            config.state_dir.display()
        ));
        return None;
    }

    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&config.lock_path)
    {
        Ok(file) => file,
        Err(error) => {
            debug(format_args!(
                "failed to open cleanup lock {}: {error}",
                config.lock_path.display()
            ));
            return None;
        }
    };

    match try_lock_exclusive(file.as_raw_fd()) {
        Ok(()) => Some(file),
        Err(error) => {
            debug(format_args!(
                "cleanup lock {} is unavailable: {error}",
                config.lock_path.display()
            ));
            None
        }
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
    if fd < 0 {
        debug(format_args!("ignoring invalid inherited lock fd: {fd}"));
        return None;
    }

    if let Err(error) = try_lock_exclusive(fd) {
        debug(format_args!(
            "inherited cleanup lock is unavailable: {error}"
        ));
        return None;
    }

    Some(CleanLock::Inherited(fd))
}

fn nix_to_io(errno: nix::errno::Errno) -> io::Error {
    io::Error::from_raw_os_error(errno as i32)
}

fn touch_stamp(path: &Path) {
    match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
    {
        Ok(mut file) => {
            if let Err(error) = file.write_all(b"") {
                debug(format_args!(
                    "failed to write cleanup stamp {}: {error}",
                    path.display()
                ));
            }
        }
        Err(error) => {
            debug(format_args!(
                "failed to update cleanup stamp {}: {error}",
                path.display()
            ));
        }
    }
}

fn clean_tmp_root() {
    let Some(root) = tmp_root_from_env() else {
        debug(format_args!("skipping cleanup: tmp root is unavailable"));
        return;
    };

    if let Some(error) = root_safety_error(&root) {
        debug(format_args!(
            "skipping cleanup for {}: {error}",
            root.display()
        ));
        return;
    }

    let ttl = env_duration("USR_TMPFILES_TTL_SEC", DEFAULT_TTL_SEC);
    let now = SystemTime::now();
    let Ok(root_metadata) = fs::symlink_metadata(&root) else {
        debug(format_args!(
            "skipping cleanup: tmp root {} is missing or unreadable",
            root.display()
        ));
        return;
    };
    if !root_metadata.is_dir() {
        debug(format_args!(
            "skipping cleanup: tmp root {} is not a directory",
            root.display()
        ));
        return;
    }

    let root_dev = root_metadata.dev();
    let Ok(entries) = fs::read_dir(&root) else {
        debug(format_args!(
            "skipping cleanup: tmp root {} cannot be read",
            root.display()
        ));
        return;
    };

    for entry in entries {
        match entry {
            Ok(entry) => clean_entry(&entry.path(), now, ttl, root_dev),
            Err(error) => debug(format_args!(
                "failed to read entry under {}: {error}",
                root.display()
            )),
        }
    }
}

fn root_safety_error(root: &Path) -> Option<&'static str> {
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return Some("path is empty or relative");
    }

    if is_known_unsafe_root(root) {
        return Some("path is a protected root");
    }

    let Ok(canonical_root) = fs::canonicalize(root) else {
        return Some("path cannot be canonicalized");
    };

    if is_known_unsafe_root(&canonical_root) {
        return Some("canonical path is a protected root");
    }

    if let Some(home) = non_empty_env_path("HOME")
        && fs::canonicalize(home).is_ok_and(|canonical_home| canonical_root == canonical_home)
    {
        return Some("path resolves to HOME");
    }

    None
}

fn is_known_unsafe_root(path: &Path) -> bool {
    path_has_exact_components(path, &[])
        || path_has_exact_components(path, &["tmp"])
        || path_has_exact_components(path, &["private", "tmp"])
        || path_has_exact_components(path, &["var", "tmp"])
        || path_has_exact_components(path, &["private", "var", "tmp"])
        || path_has_exact_components(path, &["home"])
        || path_has_exact_components(path, &["Users"])
}

fn path_has_exact_components(path: &Path, expected: &[&str]) -> bool {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::RootDir)) {
        return false;
    }

    for part in expected {
        match components.next() {
            Some(Component::Normal(actual)) if actual == OsStr::new(part) => {}
            _ => return false,
        }
    }

    components.next().is_none()
}

fn clean_entry(path: &Path, now: SystemTime, ttl: Duration, root_dev: u64) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        debug(format_args!(
            "skipping entry {}: metadata is unavailable",
            path.display()
        ));
        return;
    };

    if metadata.dev() != root_dev {
        debug(format_args!(
            "preserving {}: entry is on another filesystem",
            path.display()
        ));
        return;
    }

    if metadata.is_dir() {
        if !is_old(&metadata, now, ttl) {
            return;
        }

        let mut paths = Vec::new();
        match collect_deletable_tree(path, now, ttl, root_dev, &mut paths)
            .and_then(|()| delete_collected_tree(&paths, now, ttl, root_dev))
        {
            Ok(()) => {}
            Err(error) => debug(format_args!(
                "preserving {}: directory cleanup was not proven safe: {error}",
                path.display()
            )),
        }
    } else if is_old(&metadata, now, ttl) {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) => debug(format_args!(
                "failed to remove old entry {}: {error}",
                path.display()
            )),
        }
    }
}

fn collect_deletable_tree(
    path: &Path,
    now: SystemTime,
    ttl: Duration,
    root_dev: u64,
    paths: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    require_deletable_metadata(path, &metadata, now, ttl, root_dev)?;

    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let child_path = entry.path();
            collect_deletable_tree(&child_path, now, ttl, root_dev, paths)?;
        }
    }

    paths.push(path.to_path_buf());
    Ok(())
}

fn delete_collected_tree(
    paths: &[PathBuf],
    now: SystemTime,
    ttl: Duration,
    root_dev: u64,
) -> io::Result<()> {
    for path in paths {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        require_same_filesystem(path, &metadata, root_dev)?;

        if metadata.is_dir() {
            fs::remove_dir(path)?;
        } else {
            require_old_metadata(path, &metadata, now, ttl)?;
            fs::remove_file(path)?;
        }
    }

    Ok(())
}

fn require_deletable_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    now: SystemTime,
    ttl: Duration,
    root_dev: u64,
) -> io::Result<()> {
    require_same_filesystem(path, metadata, root_dev)?;
    require_old_metadata(path, metadata, now, ttl)?;
    Ok(())
}

fn require_same_filesystem(path: &Path, metadata: &fs::Metadata, root_dev: u64) -> io::Result<()> {
    if metadata.dev() == root_dev {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is on another filesystem",
            path.display()
        )))
    }
}

fn require_old_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    now: SystemTime,
    ttl: Duration,
) -> io::Result<()> {
    if is_old(metadata, now, ttl) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is not old enough",
            path.display()
        )))
    }
}

fn is_old(metadata: &fs::Metadata, now: SystemTime, ttl: Duration) -> bool {
    let Ok(modified) = metadata.modified() else {
        return false;
    };

    now.duration_since(modified).is_ok_and(|age| age >= ttl)
}

fn debug_enabled() -> bool {
    env::var("USR_TMPFILES_DEBUG").is_ok_and(|value| value == "1")
}

fn debug(args: fmt::Arguments<'_>) {
    if debug_enabled() {
        eprintln!("usr-tmpfiles: {args}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::UNIX_EPOCH;

    #[test]
    fn unsafe_roots_include_raw_and_macos_canonical_tmp_paths() {
        for path in [
            "/",
            "/tmp",
            "/tmp/",
            "/private/tmp",
            "/private/tmp/",
            "/var/tmp",
            "/private/var/tmp",
            "/home",
            "/Users",
        ] {
            assert!(is_known_unsafe_root(Path::new(path)), "{path}");
        }

        assert!(!is_known_unsafe_root(Path::new("/tmp/usr-tmpfiles")));
        assert!(!is_known_unsafe_root(Path::new("/Users/samuel/.local/tmp")));
    }

    #[test]
    fn collected_delete_removes_symlink_without_touching_target() {
        let base = unique_test_dir("symlink-delete");
        let root = base.join("root");
        let target = base.join("target");
        let link = root.join("link");

        fs::create_dir_all(&root).unwrap();
        fs::write(&target, "target").unwrap();
        symlink(&target, &link).unwrap();

        let now = SystemTime::now() + Duration::from_secs(1);
        let ttl = Duration::ZERO;
        let root_dev = fs::symlink_metadata(&root).unwrap().dev();
        let mut paths = Vec::new();

        collect_deletable_tree(&root, now, ttl, root_dev, &mut paths).unwrap();
        delete_collected_tree(&paths, now, ttl, root_dev).unwrap();

        assert!(!root.exists());
        assert!(!link.exists());
        assert_eq!(fs::read_to_string(&target).unwrap(), "target");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn collect_rejects_entries_on_another_filesystem() {
        let base = unique_test_dir("cross-device");
        let now = SystemTime::now();
        let ttl = Duration::ZERO;
        let actual_dev = fs::symlink_metadata(&base).unwrap().dev();
        let other_dev = actual_dev.wrapping_add(1);
        let mut paths = Vec::new();

        let error = collect_deletable_tree(&base, now, ttl, other_dev, &mut paths).unwrap_err();

        assert!(error.to_string().contains("another filesystem"));
        assert!(base.exists());

        let _ = fs::remove_dir_all(&base);
    }

    fn unique_test_dir(name: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("usr-tmpfiles-{name}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }
}
