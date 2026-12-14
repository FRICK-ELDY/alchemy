# Alchemy メモ — Web Guest 実装スライス分割

* **種別**: `memo/` 実装分割（正本は各 [`../slices/x0155`…](../slices/)）
* **日付**: 2026-12-13（改訂: 連合再判定・protocol 正本・出荷順・**x015a–x015e renumber**）
* **親設計**: [`web-guest-transport-auth-design.md`](web-guest-transport-auth-design.md)
* **状態**: x0155–x015e `done` · **x015f（薄い B）** `done` · **x0161–x0168** `done` · **x0169（一体デモ運用）** `active`

---

## 固定した配送方針（設計メモ D4c–D4d / D19–D20 と同期）

| 項目 | 内容 |
|:---|:---|
| **案 A′** | allocate 署名実行点は **relay-agent**（CSR + WT ticket → JWKS 検証 → 拠点 CA）。world 寄せは採らない |
| **protocol 正本** | ticket ベクタ・制御フレーム・kind／`protocols`／close code は **`protocol/`**。新規は protocol 先行 |
| **適合** | x0156 / x0157 / x0158 / x0159 は **同じ protocol ベクタ**を参照（クレート内コピー禁止） |
| **Echo** | x0158 は protocol ハーネス往復必須（単一 Reliable 寄せは不合格） |
| **x015a** | 完了条件を狭く: S0→ticket→WT→**Intent 1 + frame/cell 受信 1 + snapshot 1**。**方針 A**: ハーネス＋ソケット無しシェルで固定。ライブ `wtransport`/ブラウザ E2E は薄い **B**（**x015f**） |
| **出荷門順** | **x015b → x015c（Kick）→ x015d（リース）→ x015e（CSP）**（ID 順＝出荷順）。薄い B は門後の **x015f** |

W1（オフライン Dash）は [`../web_surface_plan.md`](../web_surface_plan.md) 側。本鎖と**並行可・依存なし**。

### ID 対応（旧 → 新）

| 旧 | 新 | 内容 |
|:---|:---|:---|
| x0160 | **x015a** | 狭い最小入室 |
| x0161 | **x015b** | 二重タブ UX |
| x0163 | **x015c** | Kick 即時 |
| x0162 | **x015d** | リース更新 |
| x0164 | **x015e** | 公開入口 |

---

## 依存関係

```mermaid
flowchart TB
  M["設計メモ<br/>web-guest-transport-auth-design"]
  M --> x0155["x0155 world WT ticket<br/>+ protocol ベクタ"]
  x0155 --> x0156["x0156 Gateway 認証骨格"]
  x0155 --> x0157["x0157 relay 案 A′"]
  x0155 --> x0159["x0159 SpaceTransport<br/>on protocol"]
  x0156 --> x0158["x0158 Gateway↔zenohd Echo<br/>+ protocol ハーネス"]
  x0157 --> x0158
  x0159 --> x0158
  x0158 --> x015a["x015a 狭い最小入室"]
  x0159 --> x015a
  x015a --> x015b["x015b セッション境界 UX"]
  x015a --> x015c["x015c Kick 即時"]
  x015c --> x015d["x015d リース更新"]
  x015a --> x015e["x015e 公開入口"]
  x015a --> x015f["x015f 薄い B<br/>ライブ WT"]
  x015e --> x015f
  x0158 --> x0161["x0161 ZenohRoomBus<br/>push + Compose CI"]
  x015f --> x0161
  x015c --> x0162["x0162 revoke listener<br/>プロセス結線"]
  x015f --> x0162
  x015d --> x0163["x0163 JWKS live<br/>+ lease timer"]
  x015f --> x0163
  x0161 --> x0163
  x015f --> x0160demo["x0160 live demo bin"]
  x015f --> x0164["x0164 canvas<br/>opaque preview"]
  x0160demo --> x0164
  x015a --> x0165["x0165 shell S0<br/>login/tokens/lease"]
  x015d --> x0165
  x0163 --> x0165
  x0164 --> x0165
  x0161 --> x0166["x0166 Compose agent<br/>+ prod gateway"]
  x0163 --> x0166
  x0165 --> x0167["x0167 auth+world mint<br/>+ Phoenix 入口"]
  x0166 --> x0167
  x0167 --> x0168["x0168 relay site<br/>Docker 常設"]
  x0168 --> x0169["x0169 一体デモ運用<br/>KEEP + Chrome URL"]
```

