//! Select media sources for CLI downloads.

use mogu::{ContentKind, Error, MediaItem, MediaSource, MediaSourceKind, ResolvedPost, Result};

use crate::args::Prefer;

pub fn source_kind_label(kind: MediaSourceKind) -> &'static str {
    match kind {
        MediaSourceKind::Direct => "origin",
        MediaSourceKind::Derived => "derived",
        MediaSourceKind::External => "yt-dlp",
        MediaSourceKind::H264 => "h264",
        MediaSourceKind::H265 => "h265",
        MediaSourceKind::Generic => "generic",
    }
}

/// True for kinds whose media items are independent files rather than video
/// variants.
pub fn is_independent_set(kind: ContentKind) -> bool {
    matches!(
        kind,
        ContentKind::ImageSet | ContentKind::Mixed | ContentKind::RichText
    )
}

pub fn requested_source_index(
    kind: ContentKind,
    source: Option<usize>,
    first_only: bool,
) -> Option<usize> {
    source.or_else(|| (is_independent_set(kind) && first_only).then_some(0))
}

pub fn select_sources(
    post: &ResolvedPost,
    prefer: Prefer,
    source: Option<usize>,
) -> Result<Vec<(usize, &MediaSource)>> {
    let mut sources: Vec<(usize, &MediaSource)> = post.media_sources().enumerate().collect();
    if sources.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    // Explicit indices remain stable; preferences only reorder fallbacks.
    if let Some(index) = source {
        let chosen = sources.get(index).copied().ok_or_else(|| {
            let idx = index.to_string();
            let max = sources.len().saturating_sub(1).to_string();
            Error::Config(mogu::tf(
                "cli.download.invalid_source",
                &[("index", &idx), ("max", &max)],
            ))
        })?;
        return Ok(vec![chosen]);
    }

    match prefer {
        Prefer::Best => {}
        Prefer::Smallest => sources.reverse(),
    }

    Ok(sources)
}

/// Sources to try in order for one file.
pub type DownloadSources<'a> = Vec<&'a MediaSource>;

/// Groups chosen sources into one download per media item.
///
/// Every media item of an independent set is one file, named by its position
/// in the post. A video item keeps its fallbacks and tries them in order;
/// choosing one of the fallbacks puts it first. Items keep post order whatever
/// order the sources were chosen in, so file names never depend on `--prefer`.
pub fn independent_units<'a>(
    post: &'a ResolvedPost,
    chosen: &[(usize, &'a MediaSource)],
) -> Result<Vec<(u32, DownloadSources<'a>)>> {
    let mut units = Vec::new();
    let mut cursor = 0usize;
    let mut next_sequence = 0u32;
    for item in &post.media {
        match item {
            MediaItem::LivePhoto { image, video } => {
                let image_picked = chosen.iter().any(|(index, _)| *index == cursor);
                let video_picked = chosen.iter().any(|(index, _)| *index == cursor + 1);
                if image_picked || video_picked {
                    // Selecting either half downloads the companion pair together.
                    units.push((next_sequence, vec![image]));
                    next_sequence = next_sequence.checked_add(1).ok_or_else(|| {
                        Error::Config(mogu::t("cli.download.media_count_overflow").to_owned())
                    })?;
                    units.push((next_sequence, vec![video.as_ref()]));
                    next_sequence = next_sequence.checked_add(1).ok_or_else(|| {
                        Error::Config(mogu::t("cli.download.media_count_overflow").to_owned())
                    })?;
                } else {
                    next_sequence = next_sequence.checked_add(2).ok_or_else(|| {
                        Error::Config(mogu::t("cli.download.media_count_overflow").to_owned())
                    })?;
                }
                cursor += 2;
            }
            _ => {
                let mut sources: DownloadSources<'a> = match item {
                    MediaItem::Video { primary, fallbacks } => {
                        std::iter::once(primary).chain(fallbacks).collect()
                    }
                    MediaItem::Image { source }
                    | MediaItem::Audio { source }
                    | MediaItem::Animation { source } => vec![source],
                    MediaItem::LivePhoto { .. } => unreachable!(),
                };
                let picked = chosen
                    .iter()
                    .filter_map(|(index, _)| index.checked_sub(cursor))
                    .filter(|offset| *offset < sources.len())
                    .min();
                let count = sources.len();
                if let Some(first) = picked {
                    // The chosen variant leads; the rest keep their fallback order.
                    let chosen_source = sources.remove(first);
                    sources.insert(0, chosen_source);
                    units.push((next_sequence, sources));
                }
                next_sequence = next_sequence.checked_add(1).ok_or_else(|| {
                    Error::Config(mogu::t("cli.download.media_count_overflow").to_owned())
                })?;
                cursor += count;
            }
        }
    }
    if units.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    Ok(units)
}

