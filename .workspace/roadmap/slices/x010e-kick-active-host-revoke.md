---
id: x010e
slug: kick-active-host-revoke
status: done
---

# x010e — kick × active-host 原子 revoke（P0-2）

> **ID:** `x010e` · **slug:** `kick-active-host-revoke` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x0105, x009e, x00a1]`  
> **優先度:** improvement-plan P0-2（2026-12-02）

目標: owner kick（deny + epoch rotate）と同じ CAS で、対象が現在の `active_host_sub`（live / claimed）なら host を dormant 化し lease/claim と session overlay をクリアする。`renew_host_lease` / host-token 門番は deny を見て、既発行 Token による heartbeat・mutating を即時拒否する。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P0-2 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md) · [host-verifier-abandon-redesign.md](../memo/host-verifier-abandon-redesign.md) §5.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `kick_sub` / deny+rotate CAS で `active_host_sub ∈ denied` なら `state=dormant`・`active_host_sub=NULL`・`host_lease_expires_at=NULL`・overlay clear | 既発行 Room Token JWT の即時失効（TTL；門番で mutating は止める） |
| overlay stride 上限で clear できないとき kick 全体が `:invalid_revision`（takeover / handover と同型の fail-closed；canonical save で overlay rev を戻せる · x0109） | deny だけ通して host revoke だけ後回しにする分割コミット |
| 既 deny の idempotent kick / already-applied merge でも leftover claim をクリア（別 UPDATE；`denied_subs` に残っている対象のみ） | shrink-only `PUT …/denied` での leftover claim 掃除 |
| `renew_host_lease` / `ensure_active_host` / `authorize_host_role` が `denied?/2` で `:sub_denied`；takeover / accept / activate CAS も SQL で deny 拒否 | presence 実リスト UI；Editors/Eligible からの kick 対象除去；active host セッション追い出し（P3） |
| 否定系: kick 直後の renew / host_keys → 403 `sub_denied`；owner が即 takeover 可能 | |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | deny+rotate SQL に active-host revoke | **done** |
| 2 | renew / ensure / authorize に deny | **done** |
| 3 | 否定系テスト + 保証表 | **done** |

## 完了条件

1. eligible host が live の部屋で owner `POST …/kick` 後、`active_host_sub` / lease が消え `state=dormant`。
2. 同対象の `renew_host_lease` / `host_keys` → 403 `sub_denied`。
3. owner `POST …/takeover` が即成功する。
4. architecture（world-server）保証表が本 Slice と一致。

← [目次](../README.md) · [x0105](x0105-kick-deny-list.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
