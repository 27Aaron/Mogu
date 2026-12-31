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

test-bilibili:
    cargo test --locked --test bilibili -- --ignored --nocapture

test-douyin:
    cargo test --locked --test douyin -- --ignored --nocapture

# Ignored live test; set TWITTER_URL to a public X/Twitter post link.
test-twitter:
    cargo test --locked --test twitter -- --ignored --nocapture

# Ignored live test; set WEIBO_URL to a public status or TV link.
test-weibo:
    cargo test --locked --test weibo -- --ignored --nocapture

# Ignored live tests; Weixin Channels requires YUANBAO_COOKIE.
test-weixin-channels:
    cargo test --locked --test weixin_channels -- --ignored --nocapture

# Legacy alias for the previous recipe name.
test-wechat: test-weixin-channels

test-live: test-bilibili test-douyin test-twitter test-weibo test-weixin-channels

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

resolve *args:
    cargo run --locked --bin mogu -- resolve {{ args }}

download *args:
    cargo run --locked --bin mogu -- download {{ args }}

platforms:
    cargo run --locked --bin mogu -- platforms --check

doctor:
    cargo run --locked --bin mogu -- doctor
