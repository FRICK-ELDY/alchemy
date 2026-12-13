#!/usr/bin/env bash
# x0161: WAN zenohd ACL — Host frame put → Guest ZenohRoomBus push → KIND_FRAME_DELTA.
# Starts only zenohd (WAN overlay); does not require auth/world/assets.
# Requires: docker, openssl, cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
E2E_TLS_DIR="${E2E_TLS_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wt-zenoh-push-tls}"
export E2E_TLS_DIR
ZENOH_CONNECT="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"
ROOM_ID="${ROOM_ID:-wtpush}"
WIRE_CAP="${WIRE_CAP:-wirecap01abcdef}"
PREFIX="alchemy/dev/room/${ROOM_ID}/${WIRE_CAP}/"
HEALTH_WAIT_SECS="${HEALTH_WAIT_SECS:-120}"

openssl_subj() {
  if [[ -n "${MSYSTEM:-}" || "${OSTYPE:-}" == msys* || "${OSTYPE:-}" == cygwin* ]]; then
    printf '//CN=%s' "$1"
  else
    printf '/CN=%s' "$1"
  fi
}

# Issue a short-lived client cert under the WAN client CA (CN = alchemy-host | alchemy-guest).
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
    docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" stop zenohd >/dev/null 2>&1 || true
    docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" rm -f -v zenohd >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if ! command -v openssl >/dev/null 2>&1; then
  echo "smoke-compose-wt-zenoh-push: FAILED — openssl required" >&2
  exit 1
fi
if ! command -v docker >/dev/null 2>&1; then
  echo "smoke-compose-wt-zenoh-push: FAILED — docker required" >&2
  exit 1
fi

rm -rf "${E2E_TLS_DIR}"
mkdir -p "${E2E_TLS_DIR}"
echo "smoke-compose-wt-zenoh-push: generating WAN certs in ${E2E_TLS_DIR} …"
bash "${ROOT}/relay-server/scripts/gen-wan-dev-certs.sh" "127.0.0.1" "${E2E_TLS_DIR}"

issue_client_cert "alchemy-host" "${E2E_TLS_DIR}/host"
issue_client_cert "alchemy-guest" "${E2E_TLS_DIR}/guest"

echo "smoke-compose-wt-zenoh-push: starting zenohd (WAN overlay) …"
# Only zenohd — avoid building Elixir stacks for this gate.
docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" up -d zenohd

wait_tcp() {
  local host="$1"
  local port="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "smoke-compose-wt-zenoh-push: waiting for tls ${host}:${port} …"
  while (( SECONDS < deadline )); do
    if (echo >/dev/tcp/"${host}"/"${port}") >/dev/null 2>&1; then
      echo "smoke-compose-wt-zenoh-push: zenohd tcp accept ok"
      return 0
    fi
    if command -v nc >/dev/null 2>&1 && nc -z "${host}" "${port}" >/dev/null 2>&1; then
      echo "smoke-compose-wt-zenoh-push: zenohd tcp accept ok"
      return 0
    fi
    sleep 1
  done
  echo "smoke-compose-wt-zenoh-push: FAILED — zenohd not accepting ${host}:${port}" >&2
  docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" logs --no-color --tail=80 zenohd >&2 || true
  return 1
}

wait_tcp "127.0.0.1" "7547"

export ZENOH_CONNECT
export ZENOH_TLS_ROOT_CA="${E2E_TLS_DIR}/ca-cert.pem"
export ALCHEMY_ALLOWED_PREFIX="${PREFIX}"
export ZENOH_HOST_CERT="${E2E_TLS_DIR}/host-cert.pem"
export ZENOH_HOST_KEY="${E2E_TLS_DIR}/host-key.pem"
export ZENOH_GUEST_CERT="${E2E_TLS_DIR}/guest-cert.pem"
export ZENOH_GUEST_KEY="${E2E_TLS_DIR}/guest-key.pem"

echo "smoke-compose-wt-zenoh-push: building + running alchemy-wt-zenoh-push-smoke …"
(
  cd "${ROOT}/wt-gateway"
  cargo run -q --bin alchemy-wt-zenoh-push-smoke
)

echo "smoke-compose-wt-zenoh-push: PASS"
