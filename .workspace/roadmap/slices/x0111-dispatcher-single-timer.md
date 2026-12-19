---
id: x0111
slug: dispatcher-single-timer
status: done
---

# x0111 — Dispatcher タイマー 1 本化 + outbox 滞留メトリクス（P0-4）

> **ID:** `x0111` · **slug:** `dispatcher-single-timer` · **status:** `done` · **area:** `[auth]` · **depends_on:** `[x00d7]`  
> **優先度:** improvement-plan P0-4（2026-12-02）

目標: `Auth.WorldNotify.Dispatcher` の kick と周期 poll を分離し、タイマー増殖を止める。pending / attempts 滞留を loopback Prometheus に出す。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P0-4 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 周期 `:drain` は `timer_ref` 1 本。`kick/0` は `:kick` で即時 drain し `schedule/1` しない | クロスノードの単一タイマー（プロセス再起動で再予約） |
| drain 後に `relation_outbox` pending / oldest age / max attempts を loopback metrics に反映 | scrape 時点の厳密同時性（最終 drain 時点のスナップショット） |
| kick 100 回後も `timer_ref` は同一・生存 | mailbox に溜まった `:kick` の処理遅延上限 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `:kick` 分離 + `timer_ref` / `cancel_timer` | **done** |
| 2 | `Outbox.lag_stats` + Metrics gauges | **done** |
| 3 | kick×100 否定系 + lag テスト | **done** |

## 完了条件

1. kick 100 回後も `:sys.get_state` 上の `timer_ref` は 1 本（同一 ref・`read_timer` 生存）。
2. `alchemy_auth_relation_outbox_{pending,oldest_next_attempt_age_seconds,max_attempts}` が loopback `/metrics` 文言に出る。

← [目次](../README.md) · [x00d7](x00d7-social-revoke-complete.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
