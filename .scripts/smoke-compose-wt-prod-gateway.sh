#!/usr/bin/env bash
# x0166: Compose zenohd + fixture JWKS + relay-agent + alchemy-wt-gateway (prod) + live WT smoke.
# Agent / gateway run on the host via cargo (no Docker images). Auth/world are not started.
# Requires: docker, openssl, cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
E2E_TLS_DIR="${E2E_TLS_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wt-prod-gateway-tls}"
export E2E_TLS_DIR
WORK_DIR="${WORK_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wt-prod-gateway-work}"
mkdir -p "${WORK_DIR}"
ZENOH_CONNECT="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"
ROOM_ID="${ROOM_ID:-demo-room}"
WIRE_CAP="${WIRE_CAP:-wirecap01abcdef}"
PREFIX="alchemy/dev/room/${ROOM_ID}/${WIRE_CAP}/"
HEALTH_WAIT_SECS="${HEALTH_WAIT_SECS:-120}"
# Avoid clashing with local demo / other smokes on :4433.
WT_BIND="${WT_BIND:-127.0.0.1:24433}"
WT_ENDPOINT="${WT_ENDPOINT:-https://127.0.0.1:24433/wt}"
AGENT_LISTEN="${AGENT_LISTEN:-127.0.0.1:27450}"
WT_PORT="${WT_BIND##*:}"
AGENT_PORT="${AGENT_LISTEN##*:}"
ORIGIN="${ORIGIN:-https://app.example}"

JWKS_URL_FILE="${WORK_DIR}/jwks.url"
CERTHASH_FILE="${WORK_DIR}/certhash.txt"
AGENT_LOG="${WORK_DIR}/agent.log"
GATEWAY_LOG="${WORK_DIR}/gateway.log"
JWKS_PID=""
AGENT_PID=""
GATEWAY_PID=""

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

kill_pid() {
  local pid="$1"
  if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
    kill "${pid}" 2>/dev/null || true
    wait "${pid}" 2>/dev/null || true
  fi
}

