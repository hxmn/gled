//! Rendering YAML front matter by hand (stable order, flow lists, hint comments) and parsing it
//! with serde-saphyr (ADR-0007, PLAN-0007).

use serde_json::Value;

const KEYWORDS: &[&str] = &[
    "true", "false", "yes", "no", "on", "off", "y", "n", "null", "~", "nan", ".nan", "inf", ".inf",
    "-.inf", "+.inf",
];

fn looks_numeric(text: &str) -> bool {
    let t = text.trim_start_matches(['+', '-']).to_lowercase();
    !t.is_empty()
        && (t.parse::<f64>().is_ok()
            || ["0x", "0o", "0b"]
                .iter()
                .any(|prefix| t.starts_with(prefix))
            || t.chars()
                .all(|c| c.is_ascii_digit() || c == '_' || c == '.' || c == ':'))
}

/// Whether `text` can be written as a plain scalar. `flow` = inside `[...]`.
pub fn is_plain_safe(text: &str, flow: bool) -> bool {
    if text.is_empty() || text != text.trim() || text.contains('\n') || text.contains('\t') {
        return false;
    }
    if KEYWORDS.contains(&text.to_lowercase().as_str()) || looks_numeric(text) {
        return false;
    }
    let first = text.chars().next().unwrap_or(' ');
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        return false;
    }
    if text.contains(": ") || text.ends_with(':') || text.contains(" #") {
        return false;
    }
    if flow && text.chars().any(|c| ",[]{}".contains(c)) {
        return false;
    }
    text.chars().all(|c| !c.is_control())
}

/// A string as a YAML scalar: plain when safe, otherwise double-quoted (JSON escapes are valid
/// YAML double-quoted escapes).
pub fn scalar(text: &str, flow: bool) -> String {
    if is_plain_safe(text, flow) {
        text.to_string()
    } else {
        serde_json::to_string(text).expect("strings always serialize")
    }
}

pub fn optional_scalar(text: Option<&str>) -> String {
    text.map_or_else(|| "null".to_string(), |s| scalar(s, false))
}

/// `[a, "b c"]`.
pub fn flow_list<S: AsRef<str>>(items: &[S]) -> String {
    let parts: Vec<String> = items.iter().map(|s| scalar(s.as_ref(), true)).collect();
    format!("[{}]", parts.join(", "))
}

/// Render a JSON value as YAML in flow style (single line).
pub fn flow_value(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => scalar(s, true),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(flow_value).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", scalar(k, true), flow_value(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Render an object as an indented block mapping (nested objects inline in flow style).
pub fn block_map(value: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let mut out = String::new();
    if let Value::Object(o) = value {
        for (k, val) in o {
            let rendered = match val {
                Value::String(s) => scalar(s, false),
                other => flow_value(other),
            };
            out.push_str(&format!("{pad}{}: {rendered}\n", scalar(k, false)));
        }
    }
    out
}

/// A serde-saphyr error as `(line, column, message)` (1-based), if it carries a location.
pub fn error_location(message: &str) -> (Option<usize>, Option<usize>, String) {
    let first = message.lines().next().unwrap_or(message).trim();
    let first = first.strip_prefix("error: ").unwrap_or(first);
    if let Some(rest) = first.strip_prefix("line ")
        && let Some((line, rest)) = rest.split_once(" column ")
        && let Some((col, msg)) = rest.split_once(": ")
    {
        return (line.parse().ok(), col.parse().ok(), msg.to_string());
    }
    (None, None, first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_scalars_are_quoted() {
        assert_eq!(scalar("Add login page", false), "Add login page");
        assert_eq!(scalar("Fix: crash", false), "\"Fix: crash\"");
        assert_eq!(scalar("yes", false), "\"yes\"");
        assert_eq!(scalar("1.0", false), "\"1.0\"");
        assert_eq!(scalar("v1.0", false), "v1.0");
        assert_eq!(scalar("#tag", false), "\"#tag\"");
        assert_eq!(scalar("a, b", true), "\"a, b\"");
        assert_eq!(scalar("a, b", false), "a, b");
        assert_eq!(scalar("priority::high", true), "priority::high");
        assert_eq!(scalar("", false), "\"\"");
        for number in [
            "0x1f", "0Xa", "0o17", "0O17", "0b11", "0B11", "1_000", "1e5",
        ] {
            assert_eq!(scalar(number, true), format!("\"{number}\""));
        }
        assert_eq!(scalar(" padded", false), "\" padded\"");
        assert_eq!(
            flow_list(&["frontend", "priority::high", "a b"]),
            "[frontend, priority::high, a b]"
        );
    }

    #[test]
    fn yaml_errors_are_split_into_line_column_and_message() {
        let (l, c, m) =
            error_location("error: line 3 column 1: unknown field `lables`\n --> <input>:3:1");
        assert_eq!(
            (l, c, m.as_str()),
            (Some(3), Some(1), "unknown field `lables`")
        );
        assert_eq!(error_location("weird").2, "weird");
    }
}
