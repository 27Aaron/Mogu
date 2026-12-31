//! Structural checks for the core modules.

use std::path::{Path, PathBuf};

#[test]
fn live_integration_tests_are_ignored() {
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
fn media_does_not_touch_cli_state_storage() {
    for forbidden in [".env.local", "mogu.db", "rusqlite"] {
        assert_no_source_contains("src/media", forbidden);
    }
}

#[test]
fn model_does_not_depend_on_higher_layers() {
    assert_no_source_contains("src/model.rs", "crate::media");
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
                "locale catalog {} key set diverges from the baseline locale",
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

    let unused: Vec<&String> = catalog_keys
        .iter()
        .filter(|key| !prod_sources.contains(&format!("\"{key}\"")))
        .collect();
    assert!(
        unused.is_empty(),
        "locale catalogs contain unused keys not referenced in src/: {unused:?}"
    );

    for call_prefix in ["i18n::t(\"", "i18n::tf(\"", "mogu::t(\"", "mogu::tf(\""] {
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
