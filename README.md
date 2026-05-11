# usr-tmpfiles

`usr-tmpfiles` is a small Unix-only cleanup gate for a user-local ephemeral
directory. It is designed to be safe to run from every shell startup.

Default tmp root:

```text
$HOME/.local/tmp
```

## Install

Download the archive for your platform from the GitHub Release, then install
the binary:

```bash
version=v0.1.0
platform=darwin-arm64
prefix="$HOME/.local"

gh release download "$version" \
  --repo samuelstevens/usr-tmpfiles \
  --pattern "usr-tmpfiles-$version-$platform.tar.gz"
tar -xzf "usr-tmpfiles-$version-$platform.tar.gz"
install -d "$prefix/bin"
install -m 0755 usr-tmpfiles "$prefix/bin/usr-tmpfiles"
```

Supported release platforms:

```text
darwin-arm64
darwin-x86_64
linux-arm64
linux-x86_64
```

Build and install from source:

```bash
just install
```

Install somewhere else:

```bash
PREFIX="$HOME/opt" just install
```

## First Run

Create the tmp root if it does not already exist:

```bash
mkdir -p "$HOME/.local/tmp"
```

Verify the binary:

```bash
usr-tmpfiles --version
usr-tmpfiles --dry-run
```

## Startup Hooks

Fish — run inside a fish shell:

```fish
mkdir -p ~/.config/fish/conf.d
echo 'set -l usr_tmpfiles_bin "$HOME/.local/bin/usr-tmpfiles"
if test -x "$usr_tmpfiles_bin"
    command "$usr_tmpfiles_bin"
end' > ~/.config/fish/conf.d/usr-tmpfiles.fish
```

Bash or zsh — append to `~/.bashrc` or `~/.zshrc`:

```sh
if [ -x "$HOME/.local/bin/usr-tmpfiles" ]; then
  "$HOME/.local/bin/usr-tmpfiles"
fi
```

From a source checkout, the fish hook can be written with `just install-fish`.
Override the binary path with `USR_TMPFILES_BIN="$HOME/opt/bin/usr-tmpfiles"`
if it is installed somewhere non-default.

## Configuration

Configuration is environment-only. Set these variables from your shell config
before the hook runs.

```text
USR_TMPFILES_ROOT
USR_TMPFILES_CLEAN_INTERVAL_SEC
USR_TMPFILES_TTL_SEC
USR_TMPFILES_STATE_DIR
USR_TMPFILES_DEBUG=1
```

Defaults:

```text
USR_TMPFILES_ROOT=$HOME/.local/tmp
USR_TMPFILES_CLEAN_INTERVAL_SEC=3600
USR_TMPFILES_TTL_SEC=86400
USR_TMPFILES_STATE_DIR=${XDG_CACHE_HOME:-$HOME/.cache}/usr-tmpfiles-clean
```

Fish example:

```fish
set -gx USR_TMPFILES_ROOT "$HOME/.local/tmp"
set -gx USR_TMPFILES_TTL_SEC 86400
```

## Cleanup Policy

Only top-level entries under `USR_TMPFILES_ROOT` are cleanup candidates.

Non-directories, including symlinks, are removed when their own mtime is older
than `USR_TMPFILES_TTL_SEC`.

Directories are removed only when the top-level directory mtime is old and every
descendant is also old. If any descendant is recent, unreadable, or on another
filesystem, the top-level directory is preserved.

The root is denied by default unless its canonical path is inside canonical
`$HOME` and is not `$HOME` itself. Known system roots such as `/`, `/tmp`,
`/var`, `/usr`, `/etc`, `/home`, and `/Users` are also refused.

## Dry Run

Preview what cleanup would remove without touching the filesystem:

```bash
usr-tmpfiles --dry-run
```

Each line on stdout is a top-level entry that would be deleted under the
current TTL and root. Skip reasons (missing root, unsafe root, unreadable
root) are printed to stderr unconditionally. Dry-run does not take the
cleanup lock and does not update the stamp, so it is safe to run alongside
the gate.

## Safety Notes

The hot path does not traverse the tmp root. With a fresh stamp it only reads
environment, checks the stamp metadata, compares the age, and exits. The target
is p95 <= 5 ms on a warm local filesystem.

Cleanup uses path-based traversal with `symlink_metadata`, same-filesystem
checks, and age revalidation before deletion. It does not follow symlinks.
However, v0.1.0 is not fd-anchored with `openat`/`unlinkat`, so it is not meant
to defend against hostile same-user rename races inside the tmp root. The
planned v0.2.0 hardening path is fd-based traversal and deletion.

## Uninstall

Remove the installed binary and any shell hook you installed:

```bash
rm -f "$HOME/.local/bin/usr-tmpfiles"
rm -f "$HOME/.config/fish/conf.d/usr-tmpfiles.fish"
```

Optional state cleanup:

```bash
rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/usr-tmpfiles-clean"
```

This does not remove `USR_TMPFILES_ROOT`.

## Development

```bash
just check
just acceptance
just bench-hot
```

## Release Packaging

Build a GitHub Release asset for the current machine:

```bash
just package
```

This creates a local-platform archive and checksum in `dist/v0.1.0/`:

```text
usr-tmpfiles-v0.1.0-darwin-arm64.tar.gz
usr-tmpfiles-v0.1.0-darwin-arm64.tar.gz.sha256
```

Build all supported release targets:

```bash
just package-all
```

Build one supported cross target:

```bash
TARGET=x86_64-unknown-linux-musl just package
```

Supported `TARGET` values:

```text
aarch64-apple-darwin
x86_64-apple-darwin
aarch64-unknown-linux-musl
x86_64-unknown-linux-musl
```

Linux musl targets use Rust's bundled `rust-lld` linker automatically. Install
missing targets with `rustup target add <target>`.

Create or upload a release with `gh`:

```bash
GH_REPO=samuelstevens/usr-tmpfiles just publish-release
```

`just publish-release` uploads assets from the versioned dist directory, such as
`dist/v0.1.0/`. If this checkout has no `origin` remote, set `GH_REPO`.

By default, release creation uses `gh release create --verify-tag`, so the tag
must already exist on GitHub:

```bash
git tag v0.1.0
git push origin v0.1.0
just package-all
GH_REPO=samuelstevens/usr-tmpfiles just publish-release
```

Useful overrides:

```bash
TAG=v0.1.0 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
DIST_DIR=dist/v0.1.0 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
CLOBBER=1 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
DRAFT=1 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
DRY_RUN=1 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
VERIFY_TAG=0 GH_REPO=samuelstevens/usr-tmpfiles just publish-release
```

If a release already exists, assets are uploaded to it. If it does not exist, it
is created. `CLOBBER=1` replaces existing assets with the same names.

An example `ghrel` package file lives at [docs/ghrel-package.py](docs/ghrel-package.py).
