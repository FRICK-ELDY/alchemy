---
id: s-697
slug: xr-bimanual-grab-scale
status: planned
area: [client]
surface: [vr]
depends_on: [s-560, s-562]
---

# s-697 — VR 両手 Grab でアイテムを拡縮する

> 対応 Issue: [#697](https://github.com/FRICK-ELDY/alchemy/issues/697)

**届ける結果（体感 1 文）:** VR で同じ物を両手で掴み、手を広げると大きく、縮めると小さくなる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · 既存 `GizmoRuntime::tick_two_hand`

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 左右が **同一 grabbable entity** を Grab 中、両手距離の比で **uniform Scale** する | Context Scale トグル（[s-698](s-698-context-scale-mode-toggle.md)）— 本スライスは能力本体 |
| 片手のみ、または左右が別 entity のときは両手 Scale を発火しない | Desktop 両手、Gizmo Options 一式、投げ物理との高度な合成 |
| 物理 Grab 権威（`holder_slot`）と SoftLease 編集契約を二重化しない | プロトコル必須フィールドの無断追加（必要なら別 Issue） |

## 完了条件

- [ ] 両手距離変化 → Scale の単体テストがある
- [ ] 片手／別 entity 両手で発火しないテストがある
- [ ] XR 経路で host／予測と矛盾しない適用（既存 Edit／scrub のいずれか明記）
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-560](s-560-xr-grip-only-grab.md)
