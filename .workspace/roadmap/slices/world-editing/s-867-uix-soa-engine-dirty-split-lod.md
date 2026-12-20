---
id: s-867
slug: uix-soa-engine-dirty-split-lod
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-866]
---

# s-867 — SoA ゼロアロケーション UixEngine・Canvas 単位 Dirty 分離・距離 LOD（Wave 2）

> 対応 Issue: [#867](https://github.com/FRICK-ELDY/alchemy/issues/867)

**届ける結果（体感 1 文）:** 3D 空間に複数の UI パネルを配置しホバー・編集してもフレーム間アロケーションや不要な再レイアウトが走らず、`LayoutElement` と `Mask` が 0-DrawCall 増で正しく効き、遠距離パネルは自動で軽量 LOD へ切り替わる。

根拠: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md)（Wave 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 共有ワールド `SceneStore` と個人ローカル `SceneStore`（非ネットワーク）の双方を駆動できる共通 `UixEngine` | Context Radial / Dash への実移行（Radial は [s-870](s-870-context-radial-local-uix-rebuild.md)、Dash は Phase B） |
| SoA 事前確保スクラッチバッファ再利用によるフレーム間ゼロアロケーション（DFS `HashSet` / 都度 `Vec` 廃止） | 外部レイアウトクレート（`taffy` 等）の導入 |
| Canvas 単位での **Layout Dirty** と **Visual/Hover Dirty** 分離（Hover 時はレイアウト再計算ゼロ・該当 prim のみ再パック） | CSS Flexbox の複数行折り返し（`flex-wrap`）や `GridLayout`（Phase B） |
| 2-pass レイアウト（`VerticalLayout` / `HorizontalLayout` + `LayoutElement` の Min/Preferred/Flexible/`IgnoreLayout`）と `Mask`（`clip_rect` 交差伝播・0 DrawCall 増） | ステンシルバッファによる非矩形マスク |
| `SpatialLensGpu` の 3 段階距離 LOD（LOD0 / LOD1 ベイク / LOD2 ガラス板）の `Canvas` 適用 | `NestedCanvas` の階層合成（Phase C） |

## 完了条件

- [ ] `client/app/src/world_ui/` が保証単位で二層分割され、全本体ファイルが 500 行以下
- [ ] `UixEngine` が「ルーム `SceneStore`」と「独立したローカル `SceneStore`」の両方を同じ API でベイクできる単体テスト
- [ ] Hover 状態変化のみで Layout パスが再実行されず（`layout_rebuild_count` 不変）、Visual パスのみ更新される自動テスト
- [ ] `LayoutElement`（Min / Preferred / Flexible / `IgnoreLayout`）と `Mask`（子孫への `clip_rect` 交差伝播・`ShowMaskGraphic`）の単体テスト
- [ ] カメラ距離に応じた LOD0 / LOD1 / LOD2 判定の単体テストと Desktop / XR 双方での結合確認
- [ ] `architecture/current` を同一 PR で更新する: [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`world_ui/` の Dirty 2 段階・LOD 接続・ローカル `SceneStore` 駆動の保証表）
- [ ] `cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/world_ui/`（二層分割: `mod.rs` / `engine.rs` / `layout/` / `bake/` / `hit.rs` / `tests.rs`）
- `client/app/src/surface/desktop/gpu.rs` · `client/app/src/surface/xr/core/frame/ui_pack.rs`

← [Alchemy UIX 計画](../../memo/alchemy-uix-plan.md) · [s-866](s-866-uix-core-naming-and-layout-specs.md) · [s-868](s-868-uix-interactions-volatile-preview.md) · [s-869](s-869-uix-outlined-arc-and-arc-layout.md)
