---
id: s-773
slug: legacy-node-field-compat-isolation
status: planned
area: [shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-772]
---

# s-773 — 旧 Node フィールド互換境界の隔離と architecture 保証表最終整合

> 対応 Issue: [#773](https://github.com/FRICK-ELDY/alchemy/issues/773)

**届ける結果（体感 1 文）:** 旧形状・旧 Grab 互換プロパティ（`HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE`）への参照が互換アダプタ境界だけに閉じ込められ、現行 ACL（`SCENE_FLAG_LOCKED`）を保ったまま本線コードと `architecture/` 正本が 100% コンポーネント正本として一致する。

根拠: [resonite-component-foundation-plan.md](../../memo/resonite-component-foundation-plan.md)（W17）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `edit_field_id::{HALF_EXTENT, PRIMITIVE_KIND}` および `edit_field_id::FLAGS` 内の旧 Grab 互換ビット（`SCENE_FLAG_GRABBABLE`）の直接参照を `legacy_compat`（旧 Manifest シード取り込み・旧生成経路・ワイヤ出力互換境界）へ集約し、描画・物理投影・Inspector 本線から排除。`client/shared-sim/src/demo.rs` の旧デモシードも互換シード境界へ明確に位置づける | 保存済み旧ワールド DB に対するオフライン一括マイグレーションツール |
| `host-server/src/sim/projection.rs` で行っている `self.scene_flags` への `SCENE_FLAG_GRABBABLE` ミラー書き込みは、Manifest / `SceneEntry.flags` ワイヤ出力互換のみを `legacy_compat` 出力アダプタ境界へ閉じ、物理・Grab 判定の入力正本としては使わない | `SCENE_FLAG_LOCKED` の別フィールド／別コンポーネントへの移行 |
| `edit_field_id::FLAGS` 上の現行編集保護ロック（`SCENE_FLAG_LOCKED`）は ACL 正本として隔離対象外に切り分け維持し、権限チェックを一切弱めない | ワイヤプロトコルから旧 `edit_field_id` 定数自体を即時削除すること（互換凍結を維持） |
| 既存 Manifest シード（コンポーネント無しノード）の取り込み後方互換は境界アダプタで維持し、[client.md](../../../0_doc/architecture/client.md)（保証表正本）および [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) を最終整合する | Resonite 全コンポーネントの再現や外部プラグイン対応 |

## 完了条件

- [ ] `client/shared-sim`・`client/host-server`・`client/app` の本線モジュール（`projection` / `scene` / `spatial_lens` / `sim` / `surface/desktop/app_frame.rs` の旧経路および `demo.rs` のシード生成を含む）から `HALF_EXTENT` / `PRIMITIVE_KIND` / `SCENE_FLAG_GRABBABLE` の散在参照が消え、互換境界モジュールへ集約されている
- [ ] `host-server` の `SCENE_FLAG_GRABBABLE` ミラーがワイヤ出力互換アダプタに閉じられ、物理・Grab 判定が `Grabbable` / `Collider` コンポーネント正本のみで完結するテストがある
- [ ] `SCENE_FLAG_LOCKED` による編集保護 ACL（`host-server/src/edit/acl.rs`・`live_edit/snapshot.rs`・`scene_store/store.rs` 等）が回帰テストを含めて完全に維持されている
- [ ] 旧 Manifest シードおよびコンポーネント正本（Box / Sphere 階層）の双方が既存テスト・Late Join テストで緑
- [ ] [client.md](../../../0_doc/architecture/client.md) および [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) がコードと同じ PR で最終整合されている
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/scene_store/`（互換境界モジュール＋`projection.rs`）、`client/shared-sim/src/demo.rs`、`client/host-server/src/`（`sim/` / `edit/` / `live_edit/`）、`client/app/src/`（`scene/` / `bus/edit.rs` / `inventory.rs` / `surface/desktop/app_frame.rs`）、[client.md](../../../0_doc/architecture/client.md)、[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)、[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)、[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [第3波計画](../../memo/resonite-component-foundation-plan.md) · [s-772](s-772-sphere-mesh-and-collider-benchmark.md)
