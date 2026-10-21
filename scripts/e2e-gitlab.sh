#!/usr/bin/env bash
# Throwaway GitLab CE for gled's e2e tests (ADR-0011).
#
#   scripts/e2e-gitlab.sh up       start (or reuse) the container and wait until it serves the API
#   scripts/e2e-gitlab.sh token    create the admin PAT and write target/e2e/gitlab.env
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
  status) status ;;
  down) down ;;
  *) echo "usage: $0 up|token|status|down" >&2; exit 2 ;;
esac
