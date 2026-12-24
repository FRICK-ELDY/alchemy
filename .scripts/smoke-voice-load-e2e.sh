#!/usr/bin/env bash
# x0154 Phase 2c + s-1114: voice load / latency / loss probe over the WAN stack
# (recording only; no threshold gate).
# Called while mTLS zenohd + world + auth are up (see smoke-compose-voice-load-e2e.sh).
#
# Requires the load Compose overlay (`docker-compose.e2e.wan.load.yml`): raised short-window
# login/token rate limits for up to 30 sequential joins.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

PROFILE="${VOICE_LOAD_PROFILE:-dev}"
CONDITION="${VOICE_LOAD_CONDITION:-baseline}"
PARTICIPANTS="${VOICE_LOAD_PARTICIPANTS:-30}"
SPEAKERS="${VOICE_LOAD_SPEAKERS:-5}"
WARMUP_SECS="${VOICE_LOAD_WARMUP_SECS:-3}"
MEASURE_SECS="${VOICE_LOAD_MEASURE_SECS:-20}"
LOSS_PCT="${VOICE_LOAD_LOSS_PCT:-0}"
JITTER_MS="${VOICE_LOAD_JITTER_MS:-0}"
SEED="${VOICE_LOAD_SEED:-1114}"
FRAME_HZ="${VOICE_LOAD_FRAME_HZ:-0}"
FRAME_BYTES="${VOICE_LOAD_FRAME_BYTES:-4096}"
JSON_OUT="${VOICE_LOAD_JSON_OUT:-}"
CSV_OUT="${VOICE_LOAD_CSV_OUT:-}"
RUN_ID="${VOICE_LOAD_RUN_ID:-}"

require_arg() {
  if [[ "$2" -lt 2 ]]; then
    echo "smoke-voice-load-e2e: missing value for $1" >&2
    exit 2
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release)
      PROFILE="release"
      shift
      ;;
    --dev)
      PROFILE="dev"
      shift
      ;;
    --condition)
      require_arg "$1" "$#"
      CONDITION="$2"
      shift 2
      ;;
    --participants)
      require_arg "$1" "$#"
      PARTICIPANTS="$2"
      shift 2
      ;;
    --speakers)
      require_arg "$1" "$#"
      SPEAKERS="$2"
      shift 2
      ;;
    --warmup)
      require_arg "$1" "$#"
      WARMUP_SECS="$2"
      shift 2
      ;;
    --measure)
      require_arg "$1" "$#"
      MEASURE_SECS="$2"
      shift 2
      ;;
    --loss)
      require_arg "$1" "$#"
      LOSS_PCT="$2"
      shift 2
      ;;
    --jitter)
      require_arg "$1" "$#"
      JITTER_MS="$2"
      shift 2
      ;;
    --seed)
      require_arg "$1" "$#"
      SEED="$2"
      shift 2
      ;;
    --frame-hz)
      require_arg "$1" "$#"
      FRAME_HZ="$2"
      shift 2
      ;;
    --frame-bytes)
      require_arg "$1" "$#"
      FRAME_BYTES="$2"
      shift 2
      ;;
    --json-out)
      require_arg "$1" "$#"
      JSON_OUT="$2"
      shift 2
      ;;
    --csv-out)
      require_arg "$1" "$#"
      CSV_OUT="$2"
      shift 2
      ;;
    --run-id)
      require_arg "$1" "$#"
      RUN_ID="$2"
      shift 2
      ;;
    *)
      echo "smoke-voice-load-e2e: unknown option: $1" >&2
      exit 2
      ;;
  esac
done

CARGO_PROFILE_ARGS=()
case "${PROFILE}" in
  release)
    CARGO_PROFILE_ARGS=(--release)
    ;;
  dev|debug)
    PROFILE="dev"
    ;;
  *)
    echo "smoke-voice-load-e2e: invalid VOICE_LOAD_PROFILE=${PROFILE} (expected dev|release)" >&2
    exit 2
    ;;
esac

resolve_out_path() {
  local p="$1"
  if [[ -z "${p}" ]]; then
    return 0
  fi
  case "${p}" in
    /*|[A-Za-z]:/*|[A-Za-z]:\\*)
      printf '%s\n' "${p}"
      ;;
    *)
      printf '%s/%s\n' "${CALLER_PWD}" "${p}"
      ;;
  esac
}

CALLER_PWD="$(pwd)"
if [[ -n "${JSON_OUT}" ]]; then
  JSON_OUT="$(resolve_out_path "${JSON_OUT}")"
fi
if [[ -n "${CSV_OUT}" ]]; then
  CSV_OUT="$(resolve_out_path "${CSV_OUT}")"
fi

cd "${ROOT}/client"

export VOICE_E2E_MODE=load
export VOICE_LOAD_CONDITION="${CONDITION}"
export VOICE_LOAD_PARTICIPANTS="${PARTICIPANTS}"
export VOICE_LOAD_SPEAKERS="${SPEAKERS}"
export VOICE_LOAD_WARMUP_SECS="${WARMUP_SECS}"
export VOICE_LOAD_MEASURE_SECS="${MEASURE_SECS}"
export VOICE_LOAD_LOSS_PCT="${LOSS_PCT}"
export VOICE_LOAD_JITTER_MS="${JITTER_MS}"
export VOICE_LOAD_SEED="${SEED}"
export VOICE_LOAD_FRAME_HZ="${FRAME_HZ}"
export VOICE_LOAD_FRAME_BYTES="${FRAME_BYTES}"
export VOICE_ROOM_ID="${VOICE_ROOM_ID:-wanload}"
export AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
export WORLD_URL="${WORLD_URL:-http://127.0.0.1:4103}"
export ZENOH_CONNECT="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"
export AUTH_PASSWORD="${AUTH_PASSWORD:-Password1}"
export E2E_TIMEOUT_SECS="${E2E_TIMEOUT_SECS:-180}"
if [[ -n "${JSON_OUT}" ]]; then
  export VOICE_LOAD_JSON_OUT="${JSON_OUT}"
fi
if [[ -n "${CSV_OUT}" ]]; then
  export VOICE_LOAD_CSV_OUT="${CSV_OUT}"
fi
if [[ -n "${RUN_ID}" ]]; then
  export VOICE_LOAD_RUN_ID="${RUN_ID}"
fi

echo "smoke-voice-load-e2e: profile=${PROFILE} condition=${CONDITION} peers=${PARTICIPANTS} speakers=${SPEAKERS} loss=${LOSS_PCT}% jitter=${JITTER_MS}ms seed=${SEED} frame_hz=${FRAME_HZ} …"
OUT="$(mktemp "${TMPDIR:-/tmp}/alchemy-voice-load.XXXXXX")"
set +e
RUST_LOG="${RUST_LOG:-info}" cargo run ${CARGO_PROFILE_ARGS[@]+"${CARGO_PROFILE_ARGS[@]}"} -q -p voice-e2e-probe 2>&1 | tee "${OUT}"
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
