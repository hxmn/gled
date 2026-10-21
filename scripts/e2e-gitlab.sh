#!/usr/bin/env bash
# Throwaway GitLab CE for gled's e2e tests (ADR-0011).
#
#   scripts/e2e-gitlab.sh up       start (or reuse) the container and wait until it serves the API
#   scripts/e2e-gitlab.sh token    create the admin PAT and write target/e2e/gitlab.env
#   scripts/e2e-gitlab.sh seed     create the test group/projects/data (idempotent)
#   scripts/e2e-gitlab.sh status   show container state and whether the API answers
#   scripts/e2e-gitlab.sh down     remove the container and its volumes
#
# Then: GLED_E2E=1 cargo test --test e2e -- --ignored --test-threads=1
#
# Env: GLED_E2E_IMAGE (default gitlab/gitlab-ce:18.11.13-ce.0), GLED_E2E_PORT (default 8929).
set -euo pipefail

IMAGE=${GLED_E2E_IMAGE:-gitlab/gitlab-ce:18.11.13-ce.0}
PORT=${GLED_E2E_PORT:-8929}
NAME=gled-e2e-gitlab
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

seed() {
  local g b
  g=$(ensure_group gled-e2e "gled e2e")
  b=$(ensure_group gled-e2e/backend "backend" "$g")
  ensure_project gled-e2e/web "$g" >/dev/null
  ensure_project gled-e2e/backend/api "$b" >/dev/null
  local old
  old=$(ensure_project gled-e2e/old "$g")
  api POST "projects/$old/archive" >/dev/null
  echo "seeded group gled-e2e (web, backend/api, old [archived])"
}

status() {
  docker ps -a --filter "name=^${NAME}$" --format '{{.Names}}: {{.Status}} ({{.Image}})'
  echo "API: HTTP $(api_code) at $URL/api/v4/version"
}

down() {
  docker rm -f "$NAME" >/dev/null 2>&1 || true
  docker volume rm gled-e2e-config gled-e2e-logs gled-e2e-data >/dev/null 2>&1 || true
  rm -f "$ENV_FILE"
  echo "removed $NAME"
}

case "${1:-}" in
  up) up ;;
  token) token ;;
  seed) seed ;;
  status) status ;;
  down) down ;;
  *) echo "usage: $0 up|token|seed|status|down" >&2; exit 2 ;;
esac
