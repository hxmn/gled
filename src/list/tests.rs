use serde_json::{Value, json};

use super::*;

fn table(columns: &[&str], rows: Vec<Vec<Value>>) -> Table {
    Table {
        name: String::new(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
        rows,
    }
}

fn jobs() -> Table {
    table(
        &[
            "id",
            "name",
            "status",
            "ref",
            "duration",
            "artifacts_size",
            "created_at",
            "user",
        ],
        vec![
            vec![
                json!(1),
                json!("build"),
                json!("success"),
                json!("main"),
                json!(61),
                json!(2_000_000),
                json!("2026-10-01T10:00:00Z"),
                json!("alice"),
            ],
            vec![
                json!(2),
                json!("test:unit"),
                json!("failed"),
                json!("feat/x"),
                json!(5),
                json!(0),
                json!("2026-10-20T10:00:00Z"),
                json!("bob"),
            ],
            vec![
                json!(3),
                json!("Test:e2e"),
                json!("success"),
                json!("main"),
                Value::Null,
                Value::Null,
                json!("2026-10-21T10:00:00Z"),
                Value::Null,
            ],
        ],
    )
}

fn ids(table: &Table) -> Vec<i64> {
    table.rows.iter().map(|r| r[0].as_i64().unwrap()).collect()
}

fn run(resource: Resource, table: &mut Table, f: impl FnOnce(&mut Query)) -> Result<usize, String> {
    let mut q = Query::default();
    f(&mut q);
    apply(resource, table, &q)
}

#[test]
fn where_clauses_are_parsed() {
    assert_eq!(
        parse_where("size>=10MiB").unwrap(),
        Where {
            column: "size".into(),
            operator: Operator::Ge,
            value: "10MiB".into()
        }
    );
    assert_eq!(
        parse_where(" name ~ test* ").unwrap().operator,
        Operator::Glob
    );
    assert_eq!(parse_where("a!~b").unwrap().operator, Operator::NotGlob);
    assert_eq!(
        parse_where("a!=").unwrap(),
        Where {
            column: "a".into(),
            operator: Operator::Ne,
            value: "".into()
        }
    );
    assert!(parse_where("nooperator").is_err());
    assert!(parse_where("=x").is_err());
}

#[test]
fn rows_are_sorted_and_limited_by_default() {
    let mut t = jobs();
    let matched = run(Resource::Jobs, &mut t, |q| q.limit = Some(2)).unwrap();
    assert_eq!(matched, 3);
    assert_eq!(ids(&t), [3, 2], "jobs default to id:desc");
}

#[test]
fn nulls_sort_last_in_both_directions() {
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.sort = Some("duration:desc".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [1, 2, 3], "null duration last");
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| q.sort = Some("duration".into())).unwrap();
    assert_eq!(ids(&t), [2, 1, 3], "nulls last ascending too");
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.sort = Some("status,name:desc".into());
        q.reverse = true;
    })
    .unwrap();
    assert_eq!(
        ids(&t),
        [1, 3, 2],
        "success(test:e2e, build), failed — reversed"
    );
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.sort = Some("created:desc".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [3, 2, 1], "`created` resolves to created_at");
    let err = run(Resource::Jobs, &mut jobs(), |q| {
        q.sort = Some("bogus".into())
    })
    .unwrap_err();
    assert!(
        err.contains("unknown column \"bogus\"") && err.contains("artifacts_size"),
        "{err}"
    );
    assert!(
        run(Resource::Jobs, &mut jobs(), |q| q.sort =
            Some("id:up".into()))
        .is_err()
    );
}

#[test]
fn named_flags_filter_rows() {
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.status = vec!["SUCCESS".into()]
    })
    .unwrap();
    assert_eq!(ids(&t), [3, 1]);
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.name = Some("test".into())
    })
    .unwrap();
    assert_eq!(
        ids(&t),
        [3, 2],
        "plain text matches anywhere, case-insensitively"
    );
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.name = Some("test:*".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [3, 2]);
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.git_ref = Some("feat/*".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [2]);
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.larger_than = Some(1_000_000)
    })
    .unwrap();
    assert_eq!(ids(&t), [1]);
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.author = Some("Bob".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [2]);
    let mut t = jobs();
    let since = "2026-10-15T00:00:00Z".parse().unwrap();
    run(Resource::Jobs, &mut t, |q| q.filters.since = Some(since)).unwrap();
    assert_eq!(ids(&t), [3, 2]);
    let mut t = jobs();
    run(Resource::Jobs, &mut t, |q| {
        q.filters.older_than = Some(since)
    })
    .unwrap();
    assert_eq!(ids(&t), [1]);
}

