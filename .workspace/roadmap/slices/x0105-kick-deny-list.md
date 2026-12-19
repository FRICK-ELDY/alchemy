---
id: x0105
slug: kick-deny-list
status: done
---

# x0105 — kick 拒否リスト（P1-2）

> **ID:** `x0105` · **slug:** `kick-deny-list` · **status:** `done` · **area:** `[world, client, docs]` · **depends_on:** `[x00a0, x00a1, x009e]`  
> **優先度:** improvement-plan P1-2（2026-11-18）

目標: Room に owner 管理の `denied_subs` を持ち、kick（deny 追加 + 鍵ローテ）を 1 CAS で行う。Token 発行・takeover・handover accept で拒否し、public 部屋でも追い出し後の再入室で新 Token が取れないことを保証する。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P1-2 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Room 行 `denied_subs`（JSON sub 配列）。`POST …/kick` は owner のみ・`:room_visibility` RL。新規 deny は +rotate + rotate を **1 CAS**（既 deny は idempotent） | Moderator ロール；既発行 Room Token JWT の即時失効（TTL；新 epoch AEAD は閉じる） |
| `POST …/tokens`・takeover・handover accept で `denied_subs` 内の sub を 403（`sub_denied` / 既存 `*_forbidden`）。handover **nominate** も denied を `invalid_target` で拒否 | presence 実リスト UI；mute；Editors / Eligible 一括 Permissions UI |
| `PUT …/denied` は **絶対置換**（conflict 再試行でも merge しない）。追加があれば同 CAS で rotate、縮小のみは epoch-CAS 列更新 | auth-server 側の部屋 kick |
| 既 deny の再 kick は idempotent（epoch 据え置き）。並行 kick の conflict 再試行でも同一 add が既に入っていれば再 rotate しない | （旧）active host lease 即時クリア → **[x010e](x010e-kick-active-host-revoke.md) で閉じた** |
| kick 成功（または既 deny の idempotent 経路）で対象が `handover_candidate` なら候補をクリア | `eligible_host_subs` / `editor_subs` からの kick 対象除去（リスト上は残りうる；認可は denied 優先） |
| 否定系: public で kick 後、対象の新 Token が 403 | フル Users 参加者一覧 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | migration + `denied_subs` + kick/set CAS | **done** |
| 2 | Token / takeover / accept ゲート + HTTP | **done** |
| 3 | 否定系テスト | **done** |
| 4 | client 最小導線 + 保証表 | **done** |

## 完了条件

1. public 部屋で owner `POST …/kick` 後、対象の `POST …/tokens` → 403 `sub_denied`。
2. 同対象の takeover / handover accept → 403。
3. architecture（world-server）保証表が本 Slice と一致。
