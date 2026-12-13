//! Structural checks for the platform adapter contract.
//!
//! The adapter layout is enforced here so contributor docs do not have to
//! restate it (and drift).

use std::path::{Path, PathBuf};

use parse_kit::PlatformId;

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
