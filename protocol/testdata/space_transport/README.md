# x0158 / x0159 / x015a SpaceTransport kind → carriage

SSoT for post-auth WebTransport **kind** numbers and D11 carriage rules
(design §5.1 / D11 / D19). Implemented in Rust: `alchemy_protocol::space_transport`.

Shared test vectors: [`vectors.json`](vectors.json) (accept / carriage mismatch /
oversized Datagram). Gateway and `client-core` **must reference** this file — do not
copy into other crates.

| Kind | Value | Carriage |
|:---|:---|:---|
| `control` | `0x0010` | Dedicated Reliable Stream |
| `edit` | `0x0011` | Separate Reliable Stream (not control) |
| `frame_delta` | `0x0012` | Datagram if **wire** ≤ maxDatagramSize; else **one** uni Stream (never split) |
| `audio` | `0x0013` | Datagram only (wire ≤ maxDatagramSize; **no** uni fallback) |
| `input` (x015a Intent) | `0x0014` | Datagram only (wire ≤ maxDatagramSize; **no** uni fallback) |
| `snapshot_query` (x015a) | `0x0015` | Control Stream only |
| `lease_renew` (x015d) | `0x0016` | Control Stream only (see `wt_lease`) |
| `lease_renew_ack` (x015d) | `0x0017` | Control Stream only (see `wt_lease`) |
| `echo_control` (harness) | `0x00E0` | Control Stream only |
| `echo_datagram` (harness) | `0x00E1` | Datagram only (oversized → reject; **no** uni fallback) |

Frame layout (same family as `wt_control`): `u16 BE kind` + `u32 BE payload_len` + bytes
(`SPACE_FRAME_HEADER_BYTES` = 6). **Wire size** = header + payload; Datagram decisions
compare wire size to path `maxDatagramSize` (not bare payload).

### `vectors.json` schema

| Field | Meaning |
|:---|:---|
| `kind` | u16 kind number |
| `payload_len` | Application payload bytes (excludes 6 B header) |
| `max_datagram` | Path `maxDatagramSize` (entire Datagram) |
| `expect` | `accept` \| `reject` |
| `carriage` | Required carriage when `expect=accept` (`control_stream` / `edit_stream` / `datagram` / `uni_stream`) |
| `observed` | Optional inbound observed carriage; when set, asserts `assert_inbound_carriage` |
| `reason` | Required when `expect=reject`: `carriage_mismatch` / `datagram_too_large` / `unknown_kind` |

Echo Zenoh key suffixes under P2 `allowed_prefix`:

| Lane | Suffix |
|:---|:---|
| control | `echo/control` |
| datagram | `echo/datagram` |

Narrow-join Zenoh key suffixes (x015a; same room bus as native):

| Kind / role | Suffix |
|:---|:---|
| `input` put | `input` |
| `frame_delta` sub (room) | `frame` |
| `frame_delta` sub (one cell) | `frame/cell/{cx}_{cy}_{cz}` |
| `snapshot_query` | `snapshot` |

`maxDatagramSize` is path-negotiated — do not hard-code a Gateway MTU as the contract.
