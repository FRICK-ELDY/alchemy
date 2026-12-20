---
id: s-884
slug: canvas-box-collider-ref-and-drive
status: planned
area: [protocol, shared-sim, host, client]
surface: [desktop, vr]
depends_on: [s-883]
---

# s-884 — Canvas への BoxCollider 参照追加と Offset / Size の自動固定（Drive）

> 対応 Issue: [#884](https://github.com/FRICK-ELDY/alchemy/issues/884)

**届ける結果（体感 1 文）:** `Canvas` に `BoxCollider` を参照させると、Resonite のように `BoxCollider` の `Offset` と `Size` が `Canvas` の物理寸法へ自動固定され、Inspector 上でもロック表示されてズレなくなる。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `Canvas`（`ComponentKind = 11`）へ `UI_CANVAS_COLLIDER`（`1106`, `ComponentRef { accepts: Some(ComponentRole::Collider) }`, default `0`）を追加する | 任意コンポーネント間の汎用 Field Drive / ValueCopy 機構 |
| 有効な `Canvas` が参照先 `BoxCollider` を駆動している間、Projection 側で実効 `Offset = [0.0, 0.0, 0.0]`・`Size = [width_m * 0.5, height_m * 0.5, thin_z]` を決定し、`Canvas` 寸法変更へ即座に追従させる（CRDT への毎フレーム書き戻しを行わない） | `Canvas` 以外からのコライダー駆動、`SphereCollider` への駆動（`BoxCollider` 以外は fail-closed で非駆動） |
| 参照先 `BoxCollider` の `Offset` / `Size` を Inspector 上で Driven（読み取り専用・編集ロック）として表示し、UI からの編集アクションを発行しない | `Canvas` + `Grabbable` の掴み・UI 操作優先順位の統合（[s-885](s-885-grabbable-canvas-interaction.md)） |
| `host-server` は Driven 状態の `BoxCollider` の `Offset` / `Size` への直接 `EditSetField` を fail-closed で拒否し、CRDT 値と Projection 値が乖離しないようにする | 直接編集の拒否を超える権限モデルの変更（[s-887](s-887-shared-inspector-multi-user-and-permission-gate.md) の範囲） |
| 参照解除・`Canvas` 無効化・不正参照（存在しない ID / 非 `BoxCollider` / `Canvas` と同一 `ObjectRoot` スコープ外のエンティティ）は fail-closed で駆動を解除し、`BoxCollider` 自身のフィールド値へ安全に復帰する | 認証・SoftLease・検疫の緩和 |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs` と `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}` に `UI_CANVAS_COLLIDER = 1106` が登録され、`is_ui_field_id`・コンパイル時バンド検証・8 バイト LE `ComponentRef` 検証が通る
- [ ] `client/shared-sim/src/scene_store/components/ui/canvas.rs` に `Collider` フィールド（`FieldValueKind::ComponentRef { accepts: Some(ComponentRole::Collider) }`）が追加され、Inspector の Ref Picker で `BoxCollider` を選択・解除できる
- [ ] `client/shared-sim/src/scene_store/projection/` に `Canvas` → `BoxCollider` 駆動解決が実装され、`width_m` / `height_m` 変更時に参照先の実効 `Offset`（`[0, 0, 0]`）と `Size`（`[width_m * 0.5, height_m * 0.5, thin_z]`）が即座に反映される
- [ ] 参照先が非 `BoxCollider`・無効化・未設定（`0`）・存在しない ID・同一 `ObjectRoot` スコープ外の場合は駆動されないユニットテストが緑
- [ ] `client/host-server/src/edit/` が、Driven 状態の `BoxCollider` の `Offset` / `Size` への `EditSetField` を fail-closed で拒否するテストが緑
- [ ] Inspector 表示（`client/app/src/spatial_lens/extract/inspector_fields/`）で、駆動されている `BoxCollider` の `Offset` / `Size` がロック状態として描画され、編集アクションを発行しないテストが緑
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`UI_CANVAS_COLLIDER`）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`Canvas` → `BoxCollider` Projection Drive）、[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)（Driven フィールドの編集拒否）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}`
- `client/shared-sim/src/scene_store/components/ui/canvas.rs`
- `client/shared-sim/src/scene_store/projection/`
- `client/host-server/src/edit/`
- `client/app/src/spatial_lens/extract/inspector_fields/`

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-883](s-883-box-collider-offset-projection.md) · [s-885](s-885-grabbable-canvas-interaction.md)
