//! Three-way merge of documents: base (last sync) × local (file) × remote (server) (ADR-0008).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::doc::{Document, Thread};

pub const MARKER_LOCAL: &str = "<<<<<<< local";
pub const MARKER_SEPARATOR: &str = "=======";
pub const MARKER_REMOTE: &str = ">>>>>>> remote";

/// Result of merging one document.
#[derive(Debug, Clone)]
pub struct Merged {
    pub doc: Document,
    /// Fields recorded in the `conflicts:` block.
    pub conflicts: Vec<String>,
    /// Text fields that now contain conflict markers.
    pub text_conflicts: Vec<String>,
    pub warnings: Vec<String>,
}

impl Merged {
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty() || !self.text_conflicts.is_empty()
    }
}

/// Merge text line-wise; returns the result and whether it contains conflict markers.
pub fn merge_text(base: &str, local: &str, remote: &str) -> (String, bool) {
    if local == base || local == remote {
        return (remote.to_string(), false);
    }
    if remote == base {
        return (local.to_string(), false);
    }
    let nl = |s: &str| {
        if s.is_empty() || s.ends_with('\n') {
            s.to_string()
        } else {
            format!("{s}\n")
        }
    };
    let (b, l, r) = (nl(base), nl(local), nl(remote));
    let mut opts = diffy::MergeOptions::new();
    opts.set_conflict_style(diffy::ConflictStyle::Merge)
        .set_incomplete_hunk_style(diffy::IncompleteHunkStyle::Git);
    let (text, conflict) = match opts.merge(&b, &l, &r) {
        Ok(t) => (t, false),
        Err(t) => (relabel(&t), true),
    };
    (text.trim_end_matches('\n').to_string(), conflict)
}

