---
id: x0110
slug: despawn-preflight-compensate
status: done
---

# x0110 — despawn preflight / 補償（P0-3）

> **ID:** `x0110` · **slug:** `despawn-preflight-compensate` · **status:** `done` · **area:** `[host, sim]` · **depends_on:** `[x00e3, x00e0]`  
> **優先度:** improvement-plan P0-3（2026-12-02）

目標: live despawn を Reparent と同じ補償規律に揃える。sparse trash を副作用前に検証し、CanonicalHide は sparse 先行、Overlay の遅延 `Failed` は XPBD を逆順補償して SceneStore と EpochSheet の存在集合を一致させる。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P0-3 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `prepare_despawn` が `preflight_live_despawn` を overlay HTTP / Ready 前に評価し、would-`Failed` なら `NotPresent` | overlay DELETE 成功後の shared install stale（既存 Non-guarantee） |
| CanonicalHide: sparse `note_live_despawn` 成功後にだけ XPBD remove。`Failed` 時は tip reject のみ（物理未着手 → 存在集合一致） | 本番 despawn Undo Intent（`note_despawn_undo`） |
| Overlay: 遅延 `NoteLiveDespawn::Failed` かつ sparse live なら shared `SceneEntry` から mesh を戻す | shared に entry が無い Failed（restore 不可；ログ） |
| 否定系: Failed 後に SceneStore live と mesh（EpochSheet）存在が一致 | crash 中の pending 耐久 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `SceneStore::preflight_move_to_trash_sparse` + `LiveEditLedger::preflight_live_despawn` | **done** |
| 2 | prepare preflight · CanonicalHide sparse-first · Overlay Failed 補償 | **done** |
| 3 | 否定系テスト + 非保証欄更新 | **done** |

## 完了条件

1. `NoteLiveDespawn::Failed` 後（canonical = 物理未着手 / overlay = 補償後）に SceneStore と EpochSheet mesh の存在集合が一致する否定系。
2. shared にあるが SceneStore に無い id は prepare で Reject（HTTP 前）。
3. `live_edit` モジュール冒頭の「Failed で sparse を戻さない」非保証を削除。

← [目次](../README.md) · [x00e3](x00e3-trash-uuid-gc.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
