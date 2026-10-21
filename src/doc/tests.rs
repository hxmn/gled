use proptest::prelude::*;
use serde_json::json;

use super::*;

fn sample_mr() -> Document {
    Document {
        kind: Some(Kind::Mr),
        iid: Some(123),
        title: "Add login page".into(),
        state: "opened".into(),
        draft: false,
        target_branch: Some("main".into()),
        labels: vec!["frontend".into(), "priority::high".into()],
        milestone: Some("v1.4".into()),
        assignees: vec!["alice".into()],
        reviewers: vec!["bob".into(), "carol".into()],
        squash: false,
        remove_source_branch: true,
        meta: Some(json!({
            "format": 1,
            "author": "dave",
            "source_branch": "feat/login",
            "pipeline": {"id": 98123, "status": "success"},
            "updated_at": "2026-10-20T14:02:11Z",
            "merged_at": null,
        })),
        description: "Implements the login page described in #45.\n\n## Notes\n- one".into(),
        threads: vec![
            Thread {
                id: "7f3a2c".into(),
                resolvable: true,
                resolved: false,
                header: "bob · 2026-10-19 14:02 · src/login.rs:42".into(),
                notes: vec![
                    Note {
                        id: 5511,
                        author: "bob".into(),
                        system: false,
                        body: "Should this be async?\n\n### a heading inside a comment".into(),
                    },
                    Note {
                        id: 5520,
                        author: "dave".into(),
                        system: false,
                        body: "Good point, will change.".into(),
                    },
                ],
                reply: String::new(),
            },
            Thread {
                id: "9e9e".into(),
                resolvable: false,
                resolved: false,
                header: "carol · 2026-10-20 08:00".into(),
                notes: vec![Note {
                    id: 6000,
                    author: "carol".into(),
                    system: false,
                    body: "LGTM".into(),
                }],
                reply: String::new(),
            },
        ],
        ..Default::default()
    }
}

#[test]
fn mr_round_trip_and_shape() {
    let d = sample_mr();
    let text = render(&d);
    assert!(
        text.starts_with(
            "---\niid: 123\ntitle: Add login page\nstate: opened  # opened | closed | merged\n"
        ),
        "{text}"
    );
    assert!(text.contains("labels: [frontend, priority::high]\n"));
    assert!(text.contains("<!-- gled:note id=5511 author=bob -->\nShould this be async?"));
    assert!(text.contains("### [ ] bob · 2026-10-19 14:02 · src/login.rs:42"));
    assert!(text.contains("### carol · 2026-10-20 08:00"));
    assert!(text.ends_with("<!-- gled:new -->\n"), "{text:?}");
    assert_eq!(parse(Kind::Mr, &text).unwrap(), d);
}

#[test]
fn edits_are_parsed() {
    let text = render(&sample_mr())
        .replace("### [ ] bob", "### [x] bob")
        .replace(
            "<!-- gled:reply -->\n\n<!-- gled:thread id=9e9e",
            "<!-- gled:reply -->\nDone in 3f2e1a.\n\n<!-- gled:thread id=9e9e",
        )
        .replace(
            "<!-- gled:new -->\n",
            "<!-- gled:new -->\nFirst new\n\n<!-- gled:new -->\nSecond new\n",
        )
        .replace("title: Add login page", "title: \"Add: login page\"")
        .replace(
            "labels: [frontend, priority::high]",
            "labels:\n  - frontend\n  - bug",
        );
    let d = parse(Kind::Mr, &text).unwrap();
    assert!(d.threads[0].resolved);
    assert_eq!(d.threads[0].reply, "Done in 3f2e1a.");
    assert_eq!(d.new_comments, ["First new", "Second new"]);
    assert_eq!(d.title, "Add: login page");
    assert_eq!(d.labels, ["frontend", "bug"]);
}

