#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum>=2.0,<3"]
# ///
"""Throwaway GitLab CE for gled's e2e tests (ADR-0011).

scripts/e2e-gitlab.py up              start (or reuse) the container and wait for the API
scripts/e2e-gitlab.py token           create the admin PAT and write target/e2e/gitlab.env
scripts/e2e-gitlab.py seed            create the test group, projects and data (idempotent)
scripts/e2e-gitlab.py capture         save scrubbed responses as tests/fixtures/gitlab/web/*
scripts/e2e-gitlab.py status          show the container state and whether the API answers
scripts/e2e-gitlab.py runner          start a CI runner so pipelines produce artifacts
scripts/e2e-gitlab.py wait-pipelines  wait until gled-e2e/web has no unfinished pipelines
scripts/e2e-gitlab.py stop            stop the container (frees ~3 GB RAM; data kept)
scripts/e2e-gitlab.py down            remove the container and its volumes

Then: make e2e, or make e2e-all.

Env: GLED_E2E_IMAGE, GLED_E2E_RUNNER_IMAGE, GLED_E2E_PORT (default 8929).
"""

import json
import os
import shutil
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import quote

from plumbum import local

ROOT = Path(__file__).resolve().parent.parent
IMAGE = os.environ.get("GLED_E2E_IMAGE", "gitlab/gitlab-ce:18.11.13-ce.0")
RUNNER_IMAGE = os.environ.get("GLED_E2E_RUNNER_IMAGE", "gitlab/gitlab-runner:alpine-v18.11.4")
PORT = os.environ.get("GLED_E2E_PORT", "8929")
NAME = "gled-e2e-gitlab"
RUNNER = "gled-e2e-runner"
VOLUMES = {
    "gled-e2e-config": "/etc/gitlab",
    "gled-e2e-logs": "/var/log/gitlab",
    "gled-e2e-data": "/var/opt/gitlab",
}
URL = f"http://localhost:{PORT}"
TOKEN = f"glpat-gled-e2e-{1:020d}"
ENV_FILE = ROOT / "target/e2e/gitlab.env"
FIXTURES = ROOT / "tests/fixtures/gitlab/web"
PUBLIC_URL = "https://gitlab.example.com"
OMNIBUS_CONFIG = f"""
external_url '{URL}'
gitlab_rails['initial_root_password'] = 'Zt9qR4mW7xKp2Lv8Hs3n'
gitlab_rails['monitoring_whitelist'] = ['0.0.0.0/0']
puma['worker_processes'] = 0
sidekiq['concurrency'] = 5
prometheus_monitoring['enable'] = false
gitlab_kas['enable'] = false
registry['enable'] = false
gitlab_rails['usage_ping_enabled'] = false
"""
TOKEN_SCRIPT = f"""
u = User.find_by_username('root')
u.personal_access_tokens.where(name: 'gled-e2e').each(&:destroy)
t = u.personal_access_tokens.build(scopes: ['api', 'read_user', 'sudo', 'admin_mode'],
                                   name: 'gled-e2e', expires_at: 300.days.from_now)
t.set_token('{TOKEN}')
t.save!
puts 'token ok'
"""
CI_CONFIG = """\
stages: [build, test]
build:
  stage: build
  script: [echo build > out.txt]
  artifacts:
    paths: [out.txt]
    expire_in: 30 days
test:
  stage: test
  script: [echo test]
"""
PRIVATE_KEYS = {
    "email",
    "public_email",
    "commit_email",
    "author_email",
    "committer_email",
    "runners_token",
    "private_profile",
    "avatar_url",
}
UNFINISHED = {"pending", "running", "created"}
PAGE = "per_page=100"

docker = local["docker"]


class Failure(Exception):
    """A problem to report without a traceback."""


