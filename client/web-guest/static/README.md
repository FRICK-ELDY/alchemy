# Web Guest 公開入口（x015e）+ ライブ WT デモ（x015f）

静的シェルと応答ヘッダのテンプレ。x015f でブラウザ `WebTransport` ライブ入室デモを追加（localhost / `?demo=1`）。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| デプロイ木 `public/` に CSP（`wasm-unsafe-eval`）+ Trusted Types 方針名 `alchemy-web-guest`（**`default` 無し**；シェルは createHTML/Script/ScriptURL をすべて deny・sink 未使用で CSP が主防御） | 全 UGC / XSS の根絶；アダプタ実装後の TT ポリシー強度 |
| HTML / `shell.js` は `Cache-Control: no-store`、ハッシュ付き成果物は **`/assets/*` のみ** immutable | `/assets/` 外に置いた wasm/JS のキャッシュ方針（ビルドは `/assets/<hash>.*` を出すこと） |
| COOP `same-origin` + COEP `require-corp` | 第三者 CDN の CORP 自動付与；HSTS（Cloudflare / TLS 終端の責務） |
| 公式 Origin 集合の**雛形**を文書化（Gateway allowlist は運営が揃える） | 雛形と Gateway 設定の自動一致検査；正規化（大小・末尾 `/`・既定ポート） |
| 診断キーは protocol `WtCloseCode::as_str`（+ クライアントローカル `udp_unreachable`）；シェルは localhost または `?demo=1` でのみ `?diag=` / `?live=` を表示 | 独自 close code 数値体系；`connect-src` の公式ホスト固定（出荷前に運営が `https:`/`wss:` を公式 Origin へ置換）；JS/Rust 文言のバイト一致（キー一致は CI） |
| `?live=1` で `protocols: ['alchemy-wt/1']` + `serverCertificateHashes` による狭い入室デモ | 本番 JWKS ticket 自動発行・描画・フル Moore |

## レイアウト

| パス | デプロイ対象 | 役割 |
|:---|:---|:---|
| [`public/`](public/) | **はい** | `index.html` / `shell.js` / `_headers` / `assets/` |
| [`Caddyfile.example`](Caddyfile.example) | いいえ | Compose / ローカル検証 |
| [`origins.official.example`](origins.official.example) | いいえ | 公式 Origin 雛形 |
| 本 README | いいえ | 手順 |

## Origin 許可リスト（D3c）

1. 本番 Zone のゲスト Origin だけを [`origins.official.example`](origins.official.example) 形式で列挙する。
2. **wt-gateway** の `OriginAllowlist` をその集合に閉じる（**摩擦**であり認証の主ではない — ticket / aud が主）。一致検査は自動化しない（運営責任）。
3. `OriginAllowlist` は文字列完全一致（正規化なし）。雛形も scheme+host[+port] を厳密に書く。
4. 公式集合外の Origin は公開 Gateway では受け入れない。セルフホストは自前 allowlist。

## CSP / 診断の検証手順

CI: [`.scripts/check-web-guest-public-edge.sh`](../../../.scripts/check-web-guest-public-edge.sh)

手動（Caddy・リポジトリ根）:

```bash
caddy run --config client/web-guest/static/Caddyfile.example --adapter caddyfile
curl -sI http://127.0.0.1:8080/ | tr -d '\r' | grep -i content-security-policy
# 期待: wasm-unsafe-eval と require-trusted-types-for、trusted-types alchemy-web-guest（default 無し）
curl -sI http://127.0.0.1:8080/index.html | tr -d '\r' | grep -i cache-control
# 期待: no-store
```

診断 UI デモ（**localhost** または明示 `?demo=1` のみ）:

| URL | 期待 |
|:---|:---|
| `/?diag=protocol_mismatch` | 版不一致文言 + **Reload page** ボタン |
| `/?diag=udp_unreachable` | UDP/443・Web 入室不可系の文言 |
| `/?diag=auth_failed&demo=1` | 非 localhost でも ticket 拒否文言（demo フラグ必須） |

本番ホスト名では `?diag=` / `?live=` alone は無視（偽診断リンクの摩擦）。

## ライブ WebTransport（x015f）

自動検証の正本は Gateway 側:

```powershell
cd wt-gateway
cargo test --features vector-harness,live-wt live_wt_intent
```

ブラウザ手動（Chrome 系・UDP/443 到達可能なループバック）:

1. feature `live-wt` の Gateway を自己署名で待受（統合テストと同型の `Identity::self_signed`）。
2. 証明書 SHA-256 を **base64url（padding なし）** にした `certhash` を用意する。
3. Origin allowlist にページ Origin（例: `http://127.0.0.1:8080`）を入れる。
4. 静的シェルを開き:

```
http://127.0.0.1:8080/?live=1&wt=https://127.0.0.1:PORT/wt&ticket=HEADER.PAYLOAD.SIG&certhash=BASE64URL
```

**注意:** `ticket=` を URL に載せるのは**ローカルデモ専用**（履歴・Referer・アクセスログに残る）。本番シェルではメモリ内 ticket のみを使う。

5. シェルは `alchemy-wt/1` で CONNECT → 制御 Stream に auth ticket →（短待機）Intent Datagram → snapshot 制御クエリ。frame/snapshot は Host（またはテストの `InMemoryRoomBus` put）側が載せる。認証前 Datagram は Gateway が破棄する。

Rust 側の正本コピーは `alchemy_web_guest::{PublicEdgeReason, diagnose_*, encode_connect_ticket_frame, …}`（`WtCloseCode::ALL` 参照）。

← [x015e](../../../.workspace/roadmap/slices/x015e-web-guest-public-edge.md) · [x015f](../../../.workspace/roadmap/slices/x015f-web-guest-live-wt.md)
