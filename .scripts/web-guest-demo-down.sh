#!/usr/bin/env bash
# x0169: stop/remove the KEEP demo stack started by web-guest-demo-up.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
COMPOSE_WG="${COMPOSE_WG:-docker-compose.e2e.web-guest.yml}"
COMPOSE_SITE="${COMPOSE_SITE:-docker-compose.e2e.relay-site.yml}"
DEMO_ROOT="${DEMO_ROOT:-${TMPDIR:-/tmp}/alchemy-web-guest-demo}"
E2E_TLS_DIR="${E2E_TLS_DIR:-${DEMO_ROOT}/tls}"
export E2E_TLS_DIR
export RELAY_SITE_WORK_DIR="${RELAY_SITE_WORK_DIR:-${DEMO_ROOT}/work/site}"
# Satisfy compose ${WORLD_JWKS_URL:?…} even when only tearing down.
export WORLD_JWKS_URL="${WORLD_JWKS_URL:-http://127.0.0.1:4103/.well-known/jwks.json}"

COMPOSE=(docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" -f "${COMPOSE_WG}" -f "${COMPOSE_SITE}")

echo "web-guest-demo-down: stopping site + auth/world/zenohd …"
# rm -v only removes anonymous volumes. Named e2e_postgres_data and world bind-mount SQLite
# may remain; next up reuses them and ensure_room accepts 409.
"${COMPOSE[@]}" stop \
  relay-agent wt-gateway auth world zenohd postgres mailpit >/dev/null 2>&1 || true
"${COMPOSE[@]}" rm -f -v \
  relay-agent wt-gateway auth world zenohd postgres mailpit >/dev/null 2>&1 || true

if [[ "${DEMO_PURGE_DATA:-0}" == "1" ]]; then
  echo "web-guest-demo-down: purging ${DEMO_ROOT}"
  rm -rf "${DEMO_ROOT}"
fi

echo "web-guest-demo-down: done"
