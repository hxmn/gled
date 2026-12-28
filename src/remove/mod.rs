//! `gled remove artifacts|packages --older-than`: select, preview and delete (PLAN-0010, ADR-0009).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use globset::{Glob, GlobMatcher};
use serde::Serialize;
use serde_json::Value;

use crate::api::Client;
use crate::api::endpoints::write as w;
use crate::store::Store;

fn time_at(value: &Value, key: &str) -> Option<jiff::Timestamp> {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

fn glob(pattern: Option<&str>) -> Result<Option<GlobMatcher>, String> {
    pattern
        .map(|g| {
            Glob::new(g)
                .map(|g| g.compile_matcher())
                .map_err(|e| format!("invalid glob {g:?}: {e}"))
        })
        .transpose()
}

struct RefFilter {
    matcher: GlobMatcher,
    negate: bool,
}

impl RefFilter {
    fn new(pattern: Option<&str>) -> Result<Option<Self>, String> {
        let Some(p) = pattern else { return Ok(None) };
        let (negate, pat) = match p.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, p),
        };
        Ok(glob(Some(pat))?.map(|matcher| Self { matcher, negate }))
    }

    fn selects(&self, git_ref: Option<&str>) -> bool {
        let m = git_ref.is_some_and(|r| self.matcher.is_match(r));
        m != self.negate
    }
}

/// Artifact selection options.
#[derive(Debug, Clone)]
pub struct ArtifactOptions {
    pub cutoff: jiff::Timestamp,
    pub keep_latest_per_ref: bool,
    pub ref_glob: Option<String>,
    pub job_glob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ArtifactCandidate {
    pub job_id: i64,
    pub job: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub pipeline_id: i64,
    pub finished_at: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArtifactSelection {
    pub candidates: Vec<ArtifactCandidate>,
    /// Jobs kept because they belong to the latest successful pipeline of their ref.
    pub kept_latest: usize,
    pub kept_latest_size: u64,
}

fn artifact_size(job: &Value) -> u64 {
    job.get("artifacts")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|f| f.get("file_type").and_then(Value::as_str) != Some("trace"))
                .filter_map(|f| f.get("size").and_then(Value::as_u64))
                .sum()
        })
        .unwrap_or(0)
}

fn has_artifacts(job: &Value) -> bool {
    job.get("artifacts")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|f| f.get("file_type").and_then(Value::as_str) != Some("trace"))
        })
}

/// Pick the jobs whose artifacts should be deleted.
pub fn select_artifacts(
    jobs: &[Value],
    options: &ArtifactOptions,
) -> Result<ArtifactSelection, String> {
    let ref_glob = RefFilter::new(options.ref_glob.as_deref())?;
    let job_glob = glob(options.job_glob.as_deref())?;
    let mut latest: BTreeMap<String, i64> = BTreeMap::new();
    for j in jobs {
        let p = &j["pipeline"];
        if p["status"] == "success"
            && let (Some(r), Some(id)) = (p["ref"].as_str(), p["id"].as_i64())
        {
            let e = latest.entry(r.to_string()).or_insert(id);
            *e = (*e).max(id);
        }
    }
    let mut sel = ArtifactSelection::default();
    for j in jobs {
        if !has_artifacts(j) {
            continue;
        }
        let when = time_at(j, "finished_at").or_else(|| time_at(j, "created_at"));
        let Some(when) = when else { continue };
        if when >= options.cutoff {
            continue;
        }
        let git_ref = j["ref"].as_str().unwrap_or_default().to_string();
        let name = j["name"].as_str().unwrap_or_default().to_string();
        if ref_glob
            .as_ref()
            .is_some_and(|g| !g.selects(Some(&git_ref)))
            || job_glob.as_ref().is_some_and(|g| !g.is_match(&name))
        {
            continue;
        }
        let pipeline_id = j["pipeline"]["id"].as_i64().unwrap_or_default();
        let size = artifact_size(j);
        let pref = j["pipeline"]["ref"].as_str().unwrap_or(&git_ref);
        if options.keep_latest_per_ref && latest.get(pref) == Some(&pipeline_id) {
            sel.kept_latest += 1;
            sel.kept_latest_size += size;
            continue;
        }
        sel.candidates.push(ArtifactCandidate {
            job_id: j["id"].as_i64().unwrap_or_default(),
            job: name,
            git_ref,
            pipeline_id,
            finished_at: when.to_string(),
            size,
        });
    }
    Ok(sel)
}

