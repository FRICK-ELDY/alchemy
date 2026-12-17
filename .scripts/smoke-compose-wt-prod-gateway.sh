#!/usr/bin/env bash
# x0168: Compose zenohd + fixture JWKS + relay-agent + alchemy-wt-gateway (Docker images) + live WT smoke.
# Smoke client stays on the host via cargo. Auth/world are not started.
# Requires: docker, openssl, cargo, curl.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
COMPOSE_SITE="${COMPOSE_SITE:-docker-compose.e2e.relay-site.yml}"
E2E_TLS_DIR="${E2E_TLS_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wt-prod-gateway-tls}"
export E2E_TLS_DIR
WORK_DIR="${WORK_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wt-prod-gateway-work}"
mkdir -p "${WORK_DIR}"
export RELAY_SITE_WORK_DIR="${RELAY_SITE_WORK_DIR:-${WORK_DIR}/site}"
mkdir -p "${RELAY_SITE_WORK_DIR}/gw-mtls" "${RELAY_SITE_WORK_DIR}/agent-work"
ROOM_ID="${ROOM_ID:-demo-room}"
WIRE_CAP="${WIRE_CAP:-wirecap01abcdef}"
PREFIX="alchemy/dev/room/${ROOM_ID}/${WIRE_CAP}/"
HEALTH_WAIT_SECS="${HEALTH_WAIT_SECS:-180}"
WT_ENDPOINT="${WT_ENDPOINT:-https://127.0.0.1:24433/wt}"
ORIGIN="${ORIGIN:-https://app.example}"
export WT_GATEWAY_ENDPOINT="${WT_ENDPOINT}"
export WT_GATEWAY_ORIGINS="${ORIGIN}"
# Host zenoh for the smoke client (published port). Containers use tls/zenohd:7447.
ZENOH_CONNECT_HOST="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"

CERTHASH_FILE="${RELAY_SITE_WORK_DIR}/certhash.txt"

