default:
    just --list

build: fmt test clippy
    cargo build

release: fmt test clippy
    cargo build --release

fmt:
    cargo fmt

test: fmt clippy
    cargo test

clippy:
    cargo clippy --all-targets -- -D warnings

check:
    ./scripts/check

acceptance:
    ./scripts/acceptance

bench-hot:
    ./scripts/bench-hot
