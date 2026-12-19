---
id: x015e
slug: web-guest-public-edge
status: done
---

# x015e — Web Guest 公開入口（CSP・UDP 診断・版不一致）

> **ID:** `x015e` · **slug:** `web-guest-public-edge` · **status:** `done` · **area:** `[client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015a]`  
> **Issue:** [#668](https://github.com/FRICK-ELDY/alchemy/issues/668) · **旧 ID:** `x0164`（2026-12-13 renumber）

体感 1 文: 公開ページは XSS 面が締まり、入れない理由がユーザーに分かる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D15 / D16 / D17 / **D19** · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) 出荷順

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 静的配布に **CSP**（wasm 用 `wasm-unsafe-eval` 等）と Trusted Types 方針を適用する | 全 UGC 攻撃の根絶 |
| UDP/443 非疎通・ticket 拒否・protocol pin 不一致を **診断メッセージ**で区別する。**close code → 理由の機械可読表は protocol を参照**し、文言だけ本スライス | WebSocket フォールバック実装 |
| HTML シェルは適切なキャッシュ方針（例: no-store）、ハッシュ資産は immutable | Passkey／S1 Cookie 本番 |
| Origin 許可リストが公式集合に閉じていることを文書化 | 運営者セルフホスト連合 UI |

## 完了条件

1. [x] 公開用ホスト設定（または Compose）で CSP が付くことを検証手順で確認できる。
2. [x] 版不一致 close で「再読み込み」導線が出る（`PublicEdgeReason::reload_suggested` + シェル `/?diag=protocol_mismatch` で Reload ボタン表示。ライブ WT 結線は非保証）。
3. [x] UDP 失敗時に「このネットワークでは Web 入室不可」系の文言が出る（手動可・`/?diag=udp_unreachable`）。
4. [x] 診断が独自 close code 体系を増やしていない（protocol／Gateway と対応表で一致・`WtCloseCode::ALL`）。

## 実装メモ

- `client/web-guest/static/public/` — デプロイ木（`_headers` / `index.html` / `shell.js`）；隣に `Caddyfile.example` / `origins.official.example` + [README](../../../client/web-guest/static/README.md)
- `alchemy_web_guest::{PublicEdgeReason, diagnose_*}` — `WtCloseCode` → ユーザー文言；`ProtocolMismatch.reload_suggested`；`UdpUnreachable` はクライアントローカル
- CI: `.scripts/check-web-guest-public-edge.sh`（`rust-ci` job `web-guest-public-edge`）

## 位置づけ

**一般公開の入口条件。** 内部デモは x015a までで可。  
**出荷順:** [x015c](x015c-web-gateway-kick-revoke.md) → [x015d](x015d-web-guest-lease-renewal.md) の後（または並行可だが公開ゲートは Kick・リース完了を前提）。

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md)