/// Package selection options.
#[derive(Debug, Clone)]
pub struct PackageOptions {
    pub cutoff: jiff::Timestamp,
    pub keep_latest: usize,
    pub name_glob: Option<String>,
    /// Applied after `keep_latest`, so the newest versions are kept whatever their ref.
    pub ref_glob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackageCandidate {
    pub package_id: i64,
    pub name: String,
    pub version: String,
    pub package_type: String,
    pub created_at: String,
    pub size: u64,
    /// Ref of the pipeline that built it; `None` when published outside CI.
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PackageSelection {
    pub candidates: Vec<PackageCandidate>,
    /// Versions kept by `--keep-latest`.
    pub kept_latest: usize,
    /// Versions GitLab is already deleting (`pending_destruction`): never candidates, and not
    /// counted by `--keep-latest` (ADR-0019).
    pub already_pending: usize,
    /// Candidates dropped because GitLab answered 404 for their files: already gone.
    pub gone: Vec<PackageIssue>,
    /// Candidates whose size could not be read (other errors): still candidates, size 0.
    pub size_unknown: Vec<PackageIssue>,
}

/// A package version that could not be handled normally, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackageIssue {
    pub package_id: i64,
    pub name: String,
    pub version: String,
    pub status: String,
    pub error: String,
}

impl PackageSelection {
    /// Whether the preview has something to say beyond candidates and kept versions.
    pub fn has_notes(&self) -> bool {
        self.already_pending > 0 || !self.gone.is_empty() || !self.size_unknown.is_empty()
    }
}

impl PackageIssue {
    fn new(candidate: &PackageCandidate, error: String) -> Self {
        Self {
            package_id: candidate.package_id,
            name: candidate.name.clone(),
            version: candidate.version.clone(),
            status: candidate.status.clone(),
            error,
        }
    }
}

/// The ref of the pipeline that built a package: `pipeline.ref`, else the deprecated
/// `pipelines[0].ref`.
pub fn package_ref(package: &Value) -> Option<&str> {
    package
        .pointer("/pipeline/ref")
        .and_then(Value::as_str)
        .or_else(|| package.pointer("/pipelines/0/ref").and_then(Value::as_str))
}

/// Concatenate package listings, dropping repeated ids (first one wins).
pub fn merge_by_id(lists: Vec<Vec<Value>>) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    lists
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_i64().is_none_or(|id| seen.insert(id)))
        .collect()
}

/// Pick package versions to delete (sizes are filled in later from package files).
pub fn select_packages(
    packages: &[Value],
    options: &PackageOptions,
) -> Result<PackageSelection, String> {
    let name_glob = glob(options.name_glob.as_deref())?;
    let ref_glob = RefFilter::new(options.ref_glob.as_deref())?;
    let mut groups: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
    let mut sel = PackageSelection::default();
    for p in packages {
        let name = p["name"].as_str().unwrap_or_default().to_string();
        if name_glob.as_ref().is_some_and(|g| !g.is_match(&name)) {
            continue;
        }
        if p["status"] == "pending_destruction" {
            if ref_glob.as_ref().is_none_or(|g| g.selects(package_ref(p))) {
                sel.already_pending += 1;
            }
            continue;
        }
        let ty = p["package_type"].as_str().unwrap_or_default().to_string();
        groups.entry((ty, name)).or_default().push(p);
    }
    for ((ty, name), mut versions) in groups {
        versions.sort_by_key(|p| std::cmp::Reverse((time_at(p, "created_at"), p["id"].as_i64())));
        for (i, p) in versions.iter().enumerate() {
            if i < options.keep_latest {
                sel.kept_latest += 1;
                continue;
            }
            let Some(created) = time_at(p, "created_at") else {
                continue;
            };
            if created >= options.cutoff {
                continue;
            }
            let git_ref = package_ref(p);
            if ref_glob.as_ref().is_some_and(|g| !g.selects(git_ref)) {
                continue;
            }
            sel.candidates.push(PackageCandidate {
                package_id: p["id"].as_i64().unwrap_or_default(),
                name: name.clone(),
                version: p["version"].as_str().unwrap_or_default().to_string(),
                package_type: ty.clone(),
                created_at: created.to_string(),
                size: 0,
                git_ref: git_ref.map(str::to_string),
                status: p["status"].as_str().unwrap_or("default").to_string(),
            });
        }
    }
    Ok(sel)
}