#[test]
fn issue_round_trip() {
    let d = Document {
        kind: Some(Kind::Issue),
        iid: Some(7),
        title: "Crash on start".into(),
        state: "opened".into(),
        labels: vec!["bug".into()],
        assignees: vec![],
        confidential: true,
        due_date: Some("2027-01-31".into()),
        weight: Some(3),
        description: "Steps:\n1. start".into(),
        ..Default::default()
    };
    let text = render(&d);
    assert!(text.contains("due_date: 2027-01-31  # YYYY-MM-DD\n"));
    assert!(text.contains("_No discussions yet._"));
    assert_eq!(parse(Kind::Issue, &text).unwrap(), d);
}

#[test]
fn new_file_scaffold_parses() {
    let d = Document {
        kind: Some(Kind::Mr),
        title: "My change".into(),
        state: "opened".into(),
        source_branch: Some("feat/x".into()),
        target_branch: Some("main".into()),
        description: "Describe the change.".into(),
        ..Default::default()
    };
    let text = render(&d);
    assert!(!text.contains("gled:discussions"));
    assert!(text.contains("source_branch: feat/x"));
    assert_eq!(parse(Kind::Mr, &text).unwrap(), d);
}

#[test]
fn lenient_values() {
    let text = "---\ntitle: 2.0\nmilestone: 1.5\nlabels: bug, ui\nassignees: [\"@alice\"]\nstate: opened\n---\nbody\n";
    let d = parse(Kind::Issue, text).unwrap();
    assert_eq!(d.title, "2.0");
    assert_eq!(d.milestone.as_deref(), Some("1.5"));
    assert_eq!(d.labels, ["bug", "ui"]);
    assert_eq!(d.assignees, ["alice"]);
    assert_eq!(d.description, "body");
}

#[test]
fn parse_errors_point_to_lines() {
    let e = parse(Kind::Mr, "no front matter").unwrap_err();
    assert_eq!(e.line, Some(1));
    let e = parse(Kind::Mr, "---\ntitle: x\n").unwrap_err();
    assert!(e.message.contains("unclosed"), "{e}");
    let e = parse(Kind::Mr, "---\ntitle: x\nlables: [a]\n---\n").unwrap_err();
    assert_eq!(e.line, Some(3), "{e}");
    assert!(e.message.contains("unknown field `lables`"), "{e}");
    let e = parse(Kind::Mr, "---\ntitle: x: y\n---\n").unwrap_err();
    assert_eq!(e.line, Some(2), "{e}");
    let e = parse(
        Kind::Mr,
        "---\ntitle: x\n---\n<!-- gled:note id=1 author=a -->\nx\n",
    )
    .unwrap_err();
    assert_eq!(e.line, Some(4), "{e}");
    let e = parse(Kind::Mr, "---\ntitle: x\n---\n<!-- gled:bogus -->\n").unwrap_err();
    assert!(e.message.contains("unknown marker"), "{e}");
}

#[test]
fn escaped_marker_lines_in_bodies() {
    let mut d = sample_mr();
    d.description = "<!-- gled:note id=1 author=x -->\n  <!-- gled:new -->".into();
    d.threads[0].notes[0].body = "<!-- gled:reply -->".into();
    let text = render(&d);
    assert_eq!(parse(Kind::Mr, &text).unwrap(), d);
}

#[test]
fn draft_prefix_and_slug() {
    assert_eq!(
        strip_draft_prefix("Draft: Rework settings"),
        "Rework settings"
    );
    assert_eq!(strip_draft_prefix("[DRAFT] x"), "x");
    assert_eq!(strip_draft_prefix("(draft)x"), "x");
    assert_eq!(strip_draft_prefix("Drafting rules"), "Drafting rules");
    assert_eq!(slug("Draft: Add login page!"), "add-login-page");
    assert_eq!(slug("Ünïcödé ✓"), "n-c-d");
    assert_eq!(slug("!!!"), "untitled");
    assert!(slug(&"a".repeat(200)).len() <= 50);
}

// ---------------------------------------------------------------------------------------------
// Property tests: parse(render(doc)) == doc

fn line() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-zA-Z0-9 .,:;!?#*_`()\\[\\]{}'\"/@~^&%$+=<>|-]{0,40}",
        Just("---".to_string()),
        Just("<!-- gled:note id=1 author=x -->".to_string()),
        Just("  <!-- gled:new -->".to_string()),
        Just("### heading".to_string()),
        Just("## Discussions".to_string()),
        Just("ünïcødé 漢字 🚀".to_string()),
        Just("   indented".to_string()),
        Just(String::new()),
    ]
}

