---
id: s-699
slug: desktop-ctrl-scroll-self-scale
status: planned
area: [client]
surface: [desktop]
depends_on: []
---

# s-699 — Desktop Ctrl+スクロールで自身 Scale

> 対応 Issue: [#699](https://github.com/FRICK-ELDY/alchemy/issues/699)

**届ける結果（体感 1 文）:** Ctrl+ホイールで自分の大きさを大きくしたり小さくしたりできる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| look-captured 中 **Ctrl + ホイール**で UserRoot（自身）の uniform Scale を変更する | XR 必須ジェスチャ、Web |
| 上下限クランプ（定数文書化） | 他者視点のフルアバタースキニング再計算保証 |
| Shift+ホイール（アイテム Scale・[s-696](s-696-desktop-shift-scroll-item-scale.md)）と修飾が衝突しない | 部屋全体のワールド Scale |

## 完了条件

- [ ] Ctrl 修飾時に自身 Scale が変わり、アイテム距離／Scale と混線しないテストがある
- [ ] 上下限で停止する
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md)