/// Outcome of a deletion run.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Deleted {
    pub deleted: usize,
    pub freed: u64,
    /// `(id, reason)` for 403s (locked/protected).
    pub skipped: Vec<(i64, String)>,
    /// `(id, reason)` for 404s: already gone on the server (ADR-0019), not a failure.
    pub gone: Vec<(i64, String)>,
    pub failed: Vec<(i64, String)>,
}

fn oplog(store: &Store, entity: &str, request: &str, result: &str) {
    let _ = store.connection().execute(
        "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'remove', ?2, ?3, ?4)",
        rusqlite::params![jiff::Timestamp::now().to_string(), entity, request, result],
    );
}

/// Called once per finished item, so the CLI can show progress.
pub type OnItem<'a> = &'a (dyn Fn() + Sync);

async fn delete_all(
    client: &Client,
    store: &Store,
    kind: &str,
    items: Vec<(i64, u64, crate::api::Request)>,
    on_item: OnItem<'_>,
) -> (Deleted, BTreeSet<i64>) {
    let mut set = tokio::task::JoinSet::new();
    for (id, size, req) in items {
        let c = client.clone();
        let desc = format!("DELETE {kind} {id}");
        set.spawn(async move { (id, size, c.send(&req).await.map(|_| ()), desc) });
    }
    let mut out = Deleted::default();
    let mut ok = BTreeSet::new();
    while let Some(r) = set.join_next().await {
        on_item();
        let Ok((id, size, res, desc)) = r else {
            continue;
        };
        match res {
            Ok(()) => {
                oplog(store, &format!("{kind}:{id}"), &desc, "ok");
                out.deleted += 1;
                out.freed += size;
                ok.insert(id);
            }
            Err(e) if e.status().map(|s| s.as_u16()) == Some(403) => {
                oplog(
                    store,
                    &format!("{kind}:{id}"),
                    &desc,
                    &format!("skipped: {e}"),
                );
                out.skipped.push((id, e.to_string()));
            }
            Err(e) if e.is_not_found() => {
                oplog(store, &format!("{kind}:{id}"), &desc, &format!("gone: {e}"));
                out.gone.push((id, e.to_string()));
            }
            Err(e) => {
                oplog(
                    store,
                    &format!("{kind}:{id}"),
                    &desc,
                    &format!("error: {e}"),
                );
                out.failed.push((id, e.to_string()));
            }
        }
    }
    (out, ok)
}

pub async fn delete_artifacts(
    client: &Client,
    store: &Store,
    project_id: u64,
    candidates: &[ArtifactCandidate],
    on_item: OnItem<'_>,
) -> Deleted {
    let items = candidates
        .iter()
        .map(|a| {
            (
                a.job_id,
                a.size,
                w::delete_job_artifacts(project_id, a.job_id),
            )
        })
        .collect();
    let (out, ok) = delete_all(client, store, "artifacts", items, on_item).await;
    for id in ok {
        let _ = store.connection().execute(
            "DELETE FROM job_artifacts WHERE job_id = ?1 AND file_type <> 'trace'",
            [id],
        );
        let _ = store.connection().execute(
            "UPDATE jobs SET artifacts_size = (SELECT COALESCE(SUM(size), 0) FROM job_artifacts WHERE job_id = ?1 AND file_type <> 'trace') WHERE id = ?1",
            [id],
        );
    }
    out
}

