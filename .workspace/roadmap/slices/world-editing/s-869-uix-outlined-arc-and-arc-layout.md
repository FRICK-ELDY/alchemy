---
id: s-869
slug: uix-outlined-arc-and-arc-layout
status: planned
area: [protocol, shared-sim, client]
surface: [desktop, vr]
depends_on: [s-867]
---

# s-869 — OutlinedArc SDF シェーダ・ArcLayout・極座標ヒット判定（Wave 4）

> 対応 Issue: [#869](https://github.com/FRICK-ELDY/alchemy/issues/869)

**届ける結果（体感 1 文）:** 3D 空間上の `Canvas` 内に `ArcLayout` と `OutlinedArc` を置くだけで、メッシュ再構築なしの滑らかな扇形リング UI と極座標ヒット判定付きラジアルボタンが動く。

根拠: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md)（Wave 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `UiPrimKind::OutlinedArc = 6` を 64B `GpuUiPrim`（サイズ不変）と `instanced_prim.wgsl` へ追加し、1 セクター = 1 Quad の SDF 扇形リングを描画 | CPU での扇形ポリゴンメッシュ生成や DrawCall 増加 |
| `OutlinedArc` (`27`, `UI/Graphics`) と `ArcLayout` (`28`, `UI/Layout`) の登録・fail-closed 検証・極座標セクター自動配置 | 既存 `context_radial` の置換本体（[s-870](s-870-context-radial-local-uix-rebuild.md)） |
| `OutlinedArc` を持つ `Button` に対する極座標アニュラス（半径・角度）ヒット判定 | `NestedCanvas` や任意ベジェ形状のヒット判定 |

## 完了条件

- [ ] `GpuUiPrim` が 64 Byte 固定（`align(16)`）を維持したまま `UiPrimKind::OutlinedArc = 6` と専用 payload パッカーが追加され、`instanced_prim.wgsl` が valid（シェーダ検証テスト緑）
- [ ] `OutlinedArc` (`27`) / `ArcLayout` (`28`) が `protocol` と `shared-sim` に登録され、不正角度・内外半径逆転・非有限値を fail-closed で拒否する単体テスト
- [ ] `ArcLayout` が子要素数 `N` に応じてセクター角度・間隔・ラベル中心座標を決定的に計算する単体テスト
- [ ] `world_ui/hit` が `OutlinedArc` 付き `Button` の内外半径・角度範囲で正確にヒット判定し、`clip_rect` も尊重する単体テスト
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`k=27..=28` の帯域）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`ComponentKind` 一覧）、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`spatial_lens/prim.rs` の `UiPrimKind` 一覧・`world_ui/hit` の極座標ヒット）
- [ ] `cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/spatial_lens/{prim.rs,shaders/instanced_prim.wgsl}`
- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/mod.rs`
- `client/shared-sim/src/scene_store/components/{catalog.rs,ui/*}`
- `client/app/src/world_ui/`

← [Alchemy UIX 計画](../../memo/alchemy-uix-plan.md) · [s-867](s-867-uix-soa-engine-dirty-split-lod.md) · [s-870](s-870-context-radial-local-uix-rebuild.md)
