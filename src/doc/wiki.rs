//! Wiki pages as plain files: `wiki/<slug>.<ext>` (ADR-0007).

use std::path::{Component, Path, PathBuf};

/// File extension for a wiki page format.
pub fn extension(format: &str) -> &'static str {
    match format {
        "rdoc" => "rdoc",
        "asciidoc" => "adoc",
        "org" => "org",
        _ => "md",
    }
}

/// Format for a file extension (new pages).
pub fn format_for(extension: &str) -> Option<&'static str> {
    match extension {
        "md" | "markdown" => Some("markdown"),
        "rdoc" => Some("rdoc"),
        "adoc" | "asciidoc" => Some("asciidoc"),
        "org" => Some("org"),
        _ => None,
    }
}

/// Relative path of a page, or `None` if the slug is unsafe as a path.
pub fn path_for(slug: &str, format: &str) -> Option<PathBuf> {
    if slug.is_empty()
        || slug
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return None;
    }
    let p = PathBuf::from("wiki").join(format!("{slug}.{}", extension(format)));
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(p)
}

/// Slug and format of a file below `wiki/` (inverse of [`path_for`]).
pub fn slug_for(relative: &Path) -> Option<(String, &'static str)> {
    let inner = relative.strip_prefix("wiki").ok()?;
    let ext = inner.extension()?.to_str()?;
    let format = format_for(ext)?;
    let stem = inner.with_extension("");
    let slug = stem
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?
        .join("/");
    Some((slug, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_map_to_safe_paths() {
        assert_eq!(
            path_for("docs/setup", "markdown").unwrap(),
            PathBuf::from("wiki/docs/setup.md")
        );
        assert_eq!(
            path_for("guide", "asciidoc").unwrap(),
            PathBuf::from("wiki/guide.adoc")
        );
        assert!(path_for("../etc", "markdown").is_none());
        assert!(path_for("a//b", "markdown").is_none());
        assert_eq!(
            slug_for(Path::new("wiki/docs/setup.md")).unwrap(),
            ("docs/setup".to_string(), "markdown")
        );
        assert!(slug_for(Path::new("wiki/x.txt")).is_none());
    }
}
