---
id: x0155
slug: world-wt-ticket-issue
status: done
---

# x0155 — world-server：WebTransport ticket 発行

> **ID:** `x0155` · **slug:** `world-wt-ticket-issue` · **status:** `done` · **area:** `[world, protocol, docs]` · **depends_on:** `[]` · **issue:** [#649](https://github.com/FRICK-ELDY/alchemy/issues/649)

体感 1 文: 入室 Token と一緒に、どの Gateway へどう乗るかが券面で分かる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D4 / D12 / **D19** · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `/tokens` 成功応答に短命 **WT ticket**（JWT）と `wt_endpoint` を含める | Gateway / Browser 実装 |
| claim: `aud`（= Gateway URI）、`sub`、`room_id`、`wire_cap`、`role=guest`、`jti`、`exp`、**`renewable_until`**、推奨 `spk_hash` | リース更新の実行（[x015d](x015d-web-guest-lease-renewal.md)） |
| `aud` は設定された Gateway URI と一致。固定文字列 `alchemy-wt-gateway` を使わない | 連合で他運営 Gateway を designate する運用 UI |
| **claim の肯定／否定テストベクタを `protocol/`（testdata）に置き**、後続スライスが参照できる | Allocation を Browser に返すこと（返さない） |
| 既存の ToS / content_rating / deny / audit 門番を緩めない | Web allocate を world が署名すること（**案 A′ は relay-agent**・D4c） |

## 完了条件

1. Guest Token 発行の肯定系テストで ticket + `wt_endpoint` が取れ、`aud === wt_endpoint`（正規化後）。
2. `renewable_until > exp`（または文書化した関係）がテストで固定される。
3. host role や不正 `wire_cap` 欠落で ticket を出さない（fail-closed）。
4. [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) §6.1 と claim が一致する。
5. **`protocol/` に共有ベクタ**（少なくとも: 正当 ticket、欠落 claim、偽 `aud`、期限切れ）があり、パスがスライス／設計メモから辿れる。

## 実装メモ

- Claim 正本ベクタ: [`protocol/testdata/wt_ticket/`](../../../protocol/testdata/wt_ticket/)（Rust `alchemy_protocol::wt_ticket`）
- 発行: `World.WtTicket` → guest `POST …/tokens` 応答の `wt_ticket` / `wt_endpoint`
- 関係: `renewable_until > exp`（TTL 300s / renewable 28800s 既定）

## 後続

- [x0156](x0156-wt-gateway-auth-skeleton.md) · [x0157](x0157-relay-wt-ticket-allocate.md) · [x0159](x0159-web-space-transport-contract.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [設計](../memo/web-guest-transport-auth-design.md)
