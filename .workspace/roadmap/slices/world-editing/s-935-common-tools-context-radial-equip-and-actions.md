---
id: s-935
slug: common-tools-context-radial-equip-and-actions
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-933]
---

# s-935 — ツール装備連動 Context Radial（Equip / Unequip・ツール固有項目・Dev Tool 3D Gizmo モード切替）

> 対応 Issue: [#935](https://github.com/FRICK-ELDY/alchemy/issues/935)

**届ける結果（体感 1 文）:** ワールド内のツールを Grab して Context から `Equip` でき、Dev Tool 装備中は Context メニューが `Unequip`・ツール固有操作（`Open Inspector` / `New Entity`）および 3D Gizmo モード切替（Translate / Rotate / Scale）に切り替わる。

根拠: [common-tools-slice-plan.md](../../memo/common-tools-slice-plan.md)（Slice 3）· [Resonite Wiki: Tools](https://wiki.resonite.com/Tools)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ContextItemId` の Dev Tool 固定トグル（`DevTool`）を Common Tools 共通の `ToolEquip`（ツール Entity を Grab かつ未装備時に提示）・`ToolUnequip`（ツール装備中に提示）へ整理する | 装備中ツールのアバター手元・視点への 3D 追従アタッチ |
| ツール装備中の Context Radial は、装備中 `CommonToolKind` が提供するツール固有アクションを表示する（Dev Tool の場合は `Open Inspector`・`New Entity`・3D Gizmo モード切替） | Resonite の Dev Tool 全コマンド（Destroy Selected・Create New ウィザード・Origin Sniping 等） |
| Resonite 方式に従い、Dev Tool 装備中の Context Radial に 3D Gizmo モード切替ボタン（`Translate` / `Rotate` / `Scale` の選択または循環切替、現在モードがラベルで視認可能）を表示し、`SpatialLensState.gizmo_mode` を切り替えられる | Tool Shelf（手首プレート）・MultiTool・Custom Tools |
| ツール装備解除（Desktop `1` キーまたは Context `Unequip`）で Context Radial の項目構成が即座にデフォルトへ戻る | XR コントローラ側の `ToolEquipState` 本配線（[s-936](s-936-common-tools-xr-hand-equip-and-marker.md)） |

## 完了条件

- [ ] `context_radial/state.rs` の項目ビルダーが `equipped_tool: Option<CommonToolKind>`・`grabbed_tool: Option<CommonToolKind>`・現在の `GizmoMode` を受け取り、未装備通常／未装備ツール Grab 中（`Equip` 表示）／Dev Tool 装備中（`Unequip` + `Open Inspector` + `New Entity` + Gizmo モード切替表示）の 3 状態を正しく構築する単体テストが緑
- [ ] Desktop の Context Radial から、掴んだ `DevTool` エンティティを `Equip` でき、装備中に `Unequip` で解除できる
- [ ] Dev Tool 装備中の Context Radial から 3D Gizmo モード（`Translate` / `Rotate` / `Scale`）を切り替えられ、選択中モードが `SpatialLensState.gizmo_mode` と Context ラベルの両方に即反映されるテストが緑
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/context_radial/{state.rs,tests.rs}`
- `client/app/src/tools/`（ツール種別ごとの Context 項目記述）
- `client/app/src/surface/desktop/app_frame/context_radial.rs`
- `client/app/src/surface/xr/core/frame/context_step.rs`（引数シグネチャ追従）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/common-tools-slice-plan.md) · [s-933](s-933-common-tools-core-and-dev-tool-migration.md) · [s-936](s-936-common-tools-xr-hand-equip-and-marker.md)
