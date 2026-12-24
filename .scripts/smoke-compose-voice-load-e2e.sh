#!/usr/bin/env bash
# x0154 Phase 2c + s-1114: Compose voice load (up to 30 peers / 5 speakers) + tc netem /
# deterministic app-boundary loss/jitter + optional 30 Hz Frame co-runner.
# Recording-only: prints VOICE_LOAD_JSON lines; does not fail on high p95.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
WORLD_URL="${WORLD_URL:-http://127.0.0.1:4103}"
ASSETS_URL="${ASSETS_URL:-http://127.0.0.1:4104}"
ZENOH_CONNECT="${ZENOH_CONNECT:-tls/127.0.0.1:7547}"
AUTH_PASSWORD="${AUTH_PASSWORD:-Password1}"
E2E_TIMEOUT_SECS="${E2E_TIMEOUT_SECS:-180}"
HEALTH_WAIT_SECS="${HEALTH_WAIT_SECS:-300}"
COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"
COMPOSE_WAN="${COMPOSE_WAN:-docker-compose.e2e.wan.yml}"
COMPOSE_LOAD="${COMPOSE_LOAD:-docker-compose.e2e.wan.load.yml}"
RESULTS_FILE="${VOICE_LOAD_RESULTS_FILE:-}"
CSV_OUT="${VOICE_LOAD_CSV_OUT:-}"
PROFILE="${VOICE_LOAD_PROFILE:-dev}"

E2E_TLS_DIR="${E2E_TLS_DIR:-${TMPDIR:-/tmp}/alchemy-e2e-wan-load-tls}"
export E2E_TLS_DIR

COMPOSE=(docker compose -f "${COMPOSE_FILE}" -f "${COMPOSE_WAN}" -f "${COMPOSE_LOAD}")

cleanup() {
  clear_netem || true
  if [[ "${COMPOSE_DOWN:-1}" == "1" ]] && [[ "${KEEP_COMPOSE:-0}" != "1" ]]; then
    "${COMPOSE[@]}" down -v >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

wait_http() {
  local url="$1"
  local name="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "smoke-compose-voice-load-e2e: waiting for ${name} at ${url} …"
  while (( SECONDS < deadline )); do
    if curl -sf --max-time 3 "${url}" >/dev/null 2>&1; then
      echo "smoke-compose-voice-load-e2e: ${name} ok"
      return 0
    fi
    sleep 2
  done
  echo "smoke-compose-voice-load-e2e: FAILED — ${name} not healthy" >&2
  return 1
}

wait_tcp() {
  local host="$1"
  local port="$2"
  local deadline=$((SECONDS + HEALTH_WAIT_SECS))
  echo "smoke-compose-voice-load-e2e: waiting for tls ${host}:${port} …"
  while (( SECONDS < deadline )); do
    if (echo >/dev/tcp/"${host}"/"${port}") >/dev/null 2>&1; then
      return 0
    fi
    if command -v nc >/dev/null 2>&1 && nc -z "${host}" "${port}" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "smoke-compose-voice-load-e2e: FAILED — zenohd not accepting ${host}:${port}" >&2
  return 1
}

zenohd_cid() {
  "${COMPOSE[@]}" ps -q zenohd | head -n1
}

# Apply netem in zenohd's network namespace via an alpine sidecar (zenoh image has no tc).
# zenohd still needs NET_ADMIN (load overlay) so qdisc changes stick on its interfaces.
tc_in_zenoh_netns() {
  local cid
  cid="$(zenohd_cid)"
  [[ -n "${cid}" ]] || {
    echo "smoke-compose-voice-load-e2e: FAILED — zenohd container id empty" >&2
    return 1
  }
  docker run --rm --network "container:${cid}" --cap-add=NET_ADMIN alpine:3.20 \
    sh -c "apk add --no-cache iproute2 >/dev/null && $*"
}

# First non-loopback iface in zenohd's netns (usually eth0; fail loudly if missing).
zenoh_data_if() {
  tc_in_zenoh_netns \
    'IF=$(ip -o link show | awk -F": " '\''$2 !~ /^lo/ { print $2; exit }'\'' | cut -d@ -f1)
     [ -n "$IF" ] || { echo "no data iface" >&2; exit 1; }
     printf "%s\n" "$IF"'
}

apply_netem() {
  local condition="$1"
  local ifc
  clear_netem
  case "${condition}" in
    baseline|synthetic)
      echo "smoke-compose-voice-load-e2e: netem=none (${condition})"
      ;;
    loss)
      ifc="$(zenoh_data_if)"
      echo "smoke-compose-voice-load-e2e: netem loss 5% on ${ifc}"
      tc_in_zenoh_netns "tc qdisc replace dev ${ifc} root netem loss 5%"
      ;;
    congested)
      ifc="$(zenoh_data_if)"
      echo "smoke-compose-voice-load-e2e: netem delay 50ms 20ms loss 2% on ${ifc} (may affect both directions)"
      tc_in_zenoh_netns \
        "tc qdisc replace dev ${ifc} root netem delay 50ms 20ms distribution normal loss 2%"
      ;;
    *)
      echo "smoke-compose-voice-load-e2e: FAILED — unknown condition ${condition}" >&2
      return 1
      ;;
  esac
}

