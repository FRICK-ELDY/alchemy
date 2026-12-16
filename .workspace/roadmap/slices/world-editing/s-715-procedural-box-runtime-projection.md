---
id: s-715
slug: procedural-box-runtime-projection
status: done
area: [shared-sim, host, client]
surface: [desktop, vr]
depends_on: [s-714]
---

# s-715 — プロシージャル Box の実行投影（描画・Collider・Grab）

> 対応 Issue: [#715](https://github.com/FRICK-ELDY/alchemy/issues/715)

**届ける結果（体感 1 文）:** 6 種相当を Attach したノードが、同一セッションの Late Join 後も見える・当たる・掴める。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W1）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5 / §8

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `BoxMesh` → procedural メッシュ（正道ノードは `HALF_EXTENT` / `box_defs` を形状正本にしない） | Room Save／再シード後の永続復元（S12） |
| `MeshRenderer` + 解決済み Mesh/`Material` → 描画。`Material.arena_summary_bit` を `None`、`COMP_MESH_RENDER` は MeshRenderer 集約のみ | 祖先 Collider による Grab、資産 Slot 分離、BakeMesh、複数 Material |
| `BoxCollider.Size` → `COMP_COLLIDER`；`Grabbable` → `COMP_GRABBABLE`（同一 Entity に Collider 無しはヒット対象外） | Web Guest 表面での創作パリティ |
| `ObjectRoot` はマーカー（実行コストゼロ） | ProtoFlux / ユーザー任意スクリプト |
| Material のみ旧ノードの互換方針（フォールバック有無と削除 deferred）をテストまたは文書で固定 | 新規外部クレート無断追加 |

## 完了条件

- [x] SceneStore に 6 種相当を Attach したノードが、**同一セッションの Late Join（`…/snapshot` ミラー収束）後**も描画・Grab 可能（結合またはホスト＋クライアントテスト）
- [x] Material 単独の旧互換方針（フォールバック有無と削除 deferred）をテストまたは文書で固定（当初 `UNTIL_SLICE="s-718"`；s-718 後は `RETENTION="deferred"`）
- [x] architecture 保証表に「描画は MeshRenderer サマリ」を反映
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`shared-sim` SimPatch、`host-server` live_edit、`client/app` material/scene/grab

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-714](s-714-procedural-box-component-registry.md)
