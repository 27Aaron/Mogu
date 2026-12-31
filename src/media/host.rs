//! Host validation shared by resolvers and media downloads.

/// Matches exact hosts or dot-prefixed subdomain rules with label boundaries.
pub(crate) fn host_matches_rules<I, S>(host: &str, rules: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    rules.into_iter().any(|rule| {
        let rule = rule.as_ref();
        if rule.starts_with('.') {
            host.len() > rule.len()
                && host
                    .get(host.len() - rule.len()..)
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(rule))
        } else {
            host.eq_ignore_ascii_case(rule)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_rules_require_a_domain_boundary_and_a_subdomain() {
        let rules = [".bilivideo.com", "media.example"];

        assert!(host_matches_rules("v1.bilivideo.com", rules));
        assert!(host_matches_rules("MEDIA.EXAMPLE", rules));
        assert!(!host_matches_rules("bilivideo.com", rules));
        assert!(!host_matches_rules("evilbilivideo.com", rules));
    }
}
