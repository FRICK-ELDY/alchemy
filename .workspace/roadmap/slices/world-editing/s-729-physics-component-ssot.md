---
id: s-729
slug: physics-component-ssot
status: planned
area: [host, shared-sim, client]
surface: [desktop, vr]
depends_on: [s-728, s-719]
---

# s-729 — 物理実行面を Collider／Grabbable コンポーネント正本へ寄せる（拡張・任意）

> 対応 Issue: [#729](https://github.com/FRICK-ELDY/alchemy/issues/729)

**届ける結果（体感 1 文）:** 新規作成の物理／Grab が SceneStore の Collider／Grabbable 投影だけを正本とし、FLAGS／`half_extent` 特例に依存しない。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W5.5）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 新規作成ノードの物理ボディ寿命・Grab 可否がコンポーネント投影を正本とする | Rigidbody 質量・摩擦・連続衝突のフル Resonite パリティ |
| 昇格／降格／demote 契約を architecture 保証表に反映 | 祖先 Collider による Grab；複合コライダ／トリガー全オプション |
| 新規経路で Manifest `SCENE_FLAG_GRABBABLE`／ノード `HALF_EXTENT` を形状・Grab 正本にしない | 旧シード互換フォールバックの即時削除（削除は別判断） |

## 完了条件

- [ ] 新規作成の物理／Grab がコンポーネント経路のみであることをテストで固定
- [ ] architecture（host／shared-sim）に SSoT を反映
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`host-server` sim／Frame flags、`shared-sim` 投影、必要なら Manifest シード互換の境界明示

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [第2波 W11](s-737-procedural-box-legacy-path-removal.md)（並行可） · [s-728](s-728-procedural-box-live-grab-host-sync.md) · [s-719](s-719-create-box-macro.md)
