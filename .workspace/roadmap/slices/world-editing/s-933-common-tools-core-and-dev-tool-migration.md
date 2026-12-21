---
id: s-933
slug: common-tools-core-and-dev-tool-migration
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-701, s-720]
---

# s-933 — Common Tools コア基盤と Dev Tool の Common Tool 化

> 対応 Issue: [#933](https://github.com/FRICK-ELDY/alchemy/issues/933)

**届ける結果（体感 1 文）:** Dev Tool が専用ハードコードから Resonite 流の Common Tools 共通基盤の第 1 種として再構築され、明示的な `equip(kind)` / `unequip()` とツール種別ごとの仕様定義で動作する。

根拠: [common-tools-slice-plan.md](../../memo/common-tools-slice-plan.md)（Slice 1）· [Resonite Wiki: Tools](https://wiki.resonite.com/Tools)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/tools/` に Common Tools の共通型（`CommonToolKind`・`CommonToolSpec`・ツール識別 API）とデバイス非依存の装備状態機械（`ToolEquipState`）を定義する | 2 種目以降の Common Tools（Shape / Material / Color / ProtoFlux 等）の実装 |
| `ToolEquipState` は明示的な `equip(CommonToolKind)` / `unequip()` を提供し、同一ツールへの再 `equip` は冪等に維持（解除しない）、未装備時の `unequip` は no-op、ツール切替または解除時にツール固有状態（Dev Tool の `selected_entity_id` 等）を確実にクリアする | Desktop の `2` キー装備 / `1` キー装備解除へのキーバインド切替（[s-934](s-934-desktop-tool-hotkeys-1-unequip-2-dev-tool.md)） |
| 既存 `client/app/src/dev_tool/` の黄色コーン Prefab 生成（`ConeMesh` + `ConeCollider`）・ライブエンティティ探索・先端選択・Open Inspector ターゲット解決を Common Tools 配下の Dev Tool 実装へ移設し、`s-701` / `s-720` の既存動作とテストを回帰ゼロで維持する | Context Radial の `Equip` / `Unequip` / 3D Gizmo モード切替への刷新（[s-935](s-935-common-tools-context-radial-equip-and-actions.md)） |
| 既存 `spawn_pending` タイムアウト（10 秒）・`SceneStore` 同期・非 live エンティティ prune・fail-closed な Prefab ポーズ検証をそのまま維持する | XR 左右手への装備結線（[s-936](s-936-common-tools-xr-hand-equip-and-marker.md)）、Tool Shelf / MultiTool / ToolSimulator / Custom Tools、`protocol/` ワイヤ変更 |

## 完了条件

- [ ] `client/app/src/tools/`（`mod.rs` は配線専用、`spec.rs` / `state.rs` / `dev_tool/` 等の保証・機能別分割）に `CommonToolKind`（初期要素 `DevTool`）・`CommonToolSpec`・`ToolEquipState` が実装されている
- [ ] `ToolEquipState` の単体テストで、明示的 `equip(DevTool)` の冪等性、`unequip()` の no-op／選択クリア、`spawn_pending` タイムアウト、`SceneStore` 同期（エンティティ消滅・ルーム空化）、自己当たり判定除外（`IgnoredSelf`）がすべて固定されている
- [ ] 既存の Desktop Dev Tool 経路（`s-701` 先端選択→Open Inspector・`s-720` New Entity）が `ToolEquipState` 経由で動作し、旧 `client/app/src/dev_tool/` の重複実装が残っていない
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/tools/{mod.rs,spec.rs,state.rs,dev_tool/{mod.rs,prefab.rs},tests.rs}`（旧 `client/app/src/dev_tool/` を置換）
- `client/app/src/main.rs`
- `client/app/src/surface/desktop/{mod.rs,run.rs,app_frame/dev_tool.rs,winit_handler/{keyboard.rs,pointer.rs,redraw.rs}}`（状態型・呼び出し先の差し替えのみ）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/common-tools-slice-plan.md) · [s-934](s-934-desktop-tool-hotkeys-1-unequip-2-dev-tool.md)
