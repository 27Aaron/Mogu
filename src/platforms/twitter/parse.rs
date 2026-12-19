use std::collections::{HashMap, HashSet};

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn parse_tweet_graphql(
    canonical_url: &Url,
    requested_id: &str,
    payload: &Value,
) -> Result<ResolvedPost> {
    if payload
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(Error::UpstreamChanged);
    }

    let result = payload
        .pointer("/data/tweetResult/result")
        .filter(|v| v.is_object())
        .ok_or(Error::NotFound)?;

    let (tweet_id, legacy, root_node) = if let Some(inner) = result.get("tweet") {
        let id = inner
            .get("rest_id")
            .and_then(Value::as_str)
            .unwrap_or(requested_id);
        (id, inner.get("legacy"), inner)
    } else {
        let id = result
            .get("rest_id")
            .and_then(Value::as_str)
            .unwrap_or(requested_id);
        (id, result.get("legacy"), result)
    };

    let Some(legacy) = legacy.filter(|v| v.is_object()) else {
        if result.get("__typename").and_then(Value::as_str) == Some("TweetTombstone") {
            return Err(Error::LoginRequired);
        }
        return Err(match result.get("reason").and_then(Value::as_str) {
            Some("Suspended" | "BounceDeleted") => Error::NotFound,
            Some("Protected" | "NsfwLoggedOut") => Error::LoginRequired,
            _ => Error::MediaUnavailable,
        });
    };

    if let Some(article) = root_node
        .pointer("/article/article_results/result")
        .filter(|v| v.is_object())
    {
        return render_article(canonical_url, tweet_id, article);
    }

    let legacy_entities = legacy.get("entities");
    let (raw_text, entities) = if let Some(note_result) =
        root_node.pointer("/note_tweet/note_tweet_results/result")
        && let Some(text) = note_result.get("text").and_then(Value::as_str)
        && !text.is_empty()
    {
        (text, note_result.get("entity_set").or(legacy_entities))
    } else {
        (
            legacy
                .get("full_text")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            legacy_entities,
        )
    };

    let media_entities = legacy
        .pointer("/extended_entities/media")
        .or_else(|| legacy.pointer("/entities/media"))
        .and_then(Value::as_array);
    let processed_text = process_tweet_text(raw_text, entities, media_entities);
    let title = processed_text.as_deref().and_then(|text| {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    });

    let mut media_items = Vec::new();
    let mut seen = HashSet::new();
    if let Some(list) = media_entities {
        for entry in list {
            if let Some(item) = parse_media_entity(entry)
                && seen.insert(item.sources()[0].url.clone())
            {
                media_items.push(item);
            }
        }
    }

    if media_items.is_empty() {
        return ResolvedPost::new_text(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            processed_text,
        );
    }

    let cover_url = media_items.iter().find_map(|item| match item {
        MediaItem::Image { source } | MediaItem::Animation { source } => source
            .thumb_url
            .clone()
            .or_else(|| Some(source.url.clone())),
        MediaItem::Video { primary, .. } => primary.thumb_url.clone(),
        MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
        MediaItem::Audio { .. } => None,
    });

    let all_images = media_items
        .iter()
        .all(|item| matches!(item, MediaItem::Image { .. }));
    let mut post = if all_images {
        let images = media_items
            .into_iter()
            .filter_map(|item| match item {
                MediaItem::Image { source } => Some(source),
                _ => None,
            })
            .collect();
        ResolvedPost::new_image_set(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            cover_url,
            images,
        )?
    } else if media_items.len() == 1 && matches!(media_items.first(), Some(MediaItem::Video { .. }))
    {
        let MediaItem::Video { primary, fallbacks } = media_items.remove(0) else {
            unreachable!("checked first item is MediaItem::Video");
        };
        ResolvedPost::new_video(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            cover_url,
            primary,
            fallbacks,
        )
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            cover_url,
            media_items,
        )?
    };
    post.content = processed_text;
    Ok(post)
}

