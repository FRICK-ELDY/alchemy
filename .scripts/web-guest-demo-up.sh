#!/usr/bin/env bash
# x0169: KEEP-start auth+world+zenohd+relay-site and print a Chrome S0 URL.
# Requires: Linux or WSL2 (host-network relay-site), docker, openssl, curl.
# Does NOT tear down on exit. Use web-guest-demo-down.sh when finished.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "web-guest-demo-up: FAILED — Linux/WSL2 required (relay-site uses host network)" >&2
  exit 1
fi

COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
COMPOSE_WG="${COMPOSE_WG:-docker-compose.e2e.web-guest.yml}"
COMPOSE_SITE="${COMPOSE_SITE:-docker-compose.e2e.relay-site.yml}"
DEMO_ROOT="${DEMO_ROOT:-${TMPDIR:-/tmp}/alchemy-web-guest-demo}"
E2E_TLS_DIR="${E2E_TLS_DIR:-${DEMO_ROOT}/tls}"
export E2E_TLS_DIR
WORK_DIR="${WORK_DIR:-${DEMO_ROOT}/work}"
export RELAY_SITE_WORK_DIR="${RELAY_SITE_WORK_DIR:-${WORK_DIR}/site}"
AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
WORLD_URL="${WORLD_URL:-http://127.0.0.1:4103}"
ROOM_ID="${ROOM_ID:-web-guest-demo}"
AUTH_USER="${AUTH_USER:-alice}"
AUTH_PASSWORD="${AUTH_PASSWORD:-Password1}"
HEALTH_WAIT_SECS="${HEALTH_WAIT_SECS:-300}"
WT_ENDPOINT="${WT_ENDPOINT:-https://127.0.0.1:24433/wt}"
# Browser Origin is the world shell — not the smoke-client default.
# When unset, derive from WORLD_URL so allowlist tracks a custom shell Origin.
if [[ -z "${WT_GATEWAY_ORIGINS:-}" ]]; then
  WT_GATEWAY_ORIGINS="${WORLD_URL}"
  case "${WORLD_URL}" in
    http://127.0.0.1:4103) WT_GATEWAY_ORIGINS="${WT_GATEWAY_ORIGINS},http://localhost:4103" ;;
    http://localhost:4103) WT_GATEWAY_ORIGINS="${WT_GATEWAY_ORIGINS},http://127.0.0.1:4103" ;;
  esac
fi
export WORLD_WT_ENDPOINT="${WORLD_WT_ENDPOINT:-${WT_ENDPOINT}}"
export WT_GATEWAY_ENDPOINT="${WT_ENDPOINT}"
export WT_GATEWAY_ORIGINS
export WORLD_JWKS_URL="${WORLD_JWKS_URL:-${WORLD_URL}/.well-known/jwks.json}"

CERTHASH_FILE="${RELAY_SITE_WORK_DIR}/certhash.txt"
META_FILE="${DEMO_ROOT}/demo.env"

fail_kept() {
  echo "web-guest-demo-up: FAILED — $1" >&2
  echo "web-guest-demo-up: stack may still be running; make web-guest-demo-down to clean up" >&2
  exit 1
}

