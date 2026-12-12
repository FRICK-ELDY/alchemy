# x0162 — Web Guest：セッションリース更新（公開／長時間前必須）

> **ID:** `x0162` · **slug:** `web-guest-lease-renewal` · **status:** `planned` · **area:** `[world, relay, client, docs]` · **surface:** `[web]` · **depends_on:** `[x0160]`

体感 1 文: 5 分ごとに部屋から落とされず、キックされたら更新で戻ってこれない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D12 · relay-agent mTLS ≈300s

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 制御 Stream から `session_sk` PoP 付きリース更新を行い、Gateway が mTLS を **無停止ロールオーバー**する | S1 Remember Me |
| 更新は `renewable_until` まで。超過・deny/kick 後は更新拒否 | access JWT の寿命延長をバス継続の条件にすること（**独立**） |
| claim 形（x0155）を壊さない | Channel Binding 必須化 |

## 完了条件

1. 300s 超の滞在で意図的に mTLS 期限をまたいでも、更新成功時は WT が維持されるテスト。
2. kick/deny 後の更新が失敗し、再入場には新しい `/tokens` が必要。
3. access 期限切れでも（方針どおり）リースが独立に動く、または文書化した例外がテストされる。

## 位置づけ

**公開・長時間セッションの出荷条件。** 最初の Echo PR には含めない。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md) · [x0160](x0160-web-guest-minimal-join.md)
