//! MR/issue documents: the editable markdown format of ADR-0007 (spec: `docs/format.md`).

pub mod build;
pub mod lists;
pub mod markers;
pub mod wiki;
pub mod yaml;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use markers::{Marker, normalize};

/// Current format version (`meta.format`).
pub const FORMAT: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mr,
    Issue,
}

/// One note in a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    pub author: String,
    #[serde(default)]
    pub system: bool,
    pub body: String,
}

/// A discussion (thread or individual note).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub resolvable: bool,
    pub resolved: bool,
    /// Heading text after the checkbox (author, date, location); decoration only.
    pub header: String,
    pub notes: Vec<Note>,
    /// Pending reply typed under `<!-- gled:reply -->`.
    #[serde(default)]
    pub reply: String,
}

/// An MR or issue as shown in its file. Fields that do not apply to the kind stay at defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub kind: Option<Kind>,
    pub iid: Option<i64>,
    pub title: String,
    pub state: String,
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    pub assignees: Vec<String>,
    pub discussion_locked: bool,
    /// MRs only.
    pub draft: bool,
    /// MRs only.
    pub target_branch: Option<String>,
    /// Only for new MR files; existing MRs show it in `meta`.
    pub source_branch: Option<String>,
    /// MRs only.
    pub reviewers: Vec<String>,
    /// MRs only.
    pub squash: bool,
    /// MRs only.
    pub remove_source_branch: bool,
    /// Issues only.
    pub confidential: bool,
    /// Issues only.
    pub due_date: Option<String>,
    /// Issues only.
    pub weight: Option<i64>,
    /// Read-only server data.
    pub meta: Option<Value>,
    /// Unresolved merge conflicts recorded by `pull` (ADR-0008).
    pub conflicts: Option<Value>,
    pub description: String,
    pub threads: Vec<Thread>,
    pub new_comments: Vec<String>,
}

impl Document {
    pub fn kind(&self) -> Kind {
        self.kind.unwrap_or(Kind::Mr)
    }
}

/// A parse failure with a 1-based line number (when known).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", line.map(|l| format!("line {l}: ")).unwrap_or_default())]
pub struct ParseError {
    pub line: Option<usize>,
    pub message: String,
}

fn parse_error(line: Option<usize>, message: impl Into<String>) -> ParseError {
    ParseError {
        line,
        message: message.into(),
    }
}

/// Strip a draft prefix (`Draft:`, `[Draft]`, `(Draft)`, case-insensitive) from an MR title.
pub fn strip_draft_prefix(title: &str) -> &str {
    let t = title.trim_start();
    for p in ["draft:", "[draft]", "(draft)"] {
        if t.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
        {
            return t[p.len()..].trim_start();
        }
    }
    title
}

/// `<iid>-<slug>.md` slug: lowercase ASCII alphanumerics and dashes, at most 50 chars.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in strip_draft_prefix(title).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 50 {
            break;
        }
    }
    let s = out.trim_end_matches('-').to_string();
    if s.is_empty() { "untitled".into() } else { s }
}

fn push_field(out: &mut String, key: &str, value: String, comment: Option<&str>) {
    out.push_str(key);
    out.push_str(": ");
    out.push_str(&value);
    if let Some(c) = comment {
        out.push_str("  # ");
        out.push_str(c);
    }
    out.push('\n');
}

