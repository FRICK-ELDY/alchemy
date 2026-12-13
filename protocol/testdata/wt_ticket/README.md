# x0155 WT ticket claim vectors

Shared claim fixtures for world-issued **WebTransport tickets** (design §6.1 / D4 / D12 / D19).
Consumers: `alchemy_protocol::wt_ticket`, world-server issuance tests,
[`wt-gateway/`](../../../wt-gateway/) ([x0156](../../../.workspace/roadmap/slices/x0156-wt-gateway-auth-skeleton.md)),
relay-agent ([x0157](../../../.workspace/roadmap/slices/x0157-relay-wt-ticket-allocate.md)).
**Do not copy** these files into other crates — use `wt_ticket::load_shared_vectors` / this path.

These vectors are **claim maps** (not signed JWT bytes). Signature / JWKS verification stays with
the issuer key (`alchemy-world` RS256). Claim shape and reject reasons are the SSoT here.

## Files

| File | Content |
|:---|:---|
| `vectors.json` | Catalog: `valid` / `missing_*` / `false_aud` / `expired` (+ related negatives) |

## Claim contract (§6.1)

| claim | required | notes |
|:---|:---|:---|
| `aud` | yes | Gateway URI; **must equal** configured `wt_endpoint` after normalize. Never the fixed string `alchemy-wt-gateway`. |
| `sub` | yes | user id |
| `room_id` | yes | room |
| `wire_cap` | yes | P2 routing secret (non-empty, ≤64, `[A-Za-z0-9_-]+`) |
| `role` | yes | `guest` only (host → no ticket) |
| `jti` | yes | audit id |
| `exp` | yes | short-lived connect window (unix seconds) |
| `renewable_until` | yes | bus-lease ceiling; **must be `> exp`** (documented relation) |
| `spk_hash` | recommended | lowercase hex **SHA-256** of raw 32-byte `session_pub` (world `World.WtTicket`; 64 hex chars) |

Normalize `aud` / `wt_endpoint`: trim ASCII whitespace; strip **exactly one** trailing `/` unless the string is exactly `/` (do not collapse multiple trailing slashes).

Fixed wall-clock for time-sensitive vectors: `now_unix = 1_700_000_000`.

OTP / world issuance embeds the same claims via `World.WtTicket` (live RS256). Rust validates
catalog entries with `wt_ticket::validate_claims`.
