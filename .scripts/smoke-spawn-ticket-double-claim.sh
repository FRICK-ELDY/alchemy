#!/usr/bin/env bash
# x0108: Hermetic SpawnTicket double-claim → second authorize_and_claim is invalid.
# Runs against the Compose stack (assets mint + world ETS claim). HTTP 403 mapping is
# covered by world room_controller_test; this checks the live consume path.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}"

AUTH_URL="${AUTH_URL:-http://127.0.0.1:4102}"
ASSETS_URL="${ASSETS_URL:-http://127.0.0.1:4104}"
ROOM_ID="${ROOM_ID:-local}"
AUTH_USER="${AUTH_USER:-alice}"
AUTH_PASSWORD="${AUTH_PASSWORD:-Password1}"
COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.e2e.yml}"

die() {
  echo "smoke-spawn-ticket-double-claim: FAILED — $*" >&2
  exit 1
}

command -v curl >/dev/null 2>&1 || die "curl required"
command -v python3 >/dev/null 2>&1 || command -v python >/dev/null 2>&1 || die "python required"
PY="$(command -v python3 || command -v python)"

echo "smoke-spawn-ticket-double-claim: login …"
LOGIN_JSON="$(curl -sf --max-time 15 \
  -H 'content-type: application/json' \
  -d "{\"identifier\":\"${AUTH_USER}\",\"password\":\"${AUTH_PASSWORD}\",\"remember_me\":false}" \
  "${AUTH_URL%/}/api/v1/auth/login")" || die "auth login"

ACCESS="$("${PY}" -c 'import json,sys; print(json.load(sys.stdin)["access_token"])' <<<"${LOGIN_JSON}")"
[[ -n "${ACCESS}" ]] || die "empty access_token"

SUB="$("${PY}" -c '
import base64, json, sys
tok = sys.argv[1].split(".")[1]
pad = "=" * ((4 - len(tok) % 4) % 4)
print(json.loads(base64.urlsafe_b64decode(tok + pad))["sub"])
' "${ACCESS}")"
[[ -n "${SUB}" ]] || die "could not decode sub from access_token"

BODY="alchemy-e2e-spawn-ticket-$(date +%s)-$$"
echo "smoke-spawn-ticket-double-claim: upload blob …"
BLOB_JSON="$(curl -sf --max-time 30 \
  -H "authorization: Bearer ${ACCESS}" \
  -H 'content-type: application/octet-stream' \
  --data-binary "${BODY}" \
  "${ASSETS_URL%/}/api/v1/blobs")" || die "assets blob upload"
BLAKE3="$("${PY}" -c 'import json,sys; print(json.load(sys.stdin)["blake3"])' <<<"${BLOB_JSON}")"
[[ ${#BLAKE3} -eq 64 ]] || die "bad blake3 from upload: ${BLAKE3}"

echo "smoke-spawn-ticket-double-claim: mint spawn_ticket …"
TICKET_JSON="$(curl -sf --max-time 15 \
  -H "authorization: Bearer ${ACCESS}" \
  -H 'content-type: application/json' \
  -d "{\"room_id\":\"${ROOM_ID}\",\"blake3s\":[\"${BLAKE3}\"]}" \
  "${ASSETS_URL%/}/api/v1/spawn_tickets")" || die "assets spawn_tickets (need Grant on blob)"
TICKET="$("${PY}" -c 'import json,sys; print(json.load(sys.stdin)["spawn_ticket"])' <<<"${TICKET_JSON}")"
[[ -n "${TICKET}" ]] || die "empty spawn_ticket"

echo "smoke-spawn-ticket-double-claim: world double claim …"
# Hermetic claim in a second BEAM (ETS local to this mix run). Compose world already
# holds :4003 via `mix phx.server` (PHX_SERVER + BIND_ALL → Endpoint server: true);
# unset those so Application.start does not bind again (:eaddrinuse).
# ASSETS_JWKS_URL: compose sets assets DNS; override keeps claim verify working if env is stale.
# Escape for Elixir string literals (ticket is JWT; blake3/sub/room are hex/uuid).
ELIXIR_OUT="$(docker compose -f "${COMPOSE_FILE}" exec -T \
  -e ASSETS_JWKS_URL="${ASSETS_JWKS_URL:-http://assets:4004/.well-known/jwks.json}" \
  world \
  env -u PHX_SERVER -u BIND_ALL mix run -e "
room = \"${ROOM_ID}\"
sub = \"${SUB}\"
blake3 = \"${BLAKE3}\"
ticket = \"${TICKET}\"
World.RoomParticipants.ensure_table!()
World.SpawnTicket.ensure_consume_table!()
World.RoomParticipants.note(room, sub, System.system_time(:second) + 600)
case World.SpawnTicket.authorize_and_claim(ticket, room, blake3) do
  {:ok, _} -> :ok
  other -> IO.puts(:stderr, inspect(other)); System.halt(1)
end
case World.SpawnTicket.authorize_and_claim(ticket, room, blake3) do
  {:error, :spawn_ticket_invalid} -> IO.puts(\"spawn_ticket_invalid\")
  other -> IO.puts(:stderr, \"second claim expected spawn_ticket_invalid, got: \" <> inspect(other)); System.halt(1)
end
")" || die "world mix run claim failed"

echo "${ELIXIR_OUT}" | grep -q 'spawn_ticket_invalid' \
  || die "second claim did not print spawn_ticket_invalid (got: ${ELIXIR_OUT})"

echo "smoke-spawn-ticket-double-claim: ok (first claim ok; second spawn_ticket_invalid)"
