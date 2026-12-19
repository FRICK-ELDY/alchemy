---
id: x0157
slug: relay-wt-ticket-allocate
status: done
---

# x0157 — relay-agent：案 A′（CSR + WT ticket 検証 allocate）

> **ID:** `x0157` · **slug:** `relay-wt-ticket-allocate` · **status:** `done` · **area:** `[relay, docs]` · **depends_on:** `[x0155]` · **issue:** [#654](https://github.com/FRICK-ELDY/alchemy/issues/654)

体感 1 文: Gateway が券なしで証明書を量産できない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D4c / **D4d** · [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) Web Guest 節

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| allocate が **CSR + WT ticket** を受け、world JWKS で ticket を検証してから **拠点 CA** で短命 guest cert を署名する（**Web の署名実行点は本スライス＝agent**） | Gateway / Zenoh 実装 |
| ticket の `room_id` / `wire_cap` / `role` / `aud` が要求と不一致なら **署名しない**。**検証は x0155 protocol ベクタと一致** | Web 経路で world が CSR に署名すること（x0066 ショートカットへ寄せない） |
| 無 ticket の旧 Allocation allocate を **Web 経路の抜け穴にしない**（ネイティブ Allocation 経路は別維持可） | Kick 即時（[x015c](x015c-web-gateway-kick-revoke.md)） |
| 監査・メトリクスに ticket `jti` を残せる | |
| CN は `alchemy-guest`（ACL 互換）。`sub`（可能なら `spk_hash`）を Subject `UID` / `serialNumber` と応答・監査に載せる方針を文書＋テストで固定 | mTLS TTL 変更（現行 ≈300s 維持） |

## 完了条件

1. ticket なし / 改ざん / 他 `room_id` の CSR が 4xx で拒否される否定系テスト（**protocol ベクタ**）。
2. 正当な ticket + CSR で NotAfter≈300s の guest cert が返る。
3. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) の「無 ticket allocate 禁止」および設計メモ D4d（部屋権威≠輸送 CA）と実装が一致する。
4. クレート内に ticket claim の独自コピーを増やさない（protocol／共有定義を参照）。

## 実装メモ

- Endpoint: `relay-agent` `POST /v1/wt/allocate`（ネイティブ `POST /v1/allocate` は別維持）
- Claim 正本: [`protocol/testdata/wt_ticket/`](../../../protocol/testdata/wt_ticket/)（`load_shared_vectors` / `validate_claims`）
- CN 方針: `alchemy-guest` + Subject `UID=<sub>` / `serialNumber=<spk_hash>`
- 設定: `RELAY_AGENT_WT_ENDPOINT`（または `WT_ENDPOINT`）が ticket `aud` 照合先

## 後続

- [x0158](x0158-wt-gateway-zenoh-echo.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md)
