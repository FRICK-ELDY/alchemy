# alchemy-wt-gateway (x0156 / x0158 / x015a–x015f / x0161 / x0162 / x0163 / x0166 / x0168)

WebTransport Gateway (Apache-2.0): **1-RTT auth**, **co-located zenohd Echo**, **narrow join** (`input` / `frame` / `snapshot`), **ZenohRoomBus push subscribe** (x0161), **T1 / HB miss** cleanup (no oldest replacement), **kick revoke** (`session_revoked`), optional **live `wtransport` accept** (feature `live-wt`, x015f), **loopback internal HTTP revoke listener** (x0162), **production JWKS live bin + lease renew CI** (x0163), and **Compose relay-site Docker images** (zenohd + agent + gateway, x0168; smoke since x0166).

## Deployment (D3d) — required

| Rule | Detail |
|:---|:---|
| **Co-locate with zenohd** | Same host / same rack; connect over **loopback** (e.g. `tls/127.0.0.1:7447`) |
| **Do not put on CDN edge** | Gateway holds guest mTLS keys and mid-path ciphertext; CDN / multi-tenant edge is out of scope |
| **1 WT = 1 mTLS** | No `allowPooling`-style session sharing across browser connections |

See also [architecture `08_relay.md`](../.workspace/0_doc/architecture/current/08_relay.md) and [trust-boundary.md](../.workspace/0_doc/architecture/trust-boundary.md).

## Guarantees

- 1-RTT default: first client bidi stream carries a protocol auth-ticket frame; **allocate is not
  called** until ticket verify + T1 registration succeed
- Claims via [`alchemy_protocol::wt_ticket`](../protocol/testdata/wt_ticket/) (no local vector copy)
- Control framing / close codes / P2 prefix via [`alchemy_protocol::wt_control`](../protocol/src/wt_control.rs)
- T1 fail-closed: `(sub, room_id)` ≤ 2; third → `session_conflict` (existing two kept; **no** oldest replace)
- Authenticated `HeartbeatMiss` frees that connection's T1 slot only (x015b)
- Kick / deny revoke (x015c): `(sub, room_id)` SessionTable → close with `session_revoked`;
  caller drops that WT's RoomBus / mTLS; non-matching sessions untouched
- Pre-auth datagrams / extra streams discarded (not processed, not buffered)
- After auth: `RecordingAllocate` or HTTP `POST {RELAY_WT_ALLOCATE_URL}/v1/wt/allocate` (CSR via
  OpenSSL CLI) → optional mTLS open to zenohd
- Echo: [`alchemy_protocol::space_transport`](../protocol/src/space_transport.rs) kinds — **control
  Stream** and **Datagram** lanes stay distinct; foreign `room_id` / `wire_cap` keys are denied
- Room join: the first Gateway control reply is the empty `KIND_JOIN_READY` after ticket
  verification, allocate, RoomBus open and frame subscribe. Send the auth ticket alone; wait
  for readiness before sending room traffic. Clients reading subsequent replies must consume
  readiness or skip it by kind.
- Reliable `KIND_INPUT_BIND` and Datagram `KIND_INPUT` put the unchanged sealed bytes on
  `{prefix}input`. The Host, not the Gateway, decides bind acceptance. `KIND_MANIFEST_QUERY`
  and `KIND_SNAPSHOT_QUERY` get the matching queryable under that prefix and return the sealed
  bytes under the same kind. If no sample is available, no reply is sent.
- Subscribed `{prefix}frame` or one `frame/cell/…` → `KIND_FRAME_DELTA`, on Datagram only if
  the whole frame fits the live connection limit, otherwise on one uni Stream. Payload
  ceilings are defined in [`space_transport`](../protocol/testdata/space_transport/).
- Host generation change does **not** close WT (D14)
- Lease renew (x015d / D12): control Stream `KIND_LEASE_RENEW` + `session_sk` PoP;
  re-allocate with `lease_renew` while `now < renewable_until`; WT stays open
  (`AuthOutcome::LeaseRenewed` → caller swaps mTLS / RoomBus and re-subscribes frame).
  Access JWT not consulted.
- `ZenohRoomBus` push (x0161): `declare_subscriber` → bounded inbox → `poll_inbound`.
  Compose CI verifies Host frame delivery and the Guest–Host Manifest query/reply through
  the WAN ACL (`.scripts/smoke-compose-wt-zenoh-push.sh`).
- Internal revoke listener (x0162, `live-wt`): loopback
  `POST /internal/v1/wt/revoke` + `x-alchemy-internal-token` → `apply_revoke` +
  `ConnCancelRegistry` → WT `session_revoked` (401 on bad token; 200 on zero matches)
- Production live path (x0163): `alchemy-wt-gateway` wires `JwtTicketVerifier` (`WORLD_JWKS_URL`) +
  `HttpWtAllocate` + `zenoh_bus_factory`; CI `live_wt_jwks_lease` proves JWKS HTTP ticket accept /
  forge reject / live lease ACK. Client [`LeaseRenewScheduler`](../client/web-guest/src/lease.rs)
  schedules `RENEW_HINT_SECS` renew frames from injected `now`.
