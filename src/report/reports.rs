//! The built-in reports (PLAN-0011). Each returns named tables built on the `v_*` views.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{Table, median, number, percentile, query};
use crate::store::{Result, Store};

/// Report options.
#[derive(Debug, Clone)]
pub struct ReportOptions {
    /// RFC 3339 lower bound for the period.
    pub since: String,
    /// `ci` only: restrict to one ref.
    pub git_ref: Option<String>,
}

#[derive(Default)]
struct Tally {
    runs: i64,
    ok: i64,
    bad: i64,
    durations: Vec<f64>,
    queued: Vec<f64>,
}

impl Tally {
    fn add(&mut self, status: Option<&str>, duration: Option<f64>, queued: Option<f64>) {
        self.runs += 1;
        match status {
            Some("success") => self.ok += 1,
            Some("failed") => self.bad += 1,
            _ => {}
        }
        self.durations.extend(duration);
        self.queued.extend(queued);
    }

    fn rate(&self, of_success: bool) -> Option<f64> {
        let done = self.ok + self.bad;
        (done > 0).then_some(if of_success { self.ok } else { self.bad } as f64 / done as f64)
    }
}

fn float_at(value: &Value) -> Option<f64> {
    value.as_f64()
}

/// `mr-flow`: merge speed and review latency per week, open MRs, reviewer load.
pub fn mr_flow(store: &Store, options: &ReportOptions) -> Result<Vec<Table>> {
    let rows = query(
        store,
        "",
        "SELECT strftime('%Y-W%W', merged_at) AS week, hours_to_merge, hours_to_first_review
         FROM v_mr_flow WHERE merged_at IS NOT NULL AND julianday(merged_at) >= julianday(?1)
         ORDER BY merged_at",
        &[&options.since],
    )?;
    let mut by_week: BTreeMap<String, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for r in &rows.rows {
        let e = by_week
            .entry(r[0].as_str().unwrap_or_default().to_string())
            .or_default();
        if let Some(h) = float_at(&r[1]) {
            e.0.push(h);
        }
        if let Some(h) = float_at(&r[2]) {
            e.1.push(h);
        }
    }
    let mut weekly = Table::new(
        "weekly",
        &[
            "week",
            "merged",
            "median_hours_to_merge",
            "p90_hours_to_merge",
            "median_hours_to_first_review",
        ],
    );
    for (week, (merge, review)) in by_week {
        weekly.rows.push(vec![
            Value::from(week),
            Value::from(merge.len()),
            number(median(&merge)),
            number(percentile(&merge, 90.0)),
            number(median(&review)),
        ]);
    }
    let open = query(
        store,
        "open",
        "SELECT iid, title, author, reviewers,
                round(julianday('now') - julianday(created_at), 1) AS age_days,
                round(julianday('now') - julianday(updated_at), 1) AS idle_days,
                CASE WHEN julianday('now') - julianday(updated_at) > 14 THEN 'stale' ELSE '' END AS stale
         FROM v_merge_requests WHERE state = 'opened' ORDER BY idle_days DESC",
        &[],
    )?;
    let reviewers = query(
        store,
        "reviewers",
        "SELECT u.username AS reviewer, count(*) AS open_mrs
         FROM mr_reviewers r
         JOIN merge_requests m ON m.id = r.mr_id
         JOIN users u ON u.id = r.user_id
         WHERE m.state = 'opened' AND m.deleted_at IS NULL
         GROUP BY u.username ORDER BY open_mrs DESC, reviewer",
        &[],
    )?;
    Ok(vec![weekly, open, reviewers])
}

