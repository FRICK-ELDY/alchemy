# Web Guest 公開入口（x015e）

静的シェルと応答ヘッダのテンプレ。ライブ wasm / WebTransport 結線は非保証（x015a 方針 A の続き）。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| デプロイ木 `public/` に CSP（`wasm-unsafe-eval`）+ Trusted Types 方針名 `alchemy-web-guest`（**`default` 無し**；シェルは createHTML/Script/ScriptURL をすべて deny・sink 未使用で CSP が主防御） | 全 UGC / XSS の根絶；アダプタ実装後の TT ポリシー強度 |
| HTML / `shell.js` は `Cache-Control: no-store`、ハッシュ付き成果物は **`/assets/*` のみ** immutable | `/assets/` 外に置いた wasm/JS のキャッシュ方針（ビルドは `/assets/<hash>.*` を出すこと） |
| COOP `same-origin` + COEP `require-corp` | 第三者 CDN の CORP 自動付与；HSTS（Cloudflare / TLS 終端の責務） |
| 公式 Origin 集合の**雛形**を文書化（Gateway allowlist は運営が揃える） | 雛形と Gateway 設定の自動一致検査；正規化（大小・末尾 `/`・既定ポート） |
| 診断キーは protocol `WtCloseCode::as_str`（+ クライアントローカル `udp_unreachable`）；シェルは localhost または `?demo=1` でのみ `?diag=` を表示 | 独自 close code 数値体系；`connect-src` の公式ホスト固定（出荷前に運営が `https:`/`wss:` を公式 Origin へ置換）；JS/Rust 文言のバイト一致（キー一致は CI） |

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

診断 UI デモ（ライブ WT 無し・手動可。**localhost** または明示 `?demo=1` のみ）:

| URL | 期待 |
|:---|:---|
| `/?diag=protocol_mismatch` | 版不一致文言 + **Reload page** ボタン |
| `/?diag=udp_unreachable` | UDP/443・Web 入室不可系の文言 |
| `/?diag=auth_failed&demo=1` | 非 localhost でも ticket 拒否文言（demo フラグ必須） |

本番ホスト名では `?diag=`  alone は無視（偽診断リンクの摩擦）。

Rust 側の正本コピーは `alchemy_web_guest::{PublicEdgeReason, diagnose_*}`（`WtCloseCode::ALL` 参照）。

← [x015e スライス](../../../.workspace/roadmap/slices/x015e-web-guest-public-edge.md)
