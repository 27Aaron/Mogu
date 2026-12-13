//! Structural checks for the platform adapter contract.
//!
//! The adapter layout is enforced here so contributor docs do not have to
//! restate it (and drift).

use std::path::Path;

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
