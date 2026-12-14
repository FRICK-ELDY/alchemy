#!/usr/bin/env bash
# x015e — assert public-edge static headers + Caddy parity + diagnostics contract.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HEADERS="${ROOT}/client/web-guest/static/public/_headers"
CADDY="${ROOT}/client/web-guest/static/Caddyfile.example"
INDEX="${ROOT}/client/web-guest/static/public/index.html"
SHELL_JS="${ROOT}/client/web-guest/static/public/shell.js"
ROOM_JS="${ROOT}/client/web-guest/static/public/room-guest.mjs"
WT_JS="${ROOT}/client/web-guest/static/public/wt-room-transport.mjs"
DIAG="${ROOT}/client/web-guest/src/diagnostics.rs"
WT_CONTROL="${ROOT}/protocol/src/wt_control.rs"

for f in "$HEADERS" "$CADDY" "$INDEX" "$SHELL_JS" "$ROOM_JS" "$WT_JS" "$DIAG" "$WT_CONTROL"; do
  if [[ ! -f "$f" ]]; then
    echo "missing $f" >&2
    exit 1
  fi
done

extract_csp_headers() {
  grep -E '^[[:space:]]*Content-Security-Policy:' "$HEADERS" | head -n1 | sed 's/^[[:space:]]*Content-Security-Policy:[[:space:]]*//'
}

extract_csp_caddy() {
  # Caddyfile: Content-Security-Policy "...."
  grep -E 'Content-Security-Policy' "$CADDY" | head -n1 | sed -n 's/.*"\(.*\)".*/\1/p'
}

csp_line="$(extract_csp_headers)"
if [[ -z "$csp_line" ]]; then
  echo "_headers missing Content-Security-Policy line" >&2
  exit 1
fi

echo "$csp_line" | grep -Fq "wasm-unsafe-eval" || {
  echo "CSP line missing wasm-unsafe-eval" >&2
  exit 1
}
echo "$csp_line" | grep -Fq "require-trusted-types-for" || {
  echo "CSP line missing require-trusted-types-for" >&2
  exit 1
}
echo "$csp_line" | grep -Eq "trusted-types[[:space:]]+alchemy-web-guest([[:space:]]|;|$)" || {
  echo "CSP line missing trusted-types alchemy-web-guest" >&2
  exit 1
}
# Forbid a Trusted Types *policy name* of `default` (not `default-src`).
if echo "$csp_line" | grep -Eq '(^|[;[:space:]])trusted-types([^;]*[[:space:]]|[[:space:]]+)default([;[:space:]]|$)'; then
  echo "CSP must not allow Trusted Types default policy" >&2
  exit 1
fi
# Deny classic XSS escape hatches in script-src (wasm-unsafe-eval is required separately).
if echo "$csp_line" | grep -Fq "'unsafe-inline'"; then
  echo "CSP must not include 'unsafe-inline'" >&2
  exit 1
fi
if echo "$csp_line" | grep -Fq "'unsafe-eval'"; then
  echo "CSP must not include 'unsafe-eval' (use wasm-unsafe-eval only)" >&2
  exit 1
fi

grep -Eq 'Cross-Origin-Opener-Policy:[[:space:]]*same-origin' "$HEADERS" || {
  echo "_headers missing COOP same-origin" >&2
  exit 1
}
grep -Eq 'Cross-Origin-Embedder-Policy:[[:space:]]*require-corp' "$HEADERS" || {
  echo "_headers missing COEP require-corp" >&2
  exit 1
}

awk '
  BEGIN { block=""; ok=0 }
  /^[^[:space:]#]/ { block=$0 }
  /Cache-Control:[[:space:]]*no-store/ {
    if (block ~ /index\.html/ || block == "/" || block ~ /shell\.js/ || block ~ /preview\.css/) ok=1
  }
  END { exit ok ? 0 : 1 }
' "$HEADERS" || {
  echo "_headers: Cache-Control no-store not bound to / or /index.html or /shell.js or /preview.css" >&2
  exit 1
}
grep -Fq '/preview.css' "$HEADERS" || {
  echo "_headers missing /preview.css no-store (x0164)" >&2
  exit 1
}

awk '
  BEGIN { block=""; ok=0 }
  /^[^[:space:]#]/ { block=$0 }
  /Cache-Control:[[:space:]].*immutable/ {
    if (block ~ /assets/) ok=1
  }
  END { exit ok ? 0 : 1 }
' "$HEADERS" || {
  echo "_headers: immutable Cache-Control not bound to /assets/*" >&2
  exit 1
}

if grep -Eqi '<script>' "$INDEX"; then
  echo "index.html has inline <script>; forbidden under CSP" >&2
  exit 1
fi
if grep -Eqi '<style[> ]' "$INDEX"; then
  echo "index.html has inline <style>; forbidden under CSP style-src 'self'" >&2
  exit 1
