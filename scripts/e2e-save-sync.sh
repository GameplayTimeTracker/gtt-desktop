#!/usr/bin/env bash
# The local end-to-end test of save sync (ADR 0067 § The end-to-end test, docs/guides/e2e-save-sync.md).
#
# Builds gtt-server from a checkout, starts it with its Postgres and a data volume (Docker Compose,
# 127.0.0.1 only), runs the desktop core against it (pairing, upload, list, cloud restore), and
# tears everything down. Not part of CI.
#
#   scripts/e2e-save-sync.sh
#
# Environment (all optional):
#   GTT_SERVER_DIR     the gtt-server checkout; default: ../gtt-server or ../../gtt-server
#   E2E_PORT           the port on 127.0.0.1; default: a free one
#   E2E_KEEP=1         leave the containers and volumes running after the test (for debugging)
#   E2E_REMOVE_IMAGE=1 also remove the image gtt-server:e2e at the end
#
# The credentials below are for this test only. The server listens on 127.0.0.1 and nowhere else.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
compose_file="$root/scripts/e2e-save-sync.compose.yml"

need() {
  command -v "$1" > /dev/null 2>&1 || { echo "e2e: '$1' is required" >&2; exit 2; }
}
need docker
need curl
need cargo
docker compose version > /dev/null 2>&1 || { echo "e2e: Docker Compose v2 is required" >&2; exit 2; }
# The server's Dockerfile uses BuildKit cache mounts, which need the buildx plugin.
docker buildx version > /dev/null 2>&1 || {
  echo "e2e: the Docker buildx plugin (BuildKit) is required to build the server image" >&2
  exit 2
}

if [ -z "${GTT_SERVER_DIR:-}" ]; then
  for candidate in "$root/../gtt-server" "$root/../../gtt-server"; do
    if [ -f "$candidate/docker/Dockerfile" ]; then
      GTT_SERVER_DIR="$(cd "$candidate" && pwd)"
      break
    fi
  done
fi
if [ -z "${GTT_SERVER_DIR:-}" ] || [ ! -f "$GTT_SERVER_DIR/docker/Dockerfile" ]; then
  echo "e2e: no gtt-server checkout found; set GTT_SERVER_DIR to it" >&2
  exit 2
fi
export GTT_SERVER_DIR

if [ -z "${E2E_PORT:-}" ]; then
  if command -v python3 > /dev/null 2>&1; then
    E2E_PORT="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
  else
    E2E_PORT=$((20000 + RANDOM % 20000))
  fi
fi
export E2E_PORT

# Test-only credentials of the admin that the server creates at its first start.
export E2E_EMAIL="e2e@example.test"
export E2E_PASSWORD="e2e-test-only-password"

compose() { docker compose -f "$compose_file" "$@"; }

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "e2e: failed (exit $status); the server log:" >&2
    compose logs --no-color --tail 60 gtt >&2 || true
  fi
  if [ "${E2E_KEEP:-0}" = "1" ]; then
    echo "e2e: E2E_KEEP=1, leaving the stack on http://127.0.0.1:$E2E_PORT" >&2
  else
    echo "e2e: tearing down"
    compose down -v --remove-orphans > /dev/null 2>&1 || true
    if [ "${E2E_REMOVE_IMAGE:-0}" = "1" ]; then
      docker image rm gtt-server:e2e > /dev/null 2>&1 || true
    fi
  fi
  exit "$status"
}
trap cleanup EXIT

echo "e2e: building the server image from $GTT_SERVER_DIR (the first build takes several minutes)"
compose build gtt

echo "e2e: starting the server on 127.0.0.1:$E2E_PORT"
compose up -d

url="http://127.0.0.1:$E2E_PORT"
for _ in $(seq 1 120); do
  if curl -fsS "$url/api/v1/server-info" > /dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 1
done
if [ "${ready:-0}" != "1" ]; then
  echo "e2e: the server did not answer $url/api/v1/server-info in 120 s" >&2
  exit 1
fi
curl -fsS "$url/api/v1/server-info"
echo

echo "e2e: running the desktop core against it"
cd "$root"
GTT_E2E_SERVER_URL="$url" \
GTT_E2E_EMAIL="$E2E_EMAIL" \
GTT_E2E_PASSWORD="$E2E_PASSWORD" \
  cargo test -p desktop-core --lib e2e_save_sync -- --ignored --nocapture
echo "e2e: passed"
