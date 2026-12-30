# L3 — `relay-server/` + `relay-agent/` + `wt-gateway/`

[← protocol](07_protocol.md) · [次: client workspace →](09_client_workspace.md)

---

## 役割分担

```mermaid
flowchart TB
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff
    classDef rust fill:#005f73,stroke:#94d2bd,color:#fff

    relayServer["relay-server/<br/>config*.json5<br/>zenohd プロセス用設定"]:::cfg
    relayAgent["relay-agent/<br/>Rust HTTP allocate"]:::rust
    wtGw["wt-gateway/<br/>WT auth + Echo + narrow join"]:::rust

    world["world-server<br/>Allocation / WT ticket"]
    clients["client/app · host-server<br/>zenoh-connect"]
    browser["Browser Guest (Web)"]
    zenohd["zenohd バイナリ<br/>(外部・Gateway と同居)"]

    relayServer --> zenohd
    world -->|"JWT aud=alchemy-relay"| clients
    clients -->|"POST /v1/allocate + CSR"| relayAgent
    relayAgent -->|"JWKS 検証"| world
    relayAgent -->|"短命 mTLS 証明書"| clients
    clients -->|"TLS+mTLS で接続"| zenohd

    world -->|"WT ticket + wt_endpoint"| browser
    browser -->|"WT control Stream ticket"| wtGw
    wtGw -->|"verify claims / JWKS"| world
    wtGw -->|"POST /v1/wt/allocate<br/>CSR + WT ticket (x0157)"| relayAgent
    relayAgent -->|"短命 guest mTLS"| wtGw
    wtGw -->|"1 WT = 1 mTLS · loopback"| zenohd
    world -->|"revoke(room_id,sub) x015c"| wtGw
```

`relay-server/` にアプリソースはほぼ無く、**zenohd の JSON5**（`config.json5` / `config.lab.json5` / `config.wan.json5` 等）と scripts。`config.lab.json5`（s-1070）は連合ラボ用に multicast / gossip 探索を無効化した明示接続専用 TCP 設定。  
`relay-agent/` が Alchemy 側の allocate ゲート（ネイティブ Allocation + Web 案 A′）。  
`wt-gateway/` は Web Guest の **1-RTT 認証**（x0156）、**同居 zenohd への Echo 中継**（x0158）、および **狭い本番キー中継**（x015a: `input` / `frame`|`frame/cell` / `snapshot`）。

### 配備制約（D3d / x0158）

| 必須 | 禁止・非対象 |
|:---|:---|
| Gateway と zenohd を **同一ホスト／同一ラック**に置き、**loopback**（例: `tls/127.0.0.1:7447`）で結線する | **CDN エッジ**や広域 PoP への Gateway 配備 |
| **1 WT 接続 = 1 guest mTLS Session**（接続共有なし） | `allowPooling` 相当の Session 共有 |

---

## `relay-agent/` 内部

```
relay-agent/
└── src/
    ├── lib.rs           # 公開 API 配線
    ├── agent_state.rs   # JWKS / 設定・状態保持
    ├── capacity/        # s-1118 拠点全体の同時アクティブ割当上限（mod · tests）
    ├── http_server.rs   # Allocation HTTP ハンドラ
    ├── http_wire.rs     # HTTP/1.1 フレーミング・loopback 門番・/health 収容状態応答
    ├── csr_signer.rs    # OpenSSL CSR 署名
    ├── wt_allocate/     # x0157 POST /v1/wt/allocate（案 A′: mod · tests）
    ├── main.rs
    ├── metrics.rs
    ├── openssl_version.rs
    ├── throughput.rs
    └── tests.rs
```

```mermaid
flowchart LR
    http["HTTP listener"]
    alloc["POST /v1/allocate<br/>Allocation Token"]
    wt["POST /v1/wt/allocate<br/>WT ticket + CSR"]
    jwt["world JWKS verify"]
    claims["protocol wt_ticket claims"]
    thr["throughput<br/>sub×IP バケット"]
    cap["capacity<br/>拠点 CCU 上限 (s-1118)"]
    csr["OpenSSL CSR 署名"]
    met["metrics"]

    http --> alloc --> jwt --> thr --> cap --> csr
    http --> wt --> jwt --> claims --> thr --> cap --> csr
    http --> met
```