#[test]
fn inapplicable_flags_are_errors() {
    assert!(run(Resource::Jobs, &mut jobs(), |q| q.filters.labels = vec![]).is_ok());
    let err = run(Resource::Jobs, &mut jobs(), |q| {
        q.filters.labels = vec!["x".into()]
    })
    .unwrap_err();
    assert!(
        err.starts_with("--label does not apply to jobs; it works with: mrs, issues"),
        "{err}"
    );
    let err = run(Resource::Jobs, &mut jobs(), |q| {
        q.filters.state = Some("opened".into())
    })
    .unwrap_err();
    assert!(err.contains("--state"), "{err}");
    assert!(
        run(Resource::Jobs, &mut jobs(), |q| q.filters.state =
            Some("all".into()))
        .is_ok()
    );
}

#[test]
fn where_compares_by_column_type() {
    let cases: &[(&str, &[i64])] = &[
        ("artifacts_size>1MB", &[1]),
        ("artifacts_size<=0", &[2]),
        ("duration>=1m", &[1]),
        ("duration<10", &[2]),
        ("created_at>2026-10-15", &[3, 2]),
        ("created_at<2026-10-15T00:00:00Z", &[1]),
        ("name~*E2E", &[3]),
        ("name!~test*", &[1]),
        ("user=ALICE", &[1]),
        ("user!=alice", &[3, 2]),
        ("user=", &[3]),
        ("status>m", &[3, 1]),
        ("id>1", &[3, 2]),
    ];
    for (expr, want) in cases {
        let mut t = jobs();
        run(Resource::Jobs, &mut t, |q| {
            q.filters.wheres = vec![expr.to_string()]
        })
        .unwrap();
        assert_eq!(ids(&t), *want, "{expr}");
    }
    let err = run(Resource::Jobs, &mut jobs(), |q| {
        q.filters.wheres = vec!["id>abc".into()]
    })
    .unwrap_err();
    assert!(err.contains("not a number"), "{err}");
    let err = run(Resource::Jobs, &mut jobs(), |q| {
        q.filters.wheres = vec!["nope=1".into()]
    })
    .unwrap_err();
    assert!(err.contains("unknown column \"nope\""), "{err}");
}

#[test]
fn where_accepts_booleans() {
    let mut t = table(
        &["name", "protected"],
        vec![vec![json!("main"), json!(1)], vec![json!("dev"), json!(0)]],
    );
    run(Resource::Branches, &mut t, |q| {
        q.filters.wheres = vec!["protected=yes".into()];
        q.sort = Some("name".into());
    })
    .unwrap();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0][0], "main");
}

