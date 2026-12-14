---
id: s-696
slug: desktop-shift-scroll-item-scale
status: planned
area: [client]
surface: [desktop]
depends_on: [s-695, s-562]
---

# s-696 — Desktop Shift+スクロールでアイテム Scale

> 対応 Issue: [#696](https://github.com/FRICK-ELDY/alchemy/issues/696)

**届ける結果（体感 1 文）:** 物を掴んだまま Shift+ホイールで大きくしたり小さくしたりできる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Grab 保持中、**Shift + ホイール**は距離調整ではなく **uniform Scale** | Shift 無しホイールの距離調整の廃止（#562 維持） |
| Scale は既存の揮発／Commit（scrub・EditProposal / SoftLease）契約に乗せる | 非均一軸 Scale・Collider 自動再生成の新規保証 |
| Ctrl+ホイール（自身 Scale・[s-699](s-699-desktop-ctrl-scroll-self-scale.md)）と修飾キーが衝突しない | Web / XR 同一ジェスチャ |

## 完了条件

- [ ] Shift 有無で「距離 vs Scale」が切り替わるテストがある
- [ ] 離し時の Scale 確定が既存編集経路と矛盾しない
- [ ] 上下限クランプが文書化されテストされる
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-695](s-695-desktop-rmb-only-grab.md)
