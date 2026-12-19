use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{
    PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

use super::{
    REVIEWED_MEDIA_HOSTS,
    share::{BangumiTarget, canonical_url},
};

#[derive(Debug)]
enum BbNode {
    Text(String),
    Tag {
        name: String,
        attr: Option<String>,
        children: Vec<BbNode>,
    },
}

const MAX_BBCODE_DEPTH: usize = 64;

pub(super) fn convert_bbcode(input: &str) -> (String, Vec<String>) {
    static TAG_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = TAG_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\[(/?)(img|url|b|i|s|u|mask|quote|code|user|size|color|align|left|right|center|photo)(?:=([^\]]*))?\]",
        )
        .expect("constant BBCode regex must compile")
    });

    let normalized = input.replace("\r\n", "\n");
    let mut stack: Vec<(String, Option<String>, Vec<BbNode>)> =
        vec![(String::new(), None, Vec::new())];
    let mut pos = 0;

    for caps in regex.captures_iter(&normalized) {
        let full = caps.get(0).expect("full capture");
        if full.start() > pos {
            let chunk = normalized[pos..full.start()].to_owned();
            if let Some(top) = stack.last_mut() {
                top.2.push(BbNode::Text(chunk));
            }
        }
        let closing = !caps.get(1).map_or("", |m| m.as_str()).is_empty();
        let tag = caps.get(2).map_or("", |m| m.as_str()).to_ascii_lowercase();
        let attr = caps.get(3).map(|m| m.as_str().to_owned());

        if closing {
            if let Some(open_idx) = stack
                .iter()
                .enumerate()
                .skip(1)
                .rev()
                .find(|(_, (name, _, _))| *name == tag)
                .map(|(idx, _)| idx)
            {
                while stack.len() > open_idx {
                    let (name, attr, children) = stack.pop().expect("non-empty stack");
                    if let Some(parent) = stack.last_mut() {
                        parent.2.push(BbNode::Tag {
                            name,
                            attr,
                            children,
                        });
                    }
                }
            }
        } else if stack.len() <= MAX_BBCODE_DEPTH {
            stack.push((tag, attr, Vec::new()));
        } else if let Some(top) = stack.last_mut() {
            top.2.push(BbNode::Text(full.as_str().to_owned()));
        }
        pos = full.end();
    }

    if pos < normalized.len()
        && let Some(top) = stack.last_mut()
    {
        top.2.push(BbNode::Text(normalized[pos..].to_owned()));
    }

    while stack.len() > 1 {
        let (name, attr, children) = stack.pop().expect("stack len > 1");
        if let Some(parent) = stack.last_mut() {
            parent.2.push(BbNode::Tag {
                name,
                attr,
                children,
            });
        }
    }

    let root_children = stack
        .pop()
        .map(|(_, _, children)| children)
        .unwrap_or_default();
    let mut images = Vec::new();
    let rendered = render_nodes(&root_children, &mut images);
    (rendered.trim().to_owned(), images)
}

fn render_nodes(nodes: &[BbNode], images: &mut Vec<String>) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            BbNode::Text(text) => out.push_str(text),
            BbNode::Tag {
                name,
                attr,
                children,
            } => {
                let body = render_nodes(children, images);
                match name.as_str() {
                    "img" => {
                        let url = body.trim();
                        if !url.is_empty() {
                            images.push(url.to_owned());
                            out.push_str("![]( ");
                            out.pop();
                            out.push_str(url);
                            out.push(')');
                        }
                    }
                    "photo" => {
                        let path = body.trim().trim_start_matches('/');
                        if !path.is_empty() {
                            let url = format!("https://lain.bgm.tv/pic/photo/l/{path}");
                            images.push(url.clone());
                            out.push_str("![](");
                            out.push_str(&url);
                            out.push(')');
                        }
                    }
                    "url" => {
                        if let Some(href) = attr.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        {
                            out.push('[');
                            out.push_str(&body);
                            out.push_str("](");
                            out.push_str(href);
                            out.push(')');
                        } else {
                            out.push_str(&body);
                        }
                    }
                    "b" => {
                        out.push_str("**");
                        out.push_str(&body);
                        out.push_str("**");
                    }
                    "i" => {
                        out.push('*');
                        out.push_str(&body);
                        out.push('*');
                    }
                    "s" => {
                        out.push_str("~~");
                        out.push_str(&body);
                        out.push_str("~~");
                    }
                    "quote" => {
                        let trimmed = body.trim_matches('\n');
                        if !trimmed.is_empty() {
                            for (idx, line) in trimmed.split('\n').enumerate() {
                                if idx > 0 {
                                    out.push('\n');
                                }
                                out.push_str("> ");
                                out.push_str(line);
                            }
                        }
                    }
                    "code" => {
                        out.push_str("```\n");
                        out.push_str(body.trim_matches('\n'));
                        out.push_str("\n```");
                    }
                    "user" => {
                        out.push('@');
                        out.push_str(&body);
                    }
                    _ => out.push_str(&body),
                }
            }
        }
    }
    out
}

pub(super) fn build_topic_post(target: &BangumiTarget, topic: &Value) -> Result<ResolvedPost> {
    let title = topic
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_content = topic
        .pointer("/replies/0/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (markdown, raw_images) = convert_bbcode(raw_content);
    build_post(target, title, markdown, raw_images)
}

pub(super) fn build_blog_post(
    target: &BangumiTarget,
    blog: &Value,
    photos_payload: Option<&Value>,
) -> Result<ResolvedPost> {
    let title = blog
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_content = blog
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (mut markdown, mut raw_images) = convert_bbcode(raw_content);

    let mut seen: HashSet<String> = raw_images.iter().cloned().collect();
    if let Some(data) = photos_payload
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
    {
        for photo in data {
            if let Some(rel) = photo
                .get("target")
                .and_then(Value::as_str)
                .map(|s| s.trim().trim_start_matches('/'))
                .filter(|s| !s.is_empty())
            {
                let url = format!("https://lain.bgm.tv/pic/photo/l/{rel}");
                if seen.insert(url.clone()) {
                    raw_images.push(url.clone());
                    if !markdown.is_empty() {
                        markdown.push_str("\n\n");
                    }
                    markdown.push_str(&format!("![]({url})"));
                }
            }
        }
    }

    build_post(target, title, markdown, raw_images)
}

fn build_post(
    target: &BangumiTarget,
    title: Option<String>,
    markdown: String,
    raw_images: Vec<String>,
) -> Result<ResolvedPost> {
    let canonical = canonical_url(target)?;
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    for raw in raw_images {
        let Some(url) = parse_reviewed_https(&raw) else {
            continue;
        };
        if seen.insert(url.clone()) {
            sources.push(MediaSource::new(url).with_provenance(MediaSourceKind::Direct));
        }
    }

    let content = (!markdown.trim().is_empty()).then_some(markdown);
    if sources.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Bangumi,
            &target.id,
            canonical,
            title,
            None,
            content,
            Vec::new(),
        );
    }

    let cover_url = sources.first().map(|s| s.url.clone());
    let mut post = ResolvedPost::new_image_set(
        PlatformId::Bangumi,
        &target.id,
        canonical,
        title,
        cover_url,
        sources,
    )?;
    post.content = content;
    Ok(post)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
