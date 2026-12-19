---
id: x0115
slug: trust-boundary-kick-outbox
status: done
---

# x0115 — trust-boundary に kick / outbox 行（P1-4）

> **ID:** `x0115` · **slug:** `trust-boundary-kick-outbox` · **status:** `done` · **area:** `[docs]` · **depends_on:** `[x0105, x010e, x00d7, x0111, x010a]`  
> **優先度:** improvement-plan 2026-12-02 **P1-4**

目標: 横断正本 [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) に world kick / `denied_subs` と auth `relation_outbox` の行を現行防御どおり追記する（x010a と同型）。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P1-4 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| trust-boundary の HTTP 表が kick（deny+rotate・active-host revoke）と relation outbox の現状防御・非保証を載せる | peer-delivery 表の陳腐化修正；コード変更 |
| 非保証に「既発行 Room Token JWT の即時失効（TTL）」を明示する（lease は x010e で同 CAS クリア済み） | Moderator ロール；presence 実リスト UI；セッション追い出し（P3） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | trust-boundary kick / outbox 行 + 参照スライス | **done** |
| 2 | improvement-plan P1-4 closed | **done** |

## 完了条件

1. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) に world kick / `denied_subs` 行と auth `relation_outbox` 行がある（x010a と同型の表行）。
2. 参照スライスに x0105 / x010e / x00d7 / x0111 / x0115 が載る。
3. improvement-plan P1-4 が **完了（x0115）** 表記。

## やらない

- kick / outbox のコード・テスト変更
- peer-delivery 表の追随
- Moderator / presence UI / セッション追い出し（P3）

← [目次](../README.md) · [x010a](x010a-trust-boundary-edit-sim-spawn-vcs.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
