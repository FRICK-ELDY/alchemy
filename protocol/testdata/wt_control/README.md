# x0156 WT Gateway control contract

SSoT for WebTransport Gateway **control framing**, application **close codes**,
`protocols` tokens, and P2 `allowed_prefix` (design §5 / D4b / D7 / D8 / D17 / D19).

Implemented in Rust: `alchemy_protocol::wt_control`.

| Item | Value |
|:---|:---|
| Auth ticket kind | `0x0001` (`KIND_AUTH_TICKET`) |
| Frame | `u16 BE kind` + `u32 BE payload_len` + UTF-8 JWT |
| Max payload | 4096 bytes |
| Auth deadline | 2000 ms (Gateway config default) |
| Protocol pin | `alchemy-wt/1` |
| Optional hdr opt | `alchemy-auth-hdr` |
| P2 prefix | `alchemy/dev/room/{room_id}/{wire_cap}/` |

Close code names (numeric in `WtCloseCode`): `auth_failed`, `origin_denied`,
`auth_timeout`, `frame_too_large`, `protocol_mismatch`, `session_conflict`,
`pre_auth_traffic`, `session_revoked` (x015c / D18 kick revoke),
`lease_denied` (x015d / D12 lease hard failure).

**x015e diagnostics:** user-facing copy maps these names via
`alchemy_web_guest::{PublicEdgeReason, diagnose_*}` using `WtCloseCode::ALL`
(no parallel close-code dialect). UDP/443 failure is client-local
(`udp_unreachable`) and is **not** a `WtCloseCode`.