cleanup() {
  kill_pid "${GATEWAY_PID}"
  kill_pid "${AGENT_PID}"
  kill_pid "${JWKS_PID}"
  if [[ "${COMPOSE_DOWN:-1}" == "1" ]] && [[ "${KEEP_COMPOSE:-0}" != "1" ]]; then
    docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" stop zenohd >/dev/null 2>&1 || true
    docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" rm -f -v zenohd >/dev/null 2>&1 || true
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

rm -rf "${E2E_TLS_DIR}" "${WORK_DIR}"
mkdir -p "${E2E_TLS_DIR}" "${WORK_DIR}"
echo "smoke-compose-wt-prod-gateway: generating WAN certs in ${E2E_TLS_DIR} …"
bash "${ROOT}/relay-server/scripts/gen-wan-dev-certs.sh" "127.0.0.1" "${E2E_TLS_DIR}"
issue_client_cert "alchemy-host" "${E2E_TLS_DIR}/host"
issue_client_cert "alchemy-guest" "${E2E_TLS_DIR}/guest"

echo "smoke-compose-wt-prod-gateway: starting zenohd (WAN overlay) …"
docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" up -d zenohd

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

wait_tcp "127.0.0.1" "7547"

echo "smoke-compose-wt-prod-gateway: prebuilding bins …"
(
  cd "${ROOT}/wt-gateway"
  cargo build -q --features live-wt \
    --bin alchemy-wt-jwks-serve \
    --bin alchemy-wt-gateway \
    --bin alchemy-wt-prod-gateway-smoke
)
(
  cd "${ROOT}/relay-agent"
  cargo build -q --bin alchemy-relay-agent
)

# Resolve debug bin path via cargo metadata (honors ambient CARGO_TARGET_DIR / rust-cache).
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

JWKS_BIN="$(cargo_debug_bin "${ROOT}/wt-gateway" alchemy-wt-jwks-serve)"
GATEWAY_BIN="$(cargo_debug_bin "${ROOT}/wt-gateway" alchemy-wt-gateway)"
SMOKE_BIN="$(cargo_debug_bin "${ROOT}/wt-gateway" alchemy-wt-prod-gateway-smoke)"
AGENT_BIN="$(cargo_debug_bin "${ROOT}/relay-agent" alchemy-relay-agent)"

echo "smoke-compose-wt-prod-gateway: starting fixture JWKS …"
rm -f "${JWKS_URL_FILE}"
ALCHEMY_JWKS_URL_FILE="${JWKS_URL_FILE}" \
  "${JWKS_BIN}" >"${WORK_DIR}/jwks.log" 2>&1 &
JWKS_PID=$!
for _ in $(seq 1 60); do
  if [[ -s "${JWKS_URL_FILE}" ]]; then
    break
  fi
  sleep 0.25
done
if [[ ! -s "${JWKS_URL_FILE}" ]]; then
  echo "smoke-compose-wt-prod-gateway: FAILED — JWKS URL file missing" >&2
  cat "${WORK_DIR}/jwks.log" >&2 || true
  exit 1
fi
WORLD_JWKS_URL="$(tr -d '\r\n' < "${JWKS_URL_FILE}")"
echo "smoke-compose-wt-prod-gateway: JWKS ${WORLD_JWKS_URL}"

echo "smoke-compose-wt-prod-gateway: starting relay-agent …"
(
  export WORLD_JWKS_URL
  export RELAY_AGENT_LISTEN="${AGENT_LISTEN}"
  export RELAY_TLS_DIR="${E2E_TLS_DIR}"
  export RELAY_AGENT_WT_ENDPOINT="${WT_ENDPOINT}"
  export RELAY_AGENT_WORK_DIR="${WORK_DIR}/agent-work"
  mkdir -p "${RELAY_AGENT_WORK_DIR}"
  exec "${AGENT_BIN}"
) >"${AGENT_LOG}" 2>&1 &
AGENT_PID=$!
wait_tcp "127.0.0.1" "${AGENT_PORT}"
if ! kill -0 "${AGENT_PID}" 2>/dev/null; then
  echo "smoke-compose-wt-prod-gateway: FAILED — relay-agent exited after listen" >&2
  cat "${AGENT_LOG}" >&2 || true
  exit 1
fi

echo "smoke-compose-wt-prod-gateway: starting alchemy-wt-gateway …"
rm -f "${CERTHASH_FILE}"
(
  export WORLD_JWKS_URL
  export RELAY_WT_ALLOCATE_URL="http://${AGENT_LISTEN}"
  export ZENOH_CONNECT
  export ZENOH_TLS_ROOT_CA="${E2E_TLS_DIR}/ca-cert.pem"
  export WT_GATEWAY_ORIGINS="${ORIGIN}"
  export WT_GATEWAY_BIND="${WT_BIND}"
  export WT_GATEWAY_ENDPOINT="${WT_ENDPOINT}"
  export RELAY_MTLS_WORK_DIR="${WORK_DIR}/gw-mtls"
  export ALCHEMY_WT_CERTHASH_FILE="${CERTHASH_FILE}"
  mkdir -p "${RELAY_MTLS_WORK_DIR}"
  exec "${GATEWAY_BIN}"
) >"${GATEWAY_LOG}" 2>&1 &
GATEWAY_PID=$!

for _ in $(seq 1 "${HEALTH_WAIT_SECS}"); do
  if [[ -s "${CERTHASH_FILE}" ]]; then
    break
  fi
  if ! kill -0 "${GATEWAY_PID}" 2>/dev/null; then
    echo "smoke-compose-wt-prod-gateway: FAILED — gateway exited early" >&2
    cat "${GATEWAY_LOG}" >&2 || true
    cat "${AGENT_LOG}" >&2 || true
    exit 1
  fi
  sleep 0.5
done
if [[ ! -s "${CERTHASH_FILE}" ]]; then
  echo "smoke-compose-wt-prod-gateway: FAILED — certhash file missing" >&2
  cat "${GATEWAY_LOG}" >&2 || true
  exit 1
fi
# WT listen is QUIC/UDP — do not wait_tcp on WT_PORT; certhash is written after Endpoint::server.
if ! kill -0 "${GATEWAY_PID}" 2>/dev/null; then
  echo "smoke-compose-wt-prod-gateway: FAILED — gateway exited after certhash" >&2
  cat "${GATEWAY_LOG}" >&2 || true
  exit 1
fi
CERTHASH="$(tr -d '\r\n' < "${CERTHASH_FILE}")"
echo "smoke-compose-wt-prod-gateway: certhash ${CERTHASH} (udp ${WT_BIND})"

export ZENOH_CONNECT
export ZENOH_TLS_ROOT_CA="${E2E_TLS_DIR}/ca-cert.pem"
export ALCHEMY_ALLOWED_PREFIX="${PREFIX}"
export ZENOH_HOST_CERT="${E2E_TLS_DIR}/host-cert.pem"
export ZENOH_HOST_KEY="${E2E_TLS_DIR}/host-key.pem"
export WT_GATEWAY_URL="${WT_ENDPOINT}"
export WT_GATEWAY_CERTHASH="${CERTHASH}"
export WT_GATEWAY_ORIGIN="${ORIGIN}"
export ROOM_ID
export WIRE_CAP

# Snapshot agent log offset before forged attempt so allocate-ok lines are attributable.
FORGED_MARK_BYTES="$(wc -c < "${AGENT_LOG}" | tr -d ' ')"

echo "smoke-compose-wt-prod-gateway: forged ticket reject …"
SMOKE_MODE=forged "${SMOKE_BIN}"

# Gateway must not call relay-agent allocate on forged ticket.
if tail -c +"$((FORGED_MARK_BYTES + 1))" "${AGENT_LOG}" 2>/dev/null | grep -q "wt allocate ok"; then
  echo "smoke-compose-wt-prod-gateway: FAILED — forged path hit wt allocate ok" >&2
  cat "${AGENT_LOG}" >&2 || true
  exit 1
fi

echo "smoke-compose-wt-prod-gateway: happy path (allocate + frame) …"
SMOKE_MODE=ok "${SMOKE_BIN}"

if ! grep -q "wt allocate ok" "${AGENT_LOG}"; then
  echo "smoke-compose-wt-prod-gateway: FAILED — happy path missing wt allocate ok in agent log" >&2
  cat "${AGENT_LOG}" >&2 || true
  exit 1
fi

echo "smoke-compose-wt-prod-gateway: PASS"