def request_api(method: str, path: str, body: bytes | None = None, kind: str = "") -> bytes:
    """The response body, also for HTTP errors: GitLab explains them in JSON."""
    headers = {"Authorization": f"Bearer {TOKEN}"}
    if kind:
        headers["Content-Type"] = kind
    request = urllib.request.Request(f"{URL}/api/v4/{path}", body, headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.read()
    except urllib.error.HTTPError as error:
        return error.read()


def api(method: str, path: str, body: dict | None = None):
    data = None if body is None else json.dumps(body).encode()
    text = request_api(method, path, data, "application/json")
    return json.loads(text) if text.strip() else None


def create(path: str, body: dict | None = None):
    """POST that must create something."""
    created = api("POST", path, body or {})
    if not isinstance(created, dict) or not ({"id", "iid", "name", "key", "slug"} & created.keys()):
        raise Failure(f"POST {path}: {created}")
    return created


def api_status() -> int:
    """The HTTP status of the version endpoint without a token, or 0 if nothing answers."""
    try:
        with urllib.request.urlopen(f"{URL}/api/v4/version", timeout=5) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code
    except OSError:
        return 0


def container_exists(name: str) -> bool:
    return name in docker("ps", "-a", "--format", "{{.Names}}").splitlines()


def web_id() -> int:
    return api("GET", f"projects/{quote('gled-e2e/web', safe='')}")["id"]


def up() -> None:
    if container_exists(NAME):
        docker("start", NAME)
    else:
        mounts = [part for name, path in VOLUMES.items() for part in ("-v", f"{name}:{path}")]
        docker[
            "run", "-d", "--name", NAME, "--hostname", "localhost", "-p", f"{PORT}:{PORT}",
            "--shm-size", "256m", *mounts, "-e", f"GITLAB_OMNIBUS_CONFIG={OMNIBUS_CONFIG}", IMAGE,
        ]()  # fmt: skip
    print(f"waiting for GitLab at {URL} (first boot takes several minutes)...", flush=True)
    for _ in range(180):
        if api_status() in (200, 401):
            print(f"GitLab is up ({URL})")
            return
        time.sleep(5)
    raise Failure(f"GitLab did not come up in time; see: docker logs {NAME}")


def token() -> None:
    print(docker("exec", NAME, "gitlab-rails", "runner", TOKEN_SCRIPT).strip())
    ENV_FILE.parent.mkdir(parents=True, exist_ok=True)
    ENV_FILE.write_text(f"GLED_E2E_URL={URL}\nGLED_E2E_TOKEN={TOKEN}\n")
    print(f"wrote {ENV_FILE}")


def ensure_group(path: str, name: str, parent: int | None = None) -> int:
    found = api("GET", f"groups/{quote(path, safe='')}")
    if "id" in found:
        return found["id"]
    body = {"name": name, "path": path.split("/")[-1], "visibility": "private"}
    if parent is not None:
        body["parent_id"] = parent
    return create("groups", body)["id"]


def ensure_project(path: str, namespace: int) -> int:
    found = api("GET", f"projects/{quote(path, safe='')}")
    if "id" in found:
        return found["id"]
    leaf = path.split("/")[-1]
    body = {
        "name": leaf,
        "path": leaf,
        "namespace_id": namespace,
        "initialize_with_readme": True,
        "visibility": "private",
    }
    return create("projects", body)["id"]


def commit_file(project: int, branch: str, path: str, content: str, message: str) -> None:
    body = {
        "branch": branch,
        "start_branch": "main",
        "commit_message": message,
        "actions": [{"action": "create", "file_path": path, "content": content}],
    }
    create(f"projects/{project}/repository/commits", body)


def open_mr(project: int, source: str, title: str, description: str, labels: str) -> int:
    body = {
        "source_branch": source,
        "target_branch": "main",
        "title": title,
        "description": description,
        "labels": labels,
        "assignee_ids": [1],
        "reviewer_ids": [1],
    }
    return create(f"projects/{project}/merge_requests", body)["iid"]


def upload_package(project: int, version: str, content: bytes) -> None:
    path = f"projects/{project}/packages/generic/tool/{version}/tool.txt"
    request_api("PUT", path, content, "application/octet-stream")


def merge_when_ready(project: int, iid: int) -> None:
    for _ in range(30):
        merged = api("PUT", f"projects/{project}/merge_requests/{iid}/merge", {})
        if merged.get("state") == "merged":
            return
        time.sleep(2)
    raise Failure(f"MR {iid} could not be merged: {merged}")


def seed_mrs(project: int, milestone: int) -> None:
    mrs = f"projects/{project}/merge_requests"
    commit_file(project, "feature/login", "login.md", "# Login", "Add login page")
    description = "Implements the login page.\n\n- [ ] form\n- [ ] validation"
    labels = "frontend,priority::high"
    login = open_mr(project, "feature/login", "Add login page", description, labels)
    api("PUT", f"{mrs}/{login}", {"milestone_id": milestone})
    thread = create(f"{mrs}/{login}/discussions", {"body": "Should this be async?"})["id"]
    reply = {"body": "Good point, will change."}
    create(f"{mrs}/{login}/discussions/{thread}/notes", reply)
    create(f"{mrs}/{login}/notes", {"body": "Looks good overall."})
    resolved = create(f"{mrs}/{login}/discussions", {"body": "Typo in the heading"})["id"]
    api("PUT", f"{mrs}/{login}/discussions/{resolved}?resolved=true")

    commit_file(project, "feature/draft", "draft.md", "wip", "WIP")
    open_mr(project, "feature/draft", "Draft: Rework settings", "Not ready yet.", "backend")

    commit_file(project, "feature/old", "old.md", "old", "Old idea")
    old = open_mr(project, "feature/old", "Abandoned idea", "Superseded.", "")
    api("PUT", f"{mrs}/{old}", {"state_event": "close"})

    commit_file(project, "feature/readme", "notes.md", "notes", "Add notes")
    readme = open_mr(project, "feature/readme", "Add notes file", "Small docs change.", "backend")
    merge_when_ready(project, readme)


def seed_issues(project: int, milestone: int) -> None:
    issues = f"projects/{project}/issues"
    crash = {
        "title": "Crash on start",
        "description": "Steps:\n1. start\n2. crash",
        "labels": "bug,priority::high",
        "assignee_ids": [1],
        "milestone_id": milestone,
    }
    iid = create(issues, crash)["iid"]
    create(f"{issues}/{iid}/notes", {"body": "I can reproduce this."})
    stale = {"title": "Update docs", "description": "Docs are stale.", "labels": "frontend"}
    iid = create(issues, stale)["iid"]
    api("PUT", f"{issues}/{iid}", {"state_event": "close"})
    secret = {"title": "Confidential report", "description": "secret", "confidential": True}
    create(issues, secret)


def seed_web(project: int) -> None:
    """Realistic data: labels, a milestone, MRs with threads, issues, wiki, CI, packages."""
    base = f"projects/{project}"
    if api("GET", f"{base}/labels?search=frontend"):
        print("gled-e2e/web already has seed data")
        return
    colors = {
        "frontend": "#428BCA",
        "backend": "#44AD8E",
        "priority::high": "#D9534F",
        "bug": "#FF0000",
    }
    for name, color in colors.items():
        create(f"{base}/labels", {"name": name, "color": color})
    release = {"title": "v1.0", "description": "First release", "due_date": "2027-01-31"}
    milestone = create(f"{base}/milestones", release)["id"]
    commit_file(project, "main", ".gitlab-ci.yml", CI_CONFIG, "Add CI")
    seed_mrs(project, milestone)
    seed_issues(project, milestone)

    home = {"title": "home", "content": "# Welcome\n\nProject wiki.", "format": "markdown"}
    create(f"{base}/wikis", home)
    setup = {"title": "docs/setup", "content": "Run `make`.", "format": "markdown"}
    create(f"{base}/wikis", setup)

    tag = {"tag_name": "v0.1.0", "ref": "main", "message": "First tag"}
    create(f"{base}/repository/tags", tag)
    notes = {"tag_name": "v0.1.0", "name": "v0.1.0", "description": "Initial release"}
    create(f"{base}/releases", notes)

    masked = {"key": "DEPLOY_TOKEN", "value": "s3cr3t-value-123", "masked": True}
    create(f"{base}/variables", {**masked, "protected": False})
    create(f"{base}/variables", {"key": "APP_ENV", "value": "staging"})
    staging = {"name": "staging", "external_url": "https://staging.example.com"}
    create(f"{base}/environments", staging)

    upload_package(project, "1.0.0", b"tool-binary-contents")
    upload_package(project, "1.1.0", b"tool-binary-contents-v2")
    print("seeded gled-e2e/web data")


def seed() -> None:
    group = ensure_group("gled-e2e", "gled e2e")
    backend = ensure_group("gled-e2e/backend", "backend", group)
    web = ensure_project("gled-e2e/web", group)
    ensure_project("gled-e2e/backend/api", backend)
    old = ensure_project("gled-e2e/old", group)
    api("POST", f"projects/{old}/archive")
    print("seeded group gled-e2e (web, backend/api, old [archived])")
    seed_web(web)


def scrub(value):
    """Drop personal and secret fields, and replace the local URL."""
    match value:
        case dict():
            return {k: scrub(v) for k, v in sorted(value.items()) if k not in PRIVATE_KEYS}
        case list():
            return [scrub(item) for item in value]
        case str():
            public_host = PUBLIC_URL.removeprefix("https://")
            return (
                value.replace(URL, PUBLIC_URL)
                .replace(f"localhost:{PORT}", public_host)
                .replace("http://localhost", PUBLIC_URL)
                .replace("git@localhost:", f"git@{public_host}:")
            )
        case _:
            return value


def capture_requests(project: int) -> dict[str, str]:
    """Fixture name -> API path of everything the integration tests serve."""
    base = f"projects/{project}"
    ordered = "order_by=updated_at&sort=asc"
    requests = {
        "metadata": "metadata",
        "user": "user",
        "project": base,
        "members_all": f"{base}/members/all?{PAGE}",
        "labels": f"{base}/labels?include_ancestor_groups=true&{PAGE}",
        "milestones": f"{base}/milestones?include_ancestors=true&{PAGE}",
        "branches": f"{base}/repository/branches?{PAGE}",
        "tags": f"{base}/repository/tags?{PAGE}",
        "protected_branches": f"{base}/protected_branches?{PAGE}",
        "protected_tags": f"{base}/protected_tags?{PAGE}",
        "releases": f"{base}/releases?{PAGE}",
        "merge_requests": f"{base}/merge_requests?state=all&{ordered}&{PAGE}",
        "issues": f"{base}/issues?state=all&{ordered}&{PAGE}",
    }
    for mr in api("GET", f"{base}/merge_requests?state=all&{PAGE}"):
        path = f"{base}/merge_requests/{mr['iid']}"
        requests[f"mr_{mr['iid']}_discussions"] = f"{path}/discussions?{PAGE}"
        requests[f"mr_{mr['iid']}_approvals"] = f"{path}/approvals"
    for issue in api("GET", f"{base}/issues?state=all&{PAGE}"):
        path = f"{base}/issues/{issue['iid']}/discussions?{PAGE}"
        requests[f"issue_{issue['iid']}_discussions"] = path
    requests["events_commented"] = f"{base}/events?action=commented&{PAGE}"
    requests["wikis"] = f"{base}/wikis?with_content=1"
    requests["pipelines"] = f"{base}/pipelines?{ordered}&{PAGE}"
    for pipeline in api("GET", f"{base}/pipelines?{PAGE}"):
        name, path = f"pipeline_{pipeline['id']}", f"{base}/pipelines/{pipeline['id']}"
        requests[name] = path
        requests[f"{name}_jobs"] = f"{path}/jobs?include_retried=true&{PAGE}"
        requests[f"{name}_bridges"] = f"{path}/bridges?{PAGE}"
    requests["environments"] = f"{base}/environments?{PAGE}"
    requests["deployments"] = f"{base}/deployments?{ordered}&{PAGE}"
    requests["pipeline_schedules"] = f"{base}/pipeline_schedules?{PAGE}"
    requests["variables"] = f"{base}/variables?{PAGE}"
    requests["packages"] = f"{base}/packages?{PAGE}"
    for package in api("GET", f"{base}/packages?{PAGE}"):
        path = f"{base}/packages/{package['id']}/package_files?{PAGE}"
        requests[f"package_{package['id']}_files"] = path
    return requests


def capture() -> None:
    """Fetch everything before replacing the fixtures, so a failure keeps the old ones."""
    requests = capture_requests(web_id())
    responses = {name: scrub(api("GET", path)) for name, path in requests.items()}
    shutil.rmtree(FIXTURES, ignore_errors=True)
    FIXTURES.mkdir(parents=True)
    for name, response in responses.items():
        text = json.dumps(response, indent=2, ensure_ascii=False)
        (FIXTURES / f"{name}.json").write_text(text + "\n")
    lines = [f"{path.split('?')[0]}\t{name}.json\n" for name, path in requests.items()]
    (FIXTURES / "manifest.tsv").write_text("".join(lines))
    print(f"captured {len(requests)} fixtures into {FIXTURES}")


def status() -> None:
    line = "{{.Names}}: {{.Status}} ({{.Image}})"
    print(docker("ps", "-a", "--filter", f"name=^{NAME}$", "--format", line).strip())
    print(f"API: HTTP {api_status()} at {URL}/api/v4/version")


def runner() -> None:
    """A shell-executor runner in GitLab's network namespace, so localhost:PORT resolves."""
    if container_exists(RUNNER):
        docker("start", RUNNER)
        print(f"runner {RUNNER} started")
        return
    body = {"runner_type": "instance_type", "run_untagged": True, "description": "gled-e2e"}
    created = api("POST", "user/runners", body)
    if "token" not in created:
        raise Failure("could not create a runner token")
    docker("run", "-d", "--name", RUNNER, "--network", f"container:{NAME}", RUNNER_IMAGE)
    docker[
        "exec", RUNNER, "gitlab-runner", "register", "--non-interactive", "--url", URL,
        "--token", created["token"], "--executor", "shell", "--name", "gled-e2e",
    ]()  # fmt: skip
    print(f"runner {RUNNER} registered")


def wait_pipelines() -> None:
    project = web_id()
    for _ in range(90):
        pipelines = api("GET", f"projects/{project}/pipelines?{PAGE}")
        if not any(pipeline["status"] in UNFINISHED for pipeline in pipelines):
            print("pipelines finished")
            return
        time.sleep(2)
    raise Failure("pipelines still running")


def stop() -> None:
    docker["stop", RUNNER].run(retcode=None)
    docker("stop", NAME)
    print(f"stopped {NAME} (data kept; `up` restarts it)")


def down() -> None:
    docker["rm", "-f", RUNNER].run(retcode=None)
    docker["rm", "-f", NAME].run(retcode=None)
    docker["volume", "rm", *VOLUMES].run(retcode=None)
    ENV_FILE.unlink(missing_ok=True)
    print(f"removed {NAME}")


COMMANDS = {
    "up": up,
    "token": token,
    "seed": seed,
    "capture": capture,
    "runner": runner,
    "wait-pipelines": wait_pipelines,
    "status": status,
    "stop": stop,
    "down": down,
}


def main() -> int:
    if len(sys.argv) != 2 or sys.argv[1] not in COMMANDS:
        print(f"usage: {sys.argv[0]} {'|'.join(COMMANDS)}", file=sys.stderr)
        return 2
    try:
        COMMANDS[sys.argv[1]]()
    except Failure as failure:
        print(failure, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
