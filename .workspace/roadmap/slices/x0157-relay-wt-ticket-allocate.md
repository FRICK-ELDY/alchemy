# x0157 — relay-agent：案 A′（CSR + WT ticket 検証 allocate）

> **ID:** `x0157` · **slug:** `relay-wt-ticket-allocate` · **status:** `planned` · **area:** `[relay, docs]` · **depends_on:** `[x0155]`

体感 1 文: Gateway が券なしで証明書を量産できない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D4c · [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) Web Guest 節

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| allocate が **CSR + WT ticket** を受け、world JWKS で ticket を検証してから短命 guest cert を署名する | Gateway / Zenoh 実装 |
| ticket の `room_id` / `wire_cap` / `role` / `aud` が要求と不一致なら **署名しない** | 無 ticket の旧 allocate を Web 経路で残すこと（ネイティブ Allocation 経路は別維持可） |
| 監査・メトリクスに ticket `jti` を残せる | Kick 即時（[x0163](x0163-web-gateway-kick-revoke.md)） |
| CN に `sub`（可能なら `spk_hash`）を載せる方針を文書＋テストで固定 | mTLS TTL 変更（現行 ≈300s 維持） |

## 完了条件

1. ticket なし / 改ざん / 他 `room_id` の CSR が 4xx で拒否される否定系テスト。
2. 正当な ticket + CSR で NotAfter≈300s の guest cert が返る。
3. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) の「無 ticket allocate 禁止」と実装が一致する。

## 後続

- [x0158](x0158-wt-gateway-zenoh-echo.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md)
