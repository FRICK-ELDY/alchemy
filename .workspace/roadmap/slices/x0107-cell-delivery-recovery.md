---
id: x0107
slug: cell-delivery-recovery
status: done
---

# x0107 — cell 配信の回復（P1-3）

> **ID:** `x0107` · **slug:** `cell-delivery-recovery` · **status:** `done` · **area:** `[host-server, client, docs]` · **depends_on:** `[x00c6, x00c7, x00c2]`  
> **優先度:** improvement-plan 2026-11-18 **P1-3**

目標: 既定 cell 本線で soft-put 失敗・remove 欠落から回復できるようにする。host は占有セルへ ≤1Hz のキーフレーム（occupied roster + exit removes）を soft-put し、client は AOI 不変時も Moore 外の遠方ゴーストを低頻度 prune する。セル連番 / cell 別 snapshot は作らない。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P1-3 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md) · [spatial_interest.md](../spatial_interest.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| host は `last_sent` 占有セルを ≤1Hz で **occupied roster + exit removes** soft-put（`last_keyframe_ids` は成功 put 時のみ更新） | cell put の確実到達；ACK；セル連番；cell 別 snapshot |
| empty-delta の空 Room put はキーフレーム運搬のみ。**attempt** gate（≤1Hz）は試行時に進み、全 soft-put 失敗でも物理 Hz Room 連発しない | キーフレーム間隔未満の欠落即時修復；物理 Hz ごとの空 tick；attempt 失敗後の即時再試行 |
| client は Interest スレッドで低頻度に Moore(+lod) 外 entity を prune（AOI 不変でも遠方ゴーストを残さない） | AOI 外の連続可視・軌跡再生；受信予算ゼロ |
| soft-put 失敗・remove 欠落の回帰（単体） | dual-publish 停止；`FRAME_TICK_GAP_RESYNC` 緩和 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | host keyframe gate + `plan_cell_keyframe_puts` + empty-delta 配線 | **done** |
| 2 | client 定期 prune + Non-guarantees | **done** |
| 3 | 回帰テスト + peer-delivery / spatial_interest | **done** |

## 完了条件

1. 静止 entity でも ≤1Hz で占有セルキーフレームが計画・soft-put される（empty-delta 経路含む）。
2. キーフレーム名簿は soft-put 成功時のみ進む（失敗 remove が次キーフレームで再送される）。
3. client が AOI 不変でも定期 prune で Moore 外ゴーストを消す。
4. `peer-delivery.md` / `spatial_interest.md` / `bus/frame.rs` 保証コメントが本 Slice と一致。
