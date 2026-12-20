---
id: s-886
slug: scene-inspector-shared-slot
status: planned
area: [protocol, shared-sim, client]
surface: [desktop, vr]
depends_on: [s-885]
---

# s-886 — SceneInspector コンポーネント定義と共有 Slot 化（ヒエラルキー表示・自由移動）

> 対応 Issue: [#886](https://github.com/FRICK-ELDY/alchemy/issues/886)

**届ける結果（体感 1 文）:** インスペクターを開くとルーム共有 `SceneStore` 上のエンティティ（`Canvas` + `BoxCollider` + `Grabbable` + `SceneInspector`）として出現し、ヒエラルキーに表示され、他ユーザーからも見えて自由に掴んで動かせる。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `SceneInspector` コンポーネント（`ComponentKind = 29`, 帯域 `2900..=2999`: `RootEntity: EntityRef`, `SelectedEntity: EntityRef`）を `protocol` / `shared-sim` へ登録する | 複数枚の同時操作や他者同時編集の完全競合制御・ルーム権限ゲート（[s-887](s-887-shared-inspector-multi-user-and-permission-gate.md)） |
| インスペクターを開く操作で、視線前方の初期位置に `ObjectRoot` + `Canvas` + `BoxCollider`（`Canvas.Collider` で参照固定）+ `Grabbable` + `SceneInspector` を持つ共有 Slot を Spawn する | ルーム未接続時の共有同期（未接続時は共有 Slot を生成せず、従来のローカル SpatialLens 表示を維持する。本スライスでは挙動を変えない） |
| 生成されたインスペクター Slot が他のワールドオブジェクト同様にヒエラルキー上へ表示され、自身の構成（`Canvas` / `BoxCollider` / `Grabbable` / `SceneInspector`）をインスペクトでき、掴み移動が他クライアントへリアルタイム同期される | Context Radial の共有 `SceneStore` 化（[s-888](s-888-context-radial-shared-scene-owner-only.md)） |
| 閉じる（×）操作で当該インスペクター Slot をクリーンに片付け（`DeleteNode` / Despawn 経路）、孤立エンティティを残さない | 認証・SoftLease・検疫の緩和 |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs` と `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}` に `SceneInspector` 帯域（`2900..=2999`: `SCENE_INSPECTOR_ROOT_ENTITY = 2900`, `SCENE_INSPECTOR_SELECTED_ENTITY = 2901`）が登録され、コンパイル時バンド検証・fail-closed 検証が通る
- [ ] `client/shared-sim/src/scene_store/components/{catalog.rs,ui/}` に `ComponentKind::SceneInspector = 29` が登録される
- [ ] Desktop / OpenXR でインスペクターを開くと、`ObjectRoot` + `Canvas` + 駆動 `BoxCollider` + `Grabbable` + `SceneInspector` を持つエンティティがルーム共有 `SceneStore` 上に生成され、ヒエラルキーに表示される
- [ ] `SpatialLens` の描画・ヒットポーズが当該インスペクター Slot のワールド変換から取得され、`Grabbable` で掴んで自由に移動・回転できる（旧 `SpatialLensState.world_matrix` 固定配置への依存を解消し、`place_in_front_of_ray` は初期 Spawn 位置計算に整理）
- [ ] 閉じる操作でインスペクター Slot が削除され、描画・ヒット対象からも即座に消えるテストが緑
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`k=29` 帯域）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`SceneInspector`）、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`spatial_lens` の共有 Slot 連携）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}`
- `client/shared-sim/src/scene_store/components/{catalog.rs,ui/}`
- `client/app/src/spatial_lens/`
- `client/app/src/surface/{desktop,xr}/`

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-885](s-885-grabbable-canvas-interaction.md) · [s-887](s-887-shared-inspector-multi-user-and-permission-gate.md)
