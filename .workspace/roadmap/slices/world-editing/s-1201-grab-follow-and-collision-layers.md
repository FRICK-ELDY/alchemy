---
id: s-1201
slug: grab-follow-and-collision-layers
status: planned
area: [shared-sim, host]
surface: [desktop, vr]
depends_on: [s-790, s-1112]
---

# s-1201 — 掴み追従・接触判定の分離と衝突レイヤー

> 対応 Issue: [#1201](https://github.com/FRICK-ELDY/alchemy/issues/1201)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

**届ける結果（体感 1 文）:** 掴んだ物体はこれまでどおり手元に追従し、プレイヤーと物体の当たり判定は明示した規則で決まる。

## 背景

- 掴み追従は `xpbd::step` の Grab 拘束が担っているが、compliance 0 なので実質は目標位置への直接代入である。
- `client/host-server/src/sim/triggers.rs` は接触トリガーに XPBD 側の LBVH を使っている。
- XPBD は `user_root` のセンサー球を接触から外すが、`client/shared-sim/src/rigid_solver/avbd/state/sync.rs` はすべてのコライダーを障害物として取り込む。空いている参加枠も対象になる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 掴んだ物体の追従をキネマティックな処理として独立させ、単一掴み権威（`holder_slot`）を維持する | 投げたときの初速の付与 |
| 衝突レイヤーで、静的障害物・動的剛体・プレイヤー・センサーの組み合わせを明示する | プレイヤー移動そのものの物理化 |
| 空いている参加枠の `user_root` は剛体に当たらない | レイヤーをユーザーが編集する UI |
| 接触トリガーは XPBD に依存しない広域判定から取得し、定常時の確保を増やさない | 三角形単位の接触判定 |

## 設計方針

- プレイヤーが物体を押せるかは着手時に決め、既定のレイヤー規則として本スライスに記録する。

## 完了条件

- [ ] 掴み追従が `xpbd::step` を通らずに動き、既存の掴みテストが緑
- [ ] 空いている参加枠の球が剛体を押しのけないテストがある
- [ ] プレイヤーが物体を押せるかの判断と、既定のレイヤー規則を本スライスに記録する
- [ ] 採用したプレイヤーと剛体の衝突規則を確かめるテストがある
- [ ] 接触トリガーが XPBD の LBVH に依存せず、既存のトリガーテストが緑
- [ ] [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/host-server/src/sim/grab.rs`
- `client/host-server/src/sim/triggers.rs`
- `client/host-server/src/sim/epoch/step.rs`
- `client/shared-sim/src/rigid_solver/avbd/`
- `client/shared-sim/src/spatial/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
