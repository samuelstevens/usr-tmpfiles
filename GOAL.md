## Goal

Build a tiny Rust binary, tentatively:

```text
usr-tmpfiles
```

It is safe to run from **every shell startup**. It keeps a user-local ephemeral directory from growing forever without relying on cron, systemd timers, `/tmp`, notebook code, or tool-specific wrappers.

Target Unix only, specifically macOS and Linux.

Default tmp root:

```text
$HOME/.local/tmp
```

Policy:

```text
Top-level entries under $HOME/.local/tmp are disposable and may be deleted after ~24h.
```

## Design

The binary has two modes:

```text
usr-tmpfiles
usr-tmpfiles --clean
```

Shell startup runs:

```bash
[ -x "$HOME/.local/bin/usr-tmpfiles" ] && "$HOME/.local/bin/usr-tmpfiles"
```

Normal mode is only a **gate**. It checks whether cleanup is due. If not due, it exits immediately. If due, it creates the state directory, takes a non-blocking lock, re-checks the stamp, spawns `usr-tmpfiles --clean` detached with the lock handed to the cleaner, and exits.

## Hot-path performance constraints

This is the path taken on almost every shell startup.

Allowed hot-path work:

```text
read HOME / XDG_CACHE_HOME
construct state/stamp path
stat stamp file
read current time
compare age
exit 0
```

Forbidden hot-path work:

```text
traverse $HOME/.local/tmp
spawn a shell
spawn cleanup
take a blocking lock
create directories
read config files
print output
wait for a child process
```

Acceptance target on a real device, with warm cache:

```text
p50 <= 2 ms
p95 <= 5 ms
p99 <= 10 ms
```

A good implementation should usually be below this; metadata latency on shared storage may dominate.

## Slow-path constraints

Slow path runs only when cleanup is due, by default at most once per hour.

Allowed slow-path work:

```text
create state directory
take non-blocking lock
re-check stamp
spawn detached cleaner with lock handoff
exit immediately
```

The gate must not wait for cleanup to finish.

The cleaner owns the cleanup attempt once spawned. It keeps or acquires the same non-blocking lock, updates the stamp after the lock is held, performs cleanup, and releases the lock on exit. Failed cleaner spawns should leave the stamp stale so future shell startups retry.

Defaults:

```text
cleanup attempt interval: 3600 seconds
tmp entry TTL: 86400 seconds
tmp root: $HOME/.local/tmp
state dir: ${XDG_CACHE_HOME:-$HOME/.cache}/usr-tmpfiles-clean
stamp: <state dir>/last-attempt
lock: <state dir>/lock
```

Optional env overrides:

```text
USR_TMPFILES_ROOT
USR_TMPFILES_CLEAN_INTERVAL_SEC
USR_TMPFILES_TTL_SEC
USR_TMPFILES_STATE_DIR
USR_TMPFILES_DEBUG=1
```

## Cleanup semantics

`--clean` deletes only old top-level entries under the tmp root.

Preferred policy:

```text
For each top-level non-directory:
  delete if mtime older than TTL.

For each top-level directory:
  delete only if directory mtime is older than TTL and no descendant has mtime newer than TTL.
```

Safety requirements:

```text
do not follow symlinks
do not cross filesystems; if a descendant is on another filesystem, preserve the top-level entry unless cleanup can still prove deletion is safe
delete only top-level entries under the configured tmp root
refuse unsafe roots like $HOME, /, /tmp, /home, or empty paths
default to silent failure
exit 0 on non-critical errors
```

## Concurrency requirements

Many shells may start at once.

Required behavior:

```text
lock acquisition is non-blocking
at most one cleaner runs at a time
other gates exit immediately
stamp is updated by the cleaner after the cleanup lock is held
default output is empty
```

## Implementation constraints

Use Rust standard library where possible.

Avoid:

```text
async runtime
clap
serde
logging framework
config files
shelling out to find/rm
```

Manual argument parsing is enough:

```text
--clean
--help
```

## Acceptance tests

Acceptance coverage should include a shell/perf harness using `hyperfine`, especially for hot-path timing.

An implementation meets the spec if:

```text
Fresh stamp:
  1000 runs exit 0, print nothing, spawn nothing, and do not touch $HOME/.local/tmp.

Missing/stale stamp:
  one detached cleaner is launched and the gate exits quickly.

Concurrent startup:
  100 parallel gates launch at most one cleaner.

Unsafe root:
  USR_TMPFILES_ROOT=$HOME or / causes cleaner to refuse deletion.

Symlink:
  old symlink inside tmp root may be removed, but its target is never touched.

Active directory:
  old top-level directory with a recent descendant is preserved.

Old directory:
  old top-level directory with only old descendants is deleted.

Performance:
  hot-path p95 <= 5 ms on the target machine.
```

## Decision rule

The implementation is acceptable if every shell startup pays only:

```text
process startup + one stamp metadata check + time comparison
```

and all expensive filesystem traversal happens rarely, asynchronously, under a non-blocking lock.
