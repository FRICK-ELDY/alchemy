# alchemy-wt-gateway (x0156)

WebTransport Gateway **auth skeleton** (Apache-2.0). Zenoh / live QUIC bind are out of scope
([x0158](../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md)).

## Guarantees

- 1-RTT default: first client bidi stream carries a protocol auth-ticket frame; **allocate is not
  called** until ticket verify + T1 registration succeed
- Claims via [`alchemy_protocol::wt_ticket`](../protocol/testdata/wt_ticket/) (no local vector copy)
- Control framing / close codes / P2 prefix via [`alchemy_protocol::wt_control`](../protocol/src/wt_control.rs)
- T1 fail-closed: `(sub, room_id)` ≤ 2; third → `session_conflict`
- Pre-auth datagrams / extra streams discarded (not processed, not buffered)
- Origin allowlist; Cookie WT auth not implemented

## Non-guarantees

- `wtransport` server binary / browser E2E
- relay-agent allocate signing (x0157)
- Zenoh echo (x0158)

## Test

```powershell
cd wt-gateway
cargo test
cargo deny check
```