/// Turns a source selection into the list of `(sequence, sources)` files to fetch.
pub fn download_plan<'a>(
    post: &'a ResolvedPost,
    chosen: &[(usize, &'a MediaSource)],
) -> Result<Vec<(u32, DownloadSources<'a>)>> {
    if !is_independent_set(post.kind) {
        // Every source is a variant of one video.
        let sources = chosen.iter().map(|(_, source)| *source).collect();
        return Ok(vec![(0, sources)]);
    }
    independent_units(post, chosen)
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;
    use mogu::{MediaSourceKind, PlatformId, VideoCodec};

    fn source(name: &str) -> MediaSource {
        MediaSource {
            url: Url::parse(&format!("https://media.example/{name}.mp4")).expect("test URL"),
            codec: VideoCodec::H264,
            provenance: MediaSourceKind::Direct,
            width: None,
            height: None,
            size_hint: None,
            decode_key: None,
            label: None,
            bitrate_bps: None,
            duration_secs: None,
            thumb_url: None,
        }
    }

    fn video_post() -> ResolvedPost {
        ResolvedPost::new_video(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").expect("test URL"),
            None,
            None,
            source("best"),
            vec![source("middle"), source("smallest")],
        )
    }

    #[test]
    fn preference_changes_only_automatic_fallback_order() {
        let post = video_post();
        let best = select_sources(&post, Prefer::Best, None).expect("sources");
        let smallest = select_sources(&post, Prefer::Smallest, None).expect("sources");

        assert_eq!(best[0].0, 0);
        assert!(best[0].1.url.path().ends_with("best.mp4"));
        assert_eq!(smallest[0].0, 2);
        assert!(smallest[0].1.url.path().ends_with("smallest.mp4"));
    }

    #[test]
    fn explicit_index_always_refers_to_resolve_output_order() {
        let post = video_post();
        for prefer in [Prefer::Best, Prefer::Smallest] {
            let selected = select_sources(&post, prefer, Some(1)).expect("source index 1");
            assert_eq!(selected[0].0, 1);
            assert!(selected[0].1.url.path().ends_with("middle.mp4"));
        }
    }

    #[test]
    fn rejects_an_out_of_range_index() {
        let error = select_sources(&video_post(), Prefer::Best, Some(3)).expect_err("bad index");
        assert!(matches!(error, Error::Config(_)));
    }

    #[test]
    fn first_only_selects_the_first_media_item_for_independent_sets() {
        assert!(is_independent_set(ContentKind::ImageSet));
        assert!(is_independent_set(ContentKind::Mixed));
        assert!(!is_independent_set(ContentKind::Video));
        assert_eq!(
            requested_source_index(ContentKind::ImageSet, None, true),
            Some(0)
        );
        assert_eq!(
            requested_source_index(ContentKind::Mixed, None, true),
            Some(0)
        );
        assert_eq!(requested_source_index(ContentKind::Video, None, true), None);
        assert_eq!(
            requested_source_index(ContentKind::ImageSet, Some(2), true),
            Some(2)
        );
        assert_eq!(
            requested_source_index(ContentKind::Mixed, Some(2), true),
            Some(2)
        );
    }

    #[test]
    fn mixed_source_indices_follow_resolve_output_order() {
        use mogu::MediaItem;

        let first = source("first.jpg");
        let video = source("clip.mp4");
        let second = source("second.jpg");
        let post = ResolvedPost::new_mixed(
            PlatformId::Zuiyou,
            "423835942",
            Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942").unwrap(),
            None,
            None,
            vec![
                MediaItem::Image {
                    source: first.clone(),
                },
                MediaItem::Video {
                    primary: video.clone(),
                    fallbacks: Vec::new(),
                },
                MediaItem::Image {
                    source: second.clone(),
                },
            ],
        )
        .unwrap();

        for (index, expected) in [(0, &first), (1, &video), (2, &second)] {
            let selected = select_sources(&post, Prefer::Best, Some(index)).expect("source");
            assert_eq!(selected[0].0, index);
            assert_eq!(selected[0].1.url, expected.url);
        }
    }

    /// `[image, video(primary + 2 fallbacks), image]`, flattened as `[0..5)`.
    fn mixed_post() -> (ResolvedPost, MediaSource, MediaSource, MediaSource) {
        let first = source("first");
        let video = source("clip");
        let mirror = source("clip-mirror");
        let smaller = source("clip-small");
        let second = source("second");
        let post = ResolvedPost::new_mixed(
            PlatformId::Weibo,
            "1034_abc",
            Url::parse("https://weibo.com/tv/show/1034:abc").unwrap(),
            None,
            None,
            vec![
                MediaItem::Image {
                    source: first.clone(),
                },
                MediaItem::Video {
                    primary: video.clone(),
                    fallbacks: vec![mirror.clone(), smaller.clone()],
                },
                MediaItem::Image {
                    source: second.clone(),
                },
            ],
        )
        .unwrap();
        (post, first, second, smaller)
    }

    fn urls<'a>(sources: &[&'a MediaSource]) -> Vec<&'a url::Url> {
        sources.iter().map(|source| &source.url).collect()
    }

    #[test]
    fn independent_sets_download_one_file_per_media_item() {
        let (post, first, second, _) = mixed_post();
        let chosen = post.media_sources().enumerate().collect::<Vec<_>>();

        let units = download_plan(&post, &chosen).unwrap();
        assert_eq!(units.len(), 3);
        // The video keeps both fallbacks instead of becoming three files.
        assert_eq!(units[0].0, 0);
        assert_eq!(units[1].0, 1);
        assert_eq!(units[2].0, 2);
        assert_eq!(units[0].1[0].url, first.url);
        assert_eq!(units[2].1[0].url, second.url);
        assert!(units[1].1[0].url.path().ends_with("clip.mp4"));
        assert!(units[1].1[1].url.path().ends_with("clip-mirror.mp4"));
        assert!(units[1].1[2].url.path().ends_with("clip-small.mp4"));
    }

    #[test]
    fn choosing_a_fallback_keeps_it_as_one_file_with_the_variant_first() {
        let (post, _, _, _) = mixed_post();
        let chosen = [
            (4, post.media_sources().nth(4).unwrap()),
            (3, post.media_sources().nth(3).unwrap()),
        ];

        let units = download_plan(&post, &chosen).unwrap();

        // Item order and names follow the post, not the selection order.
        assert_eq!(units.len(), 2);
        assert_eq!((units[0].0, units[1].0), (1, 2));
        assert!(units[0].1[0].url.path().ends_with("clip-small.mp4"));
        assert!(units[0].1[1].url.path().ends_with("clip.mp4"));
        assert!(units[0].1[2].url.path().ends_with("clip-mirror.mp4"));
    }

    #[test]
    fn a_single_item_keeps_its_position_and_fallbacks() {
        let (post, _, _, _) = mixed_post();
        let chosen = [(1, post.media_sources().nth(1).unwrap())];

        let units = download_plan(&post, &chosen).unwrap();

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].0, 1);
        assert_eq!(units[0].1.len(), 3);
    }

    #[test]
    fn image_sets_map_sources_to_items_one_to_one() {
        let images = [source("a"), source("b"), source("c")];
        let post = ResolvedPost::new_image_set(
            PlatformId::Jandan,
            "124561",
            Url::parse("https://jandan.net/p/124561").unwrap(),
            None,
            None,
            images.to_vec(),
        )
        .unwrap();
        let all = post.media_sources().enumerate().collect::<Vec<_>>();
        let units = download_plan(&post, &all).unwrap();
        assert_eq!(
            units
                .iter()
                .map(|(sequence, _)| *sequence)
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(urls(&units[2].1), vec![&images[2].url]);

        let last = [(2, post.media_sources().nth(2).unwrap())];
        let units = download_plan(&post, &last).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].0, 2);
        assert_eq!(urls(&units[0].1), vec![&images[2].url]);
    }

    #[test]
    fn video_posts_treat_every_source_as_one_file_with_fallbacks() {
        let best = source("best");
        let middle = source("middle");
        let smallest = source("smallest");
        let post = ResolvedPost::new_video(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
            None,
            None,
            best.clone(),
            vec![middle.clone(), smallest.clone()],
        );
        let smallest_first = select_sources(&post, Prefer::Smallest, None).unwrap();

        let units = download_plan(&post, &smallest_first).unwrap();

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].0, 0);
        assert_eq!(
            urls(&units[0].1),
            vec![&smallest.url, &middle.url, &best.url]
        );
    }

    #[test]
    fn an_empty_selection_has_nothing_to_download() {
        let (post, _, _, _) = mixed_post();
        assert!(matches!(
            independent_units(&post, &[]),
            Err(Error::MediaUnavailable)
        ));
    }

    #[test]
    fn live_photo_downloads_both_image_and_video_companion_files() {
        let img = source("photo");
        let vid = source("motion");
        let post = ResolvedPost::new_mixed(
            PlatformId::Weibo,
            "lp1",
            Url::parse("https://weibo.com/detail/1").unwrap(),
            None,
            None,
            vec![MediaItem::live_photo(img.clone(), vid.clone())],
        )
        .unwrap();
        let chosen = vec![(0, post.media_sources().next().unwrap())];
        let units = download_plan(&post, &chosen).unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].0, 0);
        assert_eq!(units[1].0, 1);
        assert_eq!(units[0].1[0].url, img.url);
        assert_eq!(units[1].1[0].url, vid.url);
    }
}
