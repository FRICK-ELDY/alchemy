---
id: s-1202
slug: retire-host-xpbd-and-legacy-nodes
status: planned
area: [protocol, shared-sim, host, client, world, relay]
surface: [desktop, vr]
depends_on: [s-1200, s-1201]
retires: [shared-sim/xpbd, shared-sim/legacy_compat, host-server/legacy-mesh-box-spawn, host-server/inventory-spawn-listener, host-server/inventory-despawn-listener]
---

# s-1202 — host 側 XPBD と旧形式ノードを廃止する

> 対応 Issue: [#1202](https://github.com/FRICK-ELDY/alchemy/issues/1202)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) · [client.md](../../../0_doc/architecture/client.md)

**届ける結果（体感 1 文）:** ワールド上の物体はすべて同じ AVBD の物理で動き、生成方法によって挙動が変わらない。

## 背景

- `client/host-server/src/sim/epoch/step.rs` は毎 tick、`RigidBody` 行を一時的に静的化してから XPBD を 4 サブステップ回し、その後に AVBD を実行している。
- 旧形式の箱とメッシュは XPBD で動き、回転せず外接球で接触する。
- 旧形式の互換処理が `legacy_compat.rs`、生成・複製・Trash・resume、クライアントの `scene_defs.rs` と `mirror.rs` に残っている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| host の物体物理は AVBD だけが担い、剛体の一時停止処理をなくす | 保存済み旧形式物体の移行や互換動作 |
| 旧形式フィールドは物理・掴み・描画の根拠にしない。新たに送られた旧形式の編集入力は fail-closed で拒否する | 凍結済みワイヤ定数の番号の再利用 |
| 保存済みシーンに旧形式物体が残っていてもルームは開ける。該当する旧形式フィールドは無視する | 無視した旧形式物体の表示 |
| `SCENE_FLAG_LOCKED` による編集保護を維持する | プレイヤー移動の変更 |
| handover / resume 後に AVBD の剛体の位置・姿勢・並進速度を復元する | 回転速度（`drot`）の復元（現行どおり） |
| アバターの揺れ物用 XPBD（`avatar_rig/xpbd_step.rs`）は残す | 比較用 `rapier` feature の扱いの変更 |

## 設計方針

- `XpbdWorld` が保持しているシーン状態は、ソルバーに依存しない名前の構造へ移す。
- 旧 `…/inventory/spawn` と `…/inventory/despawn` のリスナーを撤去し、リレー ACL からもこれらのキーを外す。overlay の登録・削除と再同期の処理は `…/edit` 経路で使い続ける。
- ワイヤ契約を変える場合は `PROTOCOL_PIN` を更新する。

## 引退条件と目標レビュー期日

- **引退対象**: `shared-sim/xpbd`、`shared-sim/legacy_compat`、`host-server/legacy-mesh-box-spawn`、`host-server/inventory-spawn-listener`、`host-server/inventory-despawn-listener`
- **引退条件**: s-1200 と s-1201 が完了し、すべての生成経路・掴み・接触トリガーが XPBD と旧形式フィールドなしで動くこと。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] host の tick から `xpbd::step` と `paused_rigid_scratch` がなくなる
- [ ] `legacy_compat` と旧形式の生成・投影・描画経路が削除される
- [ ] 旧形式の編集入力を拒否するテストと、旧形式物体を含む保存済みシーンを開けるテストがある
- [ ] `…/inventory/spawn` と `…/inventory/despawn` のリスナーと、リレー ACL の該当キーがなくなる
- [ ] `SCENE_FLAG_LOCKED` の保護テストとアバター揺れ物のテストが緑
- [ ] handover / resume 後も AVBD の剛体の位置・姿勢・並進速度が復元される
- [ ] [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[client.md](../../../0_doc/architecture/client.md)・[world-server.md](../../../0_doc/architecture/world-server.md)・[protocol.md](../../../0_doc/architecture/protocol.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)・`protocol/peer-delivery.md` をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `protocol/src/edit_field_ids/ids.rs`
- `protocol/src/room_keys/topics.rs`
- `protocol/src/wire_aead/`
- `relay-server/config.wan.json5`
- `relay-server/config.wan.e2e.json5`
- `client/host-server/src/boot_session.rs`
- `client/host-server/src/inventory_spawn/`
- `client/host-server/src/inventory_despawn/`
- `client/shared-sim/src/xpbd/`
- `client/shared-sim/src/scene_store/legacy_compat.rs`
- `client/host-server/src/sim/`
- `client/app/src/scene/shared_state/scene_defs.rs`
- `client/app/src/bus/edit/mirror.rs`
- `world-server/lib/world/rooms/scene/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
