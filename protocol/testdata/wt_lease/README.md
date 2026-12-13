# x015d WT lease renew contract

SSoT for WebTransport **lease renew** framing on the dedicated control Stream
(design D12 / §5.1).

Implemented in Rust: `alchemy_protocol::wt_lease`.

| Item | Value |
|:---|:---|
| Request kind | `0x0016` (`KIND_LEASE_RENEW`) |
| Ack kind | `0x0017` (`KIND_LEASE_RENEW_ACK`) |
| Carriage | control Stream only (see `space_transport`) |
| PoP canonical | `alchemy/wt-lease/v1\|{sub}\|{room_id}\|{jti}\|{ts}\|{nonce}` |
| Request payload | `session_pub(32)` + `ts(u64 BE)` + `nonce_len(u8)` + nonce + `sig(64)` |
| Ack payload | `status(u8)` + `expires_in(u32 BE)` + `reason_len(u8)` + UTF-8 reason |
| Renew hint | `LEASE_RENEW_HINT_SECS = 240` (before ≈300s mTLS TTL) |
| Close code | `lease_denied` (`WtCloseCode::LeaseDenied`) for hard failures |

`spk_hash` binding (SHA-256 of `session_pub`) is enforced by **Gateway** on renew
(OpenSSL SHA-256). relay-agent copies ticket `spk_hash` into the cert Subject only;
it does not see the renew frame's `session_pub`.
