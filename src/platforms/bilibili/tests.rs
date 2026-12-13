use super::{
    BilibiliResolver, extract_share_url,
    parse::{
        build_post_from_payloads, build_post_from_payloads_for_page, build_post_from_view_payload,
        canonical_bvid, cid_from_view, collect_play_sources,
    },
    share::{VideoId, page_from_url, parse_video_id, short_link_hop},
};
use crate::{CredentialStatus, Error, PlatformId};
use url::Url;

#[test]
fn extracts_bv_and_av_urls() {
    let bv = extract_share_url(
        "看 https://www.bilibili.com/video/BV1GJ411x7h7?p=2&spm_id_from=333.1007",
    )
    .unwrap();
    assert!(bv.path().contains("BV1GJ411x7h7"));
    assert_eq!(
        bv.query_pairs()
            .find(|(key, _)| key == "p")
            .map(|(_, value)| value.into_owned())
            .as_deref(),
        Some("2")
    );

    assert_eq!(page_from_url(&bv).unwrap(), Some(2));

    let av = extract_share_url("https://m.bilibili.com/video/av170001").unwrap();
    assert!(av.as_str().contains("av170001"));
}

#[test]
fn selects_and_names_requested_page() {
    let view = serde_json::json!({
        "bvid": "BV1GJ411x7h7",
        "aid": 170001,
        "title": "測試稿件",
        "cid": 111,
        "pages": [{"cid": 111}, {"cid": 222}]
    });
    let play = serde_json::json!({
        "durl": [{
            "url": "https://upos-sz-mirrorcos.bilivideo.com/page-2.mp4",
            "size": 12345
        }]
    });

    assert_eq!(cid_from_view(&view, Some(2)).unwrap(), 222);
    assert!(matches!(
        cid_from_view(&view, Some(3)),
        Err(Error::NotFound)
    ));

    let post = build_post_from_payloads_for_page(&view, &play, Some(2)).unwrap();
    assert_eq!(
        post.canonical_url.as_str(),
        "https://www.bilibili.com/video/BV1GJ411x7h7?p=2"
    );
    assert_eq!(post.download_file_stem(), "Bilibili_BV1GJ411x7h7_p2");
}

#[tokio::test]
async fn resolver_rejects_invalid_or_ambiguous_page_queries_without_network() {
    let resolver = BilibiliResolver::new().unwrap();
    for raw in [
        "https://www.bilibili.com/video/BV1GJ411x7h7?p=0",
        "https://www.bilibili.com/video/BV1GJ411x7h7?p=abc",
        "https://www.bilibili.com/video/BV1GJ411x7h7?p=1&p=2",
    ] {
        let url = url::Url::parse(raw).unwrap();
        assert!(matches!(page_from_url(&url), Err(Error::UnsupportedUrl)));
        assert!(matches!(
            resolver.resolve_text(raw).await,
            Err(Error::UnsupportedUrl)
        ));
    }
}

