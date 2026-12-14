---
id: s-696
slug: desktop-shift-scroll-item-scale
status: done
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
| Context Scale ON 時の Ctrl+ホイール（自身 Scale・[s-699](s-699-desktop-ctrl-scroll-self-scale.md)）と修飾が衝突しない（ON 時 Ctrl 優先；OFF 時は Shift→アイテム Scale） | Web / XR 同一ジェスチャ |

## 完了条件

- [x] Shift 有無で「距離 vs Scale」が切り替わるテストがある
- [x] 離し時の Scale 確定が既存編集経路と矛盾しない
- [x] 上下限クランプが文書化されテストされる（`GIZMO_SCALE_MIN/MAX` = 0.01–100）
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 実装メモ

- Desktop Grab 中のホイール: plain → 距離（#562）、Shift → uniform Scale、Context Scale ON + Ctrl → self Scale（[s-699](s-699-desktop-ctrl-scroll-self-scale.md)；ON 時 Ctrl 優先）
- 保持中: `OwnedPrediction::held_scale` でローカル描画プレビュー + `publish_inspector_transform_volatile`（SCALE dirty・`GIZMO_SCRUB_PUT_MIN_MS` スロットル）
- 離し時（host 確認済み）: `publish_set_node_scale` で `SCALE_{X,Y,Z}` EditProposal（POS の `queue_grab_release_commit` とは別経路・フィールド単位 SoftLease。原子 POS+Scale batch は非保証）
- Grab 開始 Scale baseline: Epoch curr TRS（`world_trs_for_entities`）→ 欠落時は display `sx/sy/sz`（`start_xyz` と同型フォールバック）

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-695](s-695-desktop-rmb-only-grab.md)