COMPOSE=(docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" -f "${COMPOSE_WG}" -f "${COMPOSE_SITE}")

openssl_subj() {
  if [[ -n "${MSYSTEM:-}" || "${OSTYPE:-}" == msys* || "${OSTYPE:-}" == cygwin* ]]; then
    printf '//CN=%s' "$1"
  else
    printf '/CN=%s' "$1"
  fi
}

issue_client_cert() {
  local cn="$1"
  local out_prefix="$2"
  openssl req -newkey rsa:2048 -nodes \
    -keyout "${out_prefix}-key.pem" -out "${out_prefix}.csr" \
    -subj "$(openssl_subj "${cn}")" >/dev/null 2>&1
  openssl x509 -req -in "${out_prefix}.csr" \
    -CA "${E2E_TLS_DIR}/client-ca-cert.pem" -CAkey "${E2E_TLS_DIR}/client-ca-key.pem" \
    -CAcreateserial -out "${out_prefix}-cert.pem" -days 1 >/dev/null 2>&1
  rm -f "${out_prefix}.csr"
  chmod 600 "${out_prefix}-key.pem"
}

if ! command -v openssl >/dev/null 2>&1; then
  echo "web-guest-demo-up: FAILED — openssl required" >&2
  exit 1
fi
if ! command -v docker >/dev/null 2>&1; then
  echo "web-guest-demo-up: FAILED — docker required" >&2
  exit 1
fi
if ! command -v curl >/dev/null 2>&1; then
  echo "web-guest-demo-up: FAILED — curl required" >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "web-guest-demo-up: FAILED — python3 required (login JSON)" >&2
  exit 1
fi

mkdir -p "${E2E_TLS_DIR}" "${WORK_DIR}" \
  "${RELAY_SITE_WORK_DIR}/gw-mtls" "${RELAY_SITE_WORK_DIR}/agent-work"

if [[ ! -f "${E2E_TLS_DIR}/ca-cert.pem" ]]; then
  echo "web-guest-demo-up: generating WAN certs in ${E2E_TLS_DIR} …"
  bash "${ROOT}/relay-server/scripts/gen-wan-dev-certs.sh" "127.0.0.1" "${E2E_TLS_DIR}"
  issue_client_cert "alchemy-host" "${E2E_TLS_DIR}/host"
  issue_client_cert "alchemy-guest" "${E2E_TLS_DIR}/guest"
else
  echo "web-guest-demo-up: reusing TLS dir ${E2E_TLS_DIR}"
fi

echo "web-guest-demo-up: starting auth + world + zenohd …"
"${COMPOSE[@]}" up -d postgres mailpit
"${COMPOSE[@]}" up -d --build auth world zenohd

wait_http() {
  local url="$1"
  local name="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "web-guest-demo-up: waiting for ${name} at ${url} …"
  while (( SECONDS < deadline )); do
    if curl -sf --max-time 3 "${url}" >/dev/null 2>&1; then
      echo "web-guest-demo-up: ${name} ok"
      return 0
    fi
    sleep 2
  done
  echo "web-guest-demo-up: FAILED — ${name} not healthy (${url})" >&2
  echo "web-guest-demo-up: stack may still be running; make web-guest-demo-down to clean up" >&2
  return 1
}

wait_tcp() {
  local host="$1"
  local port="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "web-guest-demo-up: waiting for tcp ${host}:${port} …"
  while (( SECONDS < deadline )); do
    if (echo >/dev/tcp/"${host}"/"${port}") >/dev/null 2>&1; then
      echo "web-guest-demo-up: ${host}:${port} accept ok"
      return 0
    fi
    if command -v nc >/dev/null 2>&1 && nc -z "${host}" "${port}" >/dev/null 2>&1; then
      echo "web-guest-demo-up: ${host}:${port} accept ok"
      return 0
    fi
    sleep 1
  done
  echo "web-guest-demo-up: FAILED — not accepting ${host}:${port}" >&2
  echo "web-guest-demo-up: stack may still be running; make web-guest-demo-down to clean up" >&2
  return 1
}

site_running() {
  local svc="$1"
  [[ -n "$("${COMPOSE[@]}" ps -q --status running "${svc}" 2>/dev/null)" ]]
}

wait_agent_health() {
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "web-guest-demo-up: waiting for relay-agent /health …"
  while (( SECONDS < deadline )); do
    if site_running wt-gateway && site_running relay-agent \
      && "${COMPOSE[@]}" exec -T wt-gateway \
        curl -sf --max-time 2 "http://127.0.0.1:27450/health" >/dev/null 2>&1; then
      echo "web-guest-demo-up: relay-agent health ok"
      return 0
    fi
    sleep 1
  done
  echo "web-guest-demo-up: FAILED — relay-agent /health timeout" >&2
  echo "web-guest-demo-up: stack may still be running; make web-guest-demo-down to clean up" >&2
  "${COMPOSE[@]}" logs --no-color --tail=120 wt-gateway relay-agent >&2 || true
  return 1
}

ensure_demo_room() {
  echo "web-guest-demo-up: ensuring room ${ROOM_ID} (login ${AUTH_USER}) …"
  local login_json access create_code
  login_json="$(curl -sf --max-time 30 -X POST "${AUTH_URL}/api/v1/auth/login" \
    -H 'content-type: application/json' \
    -d "{\"identifier\":\"${AUTH_USER}\",\"password\":\"${AUTH_PASSWORD}\",\"remember_me\":false}")" \
    || fail_kept "auth login for room create"
  access="$(printf '%s' "${login_json}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["access_token"])')" \
    || fail_kept "parse access_token"
  [[ -n "${access}" ]] || fail_kept "empty access_token"
  create_code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 30 \
    -X POST "${WORLD_URL}/api/v1/rooms" \
    -H 'content-type: application/json' \
    -H "authorization: Bearer ${access}" \
    -d "{\"room_id\":\"${ROOM_ID}\",\"visibility\":\"public\"}")"
  case "${create_code}" in
    200|201|409) echo "web-guest-demo-up: room ${ROOM_ID} ready (HTTP ${create_code})" ;;
    *) fail_kept "create room HTTP ${create_code}" ;;
  esac
}

