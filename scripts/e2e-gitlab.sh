#!/usr/bin/env bash
# Throwaway GitLab CE for gled's e2e tests (ADR-0011).
#
#   scripts/e2e-gitlab.sh up       start (or reuse) the container and wait until it serves the API
#   scripts/e2e-gitlab.sh token    create the admin PAT and write target/e2e/gitlab.env
#   scripts/e2e-gitlab.sh seed     create the test group/projects/data (idempotent)
#   scripts/e2e-gitlab.sh capture  save scrubbed real responses as tests/fixtures/gitlab/web/*
#   scripts/e2e-gitlab.sh status   show container state and whether the API answers
#   scripts/e2e-gitlab.sh runner   start a CI runner (shell executor) so pipelines produce artifacts
#   scripts/e2e-gitlab.sh wait-pipelines   wait until gled-e2e/web has no pending/running pipelines
#   scripts/e2e-gitlab.sh stop     stop the container (frees ~3 GB RAM; data kept)
#   scripts/e2e-gitlab.sh down     remove the container and its volumes
#
# Then: GLED_E2E=1 cargo test --test e2e -- --ignored --test-threads=1
#
# Env: GLED_E2E_IMAGE (default gitlab/gitlab-ce:18.11.13-ce.0), GLED_E2E_PORT (default 8929).
set -euo pipefail

IMAGE=${GLED_E2E_IMAGE:-gitlab/gitlab-ce:18.11.13-ce.0}
PORT=${GLED_E2E_PORT:-8929}
NAME=gled-e2e-gitlab
RUNNER=gled-e2e-runner
RUNNER_IMAGE=${GLED_E2E_RUNNER_IMAGE:-gitlab/gitlab-runner:alpine-v18.11.4}
URL="http://localhost:${PORT}"
TOKEN="glpat-gled-e2e-$(printf '%020d' 1)"
ROOT=$(cd "$(dirname "$0")/.." && pwd)
ENV_FILE="$ROOT/target/e2e/gitlab.env"

api_code() { curl -s -o /dev/null -w '%{http_code}' -m 5 "$URL/api/v4/version" || true; }

up() {
  if docker ps -a --format '{{.Names}}' | grep -qx "$NAME"; then
    docker start "$NAME" >/dev/null
  else
    docker run -d --name "$NAME" --hostname localhost \
      -p "${PORT}:${PORT}" --shm-size 256m \
      -v gled-e2e-config:/etc/gitlab -v gled-e2e-logs:/var/log/gitlab -v gled-e2e-data:/var/opt/gitlab \
      -e GITLAB_OMNIBUS_CONFIG="external_url '${URL}'; \
        gitlab_rails['initial_root_password'] = 'Zt9qR4mW7xKp2Lv8Hs3n'; \
        gitlab_rails['monitoring_whitelist'] = ['0.0.0.0/0']; \
        puma['worker_processes'] = 0; \
        sidekiq['concurrency'] = 5; \
        prometheus_monitoring['enable'] = false; \
        gitlab_kas['enable'] = false; \
        registry['enable'] = false; \
        gitlab_rails['usage_ping_enabled'] = false;" \
      "$IMAGE" >/dev/null
  fi
  echo "waiting for GitLab at $URL (first boot takes several minutes)..."
  for _ in $(seq 1 180); do
    code=$(api_code)
    if [ "$code" = "401" ] || [ "$code" = "200" ]; then
      echo "GitLab is up ($URL)"
      return 0
    fi
    sleep 5
  done
  echo "GitLab did not come up in time; see: docker logs $NAME" >&2
  return 1
}

token() {
  docker exec "$NAME" gitlab-rails runner "
    u = User.find_by_username('root')
    u.personal_access_tokens.where(name: 'gled-e2e').each(&:destroy)
    t = u.personal_access_tokens.build(scopes: ['api', 'read_user', 'sudo', 'admin_mode'],
                                       name: 'gled-e2e', expires_at: 300.days.from_now)
    t.set_token('${TOKEN}')
    t.save!
    puts 'token ok'
  "
  mkdir -p "$(dirname "$ENV_FILE")"
  printf 'GLED_E2E_URL=%s\nGLED_E2E_TOKEN=%s\n' "$URL" "$TOKEN" > "$ENV_FILE"
  echo "wrote $ENV_FILE"
}

