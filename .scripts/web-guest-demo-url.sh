#!/usr/bin/env bash
# x0169: re-print Chrome S0 URL from a previous web-guest-demo-up.
set -euo pipefail

DEMO_ROOT="${DEMO_ROOT:-${TMPDIR:-/tmp}/alchemy-web-guest-demo}"
META_FILE="${DEMO_ROOT}/demo.env"

AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
WORLD_URL="${WORLD_URL:-http://127.0.0.1:4103}"
ROOM_ID="${ROOM_ID:-web-guest-demo}"
AUTH_USER="${AUTH_USER:-alice}"
WT_ENDPOINT="${WT_ENDPOINT:-https://127.0.0.1:24433/wt}"

if [[ -f "${META_FILE}" ]]; then
  # META is KEY='value' lines written by demo-up (single-quoted for `&` safety).
  # Password is intentionally not persisted in demo.env.
  set -a
  # shellcheck disable=SC1090
  # shellcheck source=/dev/null
  source "${META_FILE}"
  set +a
fi

# Resolve after META so RELAY_SITE_WORK_DIR from demo.env wins over a stale default.
CERTHASH_FILE="${RELAY_SITE_WORK_DIR:-${DEMO_ROOT}/work/site}/certhash.txt"
if [[ -s "${CERTHASH_FILE}" ]]; then
  CERTHASH="$(tr -d '\r\n' < "${CERTHASH_FILE}")"
fi

if [[ -z "${CERTHASH:-}" ]]; then
  echo "web-guest-demo-url: FAILED — no certhash (run make web-guest-demo-up first)" >&2
  exit 1
fi

CHROME_URL="${WORLD_URL}/?s0=1&auth=${AUTH_URL}&world=${WORLD_URL}&room=${ROOM_ID}&certhash=${CERTHASH}&wt=${WT_ENDPOINT}"

echo "web-guest-demo-url:"
echo "  seeds login:  ${AUTH_USER} / (password as used at up; default Password1)"
echo "  room:         ${ROOM_ID}"
echo "  Open Chrome:"
echo "  ${CHROME_URL}"
