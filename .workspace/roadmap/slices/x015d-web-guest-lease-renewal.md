# x015d — Web Guest：セッションリース更新（公開／長時間前必須）

> **ID:** `x015d` · **slug:** `web-guest-lease-renewal` · **status:** `planned` · **area:** `[world, relay, client, docs]` · **surface:** `[web]` · **depends_on:** `[x015c]`  
> **旧 ID:** `x0162`（2026-12-13 renumber・Kick の後続 ID に配置）

体感 1 文: 5 分ごとに部屋から落とされず、キックされたら更新で戻ってこれない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D12 · relay-agent mTLS ≈300s · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) 出荷順

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 制御 Stream から `session_sk` PoP 付きリース更新を行い、Gateway が mTLS を **無停止ロールオーバー**する | S1 Remember Me |
| 更新は `renewable_until` まで（**x0155 claim**）。超過・deny/kick 後は更新拒否 | access JWT の寿命延長をバス継続の条件にすること（**独立**） |
| claim 形（x0155）を壊さない | Channel Binding 必須化 |

## 完了条件

1. 300s 超の滞在で意図的に mTLS 期限をまたいでも、更新成功時は WT が維持されるテスト。
2. kick/deny 後の更新が失敗し、再入場には新しい `/tokens` が必要（[x015c](x015c-web-gateway-kick-revoke.md) 前提）。
3. access 期限切れでも（方針どおり）リースが独立に動く、または文書化した例外がテストされる。

## 位置づけ

**公開・長時間セッションの出荷条件。** Echo／最小入室 PR には含めない。  
**出荷順:** [x015c](x015c-web-gateway-kick-revoke.md)（Kick）の**後**に実装する（同一 Gateway session マップの衝突を避ける）。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md) · [x015c](x015c-web-gateway-kick-revoke.md)
