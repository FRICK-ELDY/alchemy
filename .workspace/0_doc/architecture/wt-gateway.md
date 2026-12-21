# wt-gateway

> **正本**: [`wt-gateway/`](../../../wt-gateway/)（Apache-2.0）  
> **関連**: [overview](overview.md) · [relay-server](relay-server.md) · [trust-boundary](trust-boundary.md) · [protocol](protocol.md) · [current/08_relay.md](current/08_relay.md) · [`wt-gateway/README.md`](../../../wt-gateway/README.md)

ブラウザ Guest 向けの **WebTransport Gateway**。zenohd へ直接 mTLS 接続できない Web Guest に代わり、world 発行の WT ticket を検証して **relay-agent**（拠点 CA）から短命 guest mTLS を取得し、同居 zenohd との間で暗号文を中継する。

## 配備制約（D3d）

| 必須 | 禁止・非対象 |
|:---|:---|
| zenohd と **同一ホスト／同一ラックに同居**し、**loopback**（例: `tls/127.0.0.1:7447`）で接続する | **CDN エッジ**や広域 PoP への配備 |
| **1 WT 接続 = 1 guest mTLS Session**（`allowed_prefix` 単位の隔離） | `allowPooling` 相当の複数ブラウザ間 Session 共有 |

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| **1-RTT 制御 Stream 認証**: 受理後の既定経路は最初の client bidi 制御 Stream で `wt_control` の認証チケットフレームを受領し、`wt_ticket`（protocol 共有ベクタ正本）と world JWKS（RS256）で検証して T1 登録に成功するまで **allocate を呼ばない**。認証前の Datagram・非制御 Stream は処理・バッファせず破棄する。Origin 許可リスト・認証期限・フレームサイズ上限超過は切断。Cookie ベースの WT 認証は未実装 | feature `live-wt` 無しビルドでの `wtransport` / QUIC ライブ待受（既定ビルドはイベント／ハーネスのみ）；公式 Origin の `OriginAllowlist`（`WT_GATEWAY_ORIGINS`）への反映と一致検査の自動化・連合 UI（運営設定の責任） |
| **T1 有界セッション管理（fail-closed）**: 同一 `(sub, room_id)` の同時接続は最大 2 本（`MAX_SESSIONS_PER_SUB_ROOM`）。3 本目は既存接続に触れず `WtCloseCode::SessionConflict` で拒否（最古置換なし）。認証済み `HeartbeatMiss` は切断と同様に当該接続の T1 スロットのみ解放する | ブラウザ側の二重タブ抑止 UX（`navigator.locks` 等は [`client/web-guest`](../../../client/web-guest/) の責務） |
| **Kick / deny revoke**: `AuthGateway::revoke` は `(sub, room_id)` SessionTable の該当接続のみを `WtCloseCode::SessionRevoked` で切断し、呼び出し側が当該 WT の `RoomBus` / mTLS を drop する（他セッション非巻き込み）。feature `live-wt` では loopback `POST /internal/v1/wt/revoke`（`x-alchemy-internal-token` 必須・fail-closed）と `ConnCancelRegistry` を結線する | 非 loopback への revoke リスナ公開・CDN 経由の revoke・Gateway 停止時の durable revoke outbox（world 側 best-effort 通知） |
| **無停止リース更新**: 認証済み制御 Stream の `KIND_LEASE_RENEW` + `session_sk` PoP（`spk_hash` 照合）を受け、`now < renewable_until` の間は `lease_renew` で再 allocate して `AuthOutcome::LeaseRenewed` を返す。呼び出し側は **WT を閉じずに** mTLS / `RoomBus` を差し替えて frame を再購読する。access JWT の寿命は参照しない | デモバイナリ（`alchemy-wt-gateway-demo`）での `spk_hash` 検証・リース更新 ACK |
| **同居 zenohd 中継と Narrow Join**: 認証・allocate 後に 1 WT = 1 mTLS で同居 zenohd へ接続し、`space_transport` 定義に従い制御 Stream と Datagram レーンを分離して中継する（`allowed_prefix` 外のキーは拒否）。`NarrowJoinBridge` / `ZenohRoomBus`（`declare_subscriber` → 有界 inbox → `poll_inbound`）で `KIND_JOIN_READY` 通知後、`{prefix}input` put（`KIND_INPUT_BIND` / `KIND_INPUT`）・`{prefix}manifest` / `{prefix}snapshot` query・`{prefix}frame`（または単一 `frame/cell/*`）購読 → `KIND_FRAME_DELTA`（MTU 内は Datagram、超過は単一 uni Stream）を中継する。host generation 変化で WT を切断しない | フル Moore Interest（多セル追従）・音声（`…/audio/*`）・編集本線（`…/edit` / `…/edit_log`）・`space_transport` の kind 別サイズ上限超過配信 |
| **第2壁との責務分離**: Gateway は暗号文とルーティング用 prefix のみを扱い、User JWT / Room Token / `room_key` / `session_sk` は保持・復号しない | Gateway プロセス侵害時の接続メタデータ・タイミング・偽暗号文注入・DoS（平文機密性は第2壁 AEAD が保護） |
| **本番バイナリと Compose 拠点検証**: 本番 bin `alchemy-wt-gateway` は `JwtTicketVerifier`（`WORLD_JWKS_URL`）+ `HttpWtAllocate`（`RELAY_WT_ALLOCATE_URL`）+ `zenoh_bus_factory`（`ZENOH_CONNECT`）+ `WT_GATEWAY_ORIGINS` を結線し、必須環境変数の欠落・空は fail-closed。Compose 拠点イメージ（`docker-compose.e2e.relay-site.yml`）とスモーク CI で auth/world mint → allocate → Host frame 配信・偽署名拒否を検証する | 本番用 TLS 証明書の外部読み込み・差し替え（現行は自己署名 `localhost` / `127.0.0.1` / `::1` 固定）・公開用マルチリレー運用・Chrome / Playwright CI・デモ bin（`alchemy-wt-gateway-demo`：Fixed JWT + `InMemoryRoomBus` + loopback のみ）の本番配置 |

