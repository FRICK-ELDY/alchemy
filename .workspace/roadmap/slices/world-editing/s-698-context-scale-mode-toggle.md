---
id: s-698
slug: context-scale-mode-toggle
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-697]
---

# s-698 — Context の Scale モードトグル（ON 時両手拡縮）

> 対応 Issue: [#698](https://github.com/FRICK-ELDY/alchemy/issues/698)

**届ける結果（体感 1 文）:** コンテキストの Scale を ON にすると両手 Grab の広げ／縮めで大きさが変わり、OFF だと拡縮しない。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · [s-697](s-697-xr-bimanual-grab-scale.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Context radial に **Scale** トグル項目がある（状態が見える） | Create New / Destroy / Gizmo Options など Dev Tool 全項目 |
| トグル **ON** のときだけ [s-697](s-697-xr-bimanual-grab-scale.md) の両手拡縮が有効 | ON 時以外の代替スケール UI（スライダー必須化） |
| トグル **OFF** では両手距離変化で Scale しない（通常 Grab 維持） | マルチ選択一括 Scale |

## 完了条件

- [ ] Context 項目の追加とトグル状態の単体テストがある
- [ ] XR 両手 Scale がトグルでゲートされる
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-697](s-697-xr-bimanual-grab-scale.md)
