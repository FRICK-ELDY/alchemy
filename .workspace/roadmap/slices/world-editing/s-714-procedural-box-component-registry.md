---
id: s-714
slug: procedural-box-component-registry
status: planned
area: [shared-sim, protocol]
surface: [desktop, vr]
depends_on: []
---

# s-714 — プロシージャル Box 用コンポーネントレジストリ（Kind / Category / FieldSpec）

> 対応 Issue: [#714](https://github.com/FRICK-ELDY/alchemy/issues/714)

**届ける結果（体感 1 文）:** カテゴリ付きで ObjectRoot / Grabbable / BoxMesh / MeshRenderer / BoxCollider を列挙・Attach できる土台が単一レジストリに乗る。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W0）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind` に `ObjectRoot`, `Grabbable`, `BoxMesh`, `MeshRenderer`, `BoxCollider` を追加（`COUNT` / `from_u16` / `arena_summary_bit` 更新） | 実行投影・描画切替（[s-715](s-715-procedural-box-runtime-projection.md)） |
| `ComponentCategory` と `ComponentSpec.category`。既存 `Light`→World、`Logic`→Uncategorized、`Material`→Assets（表示名 PBS Metallic） | `Material` discriminant リネーム（破壊的 B 案） |
| MVP FieldSpec（設計図 §5.3） | UI ブラウザ／作成導線（[s-716](s-716-inspector-component-browser.md) / [s-717](s-717-entity-create-context-inspector.md)） |
| Host 検疫は未知 Kind fail-closed のまま、新 Kind を通す単体テスト | 描画 SSoT の MeshRenderer 移管（W0 では `Material.arena_summary_bit = COMP_MESH_RENDER` 維持） |

## 完了条件

- [ ] レジストリからカテゴリ→Kind 一覧を列挙できる純関数テスト（Light / Logic / Material 含む）
- [ ] Attach / SetField の値域テスト（Size・Metallic 等）
- [ ] Kind／Category 追加を `.workspace/0_doc/architecture/current/`（該当保証表）へ追記。**描画 SSoT の Renderer 移管は書かない**
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`client/shared-sim/src/scene_store/registry.rs`（必要なら protocol の kind 定数のみ）

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [設計図](../../memo/resonite-like-procedural-box-design.md)