fn render_front_matter(document: &Document) -> String {
    let mut fm = String::from("---\n");
    if let Some(iid) = document.iid {
        push_field(&mut fm, "iid", iid.to_string(), None);
    }
    push_field(&mut fm, "title", yaml::scalar(&document.title, false), None);
    match document.kind() {
        Kind::Mr => {
            push_field(
                &mut fm,
                "state",
                yaml::scalar(&document.state, false),
                Some("opened | closed | merged"),
            );
            push_field(&mut fm, "draft", document.draft.to_string(), None);
            if document.iid.is_none() || document.source_branch.is_some() {
                push_field(
                    &mut fm,
                    "source_branch",
                    yaml::optional_scalar(document.source_branch.as_deref()),
                    None,
                );
            }
            push_field(
                &mut fm,
                "target_branch",
                yaml::optional_scalar(document.target_branch.as_deref()),
                None,
            );
            push_field(&mut fm, "labels", yaml::flow_list(&document.labels), None);
            push_field(
                &mut fm,
                "milestone",
                yaml::optional_scalar(document.milestone.as_deref()),
                Some("milestone title"),
            );
            push_field(
                &mut fm,
                "assignees",
                yaml::flow_list(&document.assignees),
                Some("usernames"),
            );
            push_field(
                &mut fm,
                "reviewers",
                yaml::flow_list(&document.reviewers),
                None,
            );
            push_field(&mut fm, "squash", document.squash.to_string(), None);
            push_field(
                &mut fm,
                "remove_source_branch",
                document.remove_source_branch.to_string(),
                None,
            );
        }
        Kind::Issue => {
            push_field(
                &mut fm,
                "state",
                yaml::scalar(&document.state, false),
                Some("opened | closed"),
            );
            push_field(&mut fm, "labels", yaml::flow_list(&document.labels), None);
            push_field(
                &mut fm,
                "milestone",
                yaml::optional_scalar(document.milestone.as_deref()),
                Some("milestone title"),
            );
            push_field(
                &mut fm,
                "assignees",
                yaml::flow_list(&document.assignees),
                Some("usernames"),
            );
            push_field(
                &mut fm,
                "confidential",
                document.confidential.to_string(),
                None,
            );
            push_field(
                &mut fm,
                "due_date",
                yaml::optional_scalar(document.due_date.as_deref()),
                Some("YYYY-MM-DD"),
            );
            push_field(
                &mut fm,
                "weight",
                document.weight.map_or("null".into(), |w| w.to_string()),
                None,
            );
        }
    }
    push_field(
        &mut fm,
        "discussion_locked",
        document.discussion_locked.to_string(),
        None,
    );
    if let Some(c) = &document.conflicts {
        fm.push_str("conflicts:  # resolve the fields above, then delete this block; push is blocked while it exists\n");
        fm.push_str(&yaml::block_map(c, 2));
    }
    if let Some(m) = &document.meta {
        fm.push_str("meta:  # read-only, set by GitLab\n");
        fm.push_str(&yaml::block_map(m, 2));
    }
    fm.push_str("---\n");
    fm
}

/// Render a document to file text.
pub fn render(document: &Document) -> String {
    let mut out = render_front_matter(document);
    out.push('\n');
    let desc = normalize(&document.description);
    if !desc.is_empty() {
        out.push_str(&markers::escape(&desc));
        out.push('\n');
    }
    if document.iid.is_some() || !document.threads.is_empty() {
        out.push('\n');
        out.push_str(&markers::render("discussions", &[]));
        out.push_str("\n## Discussions\n");
        if document.threads.is_empty() {
            out.push_str("\n_No discussions yet._\n");
        }
        for t in &document.threads {
            out.push('\n');
            let mut attrs = vec![("id", t.id.clone())];
            attrs.push(("resolvable", t.resolvable.to_string()));
            out.push_str(&markers::render("thread", &attrs));
            out.push('\n');
            let check = if t.resolvable {
                if t.resolved { "[x] " } else { "[ ] " }
            } else {
                ""
            };
            out.push_str(&format!("### {check}{}\n", t.header.replace('\n', " ")));
            for n in &t.notes {
                out.push('\n');
                let mut attrs = vec![("id", n.id.to_string()), ("author", n.author.clone())];
                if n.system {
                    attrs.push(("system", "true".into()));
                }
                out.push_str(&markers::render("note", &attrs));
                out.push('\n');
                let body = normalize(&n.body);
                if !body.is_empty() {
                    out.push_str(&markers::escape(&body));
                    out.push('\n');
                }
            }
            out.push('\n');
            out.push_str(&markers::render("reply", &[]));
            out.push('\n');
            let reply = normalize(&t.reply);
            if !reply.is_empty() {
                out.push_str(&markers::escape(&reply));
                out.push('\n');
            }
        }
    }
    out.push('\n');
    out.push_str(&markers::render("comments", &[]));
    out.push_str("\n## New comment\n\n");
    if document.new_comments.is_empty() {
        out.push_str(&markers::render("new", &[]));
        out.push('\n');
    }
    for c in &document.new_comments {
        out.push_str(&markers::render("new", &[]));
        out.push('\n');
        out.push_str(&markers::escape(&normalize(c)));
        out.push_str("\n\n");
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

fn lenient_optional_string<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(other) => Some(other.to_string()),
    })
}