/// `issues`: opened/closed per week, age of open issues, open issues per label.
pub fn issues(store: &Store, options: &ReportOptions) -> Result<Vec<Table>> {
    let opened = query(
        store,
        "",
        "SELECT strftime('%Y-W%W', created_at), count(*) FROM v_issues
         WHERE julianday(created_at) >= julianday(?1) GROUP BY 1",
        &[&options.since],
    )?;
    let closed = query(
        store,
        "",
        "SELECT strftime('%Y-W%W', closed_at), count(*) FROM v_issues
         WHERE closed_at IS NOT NULL AND julianday(closed_at) >= julianday(?1) GROUP BY 1",
        &[&options.since],
    )?;
    let mut weeks: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for r in &opened.rows {
        weeks
            .entry(r[0].as_str().unwrap_or_default().into())
            .or_default()
            .0 = r[1].as_i64().unwrap_or(0);
    }
    for r in &closed.rows {
        weeks
            .entry(r[0].as_str().unwrap_or_default().into())
            .or_default()
            .1 = r[1].as_i64().unwrap_or(0);
    }
    let mut weekly = Table::new("weekly", &["week", "opened", "closed"]);
    for (w, (a, b)) in weeks {
        weekly
            .rows
            .push(vec![Value::from(w), Value::from(a), Value::from(b)]);
    }
    let age = query(
        store,
        "open_age",
        "SELECT CASE WHEN age_days < 7 THEN '<7d' WHEN age_days < 30 THEN '7-30d'
                     WHEN age_days < 90 THEN '30-90d' ELSE '>90d' END AS bucket,
                count(*) AS issues
         FROM v_issues WHERE state = 'opened'
         GROUP BY bucket
         ORDER BY CASE bucket WHEN '<7d' THEN 1 WHEN '7-30d' THEN 2 WHEN '30-90d' THEN 3 ELSE 4 END",
        &[],
    )?;
    let labels = query(
        store,
        "labels",
        "SELECT l.label, count(*) AS open_issues
         FROM issue_labels l JOIN issues i ON i.id = l.issue_id
         WHERE i.state = 'opened' AND i.deleted_at IS NULL
         GROUP BY l.label ORDER BY open_issues DESC, l.label",
        &[],
    )?;
    Ok(vec![weekly, age, labels])
}

/// `ci`: pipeline health per week, per-job failure rates and durations, flaky jobs, stages.
pub fn ci(store: &Store, options: &ReportOptions) -> Result<Vec<Table>> {
    let r = options.git_ref.clone().unwrap_or_default();
    let pipes = query(
        store,
        "",
        "SELECT strftime('%Y-W%W', created_at), status, duration FROM v_pipelines
         WHERE julianday(created_at) >= julianday(?1) AND (?2 = '' OR ref = ?2)",
        &[&options.since, &r],
    )?;
    let mut by_week: BTreeMap<String, Tally> = BTreeMap::new();
    for row in &pipes.rows {
        by_week
            .entry(row[0].as_str().unwrap_or_default().into())
            .or_default()
            .add(row[1].as_str(), float_at(&row[2]), None);
    }
    let mut weekly = Table::new(
        "weekly",
        &[
            "week",
            "pipelines",
            "success",
            "failed",
            "success_rate",
            "median_duration_s",
            "p90_duration_s",
        ],
    );
    for (w, a) in by_week {
        weekly.rows.push(vec![
            Value::from(w),
            Value::from(a.runs),
            Value::from(a.ok),
            Value::from(a.bad),
            number(a.rate(true)),
            number(median(&a.durations)),
            number(percentile(&a.durations, 90.0)),
        ]);
    }
    let jobs_raw = query(
        store,
        "",
        "SELECT name, status, duration, queued_duration FROM v_jobs
         WHERE kind = 'build' AND julianday(created_at) >= julianday(?1) AND (?2 = '' OR ref = ?2)",
        &[&options.since, &r],
    )?;
    let mut by_job: BTreeMap<String, Tally> = BTreeMap::new();
    for row in &jobs_raw.rows {
        by_job
            .entry(row[0].as_str().unwrap_or_default().into())
            .or_default()
            .add(row[1].as_str(), float_at(&row[2]), float_at(&row[3]));
    }
    let mut jobs = Table::new(
        "jobs",
        &[
            "job",
            "runs",
            "failed",
            "failure_rate",
            "median_duration_s",
            "median_queued_s",
        ],
    );
    let mut job_rows: Vec<_> = by_job.into_iter().collect();
    job_rows.sort_by(|a, b| b.1.bad.cmp(&a.1.bad).then(a.0.cmp(&b.0)));
    for (name, a) in job_rows {
        jobs.rows.push(vec![
            Value::from(name),
            Value::from(a.runs),
            Value::from(a.bad),
            number(a.rate(false)),
            number(median(&a.durations)),
            number(median(&a.queued)),
        ]);
    }
    let flaky = query(
        store,
        "flaky",
        "SELECT j.name AS job, count(DISTINCT j.sha) AS flaky_commits
         FROM v_jobs j
         WHERE j.kind = 'build' AND j.status = 'failed' AND julianday(j.created_at) >= julianday(?1)
           AND (?2 = '' OR j.ref = ?2)
           AND EXISTS (SELECT 1 FROM v_jobs k WHERE k.sha = j.sha AND k.name = j.name AND k.status = 'success'
                       AND julianday(k.created_at) >= julianday(j.created_at))
         GROUP BY j.name ORDER BY flaky_commits DESC, job",
        &[&options.since, &r],
    )?;
    let stages = query(
        store,
        "stages",
        "SELECT stage, count(*) AS jobs, round(avg(duration), 1) AS avg_duration_s,
                round(max(duration), 1) AS max_duration_s
         FROM v_jobs WHERE kind = 'build' AND duration IS NOT NULL
           AND julianday(created_at) >= julianday(?1) AND (?2 = '' OR ref = ?2)
         GROUP BY stage ORDER BY avg_duration_s DESC",
        &[&options.since, &r],
    )?;
    Ok(vec![weekly, jobs, flaky, stages])
}

