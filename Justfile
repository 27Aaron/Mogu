# Run `just --list` to view project tasks.

set shell := ["bash", "-eu", "-o", "pipefail", "-c"]
set dotenv-load := true

export RUSTDOCFLAGS := "-D warnings"

default:
    @just --list

# Formatting and linting

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

clippy:
    cargo clippy --locked --all-targets --all-features -- -D warnings

clippy-lib:
    cargo clippy --locked --no-default-features --lib -- -D warnings

# Tests and documentation

test:
    cargo test --locked --all-targets --all-features

test-lib:
    cargo test --locked --no-default-features --lib

doc:
    cargo doc --locked --no-default-features --no-deps

doc-all:
    cargo doc --locked --all-features --no-deps

# Matches the core GitHub Actions check job.
check: fmt-check clippy clippy-lib test test-lib doc doc-all

# Builds

build:
    cargo build --locked --all-features

release:
    cargo build --locked --release --all-features

clean:
    cargo clean

# CLI shortcuts; recipes insert Cargo's `--` separator.

mogu *args:
    cargo run --locked --bin mogu -- {{ args }}

doctor:
    cargo run --locked --bin mogu -- doctor
