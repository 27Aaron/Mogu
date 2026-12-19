//! Structural checks for the platform adapter contract.
//!
//! The adapter layout is enforced here so contributor docs do not have to
//! restate it (and drift).

use std::path::{Path, PathBuf};

use mogu::{PLATFORM_SPECS, PlatformId};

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
    for spec in PLATFORM_SPECS {
        let hosts = spec.reviewed_media_hosts();
        let mut sorted = hosts.to_vec();
        sorted.sort_unstable();
        assert_eq!(
            hosts,
            sorted.as_slice(),
            "{} hosts must stay sorted",
            spec.id()
        );
    }
}

#[test]
fn reviewed_media_hosts_are_unique_and_accepted_by_the_downloader() {
    use std::collections::HashSet;

    use mogu::media::MediaDownloader;

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("architecture-test-workspace");
    for spec in PLATFORM_SPECS {
        let hosts = spec.reviewed_media_hosts();
        let unique: HashSet<&str> = hosts.iter().copied().collect();
        assert_eq!(
            unique.len(),
            hosts.len(),
            "{} has duplicate hosts",
            spec.id()
        );
        assert!(
            hosts.iter().all(|host| *host == host.to_ascii_lowercase()),
            "{} hosts must be lowercase",
            spec.id()
        );
        // A list the downloader refuses would disable the whole platform.
        MediaDownloader::with_allowed_hosts(&workspace, hosts.iter().copied()).unwrap_or_else(
            |error| panic!("{} hosts rejected by the downloader: {error}", spec.id()),
        );
    }
}

#[test]
fn readme_platform_tables_match_registered_platforms_in_order() {
    let expected: Vec<&str> = PlatformId::ALL.iter().map(|id| id.as_str()).collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    for readme in ["README.md", "README.zh-TW.md"] {
        let content = std::fs::read_to_string(root.join(readme)).unwrap();
        let ids = extract_readme_platform_ids(&content);
        assert_eq!(
            ids, expected,
            "{readme} platform table must list every PlatformId::ALL in alphabetical order"
        );
    }
}

