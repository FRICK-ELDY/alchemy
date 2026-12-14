---
id: s-695
slug: desktop-rmb-only-grab
status: done
area: [client]
surface: [desktop]
depends_on: [s-562]
---

# s-695 — Desktop Grab を RMB 長押しのみにする

> 対応 Issue: [#695](https://github.com/FRICK-ELDY/alchemy/issues/695)

**届ける結果（体感 1 文）:** 視線先のオブジェクトは RMB を押し続けている間だけ掴み、LMB では掴まない。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · [#562](https://github.com/FRICK-ELDY/alchemy/issues/562)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| look-captured 中のワールド Grab の開始・保持は **RMB 長押しのみ** | XR Grab バインド（[s-560](s-560-xr-grip-only-grab.md)）の変更 |
| LMB では Grab を開始・維持しない（`lmb_grab_armed` 経路を撤去） | Context / Dash / Lens の LMB ヒット契約の再設計 |
| HUD・トースト・モジュールコメントが RMB のみを示す | ホイール距離・E+mouse 回転（#562）の仕様変更 |

## 完了条件

- [x] LMB のみでは Grab ボタンが立たない単体テストがある（`desktop_world_grab_button_held`）
- [x] RMB 長押しで既存どおり Grab 開始できる（`grab_down` 経路維持）
- [x] ユーザー向け文言（HUD / 起動ログ）を更新した
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 実装メモ

- `desktop_world_grab_button_held(rmb, gizmo)` — LMB を Grab 判定から除外
- `lmb_grab_armed` フィールド削除

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-562](s-562-long-range-grab-distance-rotate.md)
