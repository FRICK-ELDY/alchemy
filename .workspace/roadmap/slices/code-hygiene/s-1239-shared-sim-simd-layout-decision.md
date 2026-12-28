---
id: s-1239
slug: shared-sim-simd-layout-decision
status: planned
area: [shared-sim]
depends_on: [s-1096, s-1202]
---

# s-1239 — shared-sim の SIMD の扱いを決める

> 対応 Issue: [#1239](https://github.com/FRICK-ELDY/alchemy/issues/1239)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

**届ける結果（体感 1 文）:** シミュレーションの計算が、実際に速くなる配置と実装で動く。

## 背景

- `client/shared-sim/src/simd/` の利用は AABB の結合だけである。
- モジュール自身が、`Vec3` の AoS 配置では AVBD / XPBD の SIMD 化が遅かったと記載している。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 計測に基づいて、成分別の配列への変更か依存の削除かを決める | アーキテクチャ間のビット一致 |
| 変更後も結果が許容誤差内で一致する | — |

## 完了条件

- [ ] 計測結果と採否を本スライスに記録する
- [ ] 採用した方針を実装する
- [ ] [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/shared-sim/src/simd/`
- `client/shared-sim/src/spatial/aabb.rs`
- `client/shared-sim/src/rigid_solver/avbd/`
- `client/shared-sim/Cargo.toml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