fi
grep -Eqi '<script[^>]+src=' "$INDEX" || {
  echo "index.html must load an external <script src=...>" >&2
  exit 1
}
grep -Eqi '<link[^>]+rel=["'\'']stylesheet["'\'']' "$INDEX" || {
  echo "index.html must load an external stylesheet (x0164 preview.css)" >&2
  exit 1
}
grep -Fq 'shell.js' "$INDEX" || {
  echo "index.html must load shell.js" >&2
  exit 1
}
grep -Fq 'preview.css' "$INDEX" || {
  echo "index.html must load preview.css (x0164)" >&2
  exit 1
}
grep -Fq 'id="live-preview"' "$INDEX" || {
  echo "index.html missing #live-preview canvas (x0164)" >&2
  exit 1
}
grep -Fq 'paintLivePreview' "$SHELL_JS" || {
  echo "shell.js missing paintLivePreview (x0164)" >&2
  exit 1
}
grep -Fq 'opaquePayloadPreview' "$SHELL_JS" || {
  echo "shell.js missing opaquePayloadPreview (x0164)" >&2
  exit 1
}
grep -Fq 'PREVIEW_LABEL_MAX_CHARS = 48' "$SHELL_JS" || {
  echo "shell.js PREVIEW_LABEL_MAX_CHARS must stay 48 (Rust lockstep)" >&2
  exit 1
}
grep -Fq 'DEMO_FRAME_RGB = [106, 178, 166]' "$SHELL_JS" || {
  echo "shell.js DEMO_FRAME_RGB golden must match Rust [106,178,166]" >&2
  exit 1
}
grep -Fq 'DEMO_SNAP_RGB = [103, 134, 90]' "$SHELL_JS" || {
  echo "shell.js DEMO_SNAP_RGB golden must match Rust [103,134,90]" >&2
  exit 1
}
CADDY="${ROOT}/client/web-guest/static/Caddyfile.example"
grep -Fq '/preview.css' "$CADDY" || {
  echo "Caddyfile.example must include /preview.css in no-store paths" >&2
  exit 1
}
# shell.js success path must paint after both payloads arrive.
grep -Fq 'paintLivePreview(framePayload, snapPayload)' "$SHELL_JS" || {
  echo "shell.js must call paintLivePreview(framePayload, snapPayload)" >&2
  exit 1
}
PREVIEW_CSS="${ROOT}/client/web-guest/static/public/preview.css"
test -f "$PREVIEW_CSS" || {
  echo "missing preview.css" >&2
  exit 1
}

# x0165 — S0 wiring contract (login → tokens → session_sk → lease).
grep -Fq 'remember_me: false' "$SHELL_JS" || {
  echo "shell.js must force remember_me: false (S0)" >&2
  exit 1
}
grep -Fq 'function loginS0' "$SHELL_JS" || {
  echo "shell.js missing loginS0 (x0165)" >&2
  exit 1
}
grep -Fq 'function fetchGuestTokens' "$SHELL_JS" || {
  echo "shell.js missing fetchGuestTokens (x0165)" >&2
  exit 1
}
grep -Fq 'function buildLeaseRenewFrame' "$SHELL_JS" || {
  echo "shell.js missing buildLeaseRenewFrame (x0165)" >&2
  exit 1
}
grep -Fq 'KIND_LEASE_RENEW = 0x0016' "$SHELL_JS" || {
  echo "shell.js KIND_LEASE_RENEW must be 0x0016" >&2
  exit 1
}
grep -Fq 'RENEW_HINT_SECS = 240' "$SHELL_JS" || {
  echo "shell.js RENEW_HINT_SECS must stay 240 (Rust lockstep)" >&2
  exit 1
}
grep -Fq 'LEASE_POP_PREFIX = "alchemy/wt-lease/v1|"' "$SHELL_JS" || {
  echo "shell.js LEASE_POP_PREFIX must match protocol" >&2
  exit 1
}
grep -Fq 'AUTH_LOGIN_PATH = "/api/v1/auth/login"' "$SHELL_JS" || {
  echo "shell.js AUTH_LOGIN_PATH must match login_s0" >&2
  exit 1
}
grep -Fq 'stubFetchFactory' "$SHELL_JS" || {
  echo "shell.js missing stubFetchFactory (x0165 stub path)" >&2
  exit 1
}
grep -Fq 'id="s0-panel"' "$INDEX" || {
  echo "index.html missing #s0-panel (x0165)" >&2
  exit 1
}
grep -Fq 'id="s0-join"' "$INDEX" || {
  echo "index.html missing #s0-join (x0165)" >&2
  exit 1
}
# Secrets must not be written to web storage APIs (any localStorage/sessionStorage use).
if grep -Eq 'localStorage|sessionStorage' "$SHELL_JS" "$ROOM_JS" "$WT_JS"; then
  echo "the Guest shell and adapters must not reference web storage (S0 RAM-only)" >&2
  exit 1