fn lenient_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(lenient_optional_string(deserializer)?.unwrap_or_default())
}

fn lenient_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .into_iter()
            .map(|x| match x {
                Value::String(s) => s,
                other => other.to_string(),
            })
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().trim_start_matches('@').to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        Some(other) => vec![other.to_string()],
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MrFrontMatter {
    #[serde(default)]
    iid: Option<i64>,
    #[serde(deserialize_with = "lenient_string")]
    title: String,
    #[serde(default, deserialize_with = "lenient_string")]
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default, deserialize_with = "lenient_optional_string")]
    source_branch: Option<String>,
    #[serde(default, deserialize_with = "lenient_optional_string")]
    target_branch: Option<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    labels: Vec<String>,
    #[serde(default, deserialize_with = "lenient_optional_string")]
    milestone: Option<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    assignees: Vec<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    reviewers: Vec<String>,
    #[serde(default)]
    squash: bool,
    #[serde(default)]
    remove_source_branch: bool,
    #[serde(default)]
    discussion_locked: bool,
    #[serde(default)]
    conflicts: Option<Value>,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueFrontMatter {
    #[serde(default)]
    iid: Option<i64>,
    #[serde(deserialize_with = "lenient_string")]
    title: String,
    #[serde(default, deserialize_with = "lenient_string")]
    state: String,
    #[serde(default, deserialize_with = "lenient_list")]
    labels: Vec<String>,
    #[serde(default, deserialize_with = "lenient_optional_string")]
    milestone: Option<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    assignees: Vec<String>,
    #[serde(default)]
    confidential: bool,
    #[serde(default, deserialize_with = "lenient_optional_string")]
    due_date: Option<String>,
    #[serde(default)]
    weight: Option<i64>,
    #[serde(default)]
    discussion_locked: bool,
    #[serde(default)]
    conflicts: Option<Value>,
    #[serde(default)]
    meta: Option<Value>,
}

fn strip_users(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|u| u.trim().trim_start_matches('@').to_string())
        .filter(|u| !u.is_empty())
        .collect()
}

/// Split `---\n<yaml>\n---\n<rest>`; returns (yaml, rest, line number where rest starts).
pub fn split_front_matter(text: &str) -> Result<(&str, &str, usize), ParseError> {
    let Some(after) = text.strip_prefix("---\n") else {
        return Err(parse_error(
            Some(1),
            "missing front matter: the file must start with a `---` line",
        ));
    };
    let mut offset = 0;
    for (line_no, line) in (2..).zip(after.split_inclusive('\n')) {
        if line.trim_end() == "---" {
            let yaml = &after[..offset];
            let rest = &after[offset + line.len()..];
            return Ok((yaml, rest, line_no + 1));
        }
        offset += line.len();
    }
    Err(parse_error(
        None,
        "unclosed front matter: no closing `---` line",
    ))
}

/// Parse file text as a document of `kind`.
pub fn parse(kind: Kind, text: &str) -> Result<Document, ParseError> {
    let text = text.replace("\r\n", "\n");
    let (yaml_src, body, body_line) = split_front_matter(&text)?;
    let yaml_err = |e: serde_saphyr::Error| {
        let (line, _col, msg) = yaml::error_location(&e.to_string());
        parse_error(line.map(|l| l + 1), format!("front matter: {msg}"))
    };
    let mut d = match kind {
        Kind::Mr => {
            let fm: MrFrontMatter = serde_saphyr::from_str(yaml_src).map_err(yaml_err)?;
            Document {
                kind: Some(Kind::Mr),
                iid: fm.iid,
                title: fm.title,
                state: fm.state,
                draft: fm.draft,
                source_branch: fm.source_branch,
                target_branch: fm.target_branch,
                labels: fm.labels,
                milestone: fm.milestone,
                assignees: strip_users(fm.assignees),
                reviewers: strip_users(fm.reviewers),
                squash: fm.squash,
                remove_source_branch: fm.remove_source_branch,
                discussion_locked: fm.discussion_locked,
                conflicts: fm.conflicts,
                meta: fm.meta,
                ..Default::default()
            }
        }
        Kind::Issue => {
            let fm: IssueFrontMatter = serde_saphyr::from_str(yaml_src).map_err(yaml_err)?;
            Document {
                kind: Some(Kind::Issue),
                iid: fm.iid,
                title: fm.title,
                state: fm.state,
                labels: fm.labels,
                milestone: fm.milestone,
                assignees: strip_users(fm.assignees),
                confidential: fm.confidential,
                due_date: fm.due_date,
                weight: fm.weight,
                discussion_locked: fm.discussion_locked,
                conflicts: fm.conflicts,
                meta: fm.meta,
                ..Default::default()
            }
        }
    };
    parse_body(&mut d, body, body_line)?;
    Ok(d)
}