#[test]
fn live_integration_tests_are_ignored() {
    // Every integration test file is scanned, not only the per-platform ones,
    // so a live test added to a shared module cannot reach the network in CI.
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");

    for entry in std::fs::read_dir(&tests_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
    {
        let source = std::fs::read_to_string(&entry).unwrap();
        let lines: Vec<&str> = source.lines().collect();
        for (idx, line) in lines.iter().enumerate() {
            if line.trim().starts_with("#[tokio::test") {
                // Scan all contiguous attribute lines around `#[tokio::test]` so
                // intervening attributes like `#[allow(...)]` do not hide `#[ignore]`.
                let mut ignored = false;
                let mut back = idx;
                while back > 0 {
                    back -= 1;
                    let t = lines[back].trim();
                    if t.starts_with("#[ignore") {
                        ignored = true;
                        break;
                    }
                    if !t.starts_with("#[") && !t.is_empty() && !t.starts_with("//") {
                        break;
                    }
                }
                let mut fwd = idx + 1;
                while !ignored && fwd < lines.len() {
                    let t = lines[fwd].trim();
                    if t.starts_with("#[ignore") {
                        ignored = true;
                        break;
                    }
                    if !t.starts_with("#[") && !t.is_empty() && !t.starts_with("//") {
                        break;
                    }
                    fwd += 1;
                }
                assert!(
                    ignored,
                    "{}:{} async live test must be marked #[ignore]",
                    entry.display(),
                    idx + 1
                );
            }
        }
    }
}

#[test]
fn platforms_and_media_do_not_touch_cli_state_storage() {
    for forbidden in [".env.local", "mogu.db", "rusqlite"] {
        assert_no_source_contains("src/platforms", forbidden);
        assert_no_source_contains("src/media", forbidden);
    }
}

#[test]
fn every_platform_resolver_preserves_configured_proxy() {
    let proxy = url::Url::parse("http://127.0.0.1:7890").unwrap();
    let dummy_cookie = mogu::CookieCredential::new("hy_user=test; hy_token=test").unwrap();

    for id in PlatformId::ALL {
        let mut options = mogu::ResolverOptions::default().with_proxy(Some(proxy.clone()));
        if id == PlatformId::WeixinChannels {
            options = options.with_cookie(Some(dummy_cookie.clone()));
        }
        let platform = mogu::Platform::from_id(id, options)
            .unwrap_or_else(|e| panic!("failed to construct {} resolver: {e}", id.as_str()));
        assert_eq!(
            platform.proxy(),
            Some(&proxy),
            "{} resolver dropped its configured proxy; size probing would bypass it",
            id.as_str()
        );
    }
}

#[test]
fn every_platform_resolve_url_rejects_smuggled_hosts() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("current-thread runtime");
    let dummy_cookie = mogu::CookieCredential::new("hy_user=test; hy_token=test").unwrap();
    let samples: &[(PlatformId, &str)] = &[
        (PlatformId::Bangumi, "https://bgm.tv/blog/12345"),
        (
            PlatformId::Bilibili,
            "https://www.bilibili.com/video/BV1GJ411x7h7",
        ),
        (PlatformId::Coolapk, "https://www.coolapk.com/feed/70163953"),
        (
            PlatformId::Douban,
            "https://www.douban.com/group/topic/123456/",
        ),
        (
            PlatformId::Douyin,
            "https://www.douyin.com/video/7661946724177829115",
        ),
        (
            PlatformId::Facebook,
            "https://www.facebook.com/watch/?v=1234567890",
        ),
        (
            PlatformId::Instagram,
            "https://www.instagram.com/p/C1234567890/",
        ),
        (PlatformId::Jandan, "https://jandan.net/p/124561"),
        (
            PlatformId::Kuaishou,
            "https://www.kuaishou.com/short-video/3xabcdef123456",
        ),
        (
            PlatformId::Medium,
            "https://medium.com/@author/post-abcdef123456",
        ),
        (
            PlatformId::Pipix,
            "https://h5.pipix.com/ppx/item/7023007472809941285",
        ),
        (
            PlatformId::Snapchat,
            "https://www.snapchat.com/spotlight/W7_EDlXWTBiXAEEniNoMPwAAYabcdef",
        ),
        (
            PlatformId::Threads,
            "https://www.threads.com/@user/post/C1234567890",
        ),
        (PlatformId::Tieba, "https://tieba.baidu.com/p/9939510114"),
        (
            PlatformId::Tiktok,
            "https://www.tiktok.com/@user/video/7123456789012345678",
        ),
        (
            PlatformId::Toutiao,
            "https://www.toutiao.com/article/7714217577257386559/",
        ),
        (
            PlatformId::Twitter,
            "https://x.com/user/status/1234567890123456789",
        ),
        (
            PlatformId::Weibo,
            "https://weibo.com/detail/4588187286771006",
        ),
        (
            PlatformId::WeixinArticle,
            "https://mp.weixin.qq.com/s/AbCdEf123456",
        ),
        (
            PlatformId::WeixinChannels,
            "https://weixin.qq.com/sph/AzJ7CGPYWD",
        ),
        (
            PlatformId::Xhs,
            "https://www.xiaohongshu.com/explore/65abcdef0000000001020304",
        ),
        (
            PlatformId::Xiaoheihe,
            "https://www.xiaoheihe.cn/app/bbs/link/123456789",
        ),
        (
            PlatformId::Youtube,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        ),
        (
            PlatformId::Zhihu,
            "https://www.zhihu.com/question/123456/answer/789012",
        ),
        (
            PlatformId::Zuiyou,
            "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942",
        ),
    ];
    assert_eq!(samples.len(), PlatformId::ALL.len());

    rt.block_on(async {
        for &(id, valid_url) in samples {
            let mut options = mogu::ResolverOptions::default();
            if id == PlatformId::WeixinChannels {
                options = options.with_cookie(Some(dummy_cookie.clone()));
            }
            let platform = mogu::Platform::from_id(id, options).unwrap();
            let smuggled =
                url::Url::parse(&format!("https://evil.example/?u={valid_url}")).unwrap();
            let err = platform
                .resolve_url(&smuggled)
                .await
                .expect_err(&format!("{} accepted smuggled URL", id.as_str()));
            assert!(
                matches!(err, mogu::Error::UnsupportedUrl),
                "{} returned {err:?} instead of UnsupportedUrl for smuggled URL",
                id.as_str()
            );
        }
    });
}

