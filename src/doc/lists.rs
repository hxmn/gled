//! `labels.yaml` and `milestones.yaml`: editable lists keyed by read-only `id` (ADR-0007).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ParseError, yaml};
use crate::store::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelEntry {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MilestoneEntry {
    #[serde(default)]
    pub id: Option<i64>,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    /// `active` or `closed`.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
}

const LABELS_HEADER: &str = "# Labels of this workspace. Edit entries, add new ones (without `id`) or remove\n\
# entries, then run `gled push`. `id` is read-only. Inherited group labels are listed in\n\
# the group workspace's labels.yaml.\n";

const MILESTONES_HEADER: &str = "# Milestones of this workspace. Edit entries, add new ones (without `id`) or remove\n\
# entries, then run `gled push`. `id` is read-only; state is active or closed.\n";

fn optional(text: &Option<String>) -> String {
    yaml::optional_scalar(text.as_deref())
}

pub fn render_labels(entries: &[LabelEntry]) -> String {
    let mut out = String::from(LABELS_HEADER);
    if entries.is_empty() {
        out.push_str("[]\n");
    }
    for e in entries {
        if let Some(id) = e.id {
            out.push_str(&format!(
                "- id: {id}\n  name: {}\n",
                yaml::scalar(&e.name, false)
            ));
        } else {
            out.push_str(&format!("- name: {}\n", yaml::scalar(&e.name, false)));
        }
        out.push_str(&format!("  color: {}\n", optional(&e.color)));
        out.push_str(&format!("  description: {}\n", optional(&e.description)));
        out.push_str(&format!(
            "  priority: {}\n",
            e.priority.map_or("null".into(), |p| p.to_string())
        ));
    }
    out
}

pub fn render_milestones(entries: &[MilestoneEntry]) -> String {
    let mut out = String::from(MILESTONES_HEADER);
    if entries.is_empty() {
        out.push_str("[]\n");
    }
    for e in entries {
        if let Some(id) = e.id {
            out.push_str(&format!(
                "- id: {id}\n  title: {}\n",
                yaml::scalar(&e.title, false)
            ));
        } else {
            out.push_str(&format!("- title: {}\n", yaml::scalar(&e.title, false)));
        }
        out.push_str(&format!("  description: {}\n", optional(&e.description)));
        out.push_str(&format!("  state: {}\n", optional(&e.state)));
        out.push_str(&format!("  start_date: {}\n", optional(&e.start_date)));
        out.push_str(&format!("  due_date: {}\n", optional(&e.due_date)));
    }
    out
}

fn parse_list<T: for<'de> Deserialize<'de>>(text: &str) -> Result<Vec<T>, ParseError> {
    let text = text.replace("\r\n", "\n");
    let has_content = text
        .lines()
        .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    if !has_content {
        return Ok(Vec::new());
    }
    serde_saphyr::from_str::<Vec<T>>(&text).map_err(|e| {
        let (line, _, message) = yaml::error_location(&e.to_string());
        ParseError { line, message }
    })
}

pub fn parse_labels(text: &str) -> Result<Vec<LabelEntry>, ParseError> {
    parse_list(text)
}

pub fn parse_milestones(text: &str) -> Result<Vec<MilestoneEntry>, ParseError> {
    parse_list(text)
}

fn text_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

/// A label entry from a GitLab label object.
pub fn label_from_json(value: &Value) -> LabelEntry {
    LabelEntry {
        id: value.get("id").and_then(Value::as_i64),
        name: text_at(value, "name").unwrap_or_default(),
        color: text_at(value, "color"),
        description: text_at(value, "description").filter(|d| !d.is_empty()),
        priority: value.get("priority").and_then(Value::as_i64),
    }
}

/// A milestone entry from a GitLab milestone object.
pub fn milestone_from_json(value: &Value) -> MilestoneEntry {
    MilestoneEntry {
        id: value.get("id").and_then(Value::as_i64),
        title: text_at(value, "title").unwrap_or_default(),
        description: text_at(value, "description").filter(|d| !d.is_empty()),
        state: text_at(value, "state"),
        start_date: text_at(value, "start_date"),
        due_date: text_at(value, "due_date"),
    }
}

fn raws(store: &Store, sql: &str) -> Result<Vec<Value>> {
    let mut stmt = store.connection().prepare(sql)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for raw in rows {
        out.push(serde_json::from_str(&raw?).unwrap_or(Value::Null));
    }
    Ok(out)
}

/// Labels from the DB: project labels only in project workspaces, all rows in group roots.
pub fn labels_from_db(store: &Store, project_only: bool) -> Result<Vec<LabelEntry>> {
    let sql = if project_only {
        "SELECT raw FROM labels WHERE is_project_label = 1 ORDER BY name"
    } else {
        "SELECT raw FROM labels ORDER BY name"
    };
    Ok(raws(store, sql)?.iter().map(label_from_json).collect())
}

/// Milestones from the DB: project milestones only in project workspaces, all in group roots.
pub fn milestones_from_db(store: &Store, project_only: bool) -> Result<Vec<MilestoneEntry>> {
    let sql = if project_only {
        "SELECT raw FROM milestones WHERE project_id IS NOT NULL ORDER BY title"
    } else {
        "SELECT raw FROM milestones ORDER BY title"
    };
    Ok(raws(store, sql)?.iter().map(milestone_from_json).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_round_trip() {
        let entries = vec![
            LabelEntry {
                id: Some(1),
                name: "priority::high".into(),
                color: Some("#D9534F".into()),
                description: Some("Urgent: drop everything".into()),
                priority: Some(1),
            },
            LabelEntry {
                id: None,
                name: "new label".into(),
                color: None,
                description: None,
                priority: None,
            },
        ];
        let text = render_labels(&entries);
        assert!(text.contains("color: \"#D9534F\""), "{text}");
        assert_eq!(parse_labels(&text).unwrap(), entries);
        assert_eq!(parse_labels(&render_labels(&[])).unwrap(), vec![]);
        let err = parse_labels("- name: x\n  colour: red\n").unwrap_err();
        assert_eq!(err.line, Some(2));
    }

    #[test]
    fn milestones_survive_a_round_trip() {
        let entries = vec![MilestoneEntry {
            id: Some(4),
            title: "v1.0".into(),
            description: Some("First release".into()),
            state: Some("active".into()),
            start_date: None,
            due_date: Some("2027-01-31".into()),
        }];
        assert_eq!(
            parse_milestones(&render_milestones(&entries)).unwrap(),
            entries
        );
    }
}
