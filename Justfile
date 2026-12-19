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

# Ignored live test; set BANGUMI_URL to a public topic or blog link.
test-bangumi:
    cargo test --locked --test bangumi -- --ignored --nocapture

test-bilibili:
    cargo test --locked --test bilibili -- --ignored --nocapture

# Ignored live test; set COOLAPK_URL to a public post link with images.
test-coolapk:
    cargo test --locked --test coolapk -- --ignored --nocapture

# Ignored live test; set DOUBAN_URL to a public group topic link.
test-douban:
    cargo test --locked --test douban -- --ignored --nocapture

test-douyin:
    cargo test --locked --test douyin -- --ignored --nocapture

# Ignored live test; set FACEBOOK_URL to a public video or reel link.
test-facebook:
    cargo test --locked --test facebook -- --ignored --nocapture

# Ignored live test; set INSTAGRAM_URL (and optional INSTAGRAM_COOKIE) to a post/reel link.
test-instagram:
    cargo test --locked --test instagram -- --ignored --nocapture

# Ignored live test; set JANDAN_URL to a public post link with images.
test-jandan:
    cargo test --locked --test jandan -- --ignored --nocapture

# Ignored live test; set KUAISHOU_URL to a public short-video or atlas link.
test-kuaishou:
    cargo test --locked --test kuaishou -- --ignored --nocapture

# Ignored live test; set MEDIUM_URL to a public Medium article link.
test-medium:
    cargo test --locked --test medium -- --ignored --nocapture

# Ignored live test; set PIPIX_URL to a public item or short link.
test-pipix:
    cargo test --locked --test pipix -- --ignored --nocapture

# Ignored live test; set SNAPCHAT_URL to a public Spotlight or post link.
test-snapchat:
    cargo test --locked --test snapchat -- --ignored --nocapture

# Ignored live test; set THREADS_URL to a public Threads post link.
test-threads:
    cargo test --locked --test threads -- --ignored --nocapture

# Ignored live test; set TIEBA_URL to a public thread link with images or video.
test-tieba:
    cargo test --locked --test tieba -- --ignored --nocapture

# Ignored live test; set TIKTOK_URL to a public TikTok video or photo link.
test-tiktok:
    cargo test --locked --test tiktok -- --ignored --nocapture

# Ignored live test; set TOUTIAO_URL to a public article, video, or micro-post link.
test-toutiao:
    cargo test --locked --test toutiao -- --ignored --nocapture

# Ignored live test; set TWITTER_URL to a public X/Twitter post link.
test-twitter:
    cargo test --locked --test twitter -- --ignored --nocapture

# Ignored live test; set WEIBO_URL to a public status or TV link.
test-weibo:
    cargo test --locked --test weibo -- --ignored --nocapture

# Ignored live test; set WEIXIN_ARTICLE_URL to a public article link.
test-weixin-article:
    cargo test --locked --test weixin_article -- --ignored --nocapture

# Ignored live tests; Weixin Channels requires YUANBAO_COOKIE.
test-weixin-channels:
    cargo test --locked --test weixin_channels -- --ignored --nocapture

# Ignored live test; set XHS_URL to a public Xiaohongshu note link.
test-xhs:
    cargo test --locked --test xhs -- --ignored --nocapture

# Ignored live test; set XIAOHEIHE_URL to a public Xiaoheihe post link.
test-xiaoheihe:
    cargo test --locked --test xiaoheihe -- --ignored --nocapture

# Ignored live test; set YOUTUBE_URL to a public YouTube video link.
test-youtube:
    cargo test --locked --test youtube -- --ignored --nocapture

# Ignored live test; set ZHIHU_URL and ZHIHU_COOKIE (`d_c0=...`).
test-zhihu:
    cargo test --locked --test zhihu -- --ignored --nocapture

# Ignored live test; set ZUIYOU_URL to a public share or short link.
test-zuiyou:
    cargo test --locked --test zuiyou -- --ignored --nocapture

# Legacy aliases for the previous recipe names.
test-wechat: test-weixin-channels
test-wechat-article: test-weixin-article

test-live: test-bangumi test-bilibili test-coolapk test-douban test-douyin test-facebook test-instagram test-jandan test-kuaishou test-medium test-pipix test-snapchat test-threads test-tieba test-tiktok test-toutiao test-twitter test-weibo test-weixin-article test-weixin-channels test-xhs test-xiaoheihe test-youtube test-zhihu test-zuiyou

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
