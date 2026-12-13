# x0158 / x0159 SpaceTransport kind → carriage

SSoT for post-auth WebTransport **kind** numbers and D11 carriage rules
(design §5.1 / D11 / D19). Implemented in Rust: `alchemy_protocol::space_transport`.

| Kind | Value | Carriage |
|:---|:---|:---|
| `control` | `0x0010` | Dedicated Reliable Stream |
| `edit` | `0x0011` | Separate Reliable Stream (not control) |
| `frame_delta` | `0x0012` | Datagram if ≤ maxDatagramSize; else **one** uni Stream (never split) |
| `audio` | `0x0013` | Datagram (≤ maxDatagramSize) |
| `echo_control` (harness) | `0x00E0` | Control Stream only |
| `echo_datagram` (harness) | `0x00E1` | Datagram only (oversized → reject; **no** uni fallback) |

Frame layout (same family as `wt_control`): `u16 BE kind` + `u32 BE payload_len` + bytes.

Echo Zenoh key suffixes under P2 `allowed_prefix`:

| Lane | Suffix |
|:---|:---|
| control | `echo/control` |
| datagram | `echo/datagram` |

`maxDatagramSize` is path-negotiated — do not hard-code a Gateway MTU as the contract.