clear_netem() {
  local ifc
  ifc="$(zenoh_data_if 2>/dev/null || true)"
  [[ -n "${ifc}" ]] || return 0
  tc_in_zenoh_netns "tc qdisc del dev ${ifc} root 2>/dev/null || true" >/dev/null 2>&1 || true
}

if ! command -v curl >/dev/null 2>&1; then
  echo "smoke-compose-voice-load-e2e: FAILED — curl required" >&2
  exit 1
fi
if ! command -v openssl >/dev/null 2>&1; then
  echo "smoke-compose-voice-load-e2e: FAILED — openssl required" >&2
  exit 1
fi

CARGO_BUILD_ARGS=()
case "${PROFILE}" in
  release)
    CARGO_BUILD_ARGS=(--release)
    ;;
  dev|debug)
    PROFILE="dev"
    ;;
  *)
    echo "smoke-compose-voice-load-e2e: invalid VOICE_LOAD_PROFILE=${PROFILE} (expected dev|release)" >&2
    exit 2
    ;;
esac

rm -rf "${E2E_TLS_DIR}"
mkdir -p "${E2E_TLS_DIR}"
echo "smoke-compose-voice-load-e2e: generating WAN certs in ${E2E_TLS_DIR} …"
bash "${ROOT}/relay-server/scripts/gen-wan-dev-certs.sh" "127.0.0.1" "${E2E_TLS_DIR}"

echo "smoke-compose-voice-load-e2e: compose up (hermetic + WAN + load overlay) …"
"${COMPOSE[@]}" up -d --build

wait_http "${AUTH_URL}/health" "auth"
wait_http "${WORLD_URL}/health" "world"
wait_http "${ASSETS_URL}/health" "assets"
wait_tcp "127.0.0.1" "7547"

export AUTH_URL WORLD_URL ASSETS_URL ZENOH_CONNECT AUTH_PASSWORD E2E_TIMEOUT_SECS
export ZENOH_TLS_ROOT_CA="${E2E_TLS_DIR}/ca-cert.pem"
export COMPOSE_FILE COMPOSE_WAN COMPOSE_LOAD
export VOICE_LOAD_PROFILE="${PROFILE}"
if [[ -n "${CSV_OUT}" ]]; then
  export VOICE_LOAD_CSV_OUT="${CSV_OUT}"
fi

echo "smoke-compose-voice-load-e2e: building voice-e2e-probe (profile=${PROFILE}) …"
(
  cd "${ROOT}/client"
  cargo build ${CARGO_BUILD_ARGS[@]+"${CARGO_BUILD_ARGS[@]}"} -p voice-e2e-probe
)

RESULTS=()
CONDITIONS=(baseline loss congested)
if [[ -n "${VOICE_LOAD_ONLY_CONDITION:-}" && "${VOICE_LOAD_ONLY_CONDITION}" != "all" ]]; then
  CONDITIONS=("${VOICE_LOAD_ONLY_CONDITION}")
fi

for cond in "${CONDITIONS[@]}"; do
  apply_netem "${cond}"
  export VOICE_LOAD_CONDITION="${cond}"
  # Fresh room id per condition so leftover Presence / tokens cannot collide.
  export VOICE_ROOM_ID="wl${cond:0:4}${RANDOM}"
  LINE="$(bash "${ROOT}/.scripts/smoke-voice-load-e2e.sh" | tee /dev/stderr | grep -E '^VOICE_LOAD_JSON=' | tail -n1 || true)"
  if [[ -z "${LINE}" ]]; then
    echo "smoke-compose-voice-load-e2e: FAILED — no JSON for ${cond}" >&2
    exit 1
  fi
  RESULTS+=("${LINE#VOICE_LOAD_JSON=}")
  clear_netem
done

echo "smoke-compose-voice-load-e2e: summary"
for j in "${RESULTS[@]}"; do
  echo "  ${j}"
done

if [[ -n "${RESULTS_FILE}" ]]; then
  {
    echo "["
    for i in "${!RESULTS[@]}"; do
      if [[ "${i}" -gt 0 ]]; then echo ","; fi
      printf '  %s' "${RESULTS[$i]}"
    done
    echo
    echo "]"
  } >"${RESULTS_FILE}"
  echo "smoke-compose-voice-load-e2e: wrote ${RESULTS_FILE}"
fi

echo "smoke-compose-voice-load-e2e: ok (x0154 Phase 2c + s-1114 load/latency recorded)"