/// `storage`: artifact and package bytes by age/job/ref/name, and what cleanup would free.
pub fn storage(store: &Store, _options: &ReportOptions) -> Result<Vec<Table>> {
    let by_age = query(
        store,
        "artifacts_by_age",
        "SELECT CASE WHEN age_days < 7 THEN '0-7d' WHEN age_days < 30 THEN '7-30d'
                     WHEN age_days < 90 THEN '30-90d' ELSE '>90d' END AS age,
                count(DISTINCT job_id) AS jobs, sum(size) AS bytes
         FROM v_artifacts GROUP BY age
         ORDER BY CASE age WHEN '0-7d' THEN 1 WHEN '7-30d' THEN 2 WHEN '30-90d' THEN 3 ELSE 4 END",
        &[],
    )?;
    let by_job = query(
        store,
        "artifacts_by_job",
        "SELECT job, count(DISTINCT job_id) AS jobs, sum(size) AS bytes FROM v_artifacts
         GROUP BY job ORDER BY bytes DESC, job LIMIT 20",
        &[],
    )?;
    let by_ref = query(
        store,
        "artifacts_by_ref",
        "SELECT ref, count(DISTINCT job_id) AS jobs, sum(size) AS bytes FROM v_artifacts
         GROUP BY ref ORDER BY bytes DESC, ref LIMIT 20",
        &[],
    )?;
    let pkgs = query(
        store,
        "packages_by_name",
        "SELECT package_type, name, count(*) AS versions, sum(size) AS bytes FROM v_packages
         GROUP BY package_type, name ORDER BY bytes DESC, name",
        &[],
    )?;
    let mut free = Table::new(
        "would_free",
        &[
            "older_than",
            "artifact_jobs",
            "artifact_bytes",
            "package_versions",
            "package_bytes",
            "note",
        ],
    );
    for days in [7, 30, 90] {
        let a = query(
            store,
            "",
            "SELECT count(DISTINCT job_id), COALESCE(sum(size), 0) FROM v_artifacts WHERE age_days > ?1",
            &[&days],
        )?;
        let p = query(
            store,
            "",
            "SELECT count(*), COALESCE(sum(size), 0) FROM v_packages WHERE age_days > ?1",
            &[&days],
        )?;
        free.rows.push(vec![
            Value::from(format!("{days}d")),
            a.rows[0][0].clone(),
            a.rows[0][1].clone(),
            p.rows[0][0].clone(),
            p.rows[0][1].clone(),
            Value::from("upper bound: ignores keep-latest rules"),
        ]);
    }
    Ok(vec![by_age, by_job, by_ref, pkgs, free])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mirror;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        (dir, st)
    }

    fn options() -> ReportOptions {
        ReportOptions {
            since: "2026-01-01T00:00:00Z".into(),
            git_ref: None,
        }
    }

    #[test]
    fn mr_flow_measures_review_and_merge_times() {
        let (_d, st) = store();
        let c = st.connection();
        mirror::upsert_users(
            c,
            &[
                json!({"id": 1, "username": "alice"}),
                json!({"id": 2, "username": "bob"}),
            ],
        )
        .unwrap();
        mirror::upsert_mr(c, &json!({"id": 11, "iid": 1, "title": "a", "state": "merged", "author": {"id": 1},
            "created_at": "2026-03-02T00:00:00Z", "merged_at": "2026-03-02T10:00:00Z", "updated_at": "2026-03-02T10:00:00Z",
            "reviewers": [{"id": 2}]})).unwrap();
        mirror::upsert_mr(c, &json!({"id": 12, "iid": 2, "title": "b", "state": "merged", "author": {"id": 1},
            "created_at": "2026-03-03T00:00:00Z", "merged_at": "2026-03-04T06:00:00Z", "updated_at": "2026-03-04T06:00:00Z"})).unwrap();
        mirror::upsert_mr(c, &json!({"id": 13, "iid": 3, "title": "c", "state": "opened", "author": {"id": 1},
            "created_at": "2026-03-05T00:00:00Z", "updated_at": "2026-03-05T00:00:00Z", "reviewers": [{"id": 2}]})).unwrap();
        mirror::replace_discussions(c, mirror::Noteable::MergeRequest, 1, &[json!({"id": "d1", "notes": [
            {"id": 1, "author": {"id": 1}, "body": "self", "system": false, "created_at": "2026-03-02T01:00:00Z"},
            {"id": 2, "author": {"id": 2}, "body": "review", "system": false, "created_at": "2026-03-02T02:00:00Z"},
            {"id": 3, "author": {"id": 2}, "body": "sys", "system": true, "created_at": "2026-03-02T00:30:00Z"}
        ]})]).unwrap();
        let t = mr_flow(&st, &options()).unwrap();
        assert_eq!(t[0].rows.len(), 1, "{:?}", t[0]);
        let w = &t[0].rows[0];
        assert_eq!(w[1], json!(2));
        assert_eq!(w[2], json!(20.0));
        assert_eq!(w[3], json!(30.0));
        assert_eq!(w[4], json!(2.0));
        assert_eq!(t[1].rows.len(), 1);
        assert_eq!(t[2].rows, vec![vec![json!("bob"), json!(1)]]);
    }

    #[test]
    fn ci_report_finds_flaky_jobs_and_success_rates() {
        let (_d, st) = store();
        let c = st.connection();
        for (id, sha, status, dur) in [
            (1, "aaa", "failed", 100),
            (2, "aaa", "success", 50),
            (3, "bbb", "success", 70),
        ] {
            mirror::upsert_pipeline(
                c,
                &json!({"id": id, "sha": sha, "ref": "main", "status": status, "duration": dur,
                "created_at": format!("2026-03-0{id}T00:00:00Z")}),
                false,
            )
            .unwrap();
            mirror::replace_jobs(
                c,
                id,
                "build",
                &[
                    json!({"id": id * 10, "name": "test", "stage": "test", "status": status,
                "duration": dur as f64, "created_at": format!("2026-03-0{id}T00:00:00Z")}),
                ],
            )
            .unwrap();
        }
        let t = ci(&st, &options()).unwrap();
        let total: i64 = t[0].rows.iter().map(|r| r[1].as_i64().unwrap()).sum();
        assert_eq!(total, 3);
        assert_eq!(t[1].rows[0][0], json!("test"));
        assert_eq!(t[1].rows[0][2], json!(1));
        assert_eq!(t[1].rows[0][3], json!(0.33));
        assert_eq!(t[2].rows, vec![vec![json!("test"), json!(1)]]);
        let only_dev = ReportOptions {
            git_ref: Some("dev".into()),
            ..options()
        };
        assert!(ci(&st, &only_dev).unwrap()[0].rows.is_empty());
    }

    #[test]
    fn storage_report_sums_artifact_sizes() {
        let (_d, st) = store();
        let c = st.connection();
        mirror::replace_jobs(c, 1, "build", &[
            json!({"id": 1, "name": "build", "ref": "main", "finished_at": "2020-01-01T00:00:00Z",
                   "artifacts": [{"file_type": "archive", "filename": "a.zip", "size": 1000}, {"file_type": "trace", "filename": "job.log", "size": 5}]}),
        ]).unwrap();
        let t = storage(&st, &options()).unwrap();
        assert_eq!(t[0].rows, vec![vec![json!(">90d"), json!(1), json!(1000)]]);
        assert_eq!(t[4].rows[0][2], json!(1000));
    }
}