fn relabel(text: &str) -> String {
    text.split('\n')
        .map(|l| {
            if l.starts_with("<<<<<<< ") {
                MARKER_LOCAL.to_string()
            } else if l.starts_with(">>>>>>> ") {
                MARKER_REMOTE.to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `text` contains unresolved conflict markers.
pub fn has_markers(text: &str) -> bool {
    let mut local = false;
    for l in text.lines() {
        if l == MARKER_LOCAL {
            local = true;
        } else if l == MARKER_REMOTE && local {
            return true;
        }
    }
    false
}

fn merge_scalar<T: PartialEq + Clone>(base: &T, local: &T, remote: &T) -> Result<T, (T, T)> {
    if local == remote || local == base {
        Ok(remote.clone())
    } else if remote == base {
        Ok(local.clone())
    } else {
        Err((local.clone(), remote.clone()))
    }
}

// Sets cannot conflict: what one side added, the other cannot have removed (ADR-0008).
fn merge_set(base: &[String], local: &[String], remote: &[String]) -> Vec<String> {
    let b: BTreeSet<&String> = base.iter().collect();
    let l: BTreeSet<&String> = local.iter().collect();
    let added: BTreeSet<&String> = l.difference(&b).copied().collect();
    let removed: BTreeSet<&String> = b.difference(&l).copied().collect();
    let mut out: Vec<String> = remote
        .iter()
        .filter(|x| !removed.contains(x))
        .cloned()
        .collect();
    for a in local.iter().filter(|x| added.contains(x)) {
        if !out.contains(a) {
            out.push(a.clone());
        }
    }
    out
}

fn conflict_value<T: serde::Serialize>(local: T, remote: T) -> Value {
    json!({"local": local, "remote": remote})
}

/// Merge `local` edits onto `remote`, both descending from `base`.
pub fn merge_documents(base: &Document, local: &Document, remote: &Document) -> Merged {
    let mut doc = remote.clone();
    let mut conflicts: Map<String, Value> = match &local.conflicts {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let mut conflict_names = Vec::new();
    let mut text_conflicts = Vec::new();
    let mut warnings = Vec::new();

    macro_rules! scalar {
        ($field:ident) => {
            match merge_scalar(&base.$field, &local.$field, &remote.$field) {
                Ok(v) => doc.$field = v,
                Err((l, r)) => {
                    doc.$field = l.clone();
                    conflicts.insert(stringify!($field).into(), conflict_value(l, r));
                    conflict_names.push(stringify!($field).to_string());
                }
            }
        };
    }
    scalar!(title);
    scalar!(state);
    scalar!(draft);
    scalar!(target_branch);
    scalar!(source_branch);
    scalar!(milestone);
    scalar!(squash);
    scalar!(remove_source_branch);
    scalar!(discussion_locked);
    scalar!(confidential);
    scalar!(due_date);
    scalar!(weight);
    doc.labels = merge_set(&base.labels, &local.labels, &remote.labels);
    doc.assignees = merge_set(&base.assignees, &local.assignees, &remote.assignees);
    doc.reviewers = merge_set(&base.reviewers, &local.reviewers, &remote.reviewers);

    let (desc, c) = merge_text(&base.description, &local.description, &remote.description);
    doc.description = desc;
    if c {
        text_conflicts.push("description".into());
    }

    let base_threads: BTreeMap<&str, &Thread> =
        base.threads.iter().map(|t| (t.id.as_str(), t)).collect();
    let local_threads: BTreeMap<&str, &Thread> =
        local.threads.iter().map(|t| (t.id.as_str(), t)).collect();
    for t in doc.threads.iter_mut() {
        let Some(lt) = local_threads.get(t.id.as_str()) else {
            continue;
        };
        let bt = base_threads.get(t.id.as_str());
        t.reply = lt.reply.clone();
        let base_resolved = bt.map(|b| b.resolved).unwrap_or(t.resolved);
        if lt.resolved != base_resolved && t.resolvable {
            t.resolved = lt.resolved;
        }
        for n in t.notes.iter_mut() {
            let Some(ln) = lt.notes.iter().find(|x| x.id == n.id) else {
                continue;
            };
            let base_body = bt
                .and_then(|b| b.notes.iter().find(|x| x.id == n.id))
                .map(|x| x.body.clone())
                .unwrap_or_else(|| n.body.clone());
            if ln.body != base_body {
                let (body, c) = merge_text(&base_body, &ln.body, &n.body);
                n.body = body;
                if c {
                    text_conflicts.push(format!("note {}", n.id));
                }
            }
        }
    }
    let remote_ids: BTreeSet<&str> = remote.threads.iter().map(|t| t.id.as_str()).collect();
    let mut new_comments = local.new_comments.clone();
    for lt in &local.threads {
        if !remote_ids.contains(lt.id.as_str()) && !lt.reply.trim().is_empty() {
            warnings.push(format!(
                "thread {} was deleted on the server; your reply was moved to the new comments",
                lt.id
            ));
            new_comments.push(lt.reply.clone());
        }
    }
    doc.new_comments = new_comments;
    doc.meta = remote.meta.clone();
    doc.conflicts = (!conflicts.is_empty()).then_some(Value::Object(conflicts));
    Merged {
        doc,
        conflicts: conflict_names,
        text_conflicts,
        warnings,
    }
}

/// Whether a parsed document still has unresolved conflicts.
pub fn has_conflict_blocks(document: &Document) -> bool {
    document.conflicts.is_some()
        || has_markers(&document.description)
        || document
            .threads
            .iter()
            .any(|t| has_markers(&t.reply) || t.notes.iter().any(|n| has_markers(&n.body)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Kind, Note};

    fn document() -> Document {
        Document {
            kind: Some(Kind::Mr),
            iid: Some(1),
            title: "T".into(),
            state: "opened".into(),
            labels: vec!["a".into(), "b".into()],
            assignees: vec!["alice".into()],
            milestone: Some("v1".into()),
            description: "line 1\nline 2\nline 3".into(),
            threads: vec![Thread {
                id: "t1".into(),
                resolvable: true,
                resolved: false,
                header: "h".into(),
                notes: vec![Note {
                    id: 1,
                    author: "me".into(),
                    system: false,
                    body: "note".into(),
                }],
                reply: String::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn scalars_conflict_only_when_both_sides_changed() {
        let cases = [
            ("T", "T", "T", "T", false),
            ("T", "L", "T", "L", false),
            ("T", "T", "R", "R", false),
            ("T", "X", "X", "X", false),
            ("T", "L", "R", "L", true),
        ];
        for (b, l, r, want, conflict) in cases {
            let (mut base, mut local, mut remote) = (document(), document(), document());
            base.title = b.into();
            local.title = l.into();
            remote.title = r.into();
            let m = merge_documents(&base, &local, &remote);
            assert_eq!(m.doc.title, want, "{b}/{l}/{r}");
            assert_eq!(!m.conflicts.is_empty(), conflict, "{b}/{l}/{r}");
            if conflict {
                assert_eq!(
                    m.doc.conflicts.as_ref().unwrap()["title"],
                    json!({"local": "L", "remote": "R"})
                );
            }
        }
    }

    #[test]
    fn options_and_bools_merge_like_scalars() {
        let (base, mut local, mut remote) = (document(), document(), document());
        local.milestone = None;
        remote.draft = true;
        let m = merge_documents(&base, &local, &remote);
        assert_eq!(m.doc.milestone, None);
        assert!(m.doc.draft);
        assert!(!m.has_conflicts());
    }

    #[test]
    fn sets_apply_the_changes_of_both_sides() {
        let (base, mut local, mut remote) = (document(), document(), document());
        local.labels = vec!["a".into(), "c".into()];
        remote.labels = vec!["a".into(), "b".into(), "d".into()];
        let m = merge_documents(&base, &local, &remote);
        assert_eq!(m.doc.labels, ["a", "d", "c"]);
        let mut l2 = document();
        l2.labels = vec!["a".into()];
        let mut r2 = document();
        r2.labels = vec!["a".into()];
        assert_eq!(merge_documents(&base, &l2, &r2).doc.labels, ["a"]);
    }

    #[test]
    fn text_merges_by_line_and_marks_conflicts() {
        let (base, mut local, mut remote) = (document(), document(), document());
        local.description = "line 1 local\nline 2\nline 3".into();
        remote.description = "line 1\nline 2\nline 3 remote".into();
        let m = merge_documents(&base, &local, &remote);
        assert_eq!(m.doc.description, "line 1 local\nline 2\nline 3 remote");
        assert!(!m.has_conflicts());

        let mut local = document();
        local.description = "line 1\nline 2 LOCAL\nline 3".into();
        let mut remote = document();
        remote.description = "line 1\nline 2 REMOTE\nline 3".into();
        let m = merge_documents(&base, &local, &remote);
        assert_eq!(m.text_conflicts, ["description"]);
        assert!(m.doc.description.contains(MARKER_LOCAL));
        assert!(
            m.doc
                .description
                .contains("line 2 LOCAL\n=======\nline 2 REMOTE")
        );
        assert!(m.doc.description.contains(MARKER_REMOTE));
        assert!(has_conflict_blocks(&m.doc));
        let text = crate::doc::render(&m.doc);
        assert!(has_conflict_blocks(
            &crate::doc::parse(Kind::Mr, &text).unwrap()
        ));
    }

    #[test]
    fn threads_carry_local_work() {
        let base = document();
        let mut local = document();
        local.threads[0].reply = "my reply".into();
        local.threads[0].resolved = true;
        local.threads[0].notes[0].body = "note edited".into();
        local.new_comments = vec!["new one".into()];
        let mut remote = document();
        remote.threads.push(Thread {
            id: "t2".into(),
            resolvable: false,
            resolved: false,
            header: "x".into(),
            notes: vec![],
            reply: String::new(),
        });
        let m = merge_documents(&base, &local, &remote);
        let t = &m.doc.threads[0];
        assert_eq!(t.reply, "my reply");
        assert!(t.resolved);
        assert_eq!(t.notes[0].body, "note edited");
        assert_eq!(m.doc.threads.len(), 2);
        assert_eq!(m.doc.new_comments, ["new one"]);

        let mut remote = document();
        remote.threads.clear();
        let m = merge_documents(&base, &local, &remote);
        assert_eq!(m.doc.new_comments, ["new one", "my reply"]);
        assert_eq!(m.warnings.len(), 1);
    }

    #[test]
    fn existing_conflicts_block_is_kept() {
        let base = document();
        let mut local = document();
        local.conflicts = Some(json!({"milestone": {"local": "v1", "remote": "v2"}}));
        let m = merge_documents(&base, &local, &document());
        assert!(m.doc.conflicts.unwrap().get("milestone").is_some());
    }
}
