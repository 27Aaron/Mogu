//! Render human-readable and JSON output.

use mogu::{Error, MediaSource, ResolvedPost, Result};

use crate::{sources::source_kind_label, ui};

/// Prints a non-interactive post summary.
pub fn print_post_summary(post: &ResolvedPost) {
    for (action, detail) in summary_rows(post) {
        ui::ok(&action, detail);
    }
    let total = post.media_sources().count();
    let count = total.to_string();
    ui::ok(
        "sources",
        mogu::tf("cli.output.sources_default_best", &[("count", &count)]),
    );
    for (index, source) in post.media_sources().enumerate() {
        ui::ok(&format!("source[{index}]"), source.quality_summary());
        ui::sub(source.url.as_str());
    }
    if total > 1 {
        ui::ok(mogu::t("cli.action.tip"), mogu::t("cli.output.hint_source"));
    }
}

/// Animates an interactive post summary.
pub async fn stream_post_summary(post: &ResolvedPost) {
    stream_post_header(post).await;
    for (index, source) in post.media_sources().enumerate() {
        ui::reveal_ok(&format!("source[{index}]"), source.quality_summary()).await;
        ui::reveal_sub(source.url.as_str()).await;
    }
    if post.media_sources().count() > 1 {
        ui::reveal_ok(mogu::t("cli.action.tip"), mogu::t("cli.output.hint_source")).await;
    }
}

/// Prints post metadata before source selection.
pub async fn stream_post_header(post: &ResolvedPost) {
    ui::reveal_ok_rows(summary_rows(post)).await;
    let total = post.media_sources().count();
    let count = total.to_string();
    ui::reveal_ok(
        "sources",
        mogu::tf("cli.output.sources_available", &[("count", &count)]),
    )
    .await;
}

fn summary_rows(post: &ResolvedPost) -> Vec<(String, String)> {
    let mut rows = vec![
        ("platform".into(), post.platform.to_string()),
        ("post_id".into(), post.post_id.clone()),
        ("title".into(), ui::one_line(&post.display_title(), 100)),
        ("kind".into(), format!("{:?}", post.kind)),
        ("canonical".into(), post.canonical_url.as_str().to_owned()),
    ];
    if let Some(content) = post.content.as_deref() {
        rows.push(("content".into(), ui::one_line(content, 100)));
    }
    rows
}

pub fn print_post_json(post: &ResolvedPost, pretty: bool) -> Result<()> {
    let value = post_json_value(post);
    print_json_value(&value, pretty)
}

pub fn post_json_value(post: &ResolvedPost) -> serde_json::Value {
    let sources: Vec<_> = post
        .media_sources()
        .enumerate()
        .map(|(index, source)| source_json(index, source))
        .collect();

    serde_json::json!({
        "platform": post.platform,
        "post_id": post.post_id,
        "title": post.display_title(),
        "kind": post.kind,
        "canonical_url": post.canonical_url.as_str(),
        "cover_url": post.cover_url.as_ref().map(|u| u.as_str().to_owned()),
        "file_stem": post.download_file_stem(),
        "source_count": sources.len(),
        "content": post.content,
        "content_format": post.content.as_ref().map(|_| "markdown"),
        "sources": sources,
    })
}

pub fn print_json_value(value: &serde_json::Value, pretty: bool) -> Result<()> {
    let encoded = if pretty {
        serde_json::to_string_pretty(value)
    } else {
        serde_json::to_string(value)
    }
    .map_err(Error::Serialization)?;
    println!("{encoded}");
    Ok(())
}

fn source_json(index: usize, source: &MediaSource) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "label": source.quality_label(),
        "summary": source.quality_summary(),
        "kind": source_kind_label(source.provenance),
        "codec": source.codec,
        "width": source.width,
        "height": source.height,
        "size_hint": source.size_hint,
        "bitrate_bps": source.bitrate_bps,
        "duration_secs": source.duration_secs,
        "has_decode_key": source.decode_key.is_some(),
        "url": source.url.as_str(),
        "default": index == 0,
    })
}