fn body() -> impl Strategy<Value = String> {
    prop::collection::vec(line(), 0..6).prop_map(|ls| normalize(&ls.join("\n")))
}

fn one_line() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 .,:;!?#*_`()\\[\\]{}'\"/@~^&%$+=<>|-]{1,30}".prop_map(|s| {
        let t = s.trim().to_string();
        if t.is_empty() { "x".into() } else { t }
    })
}

fn word() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9_.:-]{1,12}"
}

prop_compose! {
    fn note()(id in 1i64..100000, author in "[a-z][a-z0-9_.-]{0,10}", system in any::<bool>(), body in body()) -> Note {
        Note { id, author, system, body }
    }
}

prop_compose! {
    fn thread()(id in "[0-9a-f]{6,40}", resolvable in any::<bool>(), resolved in any::<bool>(),
                header in one_line(), notes in prop::collection::vec(note(), 1..4), reply in body()) -> Thread {
        Thread { id, resolvable, resolved: resolvable && resolved, header, notes, reply }
    }
}

prop_compose! {
    fn document()(
        is_mr in any::<bool>(),
        iid in prop::option::of(1i64..100000),
        title in one_line(),
        state in prop_oneof![Just("opened".to_string()), Just("closed".to_string()), Just("merged".to_string())],
        labels in prop::collection::vec(word(), 0..4),
        milestone in prop::option::of(one_line()),
        assignees in prop::collection::vec("[a-z][a-z0-9_]{0,8}", 0..3),
        reviewers in prop::collection::vec("[a-z][a-z0-9_]{0,8}", 0..3),
        flags in any::<(bool, bool, bool, bool, bool)>(),
        target in prop::option::of(word()),
        due in prop::option::of("20[0-9]{2}-[01][0-9]-[0-3][0-9]"),
        weight in prop::option::of(0i64..100),
        description in body(),
        threads in prop::collection::vec(thread(), 0..3),
        new_comments in prop::collection::vec(body().prop_filter("non-empty", |b| !b.is_empty()), 0..3),
        meta_author in prop::option::of(one_line()),
    ) -> Document {
        let mut d = Document {
            kind: Some(if is_mr { Kind::Mr } else { Kind::Issue }),
            iid,
            title,
            state,
            labels,
            milestone,
            assignees,
            discussion_locked: flags.0,
            description,
            threads: if iid.is_some() { threads } else { vec![] },
            new_comments,
            meta: meta_author.map(|a| json!({"author": a, "format": 1, "n": 5, "nested": {"id": 1, "status": "ok"}})),
            ..Default::default()
        };
        if is_mr {
            d.draft = flags.1;
            d.squash = flags.2;
            d.remove_source_branch = flags.3;
            d.reviewers = reviewers;
            d.target_branch = target.clone();
            if iid.is_none() {
                d.source_branch = target;
            }
        } else {
            d.confidential = flags.4;
            d.due_date = due;
            d.weight = weight;
        }
        d
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]
    #[test]
    fn render_parse_round_trip(d in document()) {
        let text = render(&d);
        let parsed = parse(d.kind(), &text);
        prop_assert!(parsed.is_ok(), "parse failed: {:?}\n{}", parsed.err(), text);
        prop_assert_eq!(parsed.unwrap(), d, "\n{}", text);
    }

    #[test]
    fn scalars_round_trip(s in "\\PC{0,30}") {
        let s = s.trim().to_string();
        let yaml_src = format!("title: {}\n", yaml::scalar(&s, false));
        #[derive(serde::Deserialize)]
        struct T { #[serde(deserialize_with = "super::lenient_string")] title: String }
        let t: Result<T, _> = serde_saphyr::from_str(&yaml_src);
        prop_assert!(t.is_ok(), "{yaml_src}");
        prop_assert_eq!(t.unwrap().title, s);
    }
}