COMPOSE=(docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" -f "${COMPOSE_SITE}")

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

cleanup() {
  if [[ "${COMPOSE_DOWN:-1}" == "1" ]] && [[ "${KEEP_COMPOSE:-0}" != "1" ]]; then
    "${COMPOSE[@]}" --profile fixture-jwks stop \
      relay-agent wt-gateway wt-jwks zenohd >/dev/null 2>&1 || true
    "${COMPOSE[@]}" --profile fixture-jwks rm -f -v \
      relay-agent wt-gateway wt-jwks zenohd >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if ! command -v openssl >/dev/null 2>&1; then
  echo "smoke-compose-wt-prod-gateway: FAILED — openssl required" >&2
  exit 1
fi
if ! command -v docker >/dev/null 2>&1; then
  echo "smoke-compose-wt-prod-gateway: FAILED — docker required" >&2
  exit 1
fi
if ! command -v curl >/dev/null 2>&1; then
  echo "smoke-compose-wt-prod-gateway: FAILED — curl required" >&2
  exit 1
fi

rm -rf "${E2E_TLS_DIR}" "${WORK_DIR}"
mkdir -p "${E2E_TLS_DIR}" "${WORK_DIR}"
mkdir -p "${RELAY_SITE_WORK_DIR}/gw-mtls" "${RELAY_SITE_WORK_DIR}/agent-work"
echo "smoke-compose-wt-prod-gateway: generating WAN certs in ${E2E_TLS_DIR} …"
bash "${ROOT}/relay-server/scripts/gen-wan-dev-certs.sh" "127.0.0.1" "${E2E_TLS_DIR}"
issue_client_cert "alchemy-host" "${E2E_TLS_DIR}/host"
issue_client_cert "alchemy-guest" "${E2E_TLS_DIR}/guest"

# Host-network site: fixture JWKS on loopback (wt-jwks also host net).
export WORLD_JWKS_URL="http://127.0.0.1:8099/.well-known/jwks.json"

wait_tcp() {
  local host="$1"
  local port="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "smoke-compose-wt-prod-gateway: waiting for tcp ${host}:${port} …"
  while (( SECONDS < deadline )); do
    if (echo >/dev/tcp/"${host}"/"${port}") >/dev/null 2>&1; then
      echo "smoke-compose-wt-prod-gateway: ${host}:${port} accept ok"
      return 0
    fi
    if command -v nc >/dev/null 2>&1 && nc -z "${host}" "${port}" >/dev/null 2>&1; then
      echo "smoke-compose-wt-prod-gateway: ${host}:${port} accept ok"
      return 0
    fi
    sleep 1
  done
  echo "smoke-compose-wt-prod-gateway: FAILED — not accepting ${host}:${port}" >&2
  return 1
}

site_running() {
  local svc="$1"
  [[ -n "$("${COMPOSE[@]}" --profile fixture-jwks ps -q --status running "${svc}" 2>/dev/null)" ]]
}

wait_jwks() {
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  local url="http://127.0.0.1:${WT_JWKS_HOST_PORT:-8099}/.well-known/jwks.json"
  echo "smoke-compose-wt-prod-gateway: waiting for fixture JWKS at ${url} …"
  while (( SECONDS < deadline )); do
    if curl -sf --max-time 2 "${url}" >/dev/null 2>&1; then
      echo "smoke-compose-wt-prod-gateway: fixture JWKS ok"
      return 0
    fi
    sleep 1
  done
  echo "smoke-compose-wt-prod-gateway: FAILED — fixture JWKS timeout" >&2
  "${COMPOSE[@]}" --profile fixture-jwks logs --no-color --tail=80 wt-jwks >&2 || true
  return 1
}

wait_agent_health() {
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "smoke-compose-wt-prod-gateway: waiting for relay-agent /health (via wt-gateway netns) …"
  while (( SECONDS < deadline )); do
    if site_running wt-gateway && site_running relay-agent \
      && "${COMPOSE[@]}" exec -T wt-gateway \
        curl -sf --max-time 2 "http://127.0.0.1:27450/health" >/dev/null 2>&1; then
      echo "smoke-compose-wt-prod-gateway: relay-agent health ok"
      return 0
    fi
    sleep 1
  done
  echo "smoke-compose-wt-prod-gateway: FAILED — relay-agent /health timeout" >&2
  "${COMPOSE[@]}" --profile fixture-jwks logs --no-color --tail=120 \
    wt-gateway relay-agent wt-jwks >&2 || true
  return 1
}

COMPOSE_BUILD_FLAG="--build"
if [[ "${COMPOSE_BUILD:-1}" == "0" ]]; then
  COMPOSE_BUILD_FLAG="--no-build"
fi

echo "smoke-compose-wt-prod-gateway: building / starting zenohd + fixture JWKS …"
"${COMPOSE[@]}" --profile fixture-jwks up -d "${COMPOSE_BUILD_FLAG}" zenohd wt-jwks
wait_tcp "127.0.0.1" "7547"
wait_jwks

echo "smoke-compose-wt-prod-gateway: starting gateway + agent …"
"${COMPOSE[@]}" --profile fixture-jwks up -d "${COMPOSE_BUILD_FLAG}" wt-gateway relay-agent
wait_agent_health

echo "smoke-compose-wt-prod-gateway: prebuilding host smoke bin …"
(
  cd "${ROOT}/wt-gateway"
  cargo build -q --features live-wt --bin alchemy-wt-prod-gateway-smoke
)

cargo_target_dir() {
  local manifest_dir="$1"
  (
    cd "${manifest_dir}"
    cargo metadata --format-version 1 --no-deps
  ) | tr ',' '\n' | sed -n 's/.*"target_directory"[[:space:]]*:[[:space:]]*"\(.*\)".*/\1/p' | head -1 | sed 's#\\\\#/#g'
}

cargo_debug_bin() {
  local manifest_dir="$1"
  local bin_name="$2"
  local td exe
  td="$(cargo_target_dir "${manifest_dir}")"
  if [[ -z "${td}" ]]; then
    echo "smoke-compose-wt-prod-gateway: FAILED — target_directory missing for ${manifest_dir}" >&2
    exit 1
  fi
  exe="${td}/debug/${bin_name}"
  if [[ ! -x "${exe}" && ! -f "${exe}.exe" ]]; then
    echo "smoke-compose-wt-prod-gateway: FAILED — binary not found: ${exe}" >&2
    exit 1
  fi
  if [[ -f "${exe}.exe" ]]; then
    exe="${exe}.exe"
  fi
  printf '%s\n' "${exe}"
}

SMOKE_BIN="$(cargo_debug_bin "${ROOT}/wt-gateway" alchemy-wt-prod-gateway-smoke)"

# Certhash is written once at gateway startup — do not delete after `up`.
certhash_deadline=$((SECONDS + HEALTH_WAIT_SECS))
while (( SECONDS < certhash_deadline )); do
  if [[ -s "${CERTHASH_FILE}" ]]; then
    break
  fi
  if ! site_running wt-gateway; then
    echo "smoke-compose-wt-prod-gateway: FAILED — wt-gateway not running while waiting certhash" >&2
    "${COMPOSE[@]}" --profile fixture-jwks logs --no-color --tail=120 \
      wt-gateway relay-agent wt-jwks zenohd >&2 || true
    exit 1
  fi
  sleep 0.5
done
if [[ ! -s "${CERTHASH_FILE}" ]]; then
  echo "smoke-compose-wt-prod-gateway: FAILED — certhash file missing" >&2
  "${COMPOSE[@]}" --profile fixture-jwks logs --no-color --tail=120 \
    wt-gateway relay-agent wt-jwks zenohd >&2 || true
  exit 1
fi
CERTHASH="$(tr -d '\r\n' < "${CERTHASH_FILE}")"
echo "smoke-compose-wt-prod-gateway: certhash ${CERTHASH}"

export ZENOH_CONNECT="${ZENOH_CONNECT_HOST}"
export ZENOH_TLS_ROOT_CA="${E2E_TLS_DIR}/ca-cert.pem"
export ALCHEMY_ALLOWED_PREFIX="${PREFIX}"
export ZENOH_HOST_CERT="${E2E_TLS_DIR}/host-cert.pem"
export ZENOH_HOST_KEY="${E2E_TLS_DIR}/host-key.pem"
export WT_GATEWAY_URL="${WT_ENDPOINT}"
export WT_GATEWAY_CERTHASH="${CERTHASH}"
export WT_GATEWAY_ORIGIN="${ORIGIN}"
export ROOM_ID
export WIRE_CAP

AGENT_LOG="${WORK_DIR}/agent.log"
"${COMPOSE[@]}" logs --no-color relay-agent >"${AGENT_LOG}" 2>/dev/null || true
FORGED_MARK_BYTES="$(wc -c < "${AGENT_LOG}" | tr -d ' ')"

echo "smoke-compose-wt-prod-gateway: forged ticket reject …"
SMOKE_MODE=forged "${SMOKE_BIN}"

"${COMPOSE[@]}" logs --no-color relay-agent >"${AGENT_LOG}" 2>/dev/null || true
if tail -c +"$((FORGED_MARK_BYTES + 1))" "${AGENT_LOG}" 2>/dev/null | grep -q "wt allocate ok"; then
  echo "smoke-compose-wt-prod-gateway: FAILED — forged path hit wt allocate ok" >&2
  tail -n 120 "${AGENT_LOG}" >&2 || true
  exit 1
fi

echo "smoke-compose-wt-prod-gateway: happy path (allocate + frame) …"
SMOKE_MODE=ok "${SMOKE_BIN}"

"${COMPOSE[@]}" logs --no-color relay-agent >"${AGENT_LOG}" 2>/dev/null || true
if ! grep -q "wt allocate ok" "${AGENT_LOG}"; then
  echo "smoke-compose-wt-prod-gateway: FAILED — happy path missing wt allocate ok in agent log" >&2
  "${COMPOSE[@]}" logs --no-color --tail=120 relay-agent wt-gateway >&2 || true
  exit 1
fi

echo "smoke-compose-wt-prod-gateway: PASS"
