---
id: s-699
slug: desktop-ctrl-scroll-self-scale
status: in_progress
area: [client]
surface: [desktop]
depends_on: [s-698]
---

# s-699 — Desktop Ctrl+スクロールで自身 Scale

> 対応 Issue: [#699](https://github.com/FRICK-ELDY/alchemy/issues/699)

**届ける結果（体感 1 文）:** Ctrl+ホイールで自分の大きさを大きくしたり小さくしたりできる（足ピボット眼高で箱の角サイズが変わる）。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| look-captured 中 **Ctrl + ホイール**で UserRoot（自身）の uniform Scale を変更する（`user_scale_uniform`・view／WASD は [s-698](s-698-context-scale-mode-toggle.md) 結線を再利用） | XR 必須ジェスチャ、Web |
| **足ピボット眼高**（`desktop_display_eye`）で表示眼・Grab／look レイが上がり／下がり、角サイズが変わる | XR と同型の floor 圧縮・水平一様スケール；FOV ハック；眼中心 `S(1/s)*view`；`GIZMO_SCALE_MIN` 付近で眼高が `near=0.05` を下回り床がクリップされ得ること |
| 上下限クランプ（`GIZMO_SCALE_MIN`..`GIZMO_SCALE_MAX`） | 他者視点のフルアバタースキニング再計算保証 |
| Shift+ホイール（アイテム Scale・[s-696](s-696-desktop-shift-scroll-item-scale.md)）と修飾が衝突しない（**Ctrl 優先**） | 部屋全体のワールド Scale；Context Scale モード必須化 |
| look-captured 中は **Ctrl が Spatial Lens スクロールより優先**（self Scale） | Lens 非表示時以外の必須ジェスチャ |

## 完了条件

- [x] Ctrl 修飾時に自身 Scale が変わり、アイテム距離／Scale と混線しないテストがある
- [x] 上下限で停止する
- [x] 足ピボット眼高の単体テスト（s=1 恒等・s=2 上昇・view が眼高に追従）がある
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 実装メモ

- `DesktopWheelMode::SelfScale`（旧 Reserved）
- Grab 中でも Ctrl なら距離／アイテム Scale ではなく self Scale
- look-captured かつ非 Grab でも Ctrl+ホイールで self Scale（Lens スクロールより優先）
- 眼中心 `S(1/s)*view` は角サイズ不変のため廃止。`desktop_display_eye(root, s)` → `look_at` のみ

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md)