- Compose agent + prod gateway (x0166 / x0168): `.scripts/smoke-compose-wt-prod-gateway.sh`
  starts Compose zenohd + `docker-compose.e2e.relay-site.yml` images (fixture JWKS profile,
  `relay-agent` + `alchemy-wt-gateway` on Linux host network for WAN cert SAN), then live WT
  smoke (`HttpWtAllocate` → Host put → `KIND_FRAME_DELTA`; forged ticket rejected). Host
  `cargo` builds the smoke client only.
- Origin allowlist; Cookie WT auth not implemented

## Non-guarantees

- Default build without feature `live-wt` (event/harness only)
- CDN edge / remote PoP deployment / non-loopback revoke bind
- Full Moore Interest, voice, edit bus
- Chrome CI; static shell login / `/tokens` / `session_sk` (demo still Fixed JWT)
- Durable revoke retry when Gateway is down (world best-effort)
- auth/world bundled into relay-site Compose; multi-relay / CDN Gateway

## Binaries

| Bin | Role |
|:---|:---|
| `alchemy-wt-gateway` | **Production** (x0163): JWKS + HTTP allocate + Zenoh factory |
| `alchemy-wt-gateway-demo` | **Local demo only** (x0160): Fixed JWT + InMemory |
| `alchemy-wt-zenoh-push-smoke` | Compose Host→Guest frame smoke (x0161) |
| `alchemy-wt-jwks-serve` | Fixture JWKS HTTP for smoke (x0166) |
| `alchemy-wt-prod-gateway-smoke` | Live WT vs prod gateway + agent (x0166) |

## Environment

| Variable | Role |
|:---|:---|
| `WORLD_JWKS_URL` | **Required (prod bin)** world JWKS HTTP URL |
| `RELAY_WT_ALLOCATE_URL` | **Required (prod bin)** relay-agent base (e.g. `http://127.0.0.1:7450`) |
| `ZENOH_CONNECT` | **Required (prod bin)** co-located endpoint (e.g. `tls/127.0.0.1:7447`) |
| `WT_GATEWAY_ORIGINS` | **Required (prod bin)** comma-separated Origin allowlist |
| `WT_GATEWAY_BIND` | WT listen (default `127.0.0.1:4433`) |
| `WT_GATEWAY_ENDPOINT` | Ticket `aud` / config endpoint (default derived from bind) |
| `RELAY_MTLS_WORK_DIR` | Short-lived guest PEM work dir |
| `ZENOH_TLS_ROOT_CA` | zenohd / client CA path |
| `OPENSSL_BIN` | OpenSSL for CSR generation (default `openssl`) |
| `WT_GATEWAY_INTERNAL_LISTEN` | Revoke HTTP bind (default `127.0.0.1:7451`; loopback only) |
| `WT_GATEWAY_INTERNAL_TOKEN` | Required to enable revoke listener (fail-closed if listen set without token) |
| `ALCHEMY_WT_CERTHASH_FILE` | Optional: write base64url cert hash on startup (smoke / ops) |
| `ALCHEMY_WT_CERT_FILE` | Optional: write the public certificate (no key) on startup for expiration checks |

## Test

```powershell
cd wt-gateway
cargo test --features vector-harness,live-wt
cargo deny check --all-features
```

Narrow join harness: `cargo test --features vector-harness narrow_join_harness`.  
Live WT (x015f): `cargo test --features vector-harness,live-wt live_wt_intent`.  
Revoke listener (x0162): `cargo test --features vector-harness,live-wt --test live_wt_revoke_listener`.  
JWKS + lease (x0163): `cargo test --features vector-harness,live-wt --test live_wt_jwks_lease`.

### Production live Gateway (x0163)

```powershell
$env:WORLD_JWKS_URL="http://127.0.0.1:4000/.well-known/jwks.json"
$env:RELAY_WT_ALLOCATE_URL="http://127.0.0.1:7450"
$env:ZENOH_CONNECT="tls/127.0.0.1:7447"
$env:WT_GATEWAY_ORIGINS="https://app.example"
cargo run --features live-wt --bin alchemy-wt-gateway
```

### Browser local demo (x0160)

**Local-only** Fixed-JWT Gateway (prints cert hash + Chrome URL):

```powershell
cargo run --features live-wt --bin alchemy-wt-gateway-demo
```

Then serve the shell with [`../client/web-guest/static/Caddyfile.live-demo.example`](../client/web-guest/static/Caddyfile.live-demo.example) and open the printed URL. See [`../client/web-guest/static/README.md`](../client/web-guest/static/README.md).

Live mTLS Echo smoke (ignored by default): set `ZENOH_CONNECT`, `ZENOH_TLS_CONNECT_CERT`,
`ZENOH_TLS_CONNECT_KEY`, `ALCHEMY_ALLOWED_PREFIX`, then
`cargo test --features vector-harness live_zenoh_mtls_smoke -- --ignored`.

Zenoh push Compose (x0161; needs Docker):

```powershell
bash .scripts/smoke-compose-wt-zenoh-push.sh
```

Agent + prod gateway Compose (x0168 images; needs Docker + openssl):

```powershell
bash .scripts/smoke-compose-wt-prod-gateway.sh
```

Auth + world mint Compose (x0167 + x0168 site images; needs Docker + openssl):

```powershell
bash .scripts/smoke-compose-wt-auth-world.sh
```

Docker image (repo-root context):

```powershell
docker build -f wt-gateway/Dockerfile -t alchemy-wt-gateway:local .
```
