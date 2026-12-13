//! Structural checks for the platform adapter contract.
//!
//! The adapter layout is enforced here so contributor docs do not have to
//! restate it (and drift).

use std::path::{Path, PathBuf};

use mogu::{
    PLATFORM_SPECS, PlatformId, REVIEWED_BILIBILI_MEDIA_HOSTS, REVIEWED_COOLAPK_MEDIA_HOSTS,
    REVIEWED_DOUYIN_MEDIA_HOSTS, REVIEWED_JANDAN_MEDIA_HOSTS, REVIEWED_PIPIX_MEDIA_HOSTS,
    REVIEWED_TIEBA_MEDIA_HOSTS, REVIEWED_TOUTIAO_MEDIA_HOSTS, REVIEWED_WEIBO_MEDIA_HOSTS,
    REVIEWED_WEIXIN_ARTICLE_MEDIA_HOSTS, REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS,
    REVIEWED_ZUIYOU_MEDIA_HOSTS,
};

const REQUIRED_MODULES: &[&str] = &[
    "mod.rs",
    "resolver.rs",
    "share.rs",
    "parse.rs",
    "hosts.rs",
    "tests.rs",
];

#[test]
fn every_platform_adapter_has_the_standard_modules() {
    let platforms = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("platforms");

    for id in PlatformId::ALL {
        let directory = platforms.join(id.as_str());
        for module in REQUIRED_MODULES {
            let path = directory.join(module);
            assert!(
                path.is_file(),
                "{} adapter is missing {}",
                id.as_str(),
                path.display()
            );
        }
    }
}

#[test]
fn media_does_not_depend_on_platforms() {
    assert_no_source_contains("src/media", "crate::platforms");
}

#[test]
fn platform_ids_are_registered_in_alphabetical_order() {
    let ids = PlatformId::ALL.map(|id| id.as_str());
    let mut sorted = ids;
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "PlatformId::ALL must stay alphabetical");

    let registered = PLATFORM_SPECS
        .iter()
        .map(|spec| spec.id().as_str())
        .collect::<Vec<_>>();
    assert_eq!(registered, ids.to_vec());
}

#[test]
fn reviewed_media_hosts_are_sorted() {
    for (id, hosts) in [
        (PlatformId::Bilibili, REVIEWED_BILIBILI_MEDIA_HOSTS),
        (PlatformId::Coolapk, REVIEWED_COOLAPK_MEDIA_HOSTS),
        (PlatformId::Douyin, REVIEWED_DOUYIN_MEDIA_HOSTS),
        (PlatformId::Jandan, REVIEWED_JANDAN_MEDIA_HOSTS),
        (PlatformId::Pipix, REVIEWED_PIPIX_MEDIA_HOSTS),
        (PlatformId::Tieba, REVIEWED_TIEBA_MEDIA_HOSTS),
        (PlatformId::Toutiao, REVIEWED_TOUTIAO_MEDIA_HOSTS),
        (PlatformId::Weibo, REVIEWED_WEIBO_MEDIA_HOSTS),
        (
            PlatformId::WeixinArticle,
            REVIEWED_WEIXIN_ARTICLE_MEDIA_HOSTS,
        ),
        (
            PlatformId::WeixinChannels,
            REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS,
        ),
        (PlatformId::Zuiyou, REVIEWED_ZUIYOU_MEDIA_HOSTS),
    ] {
        let mut sorted = hosts.to_vec();
        sorted.sort_unstable();
        assert_eq!(hosts, sorted.as_slice(), "{} hosts must stay sorted", id);
    }
}

#[test]
fn model_does_not_depend_on_higher_layers() {
    assert_no_source_contains("src/model.rs", "crate::media");
    assert_no_source_contains("src/model.rs", "crate::platforms");
}

fn assert_no_source_contains(target: &str, needle: &str) {
    for path in rust_sources(target) {
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(
            !source.contains(needle),
            "{} must not reference {needle}",
            path.display()
        );
    }
}

fn rust_sources(target: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(target);
    let mut files = Vec::new();
    collect_rust_files(&root, &mut files);
    files
}

fn collect_rust_files(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_file() {
        if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path.to_path_buf());
        }
        return;
    }
    for entry in std::fs::read_dir(path).unwrap() {
        collect_rust_files(&entry.unwrap().path(), files);
    }
}
