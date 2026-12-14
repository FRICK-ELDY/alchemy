---
id: s-697
slug: xr-bimanual-grab-scale
status: done
area: [client]
surface: [vr]
depends_on: [s-560, s-562]
---

# s-697 — VR 両手 Grab でアイテムを拡縮する

> 対応 Issue: [#697](https://github.com/FRICK-ELDY/alchemy/issues/697)

**届ける結果（体感 1 文）:** VR で同じ物を両手で掴み、手を広げると大きく、縮めると小さくなる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · 既存 `GizmoRuntime::tick_two_hand`（Lens 経路は触らず）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 左右が **同一 grabbable entity** を Grab 中、両手距離の比で **uniform Scale** する | Context Scale＝**ユーザースケール**モード（[s-698](s-698-context-scale-mode-toggle.md)）— 本スライスはオブジェクト能力本体 |
| 片手のみ、または左右が別 entity のときは両手 Scale を発火しない | Desktop 両手、Gizmo Options 一式、投げ物理との高度な合成 |
| 物理 Grab 権威（`holder_slot`）と SoftLease 編集契約を二重化しない | プロトコル必須フィールドの無断追加（必要なら別 Issue） |

## 完了条件

- [x] 両手距離変化 → Scale の単体テストがある
- [x] 片手／別 entity 両手で発火しないテストがある
- [x] XR 経路で host／予測と矛盾しない適用（**held_scale + SCALE-only scrub + 離し `CommitGizmoEntries` Scale**；s-696 と同型。Gizmo `tick_two_hand` とは `held_grab` 排他）
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 実装メモ

- `HeldGrabState` に `start_scale` / `current_scale` / bimanual 距離ベース
- ゲート: 両 grip + 反対手レイが同一 `entity_id`
- 保持中: `OwnedPrediction::held_scale` + `VolatileTransformScrub`（SCALE dirty）
- 離し: Scale-only `CommitGizmoEntries` → Desktop companion が `publish_set_node_scale`（pending_edits ブリッジ後 sticky clear；混合 Transform のみ `publish_gizmo_commit`）
- Lens 選択中の両手は既存 Gizmo 経路（world Grab を suppress）のまま

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-560](s-560-xr-grip-only-grab.md)