## バイナリ・環境変数（要約）

| バイナリ | 役割 |
|:---|:---|
| `alchemy-wt-gateway` | **本番用**: world JWKS + HTTP `POST /v1/wt/allocate` + `ZenohRoomBus` |
| `alchemy-wt-gateway-demo` | **ローカルデモ専用**: Fixed JWT + `InMemoryRoomBus` + loopback（本番配置禁止） |
| `alchemy-wt-*-smoke` / `alchemy-wt-jwks-serve` | Compose / CI スモーク用（push・prod gateway・auth/world 結線・フィクスチャ JWKS） |

本番 bin の必須環境変数: `WORLD_JWKS_URL` / `RELAY_WT_ALLOCATE_URL` / `ZENOH_CONNECT` / `WT_GATEWAY_ORIGINS`。revoke リスナは `WT_GATEWAY_INTERNAL_TOKEN` を設定すると有効化される（`WT_GATEWAY_INTERNAL_LISTEN` は省略可・既定 `127.0.0.1:7451`・loopback 限定；`WT_GATEWAY_INTERNAL_LISTEN` のみ指定してトークンを省略すると fail-closed）。全環境変数と起動コマンドは [`wt-gateway/README.md`](../../../wt-gateway/README.md) を参照。

## 参照スライス

| ID | 概要 |
|:---|:---|
| x0155 | world guest `/tokens` の WT ticket（`aud` = Gateway URI）+ `wt_endpoint` 発行、claim テストベクタ |
| x0156 | `wt-gateway` 1-RTT 認証骨格（`wt_control`・T1・P2 prefix・認証前破棄・allocate ゲート） |
| x0157 | `relay-agent` 案 A′ `POST /v1/wt/allocate`（CSR + WT ticket → world JWKS 検証 → 拠点 CA 署名） |
| x0158 | 同居 zenohd への 1 WT = 1 mTLS 接続と `space_transport` Echo（CDN 不可・host generation 非切断） |
| x015a | `NarrowJoinBridge`（`input` / `frame` / `snapshot` 狭い本番キー中継） |
| x015b | T1 `HeartbeatMiss` スロット解放（最古置換なし） |
| x015c | world kick/deny → `GatewayNotify.revoke` と `(sub, room_id)` `session_revoked` 切断 |
| x015d | 制御 Stream `KIND_LEASE_RENEW` + `session_sk` PoP による mTLS 無停止ロールオーバー |
| x015f | feature `live-wt` の `wtransport` 待受結線と実ソケット往復 CI |
| x0160 | ローカル確認用デモ bin `alchemy-wt-gateway-demo` |
| x0161 | `ZenohRoomBus` push 購読・リース差し替え再購読・Compose Host→Guest frame CI |
| x0162 | `live-wt` loopback internal HTTP revoke リスナ＋`ConnCancelRegistry` |
| x0163 | 本番 bin `alchemy-wt-gateway` と JWKS + ライブ リース更新 CI |
| x0166–x0169 | Compose relay-site イメージ化・auth/world mint 結線スモーク・手動デモ KEEP 入口 |
| s-692 | Windows 専用 Compose での実 Host 往復（`JOIN_READY`・Manifest/Snapshot query・bind/steady Intent・MTU uni Stream） |
