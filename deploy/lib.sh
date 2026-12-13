# Shared helpers for the deploy scripts. Source it, do not run it.
#
# VELD_ENV_FILE    env file to use (default: deploy/.env)
# VELD_PROJECT     Compose project name (default: the one in docker-compose.yml, "veld")
# VELD_DATA_DIR    read from the env file when not set in the environment
# REGISTRY_URL     when set, the env file is optional (seed-demo.sh needs nothing else)

DEPLOY_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VELD_ENV_FILE="${VELD_ENV_FILE:-$DEPLOY_DIR/.env}"

die() { echo "error: $*" >&2; exit 1; }

# The env file is required unless REGISTRY_URL is set. dc() requires it anyway.
if [ ! -f "$VELD_ENV_FILE" ] && [ -z "${REGISTRY_URL:-}" ]; then
  die "no env file at $VELD_ENV_FILE (copy .env.example to .env and fill it in)"
fi

# env_value NAME: the last NAME=value in the env file, without quotes. A missing
# key or file gives an empty value, not a failed script under set -e.
env_value() {
  [ -f "$VELD_ENV_FILE" ] || return 0
  { grep -E "^$1=" "$VELD_ENV_FILE" || true; } | tail -n 1 | cut -d= -f2- | tr -d '"\r'
}

if [ -z "${VELD_DATA_DIR:-}" ]; then
  VELD_DATA_DIR="$(env_value VELD_DATA_DIR)"
fi
VELD_DATA_DIR="${VELD_DATA_DIR:-./data}"
case "$VELD_DATA_DIR" in
  /*|[A-Za-z]:*) ;;
  *) VELD_DATA_DIR="$DEPLOY_DIR/$VELD_DATA_DIR" ;;
esac

# COMPOSE_FILE_PATH: the compose file as docker sees it (C:/x form under Git Bash).
COMPOSE_FILE_PATH="$DEPLOY_DIR/docker-compose.yml"
if command -v cygpath >/dev/null 2>&1; then COMPOSE_FILE_PATH="$(cygpath -m "$COMPOSE_FILE_PATH")"; fi

# dc ARGS...: docker compose for this stack only. Never a global prune.
dc() {
  [ -f "$VELD_ENV_FILE" ] || die "no env file at $VELD_ENV_FILE (the Compose stack needs it)"
  if [ -n "${VELD_PROJECT:-}" ]; then
    docker compose --env-file "$VELD_ENV_FILE" -f "$COMPOSE_FILE_PATH" -p "$VELD_PROJECT" "$@"
  else
    docker compose --env-file "$VELD_ENV_FILE" -f "$COMPOSE_FILE_PATH" "$@"
  fi
}

# service_running SERVICE: true when a container of the service is running.
service_running() {
  local cid
  cid="$(dc ps -q "$1")"
  [ -n "$cid" ] && [ "$(docker inspect -f '{{.State.Running}}' "$cid" 2>/dev/null)" = "true" ]
}

# wait_healthy SERVICE: wait up to 120 s for the service's healthcheck to pass.
wait_healthy() {
  local svc="$1" cid status i
  for i in $(seq 1 60); do
    cid="$(dc ps -q "$svc")"
    status="$(docker inspect -f '{{.State.Health.Status}}' "$cid" 2>/dev/null || true)"
    [ "$status" = "healthy" ] && return 0
    sleep 2
  done
  die "$svc did not become healthy"
}

# to_posix PATH: a Git Bash path for tar, which reads "D:/x" as host:path.
to_posix() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -u "$1"; else printf '%s' "$1"; fi
}
VELD_DATA_DIR="$(to_posix "$VELD_DATA_DIR")"
