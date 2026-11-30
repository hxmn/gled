//! `gled remove artifacts|packages --older-than`: select, preview and delete (plan 0010, ADR-0009).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use globset::{Glob, GlobMatcher};
use serde::Serialize;
use serde_json::Value;

use crate::api::Client;
use crate::api::endpoints::write as w;
use crate::store::Store;

fn ts(v: &Value, k: &str) -> Option<jiff::Timestamp> {
    v.get(k)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

fn glob(p: Option<&str>) -> Result<Option<GlobMatcher>, String> {
    p.map(|g| {
        Glob::new(g)
            .map(|g| g.compile_matcher())
            .map_err(|e| format!("invalid glob {g:?}: {e}"))
    })
    .transpose()
}

/// Artifact selection options.
#[derive(Debug, Clone)]
pub struct ArtifactOpts {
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
pub fn select_artifacts(jobs: &[Value], opts: &ArtifactOpts) -> Result<ArtifactSelection, String> {
    let ref_glob = glob(opts.ref_glob.as_deref())?;
    let job_glob = glob(opts.job_glob.as_deref())?;
    // Latest successful pipeline per ref.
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
        let when = ts(j, "finished_at").or_else(|| ts(j, "created_at"));
        let Some(when) = when else { continue };
        if when >= opts.cutoff {
            continue;
        }
        let git_ref = j["ref"].as_str().unwrap_or_default().to_string();
        let name = j["name"].as_str().unwrap_or_default().to_string();
        if ref_glob.as_ref().is_some_and(|g| !g.is_match(&git_ref))
            || job_glob.as_ref().is_some_and(|g| !g.is_match(&name))
        {
            continue;
        }
        let pipeline_id = j["pipeline"]["id"].as_i64().unwrap_or_default();
        let size = artifact_size(j);
        let pref = j["pipeline"]["ref"].as_str().unwrap_or(&git_ref);
        if opts.keep_latest_per_ref && latest.get(pref) == Some(&pipeline_id) {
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
pub struct PackageOpts {
    pub cutoff: jiff::Timestamp,
    pub keep_latest: usize,
    pub name_glob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackageCandidate {
    pub package_id: i64,
    pub name: String,
    pub version: String,
    pub package_type: String,
    pub created_at: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PackageSelection {
    pub candidates: Vec<PackageCandidate>,
    /// Versions kept by `--keep-latest`.
    pub kept_latest: usize,
}

/// Pick package versions to delete (sizes are filled in later from package files).
pub fn select_packages(pkgs: &[Value], opts: &PackageOpts) -> Result<PackageSelection, String> {
    let name_glob = glob(opts.name_glob.as_deref())?;
    let mut groups: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
    for p in pkgs {
        let name = p["name"].as_str().unwrap_or_default().to_string();
        if name_glob.as_ref().is_some_and(|g| !g.is_match(&name)) {
            continue;
        }
        let ty = p["package_type"].as_str().unwrap_or_default().to_string();
        groups.entry((ty, name)).or_default().push(p);
    }
    let mut sel = PackageSelection::default();
    for ((ty, name), mut versions) in groups {
        versions.sort_by_key(|p| std::cmp::Reverse((ts(p, "created_at"), p["id"].as_i64())));
        for (i, p) in versions.iter().enumerate() {
            if i < opts.keep_latest {
                sel.kept_latest += 1;
                continue;
            }
            let Some(created) = ts(p, "created_at") else {
                continue;
            };
            if created >= opts.cutoff {
                continue;
            }
            sel.candidates.push(PackageCandidate {
                package_id: p["id"].as_i64().unwrap_or_default(),
                name: name.clone(),
                version: p["version"].as_str().unwrap_or_default().to_string(),
                package_type: ty.clone(),
                created_at: created.to_string(),
                size: 0,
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
    pub failed: Vec<(i64, String)>,
}

fn oplog(store: &Store, entity: &str, request: &str, result: &str) {
    let _ = store.conn().execute(
        "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'remove', ?2, ?3, ?4)",
        rusqlite::params![jiff::Timestamp::now().to_string(), entity, request, result],
    );
}

/// Called once per finished item, so the CLI can show progress.
pub type OnItem<'a> = &'a (dyn Fn() + Sync);

/// Delete `(id, size, request)` items concurrently, logging each and calling `on_item` as each
/// one finishes (deleted, skipped or failed).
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
    pid: u64,
    c: &[ArtifactCandidate],
    on_item: OnItem<'_>,
) -> Deleted {
    let items = c
        .iter()
        .map(|a| (a.job_id, a.size, w::delete_job_artifacts(pid, a.job_id)))
        .collect();
    let (out, ok) = delete_all(client, store, "artifacts", items, on_item).await;
    for id in ok {
        let _ = store.conn().execute(
            "DELETE FROM job_artifacts WHERE job_id = ?1 AND file_type <> 'trace'",
            [id],
        );
        let _ = store.conn().execute(
            "UPDATE jobs SET artifacts_size = (SELECT COALESCE(SUM(size), 0) FROM job_artifacts WHERE job_id = ?1 AND file_type <> 'trace') WHERE id = ?1",
            [id],
        );
    }
    out
}

pub async fn delete_packages(
    client: &Client,
    store: &Store,
    pid: u64,
    c: &[PackageCandidate],
    on_item: OnItem<'_>,
) -> Deleted {
    let items = c
        .iter()
        .map(|p| (p.package_id, p.size, w::delete_package(pid, p.package_id)))
        .collect();
    let (out, ok) = delete_all(client, store, "package", items, on_item).await;
    for id in ok {
        let _ = store
            .conn()
            .execute("DELETE FROM packages WHERE id = ?1", [id]);
    }
    out
}

/// Package sizes recorded by the last `gled pull` (sum of the package's file sizes), by id.
pub fn local_package_sizes(store: &Store) -> crate::store::Result<HashMap<i64, u64>> {
    let mut stmt = store
        .conn()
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

/// Fill in package sizes: from `known` when present, otherwise from the package's files (one
/// paginated request each, run concurrently and bounded by the client's per-host limit).
/// Calls `on_item` once per package.
pub async fn package_sizes(
    client: &Client,
    pid: u64,
    c: &mut [PackageCandidate],
    known: &HashMap<i64, u64>,
    on_item: OnItem<'_>,
) -> crate::api::Result<SizeSource> {
    let mut src = SizeSource::default();
    let mut set = tokio::task::JoinSet::new();
    for (idx, p) in c.iter_mut().enumerate() {
        if let Some(&size) = known.get(&p.package_id) {
            p.size = size;
            src.local += 1;
            on_item();
            continue;
        }
        let client = client.clone();
        let req = crate::api::endpoints::data::package_files(pid, p.package_id);
        set.spawn(async move { (idx, client.pager(req).all().await) });
    }
    while let Some(joined) = set.join_next().await {
        // A panicked task is a bug in this module; report it as size 0 instead of aborting.
        let Ok((idx, files)) = joined else {
            on_item();
            continue;
        };
        c[idx].size = files?.iter().filter_map(|f| f["size"].as_u64()).sum();
        src.fetched += 1;
        on_item();
    }
    Ok(src)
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
    fn artifact_selection_rules() {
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
            ), // latest success on main
            job(
                3,
                "test",
                "main",
                20,
                "success",
                "2026-09-10T00:00:00Z",
                &[("trace", 5)],
            ), // trace only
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
            ), // too new
            json!({"id": 6, "name": "x", "ref": "main", "finished_at": null, "created_at": "2026-08-01T00:00:00Z",
                   "pipeline": {"id": 5, "ref": "main", "status": "failed"}, "artifacts": [{"file_type": "junit", "size": 9}]}),
        ];
        let opts = ArtifactOpts {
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

        let all = ArtifactOpts {
            keep_latest_per_ref: false,
            ..opts.clone()
        };
        assert_eq!(select_artifacts(&jobs, &all).unwrap().candidates.len(), 4);
        let feat = ArtifactOpts {
            ref_glob: Some("feat*".into()),
            ..opts.clone()
        };
        assert_eq!(select_artifacts(&jobs, &feat).unwrap().candidates.len(), 1);
        let tests = ArtifactOpts {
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
    fn package_selection_rules() {
        let p = |id: i64, name: &str, ty: &str, v: &str, at: &str| json!({"id": id, "name": name, "package_type": ty, "version": v, "created_at": at});
        let pkgs = vec![
            p(1, "tool", "generic", "1.0", "2026-08-01T00:00:00Z"),
            p(2, "tool", "generic", "1.1", "2026-09-01T00:00:00Z"),
            p(3, "tool", "generic", "1.2", "2026-10-10T00:00:00Z"), // newest: kept
            p(4, "tool", "npm", "1.0", "2026-08-01T00:00:00Z"),     // other type: own group, kept
            p(5, "lib", "generic", "0.1", "2026-08-01T00:00:00Z"),
        ];
        let opts = PackageOpts {
            cutoff: cutoff(),
            keep_latest: 1,
            name_glob: None,
        };
        let s = select_packages(&pkgs, &opts).unwrap();
        let ids: BTreeSet<i64> = s.candidates.iter().map(|c| c.package_id).collect();
        assert_eq!(ids, BTreeSet::from([1, 2]));
        assert_eq!(s.kept_latest, 3);
        let none_kept = PackageOpts {
            keep_latest: 0,
            ..opts.clone()
        };
        assert_eq!(
            select_packages(&pkgs, &none_kept).unwrap().candidates.len(),
            4
        );
        let lib = PackageOpts {
            keep_latest: 0,
            name_glob: Some("lib".into()),
            ..opts
        };
        assert_eq!(select_packages(&pkgs, &lib).unwrap().candidates.len(), 1);
    }
}
