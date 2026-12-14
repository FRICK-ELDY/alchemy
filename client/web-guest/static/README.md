# Web Guest 公開入口（x015e / **x0167 Phoenix**）+ ライブ WT デモ + canvas + S0

静的シェルと応答ヘッダのテンプレ。**配信の正本は world-server Phoenix**（`WEB_GUEST_STATIC_DIR` → x015e 相当ヘッダ）。`_headers` はパリティ参照。Caddy 例は非推奨（ローカル互換のみ）。

## 一体デモ（x0169・推奨）

本番経路（auth + world Phoenix シェル + zenohd + Docker relay-agent / gateway）を **KEEP 起動**し、Chrome 用 URL を印字する。

**前提:** Linux または WSL2（relay-site は host network）。Docker / openssl / curl / python3。

```bash
# リポジトリ根
make web-guest-demo-up
# → Open Chrome: の URL をコピー（up が seeds で room を ensure）
make web-guest-demo-url    # 再印字
make web-guest-demo-down   # 片付け（コンテナ stop/rm。named volume e2e_postgres_data と world SQLite は残り得る）
# TLS 作業ディレクトリまで消す: DEMO_PURGE_DATA=1 make web-guest-demo-down
# 次回 up は seeds + room ensure（既存 room は 409 再利用）
```

| 項目 | 値 |
|:---|:---|
| ログイン | seeds `alice` / `Password1` |
| シェル Origin | `http://127.0.0.1:4103`（`WT_GATEWAY_ORIGINS` に含む） |
| 部屋 | 既定 `web-guest-demo`（up が login→`POST /api/v1/rooms` で作成；409 は再利用） |
| 手順 | 印字 URL（`auth`/`world`/`room`/`certhash`/`wt` 付き）を Chrome で開く → identifier/password → **S0 join** |

保証: 入室・lease 経路まで。canvas の frame ラベル帯は Host put が無いと空のまま（任意で Host / CI smoke）。**Chrome CI はしない。**

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| デプロイ木 `public/` に CSP（`wasm-unsafe-eval`）+ Trusted Types 方針名 `alchemy-web-guest`（**`default` 無し**；シェルは createHTML/Script/ScriptURL をすべて deny・sink 未使用で CSP が主防御） | 全 UGC / XSS の根絶；アダプタ実装後の TT ポリシー強度 |
| HTML / `shell.js` は `Cache-Control: no-store`、ハッシュ付き成果物は **`/assets/*` のみ** immutable | `/assets/` 外に置いた wasm/JS のキャッシュ方針（ビルドは `/assets/<hash>.*` を出すこと） |
| **world Plug**（およびパリティ用 `_headers`）が COOP `same-origin` + COEP `require-corp` | Caddy 必須運用；第三者 CDN の CORP 自動付与；HSTS（TLS 終端の責務） |
| 公式 Origin 集合の**雛形**を文書化（Gateway allowlist は運営が揃える） | 雛形と Gateway 設定の自動一致検査；正規化（大小・末尾 `/`・既定ポート） |
| 診断キーは protocol `WtCloseCode::as_str`（+ クライアントローカル `udp_unreachable`）；シェルは localhost または `?demo=1` でのみ `?diag=` / `?live=` を表示 | 独自 close code 数値体系；`connect-src` の公式ホスト固定（出荷前に運営が `https:`/`wss:` を公式 Origin へ置換）；JS/Rust 文言のバイト一致（キー一致は CI） |
| `?live=1` + デモ bin で狭い入室し、`#live-preview` canvas に `demo-frame-1` / `demo-snap-1` ラベル帯が見える | 本番 JWKS ticket・`RenderFrame`/AEAD・WebGPU・フル Moore；デモ bin の公開配置 |
| `?s0=1` で login（`remember_me:false`）→ `/tokens`（`session_pub`）→ RAM `session_sk` → WT → `KIND_LEASE_RENEW`；`?s0=1&stub=1` はネットワーク無しでフレーム生成まで | wasm パッケージ化；Chrome CI；デモ bin の lease ACK（`spk_hash` 無し）；Remember Me (S1)；パスワードを URL に載せる運用；Windows Docker Desktop host network |
| x0169 `make web-guest-demo-up` で KEEP スタック + certhash URL 印字（Linux/WSL2） | Host put なしの canvas ラベル帯；CDN Gateway |

## レイアウト

| パス | デプロイ対象 | 役割 |
|:---|:---|:---|
| [`public/`](public/) | **はい** | `index.html` / `shell.js` / `_headers` / `assets/` |
| [`Caddyfile.example`](Caddyfile.example) | いいえ | **非推奨**・ヘッダ互換参照 |
| [`Caddyfile.live-demo.example`](Caddyfile.live-demo.example) | いいえ | **非推奨**・ローカル互換（COEP 緩和） |
| [`origins.official.example`](origins.official.example) | いいえ | 公式 Origin 雛形 |
| 本 README | いいえ | 手順 |

## Origin 許可リスト（D3c）