#[test]
fn state_defaults_to_open_and_lists_match_any() {
    let mrs = || {
        table(
            &[
                "iid",
                "state",
                "labels",
                "reviewers",
                "updated_at",
                "title",
                "author",
                "assignees",
            ],
            vec![
                vec![
                    json!(1),
                    json!("opened"),
                    json!("backend,bug"),
                    json!("carol"),
                    json!("2026-10-02"),
                    json!("a"),
                    json!("x"),
                    Value::Null,
                ],
                vec![
                    json!(2),
                    json!("merged"),
                    json!("backend"),
                    Value::Null,
                    json!("2026-10-03"),
                    json!("b"),
                    json!("y"),
                    Value::Null,
                ],
                vec![
                    json!(3),
                    json!("opened"),
                    Value::Null,
                    json!("dave,carol"),
                    json!("2026-10-01"),
                    json!("c"),
                    json!("x"),
                    Value::Null,
                ],
            ],
        )
    };
    let mut t = mrs();
    run(Resource::Mrs, &mut t, |_| {}).unwrap();
    assert_eq!(ids(&t), [1, 3], "opened by default, updated_at:desc");
    let mut t = mrs();
    run(Resource::Mrs, &mut t, |q| {
        q.filters.state = Some("all".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [2, 1, 3]);
    let mut t = mrs();
    run(Resource::Mrs, &mut t, |q| {
        q.filters.state = Some("merged,opened".into())
    })
    .unwrap();
    assert_eq!(t.rows.len(), 3);
    let mut t = mrs();
    run(Resource::Mrs, &mut t, |q| {
        q.filters.state = Some("all".into());
        q.filters.labels = vec!["backend".into(), "BUG".into()];
    })
    .unwrap();
    assert_eq!(ids(&t), [1], "all labels must match");
    let mut t = mrs();
    run(Resource::Mrs, &mut t, |q| {
        q.filters.reviewer = Some("carol".into())
    })
    .unwrap();
    assert_eq!(ids(&t), [1, 3]);
}

#[test]
fn group_roots_sort_by_project_too() {
    let mut t = table(
        &["project", "name"],
        vec![
            vec![json!("b/x"), json!("main")],
            vec![json!("a/y"), json!("main")],
        ],
    );
    run(Resource::Labels, &mut t, |q| q.sort = None).unwrap();
    assert_eq!(t.rows[0][0], "a/y");
}

#[test]
fn columns_are_replaced_or_extended() {
    let t = jobs();
    let defaults: Vec<String> = vec!["id".into(), "name".into()];
    let s = select(&t, "name,id", &defaults).unwrap();
    assert_eq!(s.columns, ["name", "id"]);
    assert_eq!(s.rows[0], [json!("build"), json!(1)]);
    let s = select(&t, "+user,+duration", &defaults).unwrap();
    assert_eq!(s.columns, ["id", "name", "user", "duration"]);
    assert!(select(&t, "id,nope", &defaults).is_err());
}

#[test]
fn cells_are_formatted_for_reading() {
    let none = |_: &str| None;
    assert_eq!(
        format_cell(Resource::Jobs, "artifacts_size", &json!(1536), &none),
        "1.5 KiB"
    );
    assert_eq!(
        format_cell(Resource::Jobs, "duration", &json!(133), &none),
        "2m13s"
    );
    assert_eq!(
        format_cell(
            Resource::Jobs,
            "created_at",
            &json!("2026-10-21T10:00:00.123Z"),
            &none
        ),
        "2026-10-21 10:00"
    );
    assert_eq!(format_cell(Resource::Jobs, "id", &json!(7), &none), "#7");
    assert_eq!(format_cell(Resource::Mrs, "iid", &json!(7), &none), "!7");
    assert_eq!(
        format_cell(Resource::Branches, "protected", &json!(1), &none),
        "yes"
    );
    assert_eq!(
        format_cell(Resource::Branches, "protected", &json!(0), &none),
        ""
    );
    assert_eq!(
        format_cell(
            Resource::Branches,
            "commit_sha",
            &json!("0123456789abcdef"),
            &none
        ),
        "01234567"
    );
    assert_eq!(format_cell(Resource::Jobs, "user", &Value::Null, &none), "");
    let draft = |c: &str| (c == "draft").then(|| json!(1));
    assert_eq!(
        format_cell(Resource::Mrs, "title", &json!("Draft: Rework"), &draft),
        "Draft: Rework"
    );
    assert_eq!(
        format_cell(Resource::Mrs, "title", &json!("Rework"), &draft),
        "Draft: Rework"
    );
    let long = "word ".repeat(30);
    assert_eq!(
        format_cell(Resource::Issues, "title", &json!(long), &none)
            .chars()
            .count(),
        60
    );
}

#[test]
fn every_resource_has_a_name_and_valid_flag_columns() {
    for r in Resource::ALL {
        let s = r.spec();
        assert!(
            !s.sql.is_empty() && !s.columns.is_empty() && !s.sort.is_empty(),
            "{r:?}"
        );
        assert!(!r.name().is_empty());
        assert_eq!(r.to_possible_value().unwrap().get_name(), r.name());
    }
}
