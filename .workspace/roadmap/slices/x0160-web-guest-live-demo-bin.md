---
id: x0160
slug: web-guest-live-demo-bin
status: done
---

# x0160 — Web Guest ローカルライブ確認用 Gateway デモ bin

> **ID:** `x0160` · **slug:** `web-guest-live-demo-bin` · **status:** `done` · **area:** `[relay, client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015f]`  
> **Issue:** [#672](https://github.com/FRICK-ELDY/alchemy/issues/672)

体感 1 文: ローカルでデモ Gateway と静的シェルを起動し、Chrome から Intent / frame / snapshot まで確認できる。

根拠: [x015f](x015f-web-guest-live-wt.md)（ライブ契約は完了・常駐 bin が欠落）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| feature `live-wt` のデモバイナリが **loopback 自己署名**で待受し、**cert hash（base64url）と確認 URL** を印字する（URL は stdout、説明は stderr） | 本番 JWKS / HTTP allocate / zenohd |
| Fixed JWT（任意 ticket 文字列）+ `InMemoryRoomBus` でブラウザ狭い本線が通る | 描画・フル Guest UX・Remember Me |
| README に Caddy + デモ bin + Chrome の再現手順がある | CDN / 公開デモホストの運用 |

## 完了条件

1. [x] `cargo run --features live-wt --bin alchemy-wt-gateway-demo` が起動し、URL を表示する。
2. [x] README に Caddy live-demo + Chrome 手順がある（手動確認は利用者）。
3. [x] デモが本番認証をスキップする旨を文書とバイナリバナーで明示する。

← [x015f](x015f-web-guest-live-wt.md) · [web-guest static README](../../../client/web-guest/static/README.md)