| 波 | スライス | 目的 | 公開前必須 |
|:---|:---|:---|:---|
| **A 契約** | [x0155](../slices/x0155-world-wt-ticket-issue.md) | ticket claim / `wt_endpoint` / **protocol ベクタ** | — |
| **A 認証** | [x0156](../slices/x0156-wt-gateway-auth-skeleton.md) · [x0157](../slices/x0157-relay-wt-ticket-allocate.md) | 1-RTT・T1・案 A′（agent） | — |
| **B 中継** | [x0158](../slices/x0158-wt-gateway-zenoh-echo.md) | mTLS + Stream/Datagram Echo（**§5.1 ハーネス**） | — |
| **C クライアント** | [x0159](../slices/x0159-web-space-transport-contract.md) · [x015a](../slices/x015a-web-guest-minimal-join.md) · [x015b](../slices/x015b-web-guest-session-bounds.md) | protocol 上の契約・狭い入室・二重タブ | — |
| **D 出荷門** | [x015c](../slices/x015c-web-gateway-kick-revoke.md) · [x015d](../slices/x015d-web-guest-lease-renewal.md) · [x015e](../slices/x015e-web-guest-public-edge.md) | **Kick → リース → CSP/UDP** | **はい** |
| **E ライブ** | [x015f](../slices/x015f-web-guest-live-wt.md) | **薄い B**: `wtransport` + ブラウザ WebTransport | デモ必須・公開は門済前提 |
| **F 本番バス** | [x0161](../slices/x0161-web-guest-zenoh-room-bus-push.md) | `ZenohRoomBus` push + live 工場 + Compose CI | デモ本線の本番結線 |
| **G プロセス結線** | [x0162](../slices/x0162-web-guest-revoke-listener.md) | world→Gateway revoke **HTTP listener** | Kick 公開前の残結線 |
| **H 本番 JWKS** | [x0163](../slices/x0163-web-guest-jwks-live-lease-timer.md) | 本番 bin + JWKS ライブ E2E + リースタイマー API | 本番経路の CI 正本 |
| **I 描画入室** | [x0164](../slices/x0164-web-guest-narrow-canvas-preview.md) | opaque frame/snapshot → `<canvas>` | デモ体感 |
| **J S0 シェル結線** | [x0165](../slices/x0165-web-guest-shell-s0-wiring.md) | login → `/tokens` → `session_sk` → lease | デモ資格経路 |
| **K Compose 本番結線** | [x0166](../slices/x0166-web-guest-compose-agent-prod-gateway.md) | zenohd + agent + prod gateway スモーク | デモ再現性 |
| **L auth+world + 入口** | [x0167](../slices/x0167-web-guest-auth-world-phoenix-edge.md) | Phoenix 配信 + 実 mint CI | デモ／公開入口 |
| **M 拠点 Docker** | [x0168](../slices/x0168-web-guest-relay-site-docker.md) | agent/gateway イメージ常設 | 運用再現性 |
| **N 一体デモ** | [x0169](../slices/x0169-web-guest-integrated-demo-ops.md) | KEEP 起動 + Chrome URL 印字 | 人手再現性 |

---

## 1 PR = 1 スライスの目安

| スライス | 主変更境界 |
|:---|:---|
| x0155 | `world-server` + **`protocol/` テストベクタ**（claim／必要なら制御フレーム骨） |
| x0156 | 新規 `wt-gateway/`（または `relay-agent` 隣接クレート）認証のみ。ベクタ参照 |
| x0157 | `relay-agent` allocate（案 A′）。**同一ベクタ**で否定系 |
| x0158 | Gateway + zenohd 結線。**protocol 消費者ハーネス**で往復 |
| x0159 | `client-core` / wasm adapter（**protocol 定義の実行**。描画入室は次） |
| x015a | `client/web-guest` S0 シェル + Gateway `NarrowJoinBridge`（**狭い** Join）。ライブ WT は後続 B |
| x015b | 二重タブ lock 契約（注入 API + テスト；ライブ `navigator.locks` 非保証）+ HB miss T1 掃除 |
| x015c | world→Gateway revoke（**リースより先**） |
| x015d | world/Gateway/Browser リース |
| x015e | 静的ホストヘッダ・診断 UI（close code 表は protocol 参照） |
| x015f | `wt-gateway` feature `live-wt`（`wtransport`+`tokio`）+ `web-guest` framing / `shell.js` ライブ導線 |
| x0161 | `ZenohRoomBus` `declare_subscriber` + live/`zenoh_bus_factory` + Compose Host→Guest frame |
| x0162 | `wt-gateway` `live-wt` internal HTTP revoke listener + Conn cancel → `session_revoked` |
| x0163 | 本番 `alchemy-wt-gateway` bin（JWKS+HTTP allocate+zenoh）+ `live_wt_jwks_lease` + `LeaseRenewScheduler` |
| x0164 | `web-guest` opaque preview + `shell.js` canvas bands（demo-frame-1 / demo-snap-1） |
| x0165 | `shell.js` S0 login/`/tokens`/`session_sk`/lease + stub 契約（wasm 化はしない） |
| x0166 | Compose zenohd + ホスト cargo の relay-agent / `alchemy-wt-gateway` + 実 allocate スモーク（Docker イメージは作らない） |
| x0167 | world Phoenix で公開入口配信 + auth CORS + auth/world mint CI（S0/WT は JS のまま） |
| x0168 | relay-agent / wt-gateway Dockerfile + zenohd 同居 Compose（ホスト cargo 常設を置換） |
| x0169 | KEEP デモ up/url/down スクリプト + make + static README 正本（Chrome CI なし） |

新規依存（`wtransport` 等）は **着手前に人承認**（guardrails）。**x015f: `wtransport` 人承認 2026-12-13**（runtime `tokio` 同梱注記）。

**暗黙依存（CI の hard でなくてよい）:** x015d は x0155 の `renewable_until` claim。x015c は x0156 の session マップ。x0158 は x0159 と同波で framing を食い違わせない（ハーネスで固定）。

---

## 起票

現行ロードマップ規則では新規スライスは GitHub Issue と対応づける。着手時に Issue を切り、必要なら `slices/<領域>/s-<Issue>-…` へ移すか、本 `x0155`… を ID として維持する（既存 `xNNNN` 継続方針）。

← [`web-guest-transport-auth-design.md`](web-guest-transport-auth-design.md) · [`../web_surface_plan.md`](../web_surface_plan.md)
