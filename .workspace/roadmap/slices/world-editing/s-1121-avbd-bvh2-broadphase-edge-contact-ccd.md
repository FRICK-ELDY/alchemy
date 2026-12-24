---
id: s-1121
slug: avbd-bvh2-broadphase-edge-contact-ccd
status: planned
area: [shared-sim, host-server]
depends_on: [s-1091]
---

# s-1121 — AVBD 剛体ソルバの BVH2 広域判定統合・エッジ接触・高速体 CCD

> 対応 Issue: [#1121](https://github.com/FRICK-ELDY/alchemy/issues/1121)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [s-1091](s-1091-bvh2-cacheline-and-watertight-raycast.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

**届ける結果（体感 1 文）:** 剛体オブジェクトが密集していても処理時間が O(n²) に破綻せず、箱の角同士が自然にぶつかり、高速に投げた剛体が薄い床や壁をすり抜けなくなる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/rigid_solver/avbd/narrowphase/broadphase.rs` の X 軸 SAP を `s-1091` のキャッシュライン整列 BVH2 広域判定（再利用スクラッチ・定常ゼロアロケーション・決定論的ペア順序）へ統合する | 任意の凹トライアングルメッシュ同士の衝突や、軟体／流体シミュレーション |
| `avbd/narrowphase/box_box.rs` に SAT 分離軸ベースのエッジ-エッジ接触（最短距離・接触法線方向統一・非有限値検疫）を追加し、角同士の衝突で貫通やエネルギー発散を起こさない | `rapier` feature の即時削除（AVBD 本線品質の実証後に別スライスで廃止判断する） |
| 高速移動する剛体に対するスイープ／サブステップ CCD（速度閾値超え時のみ安全上限回数で分割または TOI クランプ）を追加し、`#![forbid(unsafe_code)]`・決定論・新規外部クレート非追加を維持する | 無限速度・極端な質量比（例: 10^6 倍）に対する完全な物理厳密性 |

## 完了条件

1. `avbd/narrowphase/broadphase.rs` で `s-1091` の BVH2 を用いた広域オーバーラップ列挙（前 tick 姿勢と予測姿勢の拡張 AABB を包含、スリープ起床規則は現行 `wake_if_moving` 契約を維持）を実装し、ペア順序の決定論性と定常 tick ゼロアロケーションをテストで固定する。
2. 密集クラスター（例: 同 X 座標帯に 256 剛体が縦積み・密集配置された条件）で、旧 SAP 相当の O(n²) 劣化を起こさず接触列挙・ソルブが完了することをテスト／計測で確認する。
3. `avbd/narrowphase/box_box.rs` にエッジ-エッジ接触を実装し、45 度傾いた 2 箱の角衝突・斜め積み・回転接触で貫通せず全座標・速度が有限値に収まること、および既存の面接触・安定積み重ねテストが全緑であることを確認する。
4. 高速体 CCD を実装し、薄い床・壁（例: 厚さ `0.05 m`）へ高速（例: `30 m/s`）で射出した剛体がすり抜けずに跳ね返りまたは停止すること、通常速度帯の定常コストを悪化させないことをユニットテストで検証する。
5. `cargo test -p alchemy-shared-sim`・`cargo test -p host-server`・`cargo clippy --all-targets -- -D warnings` が緑であり、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) を同期する。

## 主変更境界

- `client/shared-sim/src/rigid_solver/avbd/narrowphase/{broadphase.rs,box_box.rs,contacts.rs,shapes.rs}`
- `client/shared-sim/src/rigid_solver/avbd/{solver.rs,solve.rs,tests.rs}`
- `client/shared-sim/src/spatial/`（`s-1091` BVH2 の共用インターフェース）
- `.workspace/0_doc/architecture/current/12_shared_sim.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