fn extract_readme_platform_ids(markdown: &str) -> Vec<&str> {
    let mut ids = Vec::new();
    let mut in_table = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("| --- |") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if !trimmed.starts_with('|') {
            break;
        }
        let mut cols = trimmed.split('|').map(str::trim);
        // Leading empty segment before first '|', then Platform name, then ID column.
        if let Some(id_cell) = cols.nth(2)
            && let Some(id) = id_cell.strip_prefix('`').and_then(|s| s.strip_suffix('`'))
        {
            ids.push(id);
        }
    }
    ids
}

#[test]
fn model_does_not_depend_on_higher_layers() {
    assert_no_source_contains("src/model.rs", "crate::media");
    assert_no_source_contains("src/model.rs", "crate::platforms");
}

#[test]
fn platform_htmd_usage_is_guarded_by_dom_bounds() {
    for path in rust_sources("src/platforms") {
        if path.file_name().and_then(|n| n.to_str()) == Some("util.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        if source.contains("htmd::") || source.contains("HtmlToMarkdown") {
            assert!(
                source.contains("ensure_html_bounded") || source.contains("convert_html_bounded"),
                "{} uses htmd without ensure_html_bounded/convert_html_bounded",
                path.display()
            );
        }
    }
}

#[test]
fn platform_resolvers_do_not_derive_debug() {
    for path in rust_sources("src/platforms") {
        if path.file_name().and_then(|n| n.to_str()) != Some("resolver.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = source.lines().collect();
        for (idx, line) in lines.iter().enumerate() {
            if line.trim().starts_with("pub struct ") && line.contains("Resolver") {
                let prev = idx
                    .checked_sub(1)
                    .and_then(|i| lines.get(i))
                    .copied()
                    .unwrap_or("");
                assert!(
                    !(prev.contains("#[derive(") && prev.contains("Debug")),
                    "{}:{} must implement redacting Debug manually instead of #[derive(Debug)]",
                    path.display(),
                    idx + 1
                );
            }
        }
    }
}

#[test]
fn locale_catalogs_are_sorted_complete_and_referenced() {
    use std::collections::BTreeSet;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut baseline_keys: Option<BTreeSet<String>> = None;

    for locale in mogu::Locale::ALL {
        let path = root.join("locales").join(format!("{}.json", locale.code()));
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing locale catalog {}: {e}", path.display()));
        // Parse keys in file order to enforce strict alphabetical sorting.
        let ordered_keys: Vec<String> = raw
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                let rest = trimmed.strip_prefix('"')?;
                let end = rest.find("\":")?;
                Some(rest[..end].to_owned())
            })
            .collect();
        let mut sorted = ordered_keys.clone();
        sorted.sort();
        assert_eq!(
            ordered_keys,
            sorted,
            "locale catalog {} keys must stay alphabetically sorted",
            path.display()
        );
        let key_set: BTreeSet<String> = ordered_keys.into_iter().collect();
        if let Some(expected) = &baseline_keys {
            assert_eq!(
                &key_set,
                expected,
                "locale catalog {} key set diverges from zh-TW",
                path.display()
            );
        } else {
            baseline_keys = Some(key_set);
        }
    }

    let catalog_keys = baseline_keys.expect("baseline locale keys");
    let mut prod_sources = String::new();
    for path in rust_sources("src") {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if file_name == "tests.rs" || file_name.ends_with("_tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let prod = source.split("\nmod tests {").next().unwrap_or(&source);
        prod_sources.push_str(prod);
        prod_sources.push('\n');
    }

    // Every catalog key must be referenced somewhere in production `src/`.
    let unused: Vec<&String> = catalog_keys
        .iter()
        .filter(|key| !prod_sources.contains(&format!("\"{key}\"")))
        .collect();
    assert!(
        unused.is_empty(),
        "locales/zh-TW.json contains unused keys not referenced in src/: {unused:?}"
    );

    // Every `t("...")` / `tf("...")` literal call in production `src/` must exist in the catalog.
    for call_prefix in [
        "i18n::t(\"",
        "i18n::tf(\"",
        "mogu::t(\"",
        "mogu::tf(\"",
        "cookie_guide_key: \"",
    ] {
        let mut rest = prod_sources.as_str();
        while let Some(pos) = rest.find(call_prefix) {
            let after = &rest[pos + call_prefix.len()..];
            if let Some(end) = after.find('"') {
                let key = &after[..end];
                assert!(
                    catalog_keys.contains(key),
                    "unknown i18n key `{key}` referenced via `{call_prefix}`"
                );
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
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
