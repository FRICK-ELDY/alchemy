#!/usr/bin/env bash
# x0154 Phase 2c: voice load / latency over the WAN stack (recording only; no threshold gate).
# Called while mTLS zenohd + world + auth are up (see smoke-compose-voice-load-e2e.sh).
#
# Requires the load Compose overlay (`docker-compose.e2e.wan.load.yml`): raised short-window
# login/token rate limits for 30 sequential joins. Without it, default short limits (login 8 /
# room_token 15 per 10s) will 429 mid-join.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}/client"

CONDITION="${VOICE_LOAD_CONDITION:-baseline}"
export VOICE_E2E_MODE=load
export VOICE_LOAD_CONDITION="${CONDITION}"
export VOICE_ROOM_ID="${VOICE_ROOM_ID:-wanload}"
export AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
export WORLD_URL="${WORLD_URL:-http://127.0.0.1:4103}"
export ZENOH_CONNECT="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"
export AUTH_PASSWORD="${AUTH_PASSWORD:-Password1}"
export E2E_TIMEOUT_SECS="${E2E_TIMEOUT_SECS:-180}"
export VOICE_LOAD_WARMUP_SECS="${VOICE_LOAD_WARMUP_SECS:-3}"
export VOICE_LOAD_MEASURE_SECS="${VOICE_LOAD_MEASURE_SECS:-20}"

echo "smoke-voice-load-e2e: condition=${CONDITION} room=${VOICE_ROOM_ID} …"
OUT="$(mktemp "${TMPDIR:-/tmp}/alchemy-voice-load.XXXXXX")"
set +e
RUST_LOG="${RUST_LOG:-info}" cargo run -q -p voice-e2e-probe 2>&1 | tee "${OUT}"
RC=${PIPESTATUS[0]}
set -e
if [[ "${RC}" -ne 0 ]]; then
  echo "smoke-voice-load-e2e: FAILED — probe rc=${RC}" >&2
  rm -f "${OUT}"
  exit "${RC}"
fi

JSON_LINE="$(grep -E '^VOICE_LOAD_JSON=' "${OUT}" | tail -n1 || true)"
rm -f "${OUT}"
if [[ -z "${JSON_LINE}" ]]; then
  echo "smoke-voice-load-e2e: FAILED — no VOICE_LOAD_JSON line" >&2
  exit 1
fi
echo "smoke-voice-load-e2e: ok (${JSON_LINE})"
# Emit for the outer script / CI artifact collector.
echo "${JSON_LINE}"