#[test]
fn rejects_unrelated() {
    assert!(matches!(
        extract_share_url("https://www.example.com/video/BV1xx"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn builds_from_committed_fixtures() {
    let view: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/bilibili/view.json"))
            .expect("committed Bilibili view fixture");
    let play: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/bilibili/playurl.json"
    ))
    .expect("committed Bilibili playurl fixture");

    let post = build_post_from_payloads(&view, &play).unwrap();
    assert_eq!(post.platform, PlatformId::Bilibili);
    assert_eq!(post.title.as_deref(), Some("測試稿件"));
    let primary = post.primary_video().expect("primary video");
    assert!(primary.url.as_str().contains("bilivideo.com"));
    assert_eq!(primary.size_hint, Some(12345));
}

#[test]
fn rejects_video_only_dash_tracks_as_playable_sources() {
    let play = serde_json::json!({
        "dash": {
            "video": [
                {
                    "id": 16,
                    "bandwidth": 500_000,
                    "width": 640,
                    "height": 360,
                    "codecs": "avc1.64001E",
                    "base_url": "https://upos-sz-mirrorcos.bilivideo.com/low.m4s"
                },
                {
                    "id": 80,
                    "bandwidth": 2_000_000,
                    "width": 1920,
                    "height": 1080,
                    "codecs": "hev1.1.6.L150.90",
                    "baseUrl": "https://upos-sz-mirrorhw.bilivideo.com/high.m4s",
                    "backup_url": ["https://upos-sz-mirrorali.bilivideo.com/high-b.m4s"]
                }
            ]
        }
    });
    assert!(collect_play_sources(&play).is_empty());
}

#[test]
fn rejects_lookalike_media_hosts() {
    let play = serde_json::json!({
        "durl": [{
            "url": "https://evilbilivideo.com/video.mp4",
            "size": 123
        }]
    });
    assert!(collect_play_sources(&play).is_empty());

    let unrelated_akamai = serde_json::json!({
        "durl": [{"url": "https://unrelated.akamaized.net/video.mp4"}]
    });
    assert!(collect_play_sources(&unrelated_akamai).is_empty());

    let reviewed_akamai = serde_json::json!({
        "durl": [{"url": "https://upos-hz-mirrorakam.akamaized.net/video.mp4"}]
    });
    assert_eq!(collect_play_sources(&reviewed_akamai).len(), 1);
}

#[test]
fn credential_status_detects_sessdata() {
    let anon = BilibiliResolver::new().unwrap();
    assert_eq!(anon.credential_status(), CredentialStatus::Absent);
    assert!(!anon.is_authenticated());

    let ok = BilibiliResolver::with_cookie("SESSDATA=abc; bili_jct=x").unwrap();
    assert_eq!(ok.credential_status(), CredentialStatus::Present);
    assert!(ok.is_authenticated());

    let incomplete = BilibiliResolver::with_cookie("DedeUserID=1; foo=bar").unwrap();
    assert_eq!(incomplete.credential_status(), CredentialStatus::Incomplete);

    let empty = BilibiliResolver::with_cookie("SESSDATA=; bili_jct=x").unwrap();
    assert_eq!(empty.credential_status(), CredentialStatus::Incomplete);
}

#[test]
fn accepts_case_insensitive_scheme_and_host_but_not_malformed_bvids() {
    let url = extract_share_url("HTTPS://WWW.BILIBILI.COM/video/BV1GJ411x7h7").unwrap();
    assert_eq!(url.host_str(), Some("www.bilibili.com"));

    assert!(matches!(
        extract_share_url(&format!(
            "https://www.bilibili.com/video/BV{}",
            "a".repeat(65)
        )),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn multi_part_durl_is_not_treated_as_fallback_sources() {
    let play = serde_json::json!({
        "durl": [
            {"url": "https://v1.bilivideo.com/part-1.mp4"},
            {"url": "https://v1.bilivideo.com/part-2.mp4"}
        ]
    });
    assert!(collect_play_sources(&play).is_empty());
}

#[test]
fn short_link_hops_require_a_safe_https_authority() {
    // Redirect targets are upstream-controlled; none of these may be requested.
    for raw in [
        "https://b23.tv:8443/abc",
        "https://user:pw@b23.tv/abc",
        "https://user@b23.tv/abc",
        "ftp://b23.tv/abc",
    ] {
        let mut url = Url::parse(raw).unwrap();
        assert!(
            matches!(short_link_hop(&mut url), Err(Error::UpstreamChanged)),
            "{raw}"
        );
    }

    // Plain HTTP is upgraded like a user-supplied short link, never requested.
    let mut upgraded = Url::parse("http://b23.tv/abc").unwrap();
    assert!(short_link_hop(&mut upgraded).unwrap());
    assert_eq!(upgraded.as_str(), "https://b23.tv/abc");

    let mut safe = Url::parse("https://b23.tv/abc?t=1").unwrap();
    assert!(short_link_hop(&mut safe).unwrap());
    assert_eq!(safe.as_str(), "https://b23.tv/abc?t=1");
}

#[test]
fn plain_http_page_hops_are_upgraded_like_user_supplied_links() {
    // The parity claim: a user-supplied plain-HTTP page link is upgraded too.
    let supplied = extract_share_url("http://www.bilibili.com/video/BV1GJ411x7h7?p=2").unwrap();
    assert_eq!(
        supplied.as_str(),
        "https://www.bilibili.com/video/BV1GJ411x7h7?p=2"
    );
    let supplied_short = extract_share_url("http://b23.tv/abc").unwrap();
    assert_eq!(supplied_short.as_str(), "https://b23.tv/abc");

    let mut page = Url::parse("http://www.bilibili.com/video/BV1GJ411x7h7?p=2").unwrap();
    assert!(!short_link_hop(&mut page).unwrap());
    assert_eq!(page.scheme(), "https");
    assert!(matches!(page_from_url(&page), Ok(Some(2))));
    assert!(matches!(
        parse_video_id(&page),
        Ok(VideoId::Bvid(bvid)) if bvid == "BV1GJ411x7h7"
    ));

    // The final hop is handed to the page rules, which still refuse unsafe
    // authorities instead of upgrading them into a supported link.
    for raw in [
        "http://www.bilibili.com:8443/video/BV1GJ411x7h7",
        "http://user@www.bilibili.com/video/BV1GJ411x7h7",
        "http://evil.test/video/BV1GJ411x7h7",
        "http://b23.tv./abc",
    ] {
        let mut url = Url::parse(raw).unwrap();
        assert!(!short_link_hop(&mut url).unwrap(), "{raw}");
        assert!(
            matches!(parse_video_id(&url), Err(Error::UnsupportedUrl)),
            "{raw}"
        );
    }
}

fn committed_view() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/bilibili/view.json"))
        .expect("committed Bilibili view fixture")
}

fn committed_play() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/bilibili/playurl.json"
    ))
    .expect("committed Bilibili playurl fixture")
}

#[test]
fn malformed_upstream_bvids_are_upstream_drift() {
    // Left unchecked, `BV1/../clip?x=1#f` normalizes to `/video/clip?x=1#f`.
    let mut view = committed_view();
    view["bvid"] = serde_json::json!("BV1/../clip?x=1#f");
    let play = committed_play();

    for id in [
        VideoId::Bvid("BV1GJ411x7h7".to_owned()),
        VideoId::Aid(170001),
    ] {
        assert!(matches!(
            canonical_bvid(&id, &view),
            Err(Error::UpstreamChanged)
        ));
        assert!(matches!(
            build_post_from_view_payload(&id, &view, &play, None),
            Err(Error::UpstreamChanged)
        ));
    }
    assert!(matches!(
        build_post_from_payloads(&view, &play),
        Err(Error::UpstreamChanged)
    ));

    // An `av` request has no Bvid of its own and needs a usable one.
    let missing = serde_json::json!({"aid": 170001});
    assert!(matches!(
        canonical_bvid(&VideoId::Aid(170001), &missing),
        Err(Error::UpstreamChanged)
    ));
}

#[test]
fn requested_bvid_wins_when_the_response_carries_another() {
    let mut view = committed_view();
    view["bvid"] = serde_json::json!("BV1Eb411u7Fw");
    let play = committed_play();

    let requested = VideoId::Bvid("BV1GJ411x7h7".to_owned());
    assert_eq!(canonical_bvid(&requested, &view).unwrap(), "BV1GJ411x7h7");
    let post = build_post_from_view_payload(&requested, &view, &play, None).unwrap();
    assert_eq!(
        post.canonical_url.as_str(),
        "https://www.bilibili.com/video/BV1GJ411x7h7"
    );
    assert_eq!(post.download_file_stem(), "Bilibili_BV1GJ411x7h7");

    let by_aid = build_post_from_view_payload(&VideoId::Aid(170001), &view, &play, None).unwrap();
    assert_eq!(
        by_aid.canonical_url.as_str(),
        "https://www.bilibili.com/video/BV1Eb411u7Fw"
    );
    assert_eq!(by_aid.post_id, "170001");
}
