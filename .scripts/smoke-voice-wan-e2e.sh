#!/usr/bin/env bash
# x0154 Phase 2a+2b: voice over the WAN stack — run voice-e2e-probe, then check the issuance ledger.
# Called by smoke-compose-wan-e2e.sh while the stack (mTLS zenohd + world + auth) is up; needs the
# same env (AUTH_URL, WORLD_URL, ZENOH_CONNECT, ZENOH_TLS_ROOT_CA, COMPOSE_FILE, COMPOSE_WAN).
# Phase 2b scenarios stop/start zenohd and recreate auth/world for a ToS bump (then restore).
# Guarantees: non-zero exit if any probe scenario fails or world has no audit row for the minor's
# issuance (matched on session key + epoch, then on the token's jti).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Absolute compose paths: the probe runs with cwd=`client/` and shells out to docker compose.
COMPOSE_FILE="$(cd "${ROOT}" && realpath "${COMPOSE_FILE:-docker-compose.e2e.yml}")"
COMPOSE_WAN="$(cd "${ROOT}" && realpath "${COMPOSE_WAN:-docker-compose.e2e.wan.yml}")"
: "${ZENOH_TLS_ROOT_CA:?ZENOH_TLS_ROOT_CA required (WAN TLS root)}"
export COMPOSE_FILE COMPOSE_WAN

AUDIT_FILE="$(mktemp "${TMPDIR:-/tmp}/alchemy-voice-e2e-audit.XXXXXX")"
trap 'rm -f "${AUDIT_FILE}"' EXIT
export VOICE_E2E_AUDIT_FILE="${AUDIT_FILE}"

echo "smoke-voice-wan-e2e: running voice-e2e-probe (2a + key / disconnect / tos) …"
(
  cd "${ROOT}/client"
  RUST_LOG="${RUST_LOG:-info}" cargo run -q -p voice-e2e-probe
)

read -r AUDIT_SUB AUDIT_ROOM AUDIT_SPK AUDIT_EPOCH AUDIT_JTI <"${AUDIT_FILE}" || {
  echo "smoke-voice-wan-e2e: FAILED — probe wrote no audit expectation" >&2
  exit 1
}

echo "smoke-voice-wan-e2e: checking connection_audit_logs in world (minor issuance) …"
cd "${ROOT}"
# `--key=value`: a base64url session key may start with `-`, which OptionParser would otherwise
# read as the next switch.
ROWS="$(docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" exec -T world \
  mix world.audit.issuances --user="${AUDIT_SUB}" --room="${AUDIT_ROOM}" \
  --spk="${AUDIT_SPK}" --epoch="${AUDIT_EPOCH}")"

if ! grep -F "\"room_jti\":\"${AUDIT_JTI}\"" <<<"${ROWS}" >/dev/null; then
  echo "smoke-voice-wan-e2e: FAILED — no audit row for the minor's Room Token (jti not found)" >&2
  echo "${ROWS}" >&2
  exit 1
fi

echo "smoke-voice-wan-e2e: ok (2a hear/spoof/minor/report/mute + 2b key/disconnect/tos + audit row)"
