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
| `manifest_query` (#692) | `0x0018` | Control Stream; empty Guest request, sealed Manifest reply with the same kind |
| `input_bind` (#692) | `0x0019` | Control Stream; Guest → Gateway, sealed InputEvent, no Gateway acknowledgment |
| `join_ready` (#692) | `0x001A` | Control Stream; empty Gateway → Guest only, first reply after allocate, RoomBus and frame subscribe succeed |
| `echo_control` (harness) | `0x00E0` | Control Stream only |
| `echo_datagram` (harness) | `0x00E1` | Datagram only (oversized → reject; **no** uni fallback) |

Frame layout (same family as `wt_control`): `u16 BE kind` + `u32 BE payload_len` + bytes
(`SPACE_FRAME_HEADER_BYTES` = 6). **Wire size** = header + payload; Datagram decisions
compare wire size to path `maxDatagramSize` (not bare payload).

The first Guest frame on control is the auth ticket, sent alone. New clients wait for
`join_ready` before sending post-auth traffic. Older clients that do not wait for readiness
can ignore the new empty frame, but readers expecting a specific first reply must consume it
before reading that reply. `join_ready` confirms the Gateway path, not Host bind acceptance
or application readiness. Control readers must handle split and coalesced frames.

The legacy ceiling remains 64 KiB for kinds without a specific limit. Sealed `frame_delta`
and snapshot replies use 256 KiB + 40 B, sealed Manifest replies use 1 MiB + 40 B,
and sealed `input_bind` uses 32 KiB + 40 B (native protobuf decode ceilings plus AEAD
overhead). A snapshot request retains the 64 KiB framing ceiling; the Host separately
validates its own optional query body. `manifest_query` requests and `join_ready` have no body.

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
| `input` / `input_bind` put | `input` |
| `frame_delta` sub (room) | `frame` |
| `frame_delta` sub (one cell) | `frame/cell/{cx}_{cy}_{cz}` |
| `snapshot_query` | `snapshot` |
| `manifest_query` | `manifest` |

`maxDatagramSize` is path-negotiated — do not hard-code a Gateway MTU as the contract.
