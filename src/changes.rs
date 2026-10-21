//! Local changes of a file relative to its base (used by status, diff and push).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Value, json};

use crate::doc::Document;
use crate::doc::lists::{LabelEntry, MilestoneEntry};

/// One local change to an MR/issue document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Change {
    Field {
        field: &'static str,
        from: Value,
        to: Value,
    },
    Set {
        field: &'static str,
        added: Vec<String>,
        removed: Vec<String>,
    },
    Description {
        from: String,
        to: String,
    },
    Reply {
        thread: String,
        text: String,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
    EditNote {
        thread: String,
        note: i64,
        author: String,
        /// The token user wrote it (only own notes can be edited on push).
        own: bool,
        from: String,
        to: String,
    },
    NewComment {
        text: String,
    },
    /// The read-only `meta` block was edited (ignored on push).
    MetaEdited,
}

fn set_diff(field: &'static str, base: &[String], local: &[String]) -> Option<Change> {
    let b: BTreeSet<&String> = base.iter().collect();
    let l: BTreeSet<&String> = local.iter().collect();
    let added: Vec<String> = local.iter().filter(|x| !b.contains(x)).cloned().collect();
    let removed: Vec<String> = base.iter().filter(|x| !l.contains(x)).cloned().collect();
    (!added.is_empty() || !removed.is_empty()).then_some(Change::Set {
        field,
        added,
        removed,
    })
}

/// Changes from `base` to `local`. `me` is the token user's username (for own-note detection).
pub fn doc_changes(base: &Document, local: &Document, me: Option<&str>) -> Vec<Change> {
    let mut out = Vec::new();
    macro_rules! field {
        ($f:ident) => {
            if base.$f != local.$f {
                out.push(Change::Field {
                    field: stringify!($f),
                    from: json!(base.$f),
                    to: json!(local.$f),
                });
            }
        };
    }
    field!(title);
    field!(state);
    field!(draft);
    field!(source_branch);
    field!(target_branch);
    field!(milestone);
    field!(squash);
    field!(remove_source_branch);
    field!(discussion_locked);
    field!(confidential);
    field!(due_date);
    field!(weight);
    out.extend(set_diff("labels", &base.labels, &local.labels));
    out.extend(set_diff("assignees", &base.assignees, &local.assignees));
    out.extend(set_diff("reviewers", &base.reviewers, &local.reviewers));
    if base.description != local.description {
        out.push(Change::Description {
            from: base.description.clone(),
            to: local.description.clone(),
        });
    }
    let base_threads: BTreeMap<&str, &crate::doc::Thread> =
        base.threads.iter().map(|t| (t.id.as_str(), t)).collect();
    for t in &local.threads {
        let Some(bt) = base_threads.get(t.id.as_str()) else {
            continue;
        };
        if bt.resolvable && t.resolved != bt.resolved {
            out.push(Change::Resolve {
                thread: t.id.clone(),
                resolved: t.resolved,
            });
        }
        for n in &t.notes {
            if let Some(bn) = bt.notes.iter().find(|x| x.id == n.id)
                && bn.body != n.body
            {
                out.push(Change::EditNote {
                    thread: t.id.clone(),
                    note: n.id,
                    author: bn.author.clone(),
                    own: me == Some(bn.author.as_str()) && !bn.system,
                    from: bn.body.clone(),
                    to: n.body.clone(),
                });
            }
        }
        if !t.reply.trim().is_empty() {
            out.push(Change::Reply {
                thread: t.id.clone(),
                text: t.reply.clone(),
            });
        }
    }
    for c in &local.new_comments {
        out.push(Change::NewComment { text: c.clone() });
    }
    if base.meta.is_some() && local.meta.is_some() && base.meta != local.meta {
        out.push(Change::MetaEdited);
    }
    out
}