fn parse_media_entity(entry: &Value) -> Option<MediaItem> {
    let media_type = entry.get("type").and_then(Value::as_str)?;
    let media_url_https = entry.get("media_url_https").and_then(Value::as_str)?;
    let width = entry
        .pointer("/original_info/width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = entry
        .pointer("/original_info/height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);

    match media_type {
        "photo" => {
            let url = build_img_url(media_url_https, "orig")?;
            let thumb = build_img_url(media_url_https, "small");
            Some(MediaItem::Image {
                source: MediaSource::new(url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height)
                    .with_thumb_url(thumb),
            })
        }
        "video" => {
            let variants = entry
                .pointer("/video_info/variants")
                .and_then(Value::as_array)?;
            let mut mp4s = collect_mp4_variants(variants);
            if mp4s.is_empty() {
                return None;
            }
            let duration = entry
                .pointer("/video_info/duration_millis")
                .and_then(Value::as_u64)
                .map(|ms| ms / 1000)
                .filter(|s| *s > 0);
            let thumb = build_img_url(media_url_https, "medium");
            for src in &mut mp4s {
                src.width = width;
                src.height = height;
                src.duration_secs = duration;
                src.thumb_url = thumb.clone();
            }
            let primary = mp4s.remove(0);
            Some(MediaItem::Video {
                primary,
                fallbacks: mp4s,
            })
        }
        "animated_gif" => {
            let variants = entry
                .pointer("/video_info/variants")
                .and_then(Value::as_array)?;
            let mut mp4s = collect_mp4_variants(variants);
            if mp4s.is_empty() {
                return None;
            }
            let thumb = build_img_url(media_url_https, "small");
            let mut src = mp4s.remove(0);
            src.width = width;
            src.height = height;
            src.thumb_url = thumb;
            Some(MediaItem::Animation { source: src })
        }
        _ => None,
    }
}

fn collect_mp4_variants(variants: &[Value]) -> Vec<MediaSource> {
    let mut ranked: Vec<(u64, MediaSource)> = Vec::new();
    let mut seen = HashSet::new();
    for v in variants {
        if v.get("content_type").and_then(Value::as_str) != Some("video/mp4") {
            continue;
        }
        let Some(url) = v
            .get("url")
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https)
        else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let bitrate = v.get("bit_rate").and_then(Value::as_u64).unwrap_or(0);
        ranked.push((
            bitrate,
            MediaSource::new(url)
                .with_provenance(MediaSourceKind::Direct)
                .with_bitrate_bps((bitrate > 0).then_some(bitrate)),
        ));
    }
    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    ranked.into_iter().map(|(_, src)| src).collect()
}

fn process_tweet_text(
    raw: &str,
    entities: Option<&Value>,
    media_entities: Option<&Vec<Value>>,
) -> Option<String> {
    let mut text = raw.to_owned();
    if let Some(list) = media_entities {
        for media in list {
            if let Some(short) = media.get("url").and_then(Value::as_str) {
                text = text.replace(short, "");
            }
        }
    }
    if let Some(urls) = entities
        .and_then(|e| e.get("urls"))
        .and_then(Value::as_array)
    {
        for entity in urls {
            if let (Some(short), Some(expanded)) = (
                entity.get("url").and_then(Value::as_str),
                entity.get("expanded_url").and_then(Value::as_str),
            ) {
                text = text.replace(short, expanded);
            }
        }
    }
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

enum ArticleMediaRef {
    Image(String),
    Video { preview: String, video: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InsertionKind {
    Close,
    Open,
    Atomic,
}

#[derive(Debug, Clone)]
struct Insertion {
    idx: usize,
    text: String,
    kind: InsertionKind,
    length: usize,
    order: usize,
}

fn render_article(canonical_url: &Url, tweet_id: &str, article: &Value) -> Result<ResolvedPost> {
    let title = article
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut media_lookup: HashMap<String, ArticleMediaRef> = HashMap::new();
    let mut media_items: Vec<MediaItem> = Vec::new();
    let mut seen = HashSet::new();

    if let Some(entities) = article.get("media_entities").and_then(Value::as_array) {
        for entry in entities {
            let media_id = entry
                .get("media_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(info) = entry.get("media_info") else {
                continue;
            };
            match info.get("__typename").and_then(Value::as_str) {
                Some("ApiImage") => {
                    if let Some(raw_url) = info.get("original_img_url").and_then(Value::as_str)
                        && let Some(url) = parse_reviewed_https(raw_url)
                    {
                        let width = info
                            .get("original_img_width")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v > 0);
                        let height = info
                            .get("original_img_height")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v > 0);
                        if !media_id.is_empty() {
                            media_lookup.insert(
                                media_id.to_owned(),
                                ArticleMediaRef::Image(url.as_str().to_owned()),
                            );
                        }
                        if seen.insert(url.clone()) {
                            media_items.push(MediaItem::Image {
                                source: MediaSource::new(url)
                                    .with_provenance(MediaSourceKind::Direct)
                                    .with_dimensions(width, height),
                            });
                        }
                    }
                }
                Some("ApiVideo") => {
                    let preview = info
                        .pointer("/preview_image/original_img_url")
                        .and_then(Value::as_str)
                        .and_then(parse_reviewed_https);
                    let variants = info
                        .get("variants")
                        .and_then(Value::as_array)
                        .map(|v| collect_mp4_variants(v))
                        .unwrap_or_default();
                    if let Some(mut primary) = variants.into_iter().next() {
                        primary.duration_secs = info
                            .get("duration_millis")
                            .and_then(Value::as_u64)
                            .map(|ms| ms / 1000)
                            .filter(|s| *s > 0);
                        primary.thumb_url = preview.clone();
                        if !media_id.is_empty() {
                            media_lookup.insert(
                                media_id.to_owned(),
                                ArticleMediaRef::Video {
                                    preview: preview
                                        .as_ref()
                                        .map(|u| u.as_str().to_owned())
                                        .unwrap_or_default(),
                                    video: primary.url.as_str().to_owned(),
                                },
                            );
                        }
                        if seen.insert(primary.url.clone()) {
                            media_items.push(MediaItem::Video {
                                primary,
                                fallbacks: Vec::new(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let cover_url = article
        .pointer("/cover_media/media_info/original_img_url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);

    let mut entity_map: HashMap<String, &Value> = HashMap::new();
    if let Some(map_entries) = article
        .pointer("/content_state/entityMap")
        .and_then(Value::as_array)
    {
        for item in map_entries {
            if let (Some(key), Some(val)) = (
                item.get("key").and_then(|k| {
                    k.as_str()
                        .map(str::to_owned)
                        .or_else(|| k.as_i64().map(|n| n.to_string()))
                }),
                item.get("value"),
            ) {
                entity_map.insert(key, val);
            }
        }
    }

    let mut md_lines = Vec::new();
    if let Some(cover) = &cover_url {
        md_lines.push(format!("![Cover Image]({})", cover.as_str()));
        if seen.insert(cover.clone()) {
            media_items.insert(
                0,
                MediaItem::Image {
                    source: MediaSource::new(cover.clone())
                        .with_provenance(MediaSourceKind::Direct),
                },
            );
        }
    }

    if let Some(blocks) = article
        .pointer("/content_state/blocks")
        .and_then(Value::as_array)
    {
        for block in blocks {
            md_lines.push(render_draft_block(block, &entity_map, &media_lookup));
        }
    }

    let markdown = md_lines.join("\n\n").trim().to_owned();
    let content = (!markdown.is_empty()).then_some(markdown);

    if media_items.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            None,
            content,
            Vec::new(),
        );
    }

    let all_images = media_items
        .iter()
        .all(|item| matches!(item, MediaItem::Image { .. }));
    let mut post = if all_images {
        let images = media_items
            .into_iter()
            .filter_map(|item| match item {
                MediaItem::Image { source } => Some(source),
                _ => None,
            })
            .collect();
        ResolvedPost::new_image_set(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            cover_url,
            images,
        )?
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Twitter,
            tweet_id,
            canonical_url.clone(),
            title,
            cover_url,
            media_items,
        )?
    };
    post.content = content;
    Ok(post)
}

fn render_draft_block(
    block: &Value,
    entity_map: &HashMap<String, &Value>,
    media_lookup: &HashMap<String, ArticleMediaRef>,
) -> String {
    let block_type = block
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unstyled");
    let text = block.get("text").and_then(Value::as_str).unwrap_or("");
    let mut insertions = Vec::new();
    // Draft.js offsets and lengths are measured in UTF-16 code units.
    let mut utf16_to_char = Vec::with_capacity(text.len() + 1);
    let mut char_count = 0usize;
    for ch in text.chars() {
        for _ in 0..ch.len_utf16() {
            utf16_to_char.push(char_count);
        }
        char_count += 1;
    }
    utf16_to_char.push(char_count);
    let map_utf16 =
        |offset: usize| -> usize { utf16_to_char.get(offset).copied().unwrap_or(char_count) };

    let mut next_order = 0usize;
    if let Some(styles) = block.get("inlineStyleRanges").and_then(Value::as_array) {
        for style in styles {
            let marker = match style.get("style").and_then(Value::as_str) {
                Some("Bold") => "**",
                Some("Italic") => "*",
                Some("Strikethrough") => "~~",
                _ => continue,
            };
            let offset = style.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let length = style.get("length").and_then(Value::as_u64).unwrap_or(0) as usize;
            let start = map_utf16(offset);
            let end = map_utf16(offset.saturating_add(length));
            let order = next_order;
            next_order += 1;
            insertions.push(Insertion {
                idx: start,
                text: marker.to_owned(),
                kind: InsertionKind::Open,
                length: end.saturating_sub(start),
                order,
            });
            insertions.push(Insertion {
                idx: end,
                text: marker.to_owned(),
                kind: InsertionKind::Close,
                length: end.saturating_sub(start),
                order,
            });
        }
    }

    if let Some(ranges) = block.get("entityRanges").and_then(Value::as_array) {
        for ent in ranges {
            let offset = ent.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let length = ent.get("length").and_then(Value::as_u64).unwrap_or(0) as usize;
            let start = map_utf16(offset);
            let end = map_utf16(offset.saturating_add(length));
            let mapped_len = end.saturating_sub(start);
            let Some(key) = ent.get("key").and_then(|k| {
                k.as_str()
                    .map(str::to_owned)
                    .or_else(|| k.as_i64().map(|n| n.to_string()))
            }) else {
                continue;
            };
            let Some(data) = entity_map.get(&key) else {
                continue;
            };
            let order = next_order;
            next_order += 1;
            match data.get("type").and_then(Value::as_str) {
                Some("LINK") => {
                    let href = data
                        .pointer("/data/url")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    insertions.push(Insertion {
                        idx: start,
                        text: "[".into(),
                        kind: InsertionKind::Open,
                        length: mapped_len,
                        order,
                    });
                    insertions.push(Insertion {
                        idx: end,
                        text: format!("]({href})"),
                        kind: InsertionKind::Close,
                        length: mapped_len,
                        order,
                    });
                }
                Some("MEDIA") => {
                    if let Some(mid) = data
                        .pointer("/data/mediaItems/0/mediaId")
                        .and_then(Value::as_str)
                        && let Some(media) = media_lookup.get(mid)
                    {
                        let md = match media {
                            ArticleMediaRef::Image(url) => format!("![Image]({url})"),
                            ArticleMediaRef::Video { preview, video } => {
                                format!("[![Video]({preview})]({video})")
                            }
                        };
                        insertions.push(Insertion {
                            idx: start,
                            text: md,
                            kind: InsertionKind::Atomic,
                            length: mapped_len,
                            order,
                        });
                    }
                }
                Some("DIVIDER") => {
                    insertions.push(Insertion {
                        idx: start,
                        text: "\n---\n".into(),
                        kind: InsertionKind::Atomic,
                        length: mapped_len,
                        order,
                    });
                }
                _ => {}
            }
        }
    }

    // Single-pass forward render without O(N*M) Vec::insert shifts or
    // per-character String allocations.
    insertions.sort_by(|a, b| {
        let a_pos = a.idx.min(char_count);
        let b_pos = b.idx.min(char_count);
        a_pos
            .cmp(&b_pos)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| match a.kind {
                // Inner spans close before outer spans (LIFO on ties).
                InsertionKind::Close => a.length.cmp(&b.length).then_with(|| b.order.cmp(&a.order)),
                // Outer spans open before inner spans (FIFO on ties).
                InsertionKind::Open => b.length.cmp(&a.length).then_with(|| a.order.cmp(&b.order)),
                // Larger / later atomic replacements take precedence.
                InsertionKind::Atomic => {
                    b.length.cmp(&a.length).then_with(|| b.order.cmp(&a.order))
                }
            })
    });

    let extra_bytes: usize = insertions.iter().map(|ins| ins.text.len()).sum();
    let mut rendered = String::with_capacity(text.len() + extra_bytes);
    let mut cursor = 0usize;
    for (pos, ch) in text.chars().enumerate() {
        let mut replacement: Option<&str> = None;
        while cursor < insertions.len() && insertions[cursor].idx.min(char_count) == pos {
            let ins = &insertions[cursor];
            match ins.kind {
                InsertionKind::Close | InsertionKind::Open => rendered.push_str(&ins.text),
                InsertionKind::Atomic => {
                    if replacement.is_none() {
                        replacement = Some(&ins.text);
                    }
                }
            }
            cursor += 1;
        }
        if let Some(rep) = replacement {
            rendered.push_str(rep);
        } else {
            rendered.push(ch);
        }
    }
    while cursor < insertions.len() {
        rendered.push_str(&insertions[cursor].text);
        cursor += 1;
    }
    match block_type {
        "header-one" => format!("# {rendered}"),
        "header-two" => format!("## {rendered}"),
        "header-three" => format!("### {rendered}"),
        "blockquote" => rendered
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "ordered-list-item" => format!("1. {rendered}"),
        "unordered-list-item" => format!("- {rendered}"),
        _ => rendered,
    }
}

fn build_img_url(base: &str, size: &str) -> Option<Url> {
    let mut url = parse_reviewed_https(base)?;
    url.query_pairs_mut().append_pair("name", size);
    Some(url)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
