default:
    just --list

build:
    cargo build

release:
    cargo build --release

fmt:
    cargo fmt

fmt-check:
    cargo fmt --check

test:
    cargo test

clippy:
    cargo clippy --all-targets -- -D warnings

check: fmt-check test clippy

acceptance:
    ./scripts/acceptance

bench-hot:
    ./scripts/bench-hot

package:
    ./scripts/package

package-all:
    ./scripts/package-all

publish-release: package-all
    ./scripts/publish-release

install: release
    @set -euo pipefail; \
    bin_dir="${PREFIX:-$HOME/.local}/bin"; \
    bin_path="$bin_dir/usr-tmpfiles"; \
    mkdir -p "$bin_dir"; \
    cp target/release/usr-tmpfiles "$bin_path"; \
    chmod 0755 "$bin_path"; \
    echo "installed $bin_path"

install-fish:
    ./scripts/install-fish