**音声（x014d）**: `relay-server/config.wan*.json5` の `audio-peer` ACL が `…/audio/{sender_sub}` 族（`…/audio/*`）の put / subscribe だけを host・guest 双方に許す（純中継・Storage なし）。ACL は証明書 CN 単位で、キー式の `{sender_sub}` 区間は偽装できる。送信者の真正性は ACL ではなく Ed25519 署名で決まる（[02_runtime_flows.md](02_runtime_flows.md#音声パスx0149x0154)）。

**編集増分 catchup（s-942）**: `relay-server/config.wan*.json5` は `…/snapshot` と同型の 4 ルール（`host-put-sim` / `host-egress-input` / `guest-sub-sim` / `guest-egress-sim`）に `…/edit_log` を明示許可し、guest の `put` ingress は引き続き deny とする（`.scripts/check-wan-acl-e2e-coverage.sh` と WAN `trust-probe` で固定）。

**cell 本線の上書き / 掴み補正（s-1205）**: `…/visual_overrides` と `…/grab_correct/*` を `host-put-sim` / `host-egress-declare` / `guest-sub-sim` / `guest-egress-sim` に明示する。guest の `put` ingress は deny。`frame/**` への拡大はしない。

**保証**: Token / WT ticket 検証後にクライアント CSR へ短命証明書を返す（秘密鍵は返さない）。Web 経路は無 ticket CSR を署名しない；claim 正本は `protocol/testdata/wt_ticket/`（コピー禁止）。**s-1118**: `relay_id` 不一致の Allocation Token を fail-closed 拒否（`401`）し、単一拠点内の同時アクティブ割当数にソフト上限（警告）／ハード上限（`429` + `Retry-After`、`/health` も過負荷 `429` を返却）を適用する。失敗時ロールバック・期限切れ自動回収・WT `lease_renew` 重複非カウントおよび失敗時原状復元によりアクティブ数をリークさせず、スクレイプ時 purge 同期の Prometheus メトリクス `alchemy_relay_active_allocations`（gauge）と `alchemy_relay_rejected_capacity_total`（counter）を公開する。なお `GET /health` は `world-server` のフェイルオーバー用 readiness/capacity プローブとしてハード上限時に `429` を返すため、コンテナ再起動を伴うオーケストレータの liveness probe へ直接結線してはならない。  
**非保証**: 分散クラスタ横断の CCU カウンタ、L7 Zenoh プロキシ、公網マルチリレー自動発見、Kick/revoke。

---

## `wt-gateway/` 内部（x0156 / x0158 / x015a / x015b / x015c）

```
wt-gateway/
├── src/
│   ├── lib.rs
│   ├── auth/           # 1-RTT 状態機械・pre-auth discard・HeartbeatMiss（x015b）・revoke（x015c）・lease（x015d）（mod · state · handshake）
│   ├── session.rs      # T1 (sub, room_id) ≤ 2・fail-closed（最古置換なし）・take_connections
│   ├── revoke.rs       # world S2S RevokeRequest / apply_revoke（x015c）
│   ├── lease.rs        # control Stream リース更新・PoP / renewable_until（x015d）
│   ├── ticket.rs       # claim / JWKS 検証
│   ├── allocate.rs     # allocate ゲート（認証後のみ；lease_renew フラグ）
│   ├── http_allocate.rs# POST /v1/wt/allocate + CSR (OpenSSL)
│   ├── internal_http.rs# POST /internal/v1/wt/revoke（feature live-wt・x0162）
│   ├── bind.rs         # allocate identity → Zenoh EchoBridge（1 WT = 1）
│   ├── zenoh_open.rs   # mTLS Session open
│   ├── room_bus.rs     # prefix ゲート + put/sub/query（InMemory / Zenoh）
│   ├── bridge.rs       # control / Datagram / uni Echo（space_transport）
│   ├── join.rs         # narrow join: input / frame / snapshot（x015a）
│   ├── live/           # feature `live-wt`: wtransport accept ↔ Auth/Join（x015f: mod · accept · driver · transport · cancel · tests）
│   ├── csr.rs
│   ├── sha256_hex.rs   # spk_hash 照合（OpenSSL CLI）
│   ├── origin.rs
│   ├── metrics.rs
│   └── bin/
│       ├── alchemy-wt-gateway.rs              # x0163 本番（JWKS + HTTP allocate + zenoh）
│       ├── alchemy-wt-gateway-demo.rs         # x0160 ローカル確認用（Fixed JWT・loopback）
│       ├── alchemy-wt-zenoh-push-smoke.rs     # x0161 Compose Host→Guest frame
│       ├── alchemy-wt-jwks-serve.rs           # x0166 フィクスチャ JWKS HTTP
│       ├── alchemy-wt-prod-gateway-smoke.rs   # x0166 agent+prod gateway 結線
│       └── alchemy-wt-auth-world-smoke.rs     # x0167 auth+world Compose 結線スモーク
└── tests/
    ├── auth_skeleton.rs
    ├── zenoh_echo_harness.rs
    ├── narrow_join_harness.rs
    ├── lease_renew_harness.rs
    ├── live_wt_narrow_join.rs      # feature live-wt（実ソケット往復）
    ├── live_wt_revoke_listener.rs  # x0162 internal HTTP revoke + cancel
    └── live_wt_jwks_lease.rs       # x0163 JWKS HTTP + ライブ入室 + リース ACK
```

**保証**: 制御 Stream の ticket フレーム（[`wt_control`](07_protocol.md)）検証成功と T1 登録まで allocate を呼ばない；偽 aud / 欠落 / 期限切れは protocol 共有ベクタで否定（`vector-harness` の claim 注入はテスト専用；本番経路は Stream→JWT）；認証前 Datagram / 他 Stream は **破棄のみ**（close しない）；P2 `allowed_prefix`；認証後は案 A′ allocate のうえ **prefix 内のみ** Echo（[`space_transport`](07_protocol.md) で control Stream と Datagram を分離；単一 Reliable 寄せなし；kind→carriage 共有ベクタは [`testdata/space_transport/vectors.json`](../../../../protocol/testdata/space_transport/vectors.json)、コピー禁止）；**狭い本番キー**（`KIND_INPUT`→`…/input` put、`…/frame` または 1 cell の sub→`KIND_FRAME_DELTA`、`KIND_SNAPSHOT_QUERY`→`…/snapshot` query）を [`NarrowJoinBridge`](../../../../wt-gateway/src/join.rs) ハーネスで往復；`PathLimits` は protocol 正本（経路交渉値；harness Default は契約ではない）；他 `room_id` / `wire_cap` への中継拒否；host generation 変化で WT を切らない；Origin 許可リスト；Cookie WT 認証なし；**zenohd 同居・CDN 不可**；T1 は 3 本目 `session_conflict` で既存 2 本を維持し、**最古置換なし**；認証済み `HeartbeatMiss` は当該 conn のスロットのみ解放（x015b）；**kick/deny revoke（x015c）** は `(sub, room_id)` SessionTable のみを `session_revoked` で閉じ、呼び出し側が当該 RoomBus/mTLS を drop（非対象キーは非巻き込み；メトリクスに revoke 理由）；**リース更新（x015d / D12）** は認証後制御 Stream の `KIND_LEASE_RENEW` + `session_sk` PoP（`spk_hash` 照合）で `now < renewable_until` のあいだ `lease_renew` allocate → [`AuthOutcome::LeaseRenewed`]（WT は閉じず呼び出し側が mTLS/RoomBus を差し替え）；access JWT は見ない。**feature `live-wt`（x015f）** で `wtransport` 待受を [`live`](../../../../wt-gateway/src/live/mod.rs) に結線し、実ソケットで Intent / frame_delta / snapshot の狭い往復を CI（`live_wt_narrow_join`）が検証する。CI の自動検証は ticket→allocate ゲート→`InMemoryRoomBus` Echo / narrow join / revoke / lease renew / live WT と `HttpWtAllocate`／`bind_zenoh_echo`／[`open_zenoh_room_bus`](../../../../wt-gateway/src/bind.rs) API；**x0161** で [`ZenohRoomBus`](../../../../wt-gateway/src/room_bus.rs) の `declare_subscriber` → 有界 inbox → `poll_inbound`、live `zenoh_bus_factory`、リース `replace_bus` 再 subscribe、および Compose CI（[`.scripts/smoke-compose-wt-zenoh-push.sh`](../../../../.scripts/smoke-compose-wt-zenoh-push.sh)）Host frame put → Guest `KIND_FRAME_DELTA`。Echo 用の env 付き ignored スモークは任意併存。  
**保証（x0162 追記）**: feature `live-wt` で loopback `POST /internal/v1/wt/revoke`（`x-alchemy-internal-token`）→ [`apply_revoke`](../../../../wt-gateway/src/revoke.rs) + [`ConnCancelRegistry`](../../../../wt-gateway/src/live/cancel.rs) → 対象 WT を `session_revoked` で切断（RoomBus drop；偽 token は 401・切断なし；マッチ 0 も 200）。env `WT_GATEWAY_INTERNAL_LISTEN`（既定 `127.0.0.1:7451`）/ `WT_GATEWAY_INTERNAL_TOKEN`（有効化時必須・fail-closed）。  
**保証（x0163 追記）**: 本番 bin `alchemy-wt-gateway`（`WORLD_JWKS_URL` + `RELAY_WT_ALLOCATE_URL` + `ZENOH_CONNECT` + `WT_GATEWAY_ORIGINS` いずれも空/未設定は fail-closed）が `JwtTicketVerifier` / `HttpWtAllocate` / `zenoh_bus_factory` を結線；CI `live_wt_jwks_lease` がフィクスチャ JWKS HTTP + RS256 ticket のライブ入室・偽署名拒否・時計加速後の `KIND_LEASE_RENEW`→ACK を検証（allocate は `RecordingAllocate`・バスは InMemory；HTTP allocate/zenoh 実往復は本 CI 外）；`alchemy_web_guest::LeaseRenewScheduler` が `RENEW_HINT_SECS` で due フレームを生成し、ACK 後にのみ `mark_renewed`（`now` 注入）。  
**保証（x0166 追記）**: CI [`.scripts/smoke-compose-wt-prod-gateway.sh`](../../../../.scripts/smoke-compose-wt-prod-gateway.sh)（workflow `wt-prod-gateway-compose`）が Compose **zenohd** + フィクスチャ JWKS と **relay-agent / alchemy-wt-gateway イメージ**（[`docker-compose.e2e.relay-site.yml`](../../../../docker-compose.e2e.relay-site.yml)）を結線し、RS256 正当 ticket → allocate → Host frame put → `KIND_FRAME_DELTA`、および偽署名 ticket の入室拒否を検証する（ホスト側はスモーク client のみ `cargo`）。  
**保証（x0167 追記）**: CI [`.scripts/smoke-compose-wt-auth-world.sh`](../../../../.scripts/smoke-compose-wt-auth-world.sh) が Compose **auth+world+zenohd** + 同 relay-site イメージで **world JWKS mint**（login→guest `/tokens`）→ allocate → frame を検証；world Phoenix が Guest `public/` を x015e 相当ヘッダで配信（`WEB_GUEST_STATIC_DIR`）；auth は公式 Origin CORS（`AUTH_CORS_ORIGINS`・未設定はオフ）。  
**保証（x0168 追記）**: `relay-agent/Dockerfile`・`wt-gateway/Dockerfile`（Apache-2.0）と `docker-compose.e2e.relay-site.yml` が zenohd 同居の拠点を定義。CI Linux では gateway/agent を **host network** とし、WAN 開発証明書（SAN=`IP:127.0.0.1`）のまま `tls/127.0.0.1:7547` と loopback allocate（P0-4）を維持。ホスト cargo 常設は置換済み（スモーク bin のみホスト）。  
**保証（x0169 追記）**: 手動デモ KEEP 入口 [`.scripts/web-guest-demo-up.sh`](../../../../.scripts/web-guest-demo-up.sh)（`make web-guest-demo-up`）が auth+world+zenohd+relay-site を teardown せず起動し、seeds で既定 room を ensure したうえで world Origin を `WT_GATEWAY_ORIGINS` に入れた **Chrome S0 URL**（`certhash` 付き）を印字する。`web-guest-demo-url` / `web-guest-demo-down` で再印字・片付け。
**保証（s-692）**: Windows Docker Desktop 用 [専用 Compose](../../../../docker-compose.dev.web-guest-room.yml) は通常のブリッジネットワークを使う。Gateway と Agent がネットワーク名前空間を共有し、allocate は公開しない。外への HTTP/TCP/UDP は Windows のループバックに bind する。Gateway は認証・allocate・購読後に `JOIN_READY`、Guest の Manifest/Snapshot query と bind/steady Intent を認可済み prefix 内の既存 Host キーにだけ中継する。WAN ACL の追加は既存 `manifest` の query/reply だけ。kind ごとのサイズ上限と MTU による Frame uni Stream の詳細は [protocol](07_protocol.md)。

**非保証**: feature 無しビルドでのライブ待受、非 loopback / CDN への revoke 公開、durable revoke outbox、Chrome / Playwright CI、公開用 Gateway の運用、マルチリレー、Windows の host network 依存、Host put なしの canvas ラベル帯、kind ごとの上限を超える配信、フル Moore / 音声 / 編集本線。**x0160 デモ bin**（`alchemy-wt-gateway-demo`）は Fixed JWT・InMemory・loopback のみ（本番配置禁止；任意で internal revoke を env 有効化可；`spk_hash` 無しのため lease ACK は非保証）。
