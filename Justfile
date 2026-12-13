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

# Ignored live test; set COOLAPK_URL to a public post link with images.
test-coolapk:
    cargo test --locked --test coolapk -- --ignored --nocapture

test-douyin:
    cargo test --locked --test douyin -- --ignored --nocapture

# Ignored live test; set JANDAN_URL to a public post link with images.
test-jandan:
    cargo test --locked --test jandan -- --ignored --nocapture

# Ignored live test; set PIPIX_URL to a public item or short link.
test-pipix:
    cargo test --locked --test pipix -- --ignored --nocapture

# Ignored live test; set TIEBA_URL to a public thread link with images or video.
test-tieba:
    cargo test --locked --test tieba -- --ignored --nocapture

# Ignored live test; set TOUTIAO_URL to a public article, video, or micro-post link.
test-toutiao:
    cargo test --locked --test toutiao -- --ignored --nocapture

# Ignored live test; set WEIBO_URL to a public status or TV link.
test-weibo:
    cargo test --locked --test weibo -- --ignored --nocapture

# Ignored live test; set WEIXIN_ARTICLE_URL to a public article link.
test-weixin-article:
    cargo test --locked --test weixin_article -- --ignored --nocapture

# Ignored live tests; Weixin Channels requires YUANBAO_COOKIE.
test-weixin-channels:
    cargo test --locked --test weixin_channels -- --ignored --nocapture

# Ignored live test; set ZUIYOU_URL to a public share or short link.
test-zuiyou:
    cargo test --locked --test zuiyou -- --ignored --nocapture

# Legacy aliases for the previous recipe names.
test-wechat: test-weixin-channels
test-wechat-article: test-weixin-article

test-live: test-bilibili test-coolapk test-douyin test-jandan test-pipix test-tieba test-toutiao test-weibo test-weixin-article test-weixin-channels test-zuiyou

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