enum Segment {
    Description,
    Decoration,
    ThreadHeading,
    Note,
    Reply,
    New,
}

fn parse_body(document: &mut Document, body: &str, first_line: usize) -> Result<(), ParseError> {
    let mut seg = Segment::Description;
    let mut buf: Vec<&str> = Vec::new();
    let mut description: Option<String> = None;

    fn flush(
        document: &mut Document,
        segment: &Segment,
        lines: &mut Vec<&str>,
        description: &mut Option<String>,
    ) {
        let text = markers::unescape(&normalize(&lines.join("\n")));
        lines.clear();
        match segment {
            Segment::Description => *description = Some(text),
            Segment::Note => {
                if let Some(n) = document.threads.last_mut().and_then(|t| t.notes.last_mut()) {
                    n.body = text;
                }
            }
            Segment::Reply => {
                if let Some(t) = document.threads.last_mut() {
                    t.reply = text;
                }
            }
            Segment::New => {
                if !text.is_empty() {
                    document.new_comments.push(text);
                }
            }
            Segment::ThreadHeading | Segment::Decoration => {}
        }
    }

    for (i, line) in body.split('\n').enumerate() {
        let line_no = first_line + i;
        if let Some(m) = markers::parse(line) {
            flush(document, &seg, &mut buf, &mut description);
            seg = start_segment(document, &m, line_no)?;
            continue;
        }
        if let Segment::ThreadHeading = seg {
            let t = line.trim_end();
            if t == "###" || t.starts_with("### ") {
                let thread = document
                    .threads
                    .last_mut()
                    .expect("heading follows a thread marker");
                let rest = t.get(4..).unwrap_or("");
                let checkbox = |r: &str| {
                    if r.starts_with("[x]") || r.starts_with("[X]") {
                        Some(true)
                    } else if r.starts_with("[ ]") {
                        Some(false)
                    } else {
                        None
                    }
                };
                thread.header = match (thread.resolvable, checkbox(rest)) {
                    (true, Some(r)) => {
                        thread.resolved = r;
                        rest[3..].trim_start().to_string()
                    }
                    _ => rest.to_string(),
                };
                seg = Segment::Decoration;
            } else if !t.trim().is_empty() {
                seg = Segment::Decoration;
            }
            continue;
        }
        buf.push(line);
    }
    flush(document, &seg, &mut buf, &mut description);
    document.description = description.unwrap_or_default();
    Ok(())
}

fn start_segment(
    document: &mut Document,
    marker: &Marker,
    line: usize,
) -> Result<Segment, ParseError> {
    Ok(match marker.kind.as_str() {
        "discussions" | "comments" => Segment::Decoration,
        "thread" => {
            let id = marker
                .attribute("id")
                .ok_or_else(|| parse_error(Some(line), "thread marker without id"))?;
            document.threads.push(Thread {
                id: id.to_string(),
                resolvable: marker.attribute("resolvable") == Some("true"),
                resolved: false,
                header: String::new(),
                notes: Vec::new(),
                reply: String::new(),
            });
            Segment::ThreadHeading
        }
        "note" => {
            let thread = document
                .threads
                .last_mut()
                .ok_or_else(|| parse_error(Some(line), "note marker outside a thread"))?;
            let id = marker
                .attribute("id")
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| parse_error(Some(line), "note marker without a numeric id"))?;
            thread.notes.push(Note {
                id,
                author: marker.attribute("author").unwrap_or_default().to_string(),
                system: marker.attribute("system") == Some("true"),
                body: String::new(),
            });
            Segment::Note
        }
        "reply" => {
            if document.threads.is_empty() {
                return Err(parse_error(Some(line), "reply marker outside a thread"));
            }
            Segment::Reply
        }
        "new" => Segment::New,
        other => {
            return Err(parse_error(
                Some(line),
                format!("unknown marker `gled:{other}`"),
            ));
        }
    })
}

#[cfg(test)]
mod tests;
