//! `gled --agents`: write a usage guide for coding agents into `AGENTS.md`.
//!
//! The generated content lives between [`START`] and [`END`] markers. Re-running updates only that
//! section; anything outside it belongs to the user and is never touched.

use std::fs;
use std::io;
use std::path::Path;

const TEMPLATE: &str = include_str!("../../templates/AGENTS.md.tmpl");

pub const START: &str = "<!-- gled:agents:start -->";
pub const END: &str = "<!-- gled:agents:end -->";

/// What [`write()`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Created,
    Updated,
    Appended,
    Unchanged,
}

/// The managed section, markers included, for the running gled version.
pub fn managed_section() -> String {
    let body = TEMPLATE.replace("{{version}}", env!("CARGO_PKG_VERSION"));
    format!("{START}\n{}\n{END}\n", body.trim_end())
}

/// Merge the managed section into existing file content.
pub fn merge(existing: &str, section: &str) -> (String, Outcome) {
    match (existing.find(START), existing.find(END)) {
        (Some(s), Some(e)) if e > s => {
            let mut end = e + END.len();
            if existing[end..].starts_with('\n') {
                end += 1;
            }
            let mut out = String::with_capacity(existing.len() + section.len());
            out.push_str(&existing[..s]);
            out.push_str(section);
            out.push_str(&existing[end..]);
            let outcome = if out == existing {
                Outcome::Unchanged
            } else {
                Outcome::Updated
            };
            (out, outcome)
        }
        _ => {
            let mut out = existing.to_string();
            if !out.is_empty() {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push('\n');
            }
            out.push_str(section);
            (out, Outcome::Appended)
        }
    }
}

/// Create or update `AGENTS.md` in `dir`.
pub fn write(dir: &Path) -> io::Result<Outcome> {
    let path = dir.join("AGENTS.md");
    let section = managed_section();
    match fs::read_to_string(&path) {
        Ok(existing) => {
            let (content, outcome) = merge(&existing, &section);
            if outcome != Outcome::Unchanged {
                fs::write(&path, content)?;
            }
            Ok(outcome)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::write(&path, section)?;
            Ok(Outcome::Created)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECTION: &str = "<!-- gled:agents:start -->\nnew\n<!-- gled:agents:end -->\n";

    #[test]
    fn appends_when_no_markers() {
        let (out, o) = merge("# Mine\n", SECTION);
        assert_eq!(o, Outcome::Appended);
        assert_eq!(out, format!("# Mine\n\n{SECTION}"));
    }

    #[test]
    fn replaces_between_markers_and_keeps_user_text() {
        let existing = "top\n<!-- gled:agents:start -->\nold\n<!-- gled:agents:end -->\nbottom\n";
        let (out, o) = merge(existing, SECTION);
        assert_eq!(o, Outcome::Updated);
        assert_eq!(out, format!("top\n{SECTION}bottom\n"));
        let (again, o2) = merge(&out, SECTION);
        assert_eq!(o2, Outcome::Unchanged);
        assert_eq!(again, out);
    }

    #[test]
    fn managed_section_has_version_and_markers() {
        let s = managed_section();
        assert!(s.starts_with(START));
        assert!(s.trim_end().ends_with(END));
        assert!(s.contains(env!("CARGO_PKG_VERSION")));
        assert!(!s.contains("{{"));
    }
}
