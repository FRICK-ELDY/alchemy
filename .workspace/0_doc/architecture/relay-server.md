# relay-server

> **正本**: [`relay-server/`](../../../relay-server/)  
> **ステータス**: ローカル done · WAN TCP（x001b）→ **WAN TLS（x0022）** → **WAN mTLS + role ACL（x004e）** → **world 短命 mTLS（x0066）**  
> **役割**: zenohd の設定・待受（空間同期の仲介）。短命 client 証明書の **署名**は拠点 **world-server**（x0066）。**Relay Agent**（[`relay-agent/`](../../../relay-agent/)）は互換フォールバック

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| 同一マシン / LAN の pub-sub（`config.json5` tcp・ACL オフ） | JWKS / Room Token ACL（検証は host-server） |
| TCP リスナ `0.0.0.0:7447`（localhost + LAN、x0014） | CCU・帯域 QoS；**router max payload**（アプリ側 decode 上限は [protocol.md](protocol.md) x003b） |
| WAN: ConoHa 上 zenohd の **TLS+mTLS** 待受（client CA で検証） | Billing / 第三者リレー / ACL ホットリロード |
| WAN: role CN キー族 ACL（`alchemy-host` / `alchemy-guest`）+ default deny + **非対称 put**（guest sim: sub ingress + put egress、put ingress deny）+ **`declare_subscriber` egress**（`host-egress-declare` / `guest-egress-interest`）；`shared_memory` off | per-room 動的 subject；第1壁による部屋キー秘匿；`wire_cap` トピック名の秘匿（wildcard subscribe で列挙されうる） |
| WAN: **音声（x014d）のみ対称** — `audio-peer` で host / guest 双方が `…/audio/*`（1 セグメント固定・`audio/**` 禁止）に `put`・`declare_subscriber`（ingress/egress）。Storage なしの純粋中継。Hermetic WAN E2E（[x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md)）はこの ACL 上の mTLS zenohd 経由で走る | 音声のルーム間分離・帯域隔離・退室/キック判定；`{sender_sub}` セグメントの真正性；低遅延（`tls/` TCP の HoL）；帯域 QoS；受信予算（[x0151](../../roadmap/slices/x0151-client-zenoh-voice-bus-and-fast-mute.md)・client 側）；Compose で音声パイプライン遅延は [x0154 Phase 2c](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c) に**記録**するが **Frame 非併走のため空間同期影響は未計測**・口→耳／公開 SLA には使わない |
| client/host の `ZENOH_CONNECT`（既定 localhost `tcp`；WAN は `tls/` + world `mtls` または allocate） | 送信元 IP allowlist（任意の追加硬化）；Relay Allocation の課金フィールド |

**音声キー族（x014d）の非保証**: ACL は CN 単位のため、キー式末尾 `{sender_sub}` は偽装可能（真正性は送信者署名）。ライブ送信者帰属は host 信頼。入室資格・退室・キックの判定、ルーム間のトラフィック分離・帯域隔離、JWT 検証は zenohd では行わない。現行 WAN は `tls/`（TCP）のみで、パケットロス時のヘッドオブラインブロッキングにより**低遅延は保証しない**（QUIC 等は後続検証）。切断時に peer を開かないこと・`allow_p2p: false` の遵守は **client / world の保証**であり、zenohd が P2P を「禁止した」とは書かない（偽 publish の防御責任は [trust-boundary.md](trust-boundary.md)）。

部屋の**機密性**は **Room 鍵 AEAD**（第2壁・[x0069](../../roadmap/slices/x0069-room-key-aead.md)）+ アプリ署名。`wire_cap` はキー式ルーティング用。運用手順: [`manual/relay-server-wan.md`](../manual/relay-server-wan.md)

## 設定ファイル

| ファイル | 用途 |
|:---|:---|
| [`config.json5`](../../../relay-server/config.json5) | ローカル / LAN（multicast ON・tcp・ACL オフ） |
| [`config.lab.json5`](../../../relay-server/config.lab.json5) | 連合ラボ専用（multicast OFF・gossip OFF・tcp・ACL オフ、s-1070） |
| [`config.wan.json5`](../../../relay-server/config.wan.json5) | ConoHa 公網（multicast OFF・**tls+mTLS+ACL**） |

運用手順（WAN 正本: world 発行 mTLS / zenohd 検証 / Relay Agent 互換）: [`manual/relay-server-wan.md`](../manual/relay-server-wan.md)  
DNS / Let's Encrypt（追加）: [`manual/relay-server-dns.md`](../manual/relay-server-dns.md)

## MVP キー式（x004e）

| 用途 | キー |
|:---|:---|
| RenderFrame | `alchemy/dev/room/{room_id}/{wire_cap}/frame` |
| RenderFrame (cell) | `alchemy/dev/room/{room_id}/{wire_cap}/frame/cell/{cx}_{cy}_{cz}`（x00be ACL `frame/cell/*` 明示；x00c0 host セル別 dirty soft-put） |
| RenderFrame (lod) | `alchemy/dev/room/{room_id}/{wire_cap}/frame/lod/{lx}_{ly}_{lz}`（x00c7 ACL `frame/lod/*` 明示；中距離 sync LOD · user_root ≤5 Hz） |
| VisualOverrides | `alchemy/dev/room/{room_id}/{wire_cap}/visual_overrides`（s-1205 ACL 明示；host put / guest sub） |
| GrabCorrect | `alchemy/dev/room/{room_id}/{wire_cap}/grab_correct/{slot}`（s-1205 ACL `grab_correct/*` 明示；host put / guest sub） |
| Audio | `alchemy/dev/room/{room_id}/{wire_cap}/audio/{sender_sub}`（x014d ACL `audio/*` のみ明示・host/guest 双方 put+subscribe；zenohd は Storage なしの純粋中継） |
| InputEvent | `alchemy/dev/room/{room_id}/{wire_cap}/input` |
| SceneManifest | `alchemy/dev/room/{room_id}/{wire_cap}/manifest` |
| PresenceState | `alchemy/dev/room/{room_id}/{wire_cap}/presence` |
| Snapshot | `alchemy/dev/room/{room_id}/{wire_cap}/snapshot` |
| Edit / EditLog | `alchemy/dev/room/{room_id}/{wire_cap}/edit` · `…/edit_log`（s-942: `…/snapshot` と同型の最小権限 queryable/get ACL；guest `put` ingress は deny） |
| Inventory spawn | `alchemy/dev/room/{room_id}/{wire_cap}/inventory/spawn`（x006d / x0081） |
| Inventory despawn | `alchemy/dev/room/{room_id}/{wire_cap}/inventory/despawn`（x007b / x0081） |
| Liveliness | `alchemy/dev/room/{room_id}/{wire_cap}/alive/{sub}/{jti}` |
| Host control | `alchemy/dev/room/{room_id}/{wire_cap}/host_control`（**既定オフ**・x001e） |

`wire_cap` は world が room 作成時に発行し、Room Token / Allocation Token 応答で配布する（ルーティング用）。平文の機密性は Token JSON の **`room_key`**（x0069）による AEAD。

偽 publish 時の防御責任: [trust-boundary.md](trust-boundary.md)。

## トークン検証と mTLS 発行

zenohd は Token を見ない。**推奨（x0066）**: world が Room Token 発行時に CSR を受け、同一 client CA で短命 cert を返す。**互換（x004e / x00d3）**: Relay Agent が Allocation Token（`aud=alchemy-relay`）を world JWKS（**ureq** GET）で検証してから短命 mTLS 証明書を渡す。Room Token は従来どおり host-server。アプリ層の境界は [trust-boundary.md](trust-boundary.md)。
