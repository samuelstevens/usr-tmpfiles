# Changelog

## v0.1.0 - 2026-05-11

Initial public release.

### Added

- Shell-startup cleanup gate for `$HOME/.local/tmp`.
- Detached cleanup mode with a non-blocking lock and cleanup stamp.
- Conservative cleanup semantics for old top-level files, symlinks, and
  directories.
- Fish startup hook installer.
- GitHub Release packaging scripts for macOS and Linux assets.

### Safety Notes

- Cleanup roots must canonicalize inside `$HOME` and must not resolve to `$HOME`
  itself.
- Known system roots such as `/`, `/tmp`, `/var`, `/usr`, `/etc`, `/home`, and
  `/Users` are refused.
- v0.1.0 uses path-based traversal with symlink, mtime, and filesystem
  revalidation. It is not fd-anchored against hostile same-user rename races
  inside the tmp root.

### Planned

- v0.2.0 should replace path-based traversal/deletion with fd-based
  `openat`/`unlinkat` hardening.