fi
grep -Fq 'createFramePump' "$SHELL_JS" || {
  echo "shell.js missing createFramePump (single-reader control stream)" >&2
  exit 1
}
grep -Fq 'controlPump = createFramePump(framing.streamFrameReader(reader), true)' "$SHELL_JS" || {
  echo "shell.js must reassemble one Control Stream before dispatching frames" >&2
  exit 1
}
grep -Fq 'dgramPump.abort()' "$SHELL_JS" || {
  echo "shell.js must abort datagram pump after frame wait (S0 long-lived WT)" >&2
  exit 1
}
S0_RS="${ROOT}/client/web-guest/src/s0_shell.rs"
test -f "$S0_RS" || {
  echo "missing s0_shell.rs (x0165)" >&2
  exit 1
}
grep -Fq 'alchemy/wt-lease/v1|' "$S0_RS" || {
  echo "s0_shell.rs missing LEASE_POP_PREFIX" >&2
  exit 1
}

grep -Fq 'protocol_mismatch' "$SHELL_JS" || {
  echo "shell.js missing protocol_mismatch demo" >&2
  exit 1
}
grep -Fq 'udp_unreachable' "$SHELL_JS" || {
  echo "shell.js missing udp_unreachable demo" >&2
  exit 1
}
grep -Fq 'demoEnabled' "$SHELL_JS" || {
  echo "shell.js must gate ?diag= behind demoEnabled (localhost or ?demo=1)" >&2
  exit 1
}
grep -Fq 'Reload page' "$INDEX" || {
  echo "index.html missing Reload page control" >&2
  exit 1
}

# shell.js MESSAGES keys must cover every WtCloseCode::as_str (+ udp_unreachable).
mapfile -t CLOSE_NAMES < <(grep -E 'Self::[A-Za-z]+ => "[a-z_]+"' "$WT_CONTROL" | sed -n 's/.*"\([a-z_]*\)".*/\1/p' | sort -u)
if [[ ${#CLOSE_NAMES[@]} -lt 9 ]]; then
  echo "failed to extract WtCloseCode as_str names from wt_control.rs" >&2
  exit 1
fi
for name in "${CLOSE_NAMES[@]}" udp_unreachable; do
  grep -Fq "${name}:" "$SHELL_JS" || {
    echo "shell.js MESSAGES missing key: ${name}" >&2
    exit 1
  }
done

caddy_csp="$(extract_csp_caddy)"
if [[ -z "$caddy_csp" ]]; then
  echo "Caddyfile.example missing quoted Content-Security-Policy" >&2
  exit 1
fi
# Required tokens must appear in both CSPs (full-string equality is brittle across quoting).
for tok in "default-src 'self'" "object-src 'none'" "frame-ancestors 'none'" "wasm-unsafe-eval" "require-trusted-types-for 'script'" "trusted-types alchemy-web-guest"; do
  echo "$csp_line" | grep -Fq "$tok" || {
    echo "_headers CSP missing token: $tok" >&2
    exit 1
  }
  echo "$caddy_csp" | grep -Fq "$tok" || {
    echo "Caddyfile CSP missing token: $tok" >&2
    exit 1
  }
done
if echo "$caddy_csp" | grep -Eq '(^|[;[:space:]])trusted-types([^;]*[[:space:]]|[[:space:]]+)default([;[:space:]]|$)'; then
  echo "Caddyfile must not allow Trusted Types default policy" >&2
  exit 1
fi
if echo "$caddy_csp" | grep -Fq "'unsafe-inline'" || echo "$caddy_csp" | grep -Fq "'unsafe-eval'"; then
  echo "Caddyfile CSP must not include unsafe-inline / unsafe-eval" >&2
  exit 1
fi
grep -Fq 'no-store' "$CADDY" || {
  echo "Caddyfile.example missing no-store" >&2
  exit 1
}
grep -Fq 'immutable' "$CADDY" || {
  echo "Caddyfile.example missing immutable" >&2
  exit 1
}
# Caddy should bind immutable to assets path matcher.
grep -Eq 'path /assets/\*|@hashed' "$CADDY" || {
  echo "Caddyfile.example missing /assets/* path matcher for immutable" >&2
  exit 1
}

grep -Fq 'WtCloseCode' "$DIAG" || {
  echo "diagnostics.rs missing WtCloseCode" >&2
  exit 1
}
grep -Fq 'WtCloseCode::ALL' "$DIAG" || {
  echo "diagnostics.rs must use WtCloseCode::ALL (no hand-copied close list)" >&2
  exit 1
}
grep -Fq 'ProtocolMismatch' "$DIAG" || {
  echo "diagnostics.rs missing ProtocolMismatch" >&2
  exit 1
}
grep -Fq 'UdpUnreachable' "$DIAG" || {
  echo "diagnostics.rs missing UdpUnreachable" >&2
  exit 1
}
grep -Fq 'reload_suggested' "$DIAG" || {
  echo "diagnostics.rs missing reload_suggested" >&2
  exit 1
}

# Soft reminder: example connect-src is wide open (ops must tighten for prod).
if echo "$csp_line" | grep -Fq "https:"; then
  echo "note: connect-src still allows https: (tighten to official Origins before public launch)" >&2
fi

echo "web-guest public-edge headers + shell + diagnostics contract OK"
