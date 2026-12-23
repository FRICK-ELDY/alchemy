---
id: s-1058
slug: flux-common-tool-and-context-radial
status: planned
area: [protocol, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-914, s-936]
---

# s-1058 — Node Tool（`FluxTool`）の Common Tools 追加・装備・Context Radial 統合

> 対応 Issue: [#1058](https://github.com/FRICK-ELDY/alchemy/issues/1058)

**届ける結果（体感 1 文）:** ProtoFlux Tool 相当の `FluxTool` を Desktop（キー `3`）・XR ハンドの双方で装備でき、Context Radial からノードブラウザ起動・Pack/Unpack・Packing Root 設定・ノード削除を操作できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::FluxTool = 40`（`ComponentRole::Marker`、`ComponentCategory::Interaction`、`category_path = &["Interaction", "Tools"]`、帯域 `4000..=4099` 予約、`arena_summary_bit = None`）を登録し、`DevTool = 35` と同型のマーカーファースト識別（リネーム耐性・無効化時 fail-closed）を提供する | ノード専用パネル（`NodeBrowser`）本体の UI 実装とノードスポーン（[s-1059](s-1059-node-browser-panel-and-spatial-spawn.md)） |
| `client/app/src/tools/` に `CommonToolKind::FluxTool`（シアン系コーン Prefab・`selected_node_id` / `packing_root_entity_id` セッション状態・Desktop ホットキー `3`・XR 左右ハンド独立装備・自己ヒット除外）を追加する | レーザーワイヤー切断・Input/Display 自動引き出し・参照ドロップからのノード生成（[s-1060](s-1060-flux-tool-wire-cut-pull-and-ref-spawn.md)） |
| `client/app/src/context_radial/` に `FluxTool` 装備専用アクション（`OpenNodeBrowser` / `PackUnpack` / `SetPackingRoot` / `DeleteNode`）を追加し、`client/app/src/dual_editor/arbitration.rs` で `FluxTool` 装備時の空間ノード操作優先アービトレーションを保証する | ツールシェルフ永続化・複数ツール同時スロット（MultiTool） |

## 完了条件

- [ ] `ComponentKind::FluxTool = 40` が `catalog.rs`・`interaction/flux_tool.rs`・`protocol` 帯域整合テストに登録され、無効／デタッチ時は fail-closed となるテストが緑
- [ ] `ToolEquipState` / `PerHandToolEquipState` が `DevTool` ⇄ `FluxTool` 切替・再装備冪等・解除・ルーム切替時の状態クリア（`packing_root_entity_id` 含む）・非生存エンティティ自動剪定をテストで検証できる
- [ ] Desktop ホットキー（`1`=解除 / `2`=DevTool / `3`=FluxTool）および XR 左右ハンド装備・Context Radial の `FluxTool` 専用アクション一覧と実行ルーティングの単体テストが緑
- [ ] `dual_editor/arbitration.rs` の入力アービトレーションテストで、`FluxTool` 装備中に Unpacked ノード／ポート操作がワールド Grab より優先され、未装備時・空間外では従来どおり動作することが緑
- [ ] `architecture/current/{07_protocol.md,10_client_app.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field/tests.rs`（予約帯域 `4000..=4099` の回帰テストのみ。マーカー専用のため新規 `edit_field_id` 定数は追加しない）
- `client/shared-sim/src/scene_store/components/{catalog.rs,interaction/flux_tool.rs,interaction/mod.rs}`
- `client/app/src/tools/{mod.rs,spec.rs,state.rs,flux_tool/}`
- `client/app/src/context_radial/{mod.rs,state.rs,uix.rs}`
- `client/app/src/dual_editor/arbitration.rs`
- `client/app/src/surface/{desktop/,xr/}`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md) · [s-936](s-936-common-tools-xr-hand-equip-and-marker.md) · [s-1059](s-1059-node-browser-panel-and-spatial-spawn.md)