# --- seeding (idempotent) -----------------------------------------------------------------------
api() { # api METHOD PATH [JSON]
  curl -sS -X "$1" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    "$URL/api/v4/$2" ${3:+--data "$3"}
}
enc() { jq -rn --arg v "$1" '$v|@uri'; }
ensure_group() { # ensure_group PATH NAME [PARENT_ID] -> id
  local id
  id=$(api GET "groups/$(enc "$1")" | jq -r '.id // empty')
  if [ -z "$id" ]; then
    local leaf=${1##*/}
    id=$(api POST groups "$(jq -nc --arg n "$2" --arg p "$leaf" --arg parent "${3:-}" \
      '{name:$n, path:$p, visibility:"private"} + (if $parent != "" then {parent_id:($parent|tonumber)} else {} end)')" | jq -r .id)
  fi
  echo "$id"
}
ensure_project() { # ensure_project FULL_PATH NAMESPACE_ID -> id
  local id
  id=$(api GET "projects/$(enc "$1")" | jq -r '.id // empty')
  if [ -z "$id" ]; then
    local leaf=${1##*/}
    id=$(api POST projects "$(jq -nc --arg p "$leaf" --argjson ns "$2" \
      '{name:$p, path:$p, namespace_id:$ns, initialize_with_readme:true, visibility:"private"}')" | jq -r .id)
  fi
  echo "$id"
}

commit_file() { # commit_file PROJECT_ID BRANCH START_BRANCH PATH CONTENT MESSAGE
  api POST "projects/$1/repository/commits" "$(jq -nc --arg b "$2" --arg sb "$3" --arg f "$4" --arg c "$5" --arg m "$6" \
    '{branch:$b, start_branch:$sb, commit_message:$m, actions:[{action:"create", file_path:$f, content:$c}]}')" >/dev/null
}

open_mr() { # open_mr PROJECT_ID SOURCE TITLE DESCRIPTION LABELS -> iid
  api POST "projects/$1/merge_requests" "$(jq -nc --arg s "$2" --arg t "$3" --arg d "$4" --arg l "$5" \
    '{source_branch:$s, target_branch:"main", title:$t, description:$d, labels:$l, assignee_ids:[1], reviewer_ids:[1]}')" | jq -r .iid
}

# Realistic data for gled-e2e/web: labels, milestone, MRs (open/draft/closed/merged) with threads,
# issues with comments, wiki pages, tag + release, a CI pipeline, a generic package, a variable.
seed_web() {
  local p=$1
  if [ "$(api GET "projects/$p/labels?search=frontend" | jq length)" != "0" ]; then
    echo "gled-e2e/web already has seed data"; return 0
  fi
  for l in 'frontend:#428BCA' 'backend:#44AD8E' 'priority::high:#D9534F' 'bug:#FF0000'; do
    api POST "projects/$p/labels" "$(jq -nc --arg n "${l%:*}" --arg c "${l##*:}" '{name:$n, color:$c}')" >/dev/null
  done
  local ms
  ms=$(api POST "projects/$p/milestones" '{"title":"v1.0","description":"First release","due_date":"2027-01-31"}' | jq -r .id)

  commit_file "$p" main main .gitlab-ci.yml $'stages: [build, test]\nbuild:\n  stage: build\n  script: [echo build > out.txt]\n  artifacts:\n    paths: [out.txt]\n    expire_in: 30 days\ntest:\n  stage: test\n  script: [echo test]\n' "Add CI"

  commit_file "$p" feature/login main login.md "# Login" "Add login page"
  local mr1
  mr1=$(open_mr "$p" feature/login "Add login page" $'Implements the login page.\n\n- [ ] form\n- [ ] validation' "frontend,priority::high")
  api PUT "projects/$p/merge_requests/$mr1" "{\"milestone_id\": $ms}" >/dev/null
  local d
  d=$(api POST "projects/$p/merge_requests/$mr1/discussions" '{"body":"Should this be async?"}' | jq -r .id)
  api POST "projects/$p/merge_requests/$mr1/discussions/$d/notes" '{"body":"Good point, will change."}' >/dev/null
  api POST "projects/$p/merge_requests/$mr1/notes" '{"body":"Looks good overall."}' >/dev/null
  local d2
  d2=$(api POST "projects/$p/merge_requests/$mr1/discussions" '{"body":"Typo in the heading"}' | jq -r .id)
  api PUT "projects/$p/merge_requests/$mr1/discussions/$d2?resolved=true" >/dev/null

  commit_file "$p" feature/draft main draft.md "wip" "WIP"
  open_mr "$p" feature/draft "Draft: Rework settings" "Not ready yet." "backend" >/dev/null

  commit_file "$p" feature/old main old.md "old" "Old idea"
  local mr3
  mr3=$(open_mr "$p" feature/old "Abandoned idea" "Superseded." "")
  api PUT "projects/$p/merge_requests/$mr3" '{"state_event":"close"}' >/dev/null

  commit_file "$p" feature/readme main notes.md "notes" "Add notes"
  local mr4
  mr4=$(open_mr "$p" feature/readme "Add notes file" "Small docs change." "backend")
  for _ in $(seq 1 30); do
    if api PUT "projects/$p/merge_requests/$mr4/merge" '{}' | jq -e '.state == "merged"' >/dev/null; then break; fi
    sleep 2
  done

  local i1
  i1=$(api POST "projects/$p/issues" "$(jq -nc --argjson ms "$ms" '{title:"Crash on start", description:"Steps:\n1. start\n2. crash", labels:"bug,priority::high", assignee_ids:[1], milestone_id:$ms}')" | jq -r .iid)
  api POST "projects/$p/issues/$i1/notes" '{"body":"I can reproduce this."}' >/dev/null
  local i2
  i2=$(api POST "projects/$p/issues" '{"title":"Update docs","description":"Docs are stale.","labels":"frontend"}' | jq -r .iid)
  api PUT "projects/$p/issues/$i2" '{"state_event":"close"}' >/dev/null
  api POST "projects/$p/issues" '{"title":"Confidential report","description":"secret","confidential":true}' >/dev/null

  api POST "projects/$p/wikis" '{"title":"home","content":"# Welcome\n\nProject wiki.","format":"markdown"}' >/dev/null
  api POST "projects/$p/wikis" '{"title":"docs/setup","content":"Run `make`.","format":"markdown"}' >/dev/null

  api POST "projects/$p/repository/tags" '{"tag_name":"v0.1.0","ref":"main","message":"First tag"}' >/dev/null
  api POST "projects/$p/releases" '{"tag_name":"v0.1.0","name":"v0.1.0","description":"Initial release"}' >/dev/null

  api POST "projects/$p/variables" '{"key":"DEPLOY_TOKEN","value":"s3cr3t-value-123","masked":true,"protected":false}' >/dev/null
  api POST "projects/$p/variables" '{"key":"APP_ENV","value":"staging"}' >/dev/null
  api POST "projects/$p/environments" '{"name":"staging","external_url":"https://staging.example.com"}' >/dev/null

  printf 'tool-binary-contents' | curl -sS -X PUT -H "Authorization: Bearer $TOKEN" --data-binary @- \
    "$URL/api/v4/projects/$p/packages/generic/tool/1.0.0/tool.txt" >/dev/null
  printf 'tool-binary-contents-v2' | curl -sS -X PUT -H "Authorization: Bearer $TOKEN" --data-binary @- \
    "$URL/api/v4/projects/$p/packages/generic/tool/1.1.0/tool.txt" >/dev/null
  echo "seeded gled-e2e/web data"
}

seed() {
  local g b
  g=$(ensure_group gled-e2e "gled e2e")
  b=$(ensure_group gled-e2e/backend "backend" "$g")
  local web
  web=$(ensure_project gled-e2e/web "$g")
  ensure_project gled-e2e/backend/api "$b" >/dev/null
  local old
  old=$(ensure_project gled-e2e/old "$g")
  api POST "projects/$old/archive" >/dev/null
  echo "seeded group gled-e2e (web, backend/api, old [archived])"
  seed_web "$web"
}

# --- fixture capture ----------------------------------------------------------------------------
# Saves real responses for gled-e2e/web as test fixtures, scrubbed of emails/tokens and with the
# local URL replaced by https://gitlab.example.com. tests/fixtures/gitlab/web/manifest.tsv maps
# "API path (without query)" -> file.
capture() {
  local p out
  p=$(api GET "projects/$(enc gled-e2e/web)" | jq -r .id)
  out="$ROOT/tests/fixtures/gitlab/web"
  rm -rf "$out"; mkdir -p "$out"
  : > "$out/manifest.tsv"
  save() { # save NAME API_PATH_WITH_QUERY
    local file="$out/$1.json" path="${2%%\?*}"
    api GET "$2" | jq --sort-keys 'walk(if type == "object" then del(.email, .public_email, .commit_email, .author_email, .committer_email, .runners_token, .private_profile, .avatar_url) else . end)' \
      | sed -e "s#$URL#https://gitlab.example.com#g" -e "s#localhost:${PORT}#gitlab.example.com#g" -e "s#http://localhost#https://gitlab.example.com#g" -e "s#git@localhost:#git@gitlab.example.com:#g" > "$file"
    printf '%s\t%s\n' "$path" "$1.json" >> "$out/manifest.tsv"
  }
  save metadata metadata
  save user user
  save project "projects/$p"
  save members_all "projects/$p/members/all?per_page=100"
  save labels "projects/$p/labels?include_ancestor_groups=true&per_page=100"
  save milestones "projects/$p/milestones?include_ancestors=true&per_page=100"
  save branches "projects/$p/repository/branches?per_page=100"
  save tags "projects/$p/repository/tags?per_page=100"
  save protected_branches "projects/$p/protected_branches?per_page=100"
  save protected_tags "projects/$p/protected_tags?per_page=100"
  save releases "projects/$p/releases?per_page=100"
  save merge_requests "projects/$p/merge_requests?state=all&order_by=updated_at&sort=asc&per_page=100"
  save issues "projects/$p/issues?state=all&order_by=updated_at&sort=asc&per_page=100"
  for iid in $(api GET "projects/$p/merge_requests?state=all&per_page=100" | jq -r '.[].iid'); do
    save "mr_${iid}_discussions" "projects/$p/merge_requests/$iid/discussions?per_page=100"
    save "mr_${iid}_approvals" "projects/$p/merge_requests/$iid/approvals"
  done
  for iid in $(api GET "projects/$p/issues?state=all&per_page=100" | jq -r '.[].iid'); do
    save "issue_${iid}_discussions" "projects/$p/issues/$iid/discussions?per_page=100"
  done
  save events_commented "projects/$p/events?action=commented&per_page=100"
  save wikis "projects/$p/wikis?with_content=1"
  save pipelines "projects/$p/pipelines?order_by=updated_at&sort=asc&per_page=100"
  for id in $(api GET "projects/$p/pipelines?per_page=100" | jq -r '.[].id'); do
    save "pipeline_${id}" "projects/$p/pipelines/$id"
    save "pipeline_${id}_jobs" "projects/$p/pipelines/$id/jobs?include_retried=true&per_page=100"
    save "pipeline_${id}_bridges" "projects/$p/pipelines/$id/bridges?per_page=100"
  done
  save environments "projects/$p/environments?per_page=100"
  save deployments "projects/$p/deployments?order_by=updated_at&sort=asc&per_page=100"
  save pipeline_schedules "projects/$p/pipeline_schedules?per_page=100"
  save variables "projects/$p/variables?per_page=100"
  save packages "projects/$p/packages?per_page=100"
  for id in $(api GET "projects/$p/packages?per_page=100" | jq -r '.[].id'); do
    save "package_${id}_files" "projects/$p/packages/$id/package_files?per_page=100"
  done
  echo "captured $(wc -l < "$out/manifest.tsv") fixtures into $out"
}

status() {
  docker ps -a --filter "name=^${NAME}$" --format '{{.Names}}: {{.Status}} ({{.Image}})'
  echo "API: HTTP $(api_code) at $URL/api/v4/version"
}

# A shell-executor runner sharing GitLab's network namespace (so localhost:PORT resolves).
runner() {
  if docker ps -a --format '{{.Names}}' | grep -qx "$RUNNER"; then
    docker start "$RUNNER" >/dev/null
    echo "runner $RUNNER started"
    return 0
  fi
  local tok
  tok=$(api POST user/runners '{"runner_type":"instance_type","run_untagged":true,"description":"gled-e2e"}' | jq -r '.token // empty')
  [ -n "$tok" ] || { echo "could not create a runner token" >&2; return 1; }
  docker run -d --name "$RUNNER" --network "container:$NAME" "$RUNNER_IMAGE" >/dev/null
  docker exec "$RUNNER" gitlab-runner register --non-interactive \
    --url "$URL" --token "$tok" --executor shell --name gled-e2e >/dev/null
  echo "runner $RUNNER registered"
}

# Wait until no pipeline of gled-e2e/web is pending or running (needs the runner).
wait_pipelines() {
  local p n
  p=$(api GET "projects/$(enc gled-e2e/web)" | jq -r .id)
  for _ in $(seq 1 90); do
    n=$(api GET "projects/$p/pipelines?per_page=100" | jq '[.[] | select(.status == "pending" or .status == "running" or .status == "created")] | length')
    [ "$n" = "0" ] && { echo "pipelines finished"; return 0; }
    sleep 2
  done
  echo "pipelines still running" >&2
  return 1
}

stop() {
  docker stop "$RUNNER" >/dev/null 2>&1 || true
  docker stop "$NAME" >/dev/null && echo "stopped $NAME (data kept; \`up\` restarts it)"
}

down() {
  docker rm -f "$RUNNER" >/dev/null 2>&1 || true
  docker rm -f "$NAME" >/dev/null 2>&1 || true
  docker volume rm gled-e2e-config gled-e2e-logs gled-e2e-data >/dev/null 2>&1 || true
  rm -f "$ENV_FILE"
  echo "removed $NAME"
}

case "${1:-}" in
  up) up ;;
  token) token ;;
  seed) seed ;;
  capture) capture ;;
  runner) runner ;;
  wait-pipelines) wait_pipelines ;;
  status) status ;;
  stop) stop ;;
  down) down ;;
  *) echo "usage: $0 up|token|seed|capture|runner|wait-pipelines|status|stop|down" >&2; exit 2 ;;
esac
