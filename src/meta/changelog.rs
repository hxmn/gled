//! The changelog embedded in the binary (ADR-0010).
//!
//! `CHANGELOG.md` follows Keep a Changelog: one `## [X.Y.Z] - YYYY-MM-DD` section per version,
//! newest first, plus an optional `## [Unreleased]` section that must be empty at commit time.

/// The full `CHANGELOG.md`, embedded at compile time.
pub const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// One `## [...]` section of the changelog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section<'a> {
    /// The text inside the brackets: a version or `Unreleased`.
    pub version: &'a str,
    /// The whole section, heading included, without trailing blank lines.
    pub text: &'a str,
}

/// Split a changelog into its `## [...]` sections, in file order.
pub fn sections(changelog: &str) -> Vec<Section<'_>> {
    let mut starts: Vec<(usize, &str)> = Vec::new();
    let mut offset = 0;
    for line in changelog.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("## [")
            && let Some(end) = rest.find(']')
        {
            starts.push((offset, &rest[..end]));
        }
        offset += line.len();
    }
    let mut out = Vec::with_capacity(starts.len());
    for (i, &(start, version)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(changelog.len(), |&(s, _)| s);
        let text = strip_link_refs(&changelog[start..end]);
        out.push(Section { version, text });
    }
    out
}

/// The section for `version`, if the changelog has one.
pub fn section_for<'a>(changelog: &'a str, version: &str) -> Option<Section<'a>> {
    sections(changelog)
        .into_iter()
        .find(|s| s.version == version)
}

/// Whether the `[Unreleased]` section (if any) has content besides its heading and empty
/// subsection headings.
pub fn unreleased_has_content(changelog: &str) -> bool {
    section_for(changelog, "Unreleased").is_some_and(|s| {
        s.text
            .lines()
            .skip(1)
            .any(|l| !l.trim().is_empty() && !l.starts_with("### "))
    })
}

/// Trim trailing link reference definitions (`[0.1.0]: https://...`) and blank lines, so terminal
/// output stays clean. Returns a subslice of the input.
pub fn strip_link_refs(text: &str) -> &str {
    let mut end = text.len();
    loop {
        let head = text[..end].trim_end();
        let line_start = head.rfind('\n').map_or(0, |i| i + 1);
        let last = &head[line_start..];
        let is_link_ref = last.starts_with('[') && last.contains("]: ");
        end = head.len();
        if is_link_ref {
            end = line_start;
        } else {
            return &text[..end];
        }
    }
}

/// The whole changelog for `--full-changelog`, without link reference definitions.
pub fn full(changelog: &str) -> String {
    changelog
        .lines()
        .filter(|l| !(l.starts_with('[') && l.contains("]: ")))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Changelog\n\nIntro.\n\n## [Unreleased]\n\n## [0.2.0] - 2026-11-01\n\n### Added\n\n- Thing.\n\n## [0.1.0] - 2026-10-21\n\n### Added\n\n- First.\n\n[0.2.0]: https://example.com/0.2.0\n[0.1.0]: https://example.com/0.1.0\n";

    #[test]
    fn splits_sections() {
        let s = sections(SAMPLE);
        let versions: Vec<_> = s.iter().map(|s| s.version).collect();
        assert_eq!(versions, ["Unreleased", "0.2.0", "0.1.0"]);
        assert_eq!(
            s[1].text,
            "## [0.2.0] - 2026-11-01\n\n### Added\n\n- Thing."
        );
        assert_eq!(
            s[2].text,
            "## [0.1.0] - 2026-10-21\n\n### Added\n\n- First."
        );
    }

    #[test]
    fn unreleased_detection() {
        assert!(!unreleased_has_content(SAMPLE));
        let dirty = SAMPLE.replace("## [Unreleased]\n", "## [Unreleased]\n\n### Fixed\n\n- x\n");
        assert!(unreleased_has_content(&dirty));
        assert!(!unreleased_has_content("## [0.1.0]\n- x\n"));
    }

    #[test]
    fn full_strips_link_refs() {
        let f = full(SAMPLE);
        assert!(!f.contains("https://example.com"));
        assert!(f.ends_with("- First."));
    }

    /// ADR-0010 guard: every version bump must come with a changelog section.
    #[test]
    fn changelog_has_current_version() {
        let version = env!("CARGO_PKG_VERSION");
        assert!(
            section_for(CHANGELOG, version).is_some(),
            "CHANGELOG.md has no `## [{version}] - YYYY-MM-DD` section; add one (ADR-0010)"
        );
        assert!(
            !unreleased_has_content(CHANGELOG),
            "CHANGELOG.md has content under [Unreleased]; move it into a version section (ADR-0010)"
        );
    }

    /// The newest released section must be the current version (no stale bump).
    #[test]
    fn current_version_is_newest() {
        let newest = sections(CHANGELOG)
            .into_iter()
            .find(|s| s.version != "Unreleased")
            .map(|s| s.version);
        assert_eq!(newest, Some(env!("CARGO_PKG_VERSION")));
    }
}