fn short(v: &Value) -> String {
    match v {
        Value::Null => "none".into(),
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

/// One-line human summary of changes.
pub fn summary(changes: &[Change]) -> String {
    let mut parts = Vec::new();
    let (mut replies, mut comments, mut resolves, mut notes, mut foreign) = (0, 0, 0, 0, 0);
    for c in changes {
        match c {
            Change::Field { field, from, to } => {
                parts.push(format!("{field} {} → {}", short(from), short(to)))
            }
            Change::Set {
                field,
                added,
                removed,
            } => {
                let mut s = format!("{field} (");
                let items: Vec<String> = added
                    .iter()
                    .map(|a| format!("+{a}"))
                    .chain(removed.iter().map(|r| format!("-{r}")))
                    .collect();
                s.push_str(&items.join(" "));
                s.push(')');
                parts.push(s);
            }
            Change::Description { .. } => parts.push("description".into()),
            Change::Reply { .. } => replies += 1,
            Change::NewComment { .. } => comments += 1,
            Change::Resolve { .. } => resolves += 1,
            Change::EditNote { own: true, .. } => notes += 1,
            Change::EditNote { own: false, .. } => foreign += 1,
            Change::MetaEdited => parts.push("meta edited (ignored)".into()),
        }
    }
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if replies > 0 {
        parts.push(plural(replies, "reply", "replies"));
    }
    if comments > 0 {
        parts.push(plural(comments, "new comment", "new comments"));
    }
    if resolves > 0 {
        parts.push(plural(
            resolves,
            "thread (un)resolved",
            "threads (un)resolved",
        ));
    }
    if notes > 0 {
        parts.push(plural(notes, "edited comment", "edited comments"));
    }
    if foreign > 0 {
        parts.push(format!("{foreign} edit(s) of others' comments (ignored)"));
    }
    parts.join(", ")
}

/// Changes to an id-keyed list (`labels.yaml`, `milestones.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ListChange {
    Create {
        name: String,
        entry: Value,
    },
    Update {
        id: i64,
        name: String,
        fields: Vec<String>,
        entry: Value,
    },
    Delete {
        id: i64,
        name: String,
    },
}

fn list_changes<T: Serialize + PartialEq>(
    base: &[T],
    local: &[T],
    id: impl Fn(&T) -> Option<i64>,
    name: impl Fn(&T) -> String,
) -> Vec<ListChange> {
    let mut out = Vec::new();
    let base_by_id: BTreeMap<i64, &T> = base.iter().filter_map(|e| id(e).map(|i| (i, e))).collect();
    let mut seen = BTreeSet::new();
    for e in local {
        match id(e) {
            None => out.push(ListChange::Create {
                name: name(e),
                entry: json!(e),
            }),
            Some(i) => {
                seen.insert(i);
                if let Some(b) = base_by_id.get(&i)
                    && *b != e
                {
                    let (bv, lv) = (json!(b), json!(e));
                    let fields = lv
                        .as_object()
                        .map(|o| {
                            o.iter()
                                .filter(|(k, v)| bv.get(k.as_str()) != Some(v))
                                .map(|(k, _)| k.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    out.push(ListChange::Update {
                        id: i,
                        name: name(e),
                        fields,
                        entry: lv,
                    });
                }
            }
        }
    }
    for (i, b) in &base_by_id {
        if !seen.contains(i) {
            out.push(ListChange::Delete {
                id: *i,
                name: name(b),
            });
        }
    }
    out
}

pub fn label_changes(base: &[LabelEntry], local: &[LabelEntry]) -> Vec<ListChange> {
    list_changes(base, local, |e| e.id, |e| e.name.clone())
}

pub fn milestone_changes(base: &[MilestoneEntry], local: &[MilestoneEntry]) -> Vec<ListChange> {
    list_changes(base, local, |e| e.id, |e| e.title.clone())
}

pub fn list_summary(changes: &[ListChange]) -> String {
    let (mut c, mut u, mut d) = (0, 0, 0);
    for ch in changes {
        match ch {
            ListChange::Create { .. } => c += 1,
            ListChange::Update { .. } => u += 1,
            ListChange::Delete { .. } => d += 1,
        }
    }
    let mut parts = Vec::new();
    if c > 0 {
        parts.push(format!("{c} new"));
    }
    if u > 0 {
        parts.push(format!("{u} updated"));
    }
    if d > 0 {
        parts.push(format!("{d} deleted"));
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Kind, Note, Thread};

    fn base() -> Document {
        Document {
            kind: Some(Kind::Mr),
            iid: Some(1),
            title: "T".into(),
            state: "opened".into(),
            labels: vec!["a".into(), "b".into()],
            meta: Some(json!({"id": 1})),
            threads: vec![Thread {
                id: "t".into(),
                resolvable: true,
                resolved: false,
                header: String::new(),
                notes: vec![
                    Note {
                        id: 1,
                        author: "me".into(),
                        system: false,
                        body: "mine".into(),
                    },
                    Note {
                        id: 2,
                        author: "bob".into(),
                        system: false,
                        body: "his".into(),
                    },
                ],
                reply: String::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn detects_every_change() {
        let b = base();
        let mut l = base();
        l.title = "T2".into();
        l.labels = vec!["a".into(), "c".into()];
        l.description = "new".into();
        l.threads[0].resolved = true;
        l.threads[0].reply = "r".into();
        l.threads[0].notes[0].body = "mine2".into();
        l.threads[0].notes[1].body = "his2".into();
        l.new_comments = vec!["hello".into()];
        l.meta = Some(json!({"id": 2}));
        let ch = doc_changes(&b, &l, Some("me"));
        assert!(ch.contains(&Change::Field {
            field: "title",
            from: json!("T"),
            to: json!("T2")
        }));
        assert!(ch.contains(&Change::Set {
            field: "labels",
            added: vec!["c".into()],
            removed: vec!["b".into()]
        }));
        assert!(ch.contains(&Change::Resolve {
            thread: "t".into(),
            resolved: true
        }));
        assert!(ch.iter().any(|c| matches!(
            c,
            Change::EditNote {
                note: 1,
                own: true,
                ..
            }
        )));
        assert!(ch.iter().any(|c| matches!(
            c,
            Change::EditNote {
                note: 2,
                own: false,
                ..
            }
        )));
        assert!(ch.contains(&Change::Reply {
            thread: "t".into(),
            text: "r".into()
        }));
        assert!(ch.contains(&Change::NewComment {
            text: "hello".into()
        }));
        assert!(ch.contains(&Change::MetaEdited));
        let s = summary(&ch);
        assert!(
            s.starts_with("title \"T\" → \"T2\", labels (+c -b), description"),
            "{s}"
        );
        assert!(
            s.contains("1 reply") && s.contains("1 new comment") && s.contains("others' comments"),
            "{s}"
        );
        assert!(doc_changes(&b, &base(), Some("me")).is_empty());
    }

    #[test]
    fn list_changes_by_id() {
        let e = |id: Option<i64>, name: &str, color: &str| LabelEntry {
            id,
            name: name.into(),
            color: Some(color.into()),
            description: None,
            priority: None,
        };
        let base = vec![e(Some(1), "a", "#000"), e(Some(2), "b", "#111")];
        let local = vec![e(Some(1), "a", "#fff"), e(None, "c", "#222")];
        let ch = label_changes(&base, &local);
        assert_eq!(ch.len(), 3);
        assert!(matches!(&ch[0], ListChange::Update { id: 1, fields, .. } if fields == &["color"]));
        assert!(matches!(&ch[1], ListChange::Create { name, .. } if name == "c"));
        assert!(matches!(&ch[2], ListChange::Delete { id: 2, .. }));
        assert_eq!(list_summary(&ch), "1 new, 1 updated, 1 deleted");
    }
}