pub async fn delete_packages(
    client: &Client,
    store: &Store,
    project_id: u64,
    candidates: &[PackageCandidate],
    on_item: OnItem<'_>,
) -> Deleted {
    let items = candidates
        .iter()
        .map(|p| {
            (
                p.package_id,
                p.size,
                w::delete_package(project_id, p.package_id),
            )
        })
        .collect();
    let (out, ok) = delete_all(client, store, "package", items, on_item).await;
    for id in ok {
        let _ = store
            .connection()
            .execute("DELETE FROM packages WHERE id = ?1", [id]);
    }
    out
}

/// Package sizes recorded by the last `gled pull` (sum of the package's file sizes), by id.
pub fn local_package_sizes(store: &Store) -> crate::store::Result<HashMap<i64, u64>> {
    let mut stmt = store
        .connection()
        .prepare("SELECT id, size FROM packages WHERE size IS NOT NULL")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, size) = row?;
        out.insert(id, u64::try_from(size).unwrap_or(0));
    }
    Ok(out)
}

/// Where the candidate sizes came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeSource {
    /// Taken from `known` (the local DB).
    pub local: usize,
    /// Fetched from the package files endpoint.
    pub fetched: usize,
}

/// Fill in candidate sizes: from `known` when present, otherwise from the package's files (one
/// paginated request each, run concurrently and bounded by the client's per-host limit).
/// Calls `on_item` once per candidate. Never fails (ADR-0019): a 404 moves the candidate to
/// `sel.gone`, any other error leaves its size at 0 and records it in `sel.size_unknown`.
pub async fn package_sizes(
    client: &Client,
    project_id: u64,
    selection: &mut PackageSelection,
    known: &HashMap<i64, u64>,
    on_item: OnItem<'_>,
) -> SizeSource {
    let mut src = SizeSource::default();
    let mut set = tokio::task::JoinSet::new();
    for (idx, p) in selection.candidates.iter_mut().enumerate() {
        if let Some(&size) = known.get(&p.package_id) {
            p.size = size;
            src.local += 1;
            on_item();
            continue;
        }
        let client = client.clone();
        let req = crate::api::endpoints::read::package_files(project_id, p.package_id);
        set.spawn(async move { (idx, client.pager(req).all().await) });
    }
    let mut gone = BTreeSet::new();
    while let Some(joined) = set.join_next().await {
        on_item();
        // A panicked task leaves the size unknown instead of ending the run (ADR-0019).
        let Ok((idx, files)) = joined else {
            continue;
        };
        let c = &mut selection.candidates[idx];
        match files {
            Ok(files) => {
                c.size = files.iter().filter_map(|f| f["size"].as_u64()).sum();
                src.fetched += 1;
            }
            Err(e) if e.is_not_found() => {
                selection.gone.push(PackageIssue::new(c, e.to_string()));
                gone.insert(idx);
            }
            Err(e) => selection
                .size_unknown
                .push(PackageIssue::new(c, e.to_string())),
        }
    }
    if !gone.is_empty() {
        let mut idx = 0;
        selection.candidates.retain(|_| {
            idx += 1;
            !gone.contains(&(idx - 1))
        });
    }
    selection.gone.sort_by_key(|g| g.package_id);
    selection.size_unknown.sort_by_key(|g| g.package_id);
    src
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(
        id: i64,
        name: &str,
        git_ref: &str,
        pipeline: i64,
        status: &str,
        finished: &str,
        files: &[(&str, u64)],
    ) -> Value {
        json!({
            "id": id, "name": name, "ref": git_ref, "finished_at": finished, "created_at": finished,
            "pipeline": {"id": pipeline, "ref": git_ref, "status": status},
            "artifacts": files.iter().map(|(t, s)| json!({"file_type": t, "size": s})).collect::<Vec<_>>(),
        })
    }

    fn cutoff() -> jiff::Timestamp {
        "2026-10-01T00:00:00Z".parse().unwrap()
    }

    #[test]
    fn artifacts_are_selected_by_age_and_latest_pipeline() {
        let jobs = vec![
            job(
                1,
                "build",
                "main",
                10,
                "success",
                "2026-09-01T00:00:00Z",
                &[("archive", 100), ("trace", 5)],
            ),
            job(
                2,
                "build",
                "main",
                20,
                "success",
                "2026-09-10T00:00:00Z",
                &[("archive", 200)],
            ),
            job(
                3,
                "test",
                "main",
                20,
                "success",
                "2026-09-10T00:00:00Z",
                &[("trace", 5)],
            ),
            job(
                4,
                "build",
                "feat",
                30,
                "failed",
                "2026-09-05T00:00:00Z",
                &[("archive", 50)],
            ),
            job(
                5,
                "build",
                "main",
                40,
                "failed",
                "2026-10-05T00:00:00Z",
                &[("archive", 70)],
            ),
            json!({"id": 6, "name": "x", "ref": "main", "finished_at": null, "created_at": "2026-08-01T00:00:00Z",
                   "pipeline": {"id": 5, "ref": "main", "status": "failed"}, "artifacts": [{"file_type": "junit", "size": 9}]}),
        ];
        let opts = ArtifactOptions {
            cutoff: cutoff(),
            keep_latest_per_ref: true,
            ref_glob: None,
            job_glob: None,
        };
        let s = select_artifacts(&jobs, &opts).unwrap();
        let ids: Vec<i64> = s.candidates.iter().map(|c| c.job_id).collect();
        assert_eq!(ids, [1, 4, 6]);
        assert_eq!(s.candidates[0].size, 100, "trace size excluded");
        assert_eq!((s.kept_latest, s.kept_latest_size), (1, 200));

        let all = ArtifactOptions {
            keep_latest_per_ref: false,
            ..opts.clone()
        };
        assert_eq!(select_artifacts(&jobs, &all).unwrap().candidates.len(), 4);
        let feat = ArtifactOptions {
            ref_glob: Some("feat*".into()),
            ..opts.clone()
        };
        assert_eq!(select_artifacts(&jobs, &feat).unwrap().candidates.len(), 1);
        let tests = ArtifactOptions {
            job_glob: Some("test".into()),
            ..opts
        };
        assert!(
            select_artifacts(&jobs, &tests)
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    #[test]
    fn packages_are_selected_by_age_and_latest_version() {
        let p = |id: i64, name: &str, ty: &str, v: &str, at: &str| json!({"id": id, "name": name, "package_type": ty, "version": v, "created_at": at});
        let pkgs = vec![
            p(1, "tool", "generic", "1.0", "2026-08-01T00:00:00Z"),
            p(2, "tool", "generic", "1.1", "2026-09-01T00:00:00Z"),
            p(3, "tool", "generic", "1.2", "2026-10-10T00:00:00Z"),
            p(4, "tool", "npm", "1.0", "2026-08-01T00:00:00Z"),
            p(5, "lib", "generic", "0.1", "2026-08-01T00:00:00Z"),
        ];
        let opts = PackageOptions {
            cutoff: cutoff(),
            keep_latest: 1,
            name_glob: None,
            ref_glob: None,
        };
        let s = select_packages(&pkgs, &opts).unwrap();
        let ids: BTreeSet<i64> = s.candidates.iter().map(|c| c.package_id).collect();
        assert_eq!(ids, BTreeSet::from([1, 2]));
        assert_eq!(s.kept_latest, 3);
        let none_kept = PackageOptions {
            keep_latest: 0,
            ..opts.clone()
        };
        assert_eq!(
            select_packages(&pkgs, &none_kept).unwrap().candidates.len(),
            4
        );
        let lib = PackageOptions {
            keep_latest: 0,
            name_glob: Some("lib".into()),
            ..opts
        };
        assert_eq!(select_packages(&pkgs, &lib).unwrap().candidates.len(), 1);
    }

    fn ids(selection: &PackageSelection) -> BTreeSet<i64> {
        selection.candidates.iter().map(|c| c.package_id).collect()
    }

    #[test]
    fn packages_are_filtered_by_pipeline_ref() {
        let p = |id: i64, at: &str, pipeline: Value| {
            let mut v = json!({"id": id, "name": "tool", "package_type": "generic",
                "version": format!("1.{id}"), "created_at": at, "status": "default"});
            if !pipeline.is_null() {
                v.as_object_mut()
                    .unwrap()
                    .extend(pipeline.as_object().unwrap().clone());
            }
            v
        };
        let pkgs = vec![
            p(
                1,
                "2026-08-01T00:00:00Z",
                json!({"pipeline": {"ref": "master"}}),
            ),
            p(
                2,
                "2026-08-02T00:00:00Z",
                json!({"pipeline": {"ref": "feature/a"}}),
            ),
            p(
                3,
                "2026-08-03T00:00:00Z",
                json!({"pipelines": [{"ref": "feature/b"}]}),
            ),
            p(4, "2026-08-04T00:00:00Z", Value::Null),
            p(
                5,
                "2026-08-05T00:00:00Z",
                json!({"pipeline": {"ref": "feature/c"}}),
            ),
        ];
        let opts = |r: Option<&str>| PackageOptions {
            cutoff: cutoff(),
            keep_latest: 1,
            name_glob: None,
            ref_glob: r.map(str::to_string),
        };
        let all = select_packages(&pkgs, &opts(None)).unwrap();
        assert_eq!(ids(&all), BTreeSet::from([1, 2, 3, 4]));
        let refs: Vec<Option<&str>> = all
            .candidates
            .iter()
            .map(|c| c.git_ref.as_deref())
            .collect();
        assert!(
            refs.contains(&Some("feature/b")),
            "pipelines[0].ref fallback"
        );
        assert!(refs.contains(&None));

        let feature = select_packages(&pkgs, &opts(Some("feature/*"))).unwrap();
        assert_eq!(
            ids(&feature),
            BTreeSet::from([2, 3]),
            "5 stays kept as newest"
        );
        assert_eq!(feature.kept_latest, 1);

        let not_master = select_packages(&pkgs, &opts(Some("!master"))).unwrap();
        assert_eq!(
            ids(&not_master),
            BTreeSet::from([2, 3, 4]),
            "refless packages included"
        );

        assert!(select_packages(&pkgs, &opts(Some("["))).is_err());
    }

    #[test]
    fn exclamation_mark_inverts_the_ref_filter() {
        let jobs = vec![
            job(
                1,
                "build",
                "main",
                10,
                "failed",
                "2026-08-01T00:00:00Z",
                &[("archive", 5)],
            ),
            job(
                2,
                "build",
                "dev",
                11,
                "failed",
                "2026-08-01T00:00:00Z",
                &[("archive", 5)],
            ),
        ];
        let opts = ArtifactOptions {
            cutoff: cutoff(),
            keep_latest_per_ref: false,
            ref_glob: Some("!main".into()),
            job_glob: None,
        };
        let s = select_artifacts(&jobs, &opts).unwrap();
        let ids: Vec<i64> = s.candidates.iter().map(|c| c.job_id).collect();
        assert_eq!(ids, [2]);
    }

    #[test]
    fn merge_by_id_drops_repeats() {
        let merged = merge_by_id(vec![
            vec![json!({"id": 1, "status": "default"}), json!({"id": 2})],
            vec![json!({"id": 1, "status": "hidden"}), json!({"id": 3})],
        ]);
        let ids: Vec<i64> = merged.iter().filter_map(|p| p["id"].as_i64()).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert_eq!(merged[0]["status"], "default", "first listing wins");
    }
}
