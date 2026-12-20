---
id: s-866
slug: uix-core-naming-and-layout-specs
status: planned
area: [protocol, shared-sim, client]
surface: [desktop, vr]
---

# s-866 — UIX コンポーネント命名統一とコアレイアウト／マスク仕様の再編（Wave 1）

> 対応 Issue: [#866](https://github.com/FRICK-ELDY/alchemy/issues/866)

**届ける結果（体感 1 文）:** Inspector の `UI` カテゴリから Resonite 準拠の名称で `Canvas` / `RectTransform` / `VerticalLayout` / `HorizontalLayout` / `LayoutElement` / `Image` / `Text` / `Mask` / `Button` を追加・編集できる。

根拠: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md)（Wave 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Phase 1 の 6 Kind（`11..=16`）を `Canvas` / `RectTransform` / `VerticalLayout` / `Image` / `Text` / `Button` へ命名統一・整理 | 旧 Phase 1 命名（`UiCanvas` / `UiRect` / `UiLayout` 等）との後方互換維持 |
| `HorizontalLayout` (`20`) / `LayoutElement` (`21`) / `Mask` (`22`) を `k * 100` フィールドバンド規約・fail-closed 検証付きで登録 | `LayoutElement` / `Mask` の 2-pass 実行ソルバー本体（[s-867](s-867-uix-soa-engine-dirty-split-lod.md)） |
| `RectTransform.Anchors/Offsets` や `Padding` 向けの専用 `FieldValueKind::F32x4`（`ColorRgba` 流用解消） | `Checkbox` / `Slider` / `ScrollRect`（[s-868](s-868-uix-interactions-volatile-preview.md)） |
| `dual_ast` / `world_ui` / `spatial_lens` / 既存テストの命名追従と fail-closed 検疫維持 | Context Radial 側の `architecture/current` 記述の差し替え（[s-870](s-870-context-radial-local-uix-rebuild.md)）。本 Wave で変わる命名・帯域の記述は本 PR で更新する |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs` と `protocol/src/edit_field/mod.rs` に `11..=16` 再編と `20..=22`（`HorizontalLayout` / `LayoutElement` / `Mask`）の定数・`is_ui_field_id`・コンパイル時バンド検証が揃っている
- [ ] `client/shared-sim/src/scene_store/components/ui/` の各 spec が Resonite 準拠の `title` / `category_path`（`UI`, `UI/Layout`, `UI/Graphics`, `UI/Interaction`）で登録され、`FieldValueKind::F32x4` により `ColorRgba` 流用が解消されている
- [ ] `FieldValueKind::F32x4` で定義された `RectTransform.Anchors/Offsets` と `Padding` が、`spatial_lens` の Inspector で 4 要素の数値フィールドとして表示・編集でき、範囲外入力が fail-closed で拒否される
- [ ] `UI_LAYOUT_DIRECTION`（`1300`）は `HorizontalLayout` 分離に伴い廃止する。`VerticalLayout` の定数は `VERTICAL_LAYOUT_SPACING` / `VERTICAL_LAYOUT_PADDING` / `VERTICAL_LAYOUT_ALIGN`（値 `1301..=1303` は維持）へ改名し、wire 互換は保証しない（旧 `UI_LAYOUT_*` の参照は全て追従）
- [ ] `dual_ast`（`Button` パルス連動）・`world_ui`・`spatial_lens` が新命名でビルド・テスト緑
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`edit_field` 帯域・Kind 名）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`ComponentKind` 一覧・`UiCanvas`〜`UiButton` 記述の置換）、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`world_ui/` 行の命名）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/mod.rs`
- `client/shared-sim/src/scene_store/components/{catalog.rs,spec.rs,ui/*}`
- `client/shared-sim/src/dual_ast/` · `client/app/src/{world_ui,spatial_lens}/`

← [Alchemy UIX 計画](../../memo/alchemy-uix-plan.md) · [s-867](s-867-uix-soa-engine-dirty-split-lod.md)