1. 本番 Zone のゲスト Origin だけを [`origins.official.example`](origins.official.example) 形式で列挙する。
2. **wt-gateway** の `OriginAllowlist` をその集合に閉じる（**摩擦**であり認証の主ではない — ticket / aud が主）。一致検査は自動化しない（運営責任）。
3. `OriginAllowlist` は文字列完全一致（正規化なし）。雛形も scheme+host[+port] を厳密に書く。
4. 公式集合外の Origin は公開 Gateway では受け入れない。セルフホストは自前 allowlist。

## CSP / 診断の検証手順

CI: [`.scripts/check-web-guest-public-edge.sh`](../../../.scripts/check-web-guest-public-edge.sh)

手動（**world Phoenix**・`WEB_GUEST_STATIC_DIR` を `public/` に）:

```bash
curl -sI http://127.0.0.1:4003/ | tr -d '\r' | grep -i content-security-policy
# 期待: wasm-unsafe-eval と require-trusted-types-for、trusted-types alchemy-web-guest（default 無し）
curl -sI http://127.0.0.1:4003/ | tr -d '\r' | grep -i cache-control
# 期待: no-store
```

診断 UI デモ（**localhost** または明示 `?demo=1` のみ）:

| URL | 期待 |
|:---|:---|
| `/?diag=protocol_mismatch` | 版不一致文言 + **Reload page** ボタン |
| `/?diag=udp_unreachable` | UDP/443・Web 入室不可系の文言 |
| `/?diag=auth_failed&demo=1` | 非 localhost でも ticket 拒否文言（demo フラグ必須） |

本番ホスト名では `?diag=` / `?live=` / `?s0=` alone は無視（偽診断リンクの摩擦）。

## S0 結線を確認する（x0165）

### stub（ネットワーク不要）

```
http://127.0.0.1:8080/?s0=1&stub=1
```

期待: 本文が `S0 stub OK: session_sk in RAM; lease renew frame built … refresh dropped.`  

CI / オフライン用。`localStorage` には何も書かない。

### 実 auth / world（手動）

**正本は上記「一体デモ（x0169）」**（`make web-guest-demo-up`）。  
CI 自動（teardown あり・Chrome なし）: `bash .scripts/smoke-compose-wt-auth-world.sh`。

## ブラウザでライブ入室を確認する（x0160・軽量ローカル）

**前提:** Chrome / Chromium。デモ Gateway は **Fixed JWT（任意 ticket）・InMemoryRoomBus・loopback のみ**。本番には出さない。

### 端末 1 — デモ Gateway

```powershell
cd wt-gateway
cargo run --features live-wt --bin alchemy-wt-gateway-demo
```

起動ログに `certhash` と **Open Chrome** 用の完全 URL が出る。コピーする。

環境変数（任意）:

| 変数 | 既定 | 意味 |
|:---|:---|:---|
| `WT_DEMO_BIND` | `127.0.0.1:4433` | 待受（loopback 以外は拒否） |
| `WT_DEMO_SHELL_ORIGIN` | `http://127.0.0.1:8080` | Origin allowlist に入れるシェル Origin |

### 端末 2 — 静的シェル（COEP 緩和版）

```powershell
# リポジトリ根から
caddy run --config client/web-guest/static/Caddyfile.live-demo.example --adapter caddyfile
```

`Caddyfile.live-demo.example` は本番 `_headers` と違い **COEP を外し**、`connect-src` に `http:` を足している（クロスポート WT 用・ローカル専用）。

### ブラウザ

1. デモ Gateway が印字した URL を Chrome で開く（例）:

```
http://127.0.0.1:8080/?live=1&wt=https://127.0.0.1:4433/wt&ticket=demo.local.ticket&certhash=...
```

2. ページ本文が `Live join OK: canvas shows frame + snapshot (opaque preview).` になり、キャンバス上段に `frame: demo-frame-1`、下段に `snapshot: demo-snap-1` が見えれば成功（x0164）。

**注意:** `ticket=` を URL に載せるのはローカルデモ専用。本番シェルではメモリ内 ticket のみ。 opaque プレビューはデモ seed 向けで、密封 `RenderFrame` は描かない。

## 自動検証（x015f 正本）

```powershell
cd wt-gateway
cargo test --features vector-harness,live-wt live_wt_intent
```

Rust 側の正本コピーは `alchemy_web_guest::{PublicEdgeReason, diagnose_*, encode_connect_ticket_frame, …}`（`WtCloseCode::ALL` 参照）。

← [x015e](../../../.workspace/roadmap/slices/x015e-web-guest-public-edge.md) · [x015f](../../../.workspace/roadmap/slices/x015f-web-guest-live-wt.md) · [x0160](../../../.workspace/roadmap/slices/x0160-web-guest-live-demo-bin.md) · [x0164](../../../.workspace/roadmap/slices/x0164-web-guest-narrow-canvas-preview.md) · [x0165](../../../.workspace/roadmap/slices/x0165-web-guest-shell-s0-wiring.md) · [x0169](../../../.workspace/roadmap/slices/x0169-web-guest-integrated-demo-ops.md)
