---
id: s-868
slug: uix-interactions-volatile-preview
status: planned
area: [protocol, shared-sim, client]
surface: [desktop, vr]
depends_on: [s-867]
---

# s-868 — Checkbox / Slider / ScrollRect / InteractionBlock とローカル揮発プレビュー（Wave 3）

> 対応 Issue: [#868](https://github.com/FRICK-ELDY/alchemy/issues/868)

**届ける結果（体感 1 文）:** 3D 空間上の UI パネルでチェックボックス切替・スライダードラッグ・スクロール枠操作がデスクトップ／VR 双方で滑らかに反応し、通信は確定時の 1 Commit に抑えられる。

根拠: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md)（Wave 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `Checkbox` (`23`) / `Slider` (`24`) / `ScrollRect` (`25`) / `InteractionBlock` (`26`) の `k * 100` 登録と fail-closed 検証 | ジェネリック `Slider<T>` の多型登録（Wave 3 は最小 `f32` 版のみ） |
| `Slider` ドラッグ中・`ScrollRect` スクロール位置のローカル即時プレビュー（通信 0 Byte）と、リリース確定時の署名付き `EditSetField` 1 回 Commit | スクロール位置のルーム全員強制同期（既定は個人ローカル状態） |
| `Checkbox`（`Checked`）および `Slider`（`Value`）の Dual-AST `Logic` ソース連動 | `TextField` / OS IME / 仮想キーボード統合（Phase B） |
| Desktop / XR のレーザー Stickiness / Press-Lock と `LaserCursorKind`（`Interaction` / `Slider` バリアント、[`laser/cursor.rs`](../../../../client/app/src/spatial_lens/laser/cursor.rs)）の `world_ui` 接続 | `Expander` / `ValueRadio` / `ModalOverlay`（Phase B/C） |

## 完了条件

- [ ] `Checkbox` / `Slider` / `ScrollRect` / `InteractionBlock` のフィールド定義・バリデーション・`is_ui_field_id`・コンパイル時バンド検証が揃っている
- [ ] `Slider` ドラッグ中はローカル視覚値のみ更新されネットワーク送信 0 回、リリース時のみ署名付き `EditSetField` が 1 回発行されるテスト
- [ ] `ScrollRect` が `Mask` と組み合わせて 2D スクロールし、クリップ外要素のヒットが拒否されるテスト
- [ ] `InteractionBlock` が背面要素へのレイ貫通を遮断するテスト
- [ ] `Checkbox` / `Slider` の値変化が Dual-AST `Logic` へ伝播する単体テスト
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`k=23..=26` の帯域）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`ComponentKind` / `dual_ast` 購読対象）、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`world_ui/` のヒット・揮発プレビュー）
- [ ] `cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/mod.rs`
- `client/shared-sim/src/scene_store/components/{catalog.rs,ui/*}` · `client/shared-sim/src/dual_ast/`
- `client/app/src/world_ui/` · `client/app/src/surface/{desktop,xr}/`

← [Alchemy UIX 計画](../../memo/alchemy-uix-plan.md) · [s-867](s-867-uix-soa-engine-dirty-split-lod.md) · [s-870](s-870-context-radial-local-uix-rebuild.md)