wait_http "${AUTH_URL}/health" "auth" || exit 1
wait_http "${WORLD_URL}/health" "world" || exit 1
wait_tcp "127.0.0.1" "7547" || exit 1

SHELL_HDRS="$(curl -sI "${WORLD_URL}/" || true)"
echo "${SHELL_HDRS}" | grep -qi 'content-security-policy:' || {
  echo "${SHELL_HDRS}" >&2
  fail_kept "world shell missing CSP"
}

ensure_demo_room

echo "web-guest-demo-up: starting gateway + agent …"
"${COMPOSE[@]}" up -d --build wt-gateway relay-agent
wait_agent_health || exit 1

certhash_deadline=$((SECONDS + HEALTH_WAIT_SECS))
while (( SECONDS < certhash_deadline )); do
  if [[ -s "${CERTHASH_FILE}" ]]; then
    break
  fi
  if ! site_running wt-gateway; then
    "${COMPOSE[@]}" logs --no-color --tail=120 wt-gateway relay-agent >&2 || true
    fail_kept "wt-gateway not running while waiting certhash"
  fi
  sleep 0.5
done
if [[ ! -s "${CERTHASH_FILE}" ]]; then
  fail_kept "certhash missing"
fi
CERTHASH="$(tr -d '\r\n' < "${CERTHASH_FILE}")"

CHROME_URL="${WORLD_URL}/?s0=1&auth=${AUTH_URL}&world=${WORLD_URL}&room=${ROOM_ID}&certhash=${CERTHASH}&wt=${WT_ENDPOINT}"

# Values are single-quoted so URL query `&` is safe if `source`d.
cat >"${META_FILE}" <<EOF
DEMO_ROOT='${DEMO_ROOT}'
E2E_TLS_DIR='${E2E_TLS_DIR}'
RELAY_SITE_WORK_DIR='${RELAY_SITE_WORK_DIR}'
AUTH_URL='${AUTH_URL}'
WORLD_URL='${WORLD_URL}'
ROOM_ID='${ROOM_ID}'
AUTH_USER='${AUTH_USER}'
WT_ENDPOINT='${WT_ENDPOINT}'
CERTHASH='${CERTHASH}'
EOF

echo ""
echo "web-guest-demo-up: READY (stack kept running)"
echo "  seeds login:  ${AUTH_USER} / ${AUTH_PASSWORD}"
echo "  room:         ${ROOM_ID} (created if missing)"
echo "  certhash:     ${CERTHASH}"
echo "  Open Chrome:"
echo "  ${CHROME_URL}"
echo ""
echo "  re-print URL:  make web-guest-demo-url"
echo "  tear down:     make web-guest-demo-down"
echo ""
