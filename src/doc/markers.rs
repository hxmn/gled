//! `<!-- gled:<kind> k=v ... -->` section markers (ADR-0007).

use std::collections::BTreeMap;

pub const PREFIX: &str = "<!-- gled:";

/// A parsed marker line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub kind: String,
    pub attributes: BTreeMap<String, String>,
}

impl Marker {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }
}

/// Parse a line as a marker. Only lines starting in column 0 count.
pub fn parse(line: &str) -> Option<Marker> {
    let rest = line.strip_prefix(PREFIX)?.trim_end();
    let inner = rest.strip_suffix("-->")?.trim();
    let mut parts = inner.split_whitespace();
    let kind = parts.next()?.to_string();
    if !kind.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
        return None;
    }
    let mut attrs = BTreeMap::new();
    for p in parts {
        let (k, v) = p.split_once('=')?;
        attrs.insert(k.to_string(), v.to_string());
    }
    Some(Marker {
        kind,
        attributes: attrs,
    })
}

/// Render a marker line.
pub fn render(kind: &str, attributes: &[(&str, String)]) -> String {
    let mut s = format!("{PREFIX}{kind}");
    for (k, v) in attributes {
        s.push_str(&format!(" {k}={v}"));
    }
    s.push_str(" -->");
    s
}

fn is_escapable(line: &str) -> bool {
    line.trim_start_matches(' ').starts_with(PREFIX)
}

/// Escape body text so no line can be mistaken for a marker: lines that are (indented) marker
/// look-alikes get one extra leading space.
pub fn escape(text: &str) -> String {
    text.split('\n')
        .map(|l| {
            if is_escapable(l) {
                format!(" {l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Undo [`escape`].
pub fn unescape(text: &str) -> String {
    text.split('\n')
        .map(|l| {
            if l.starts_with(' ') && is_escapable(l) {
                l[1..].to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Normalize line endings and trim blank lines at both ends (spaces inside lines are kept).
pub fn normalize(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = t.split('\n').collect();
    let start = lines.iter().position(|l| !l.trim().is_empty());
    let end = lines.iter().rposition(|l| !l.trim().is_empty());
    match (start, end) {
        (Some(s), Some(e)) => lines[s..=e].join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markers() {
        let m = parse("<!-- gled:note id=5511 author=bob -->").unwrap();
        assert_eq!(m.kind, "note");
        assert_eq!(m.attribute("id"), Some("5511"));
        assert_eq!(m.attribute("author"), Some("bob"));
        assert!(parse(" <!-- gled:note id=1 -->").is_none());
        assert!(parse("<!-- gled:Note -->").is_none());
        assert!(parse("<!-- other -->").is_none());
        assert_eq!(parse("<!-- gled:new -->").unwrap().kind, "new");
        assert_eq!(
            render("note", &[("id", "1".into())]),
            "<!-- gled:note id=1 -->"
        );
    }

    #[test]
    fn escaping_survives_a_round_trip() {
        let body = "text\n<!-- gled:note id=1 -->\n  <!-- gled:x -->\nend";
        let e = escape(body);
        assert!(e.lines().all(|l| parse(l).is_none()));
        assert_eq!(unescape(&e), body);
    }

    #[test]
    fn line_endings_and_outer_blank_lines_are_normalized() {
        assert_eq!(normalize("\n\n  a\r\nb  \n\n"), "  a\nb  ");
        assert_eq!(normalize("\n \n"), "");
    }
}
