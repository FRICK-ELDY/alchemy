# x0164 — Web Guest 公開入口（CSP・UDP 診断・版不一致）

> **ID:** `x0164` · **slug:** `web-guest-public-edge` · **status:** `planned` · **area:** `[client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x0160]`

体感 1 文: 公開ページは XSS 面が締まり、入れない理由がユーザーに分かる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D15 / D16 / D17

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 静的配布に **CSP**（wasm 用 `wasm-unsafe-eval` 等）と Trusted Types 方針を適用する | 全 UGC 攻撃の根絶 |
| UDP/443 非疎通・ticket 拒否・protocol pin 不一致を **診断メッセージ**で区別する | WebSocket フォールバック実装 |
| HTML シェルは適切なキャッシュ方針（例: no-store）、ハッシュ資産は immutable | Passkey／S1 Cookie 本番 |
| Origin 許可リストが公式集合に閉じていることを文書化 | 運営者セルフホスト連合 UI |

## 完了条件

1. 公開用ホスト設定（または Compose）で CSP が付くことを検証手順で確認できる。
2. 版不一致 close で「再読み込み」導線が出る。
3. UDP 失敗時に「このネットワークでは Web 入室不可」系の文言が出る（手動可）。

## 位置づけ

**一般公開の入口条件。** 内部デモは x0160 までで可。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0160](x0160-web-guest-minimal-join.md)
