---
id: s-734
slug: explicit-mesh-renderer-refs
status: planned
area: [shared-sim, client]
surface: [desktop, vr]
depends_on: [s-733]
---

# s-734 — MeshRenderer 明示 ComponentRef 必須（0 暗黙解決の廃止）

> 対応 Issue: [#734](https://github.com/FRICK-ELDY/alchemy/issues/734)

**届ける結果（体感 1 文）:** Mesh／Material 参照を張るまで MeshRenderer は描画しない（Resonite 風）。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W8）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5.2 / §8.1

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentRef(0)`／未設定＝未解決＝非描画 | 旧ワールドの暗黙 0 を実行時に自動補完し続ける |
| FieldSpec 既定が「未設定」として文書・テストで固定 | Material リスト複数 |
| 既存同一 Entity 積み上げテストは明示 `SetComponentField` で緑維持 | +B 階層マクロそのもの（[s-736](s-736-create-box-slot-hierarchy-macro.md)） |

## 完了条件

- [ ] MeshRenderer のみ（Ref 未設定）で `entity_mesh_renderer_draw_half_extent` が `None`
- [ ] 明示 Ref 設定後に描画 half-extent が立つテスト
- [ ] Phase1 相当の同一 Entity テストが明示 SetField 付きで通る
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`client/shared-sim/src/scene_store/registry.rs`、`projection.rs`、関連テスト

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-733](s-733-cross-entity-component-ref.md) · [s-736](s-736-create-box-slot-hierarchy-macro.md)
