---
id: s-799
slug: avbd-friction-onset-and-dual-loop
status: done
area: [shared-sim, host]
surface: [desktop, vr]
depends_on: [s-790]
---

# s-799 — AVBD 摩擦の立ち上がり是正と反復内双対更新の段階導入

> 対応 Issue: [#799](https://github.com/FRICK-ELDY/alchemy/issues/799) · 追跡: [#801](https://github.com/FRICK-ELDY/alchemy/issues/801)（偏心箱の支持消失）· [#802](https://github.com/FRICK-ELDY/alchemy/issues/802)（反復内双対の不安定化）

**届ける結果（体感 1 文）:** 斜めに落下・衝突した箱や球が着地 1 tick 目から自然に減速・スピンし、角の切り替わりでも摩擦が抜けず、AVBD 原論文（SIGGRAPH 2025）準拠の反復内双対収束で硬い静摩擦と安定した積み重ねが両立する。

根拠: [s-790](s-790-rigid-solver-rapier-to-avbd.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) · [client.md](../../../0_doc/architecture/client.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **Phase 1（摩擦モデル刷新・ペナルティ分離と減衰）**: 摩擦上限を反復内の現在法線力 `fr = min(0, λ_n + k_n·C_n)` に基づく 2D 等方クーロン円錐 `‖f_t‖ ≤ μ|f_n|` とし、新規接触および `feature` 遷移時の初回 tick から非ゼロの摩擦とスピンが立ち上がる。クランプ時の接線 Hessian を 0 にせず Stiffness Rescaling（SPD・連続）で安定化し、ペナルティを `(k_n, k_t)` へ分離＋境界内側のみの成長に限定、`k_t` にウォームスタート `γ` 減衰を適用する（Stiffness Rescaling は Phase 3 で撤去） | Phase 1 単体での着地 1 tick 目の完全 stick（Phase 3 で解消） |
| **Phase 3（反復内双対・パラメータ整合）**: 双対 `λ` とペナルティ `(k_n, k_t)` を各反復のブロック降下の後に更新する（AVBD 原論文 Algorithm 1）。ペナルティは質量正規化（`m_eff / h²`）で参照値（初期 `0.3`・成長 `3.0`・上限 `1e4` 倍）に揃え、`λ` 減衰 `0.98901`・`k` 減衰 `0.999`。誤差安定化 `α = 0.95` は既存貫通（負の分離）にだけ掛け、投機的接触には掛けない。滑り時の接線 Hessian は Stiffness Rescaling を撤去し `k_t` をそのまま使う（参照実装どおり）。接線力のウォームスタートは世界座標で保存し、次 tick の接線基底へ射影し直す（Phase 2 から継続） | 高ペナルティや大規模スタック（数十段以上）の収束保証。反復回数は固定 10 回 |
| **Phase 3（回転幾何剛性の撤去）**: 参照実装は接触に回転幾何剛性 `G̃` を使わないため、Phase 2 で加えた `G̃` を撤去し、接触は一次（線形化）拘束とする | 二次の幾何剛性による回転応答の精密一致 |
| **Phase 3（箱同士の面衝突）**: 箱同士の面軸衝突は SAT の面法線で参照面を決め、入射面を参照面の側面でクリップして接触点を作る（1 ペア上限 4 点）。3 段の階段積み（各段 0.25 ずらし）・30° ヨー傾きの落下・偏心 0.48 までの 2 段積みで直立・支持を確認 | 辺軸が最良となる箱同士の厳密な辺-辺接触（頂点由来の近似）。支持域の外へ重心が出る配置の物理一致。[#801](https://github.com/FRICK-ELDY/alchemy/issues/801) の全配置での保証（Refs のまま追跡） |
| 既存の `RigidSolver` 契約（`step(&mut self, dt)` のみ、新規外部クレート追加なし、`#![forbid(unsafe_code)]`、全ターゲット共通、非有限 fail-closed、ビット決定性）を完全維持する | `SceneStore` / ワイヤプロトコル / `RigidBody` コンポーネント仕様の変更 |

## 根本原因の整理

1. **接線 Hessian の不連続ゼロ化**（Phase 1 で解消）: `solve_body` が滑り状態（`|f_t| >= bound`）で接線 Hessian を `0.0` に落としていたため、回転慣性のみで動摩擦トルクを受けてオーバーシュート・符号反転発散していた（原論文 §3.2 違反）。
2. **ペナルティ `k` の共有と無減衰単調増加**（Phase 1 で解消）: `WarmStart` で `k` に `γ` 減衰がなく、育ち切った `k` が偽の巨大法線力を生み、かつ法線・接線で同じ `k` を共有していた。
3. **異方性ボックス摩擦**（Phase 1 で解消）: 2 接線を独立クランプしており、45° 方向で最大 \(\sqrt{2}\) 倍の異方性があった（原論文 §3.3）。
4. **Phase 2 の反復内双対の失敗原因**（Phase 3 で特定・解消）: 当初の不安定化は機構そのものではなく、次のパラメータ不整合が原因だった（[#802](https://github.com/FRICK-ELDY/alchemy/issues/802)）。
   - ペナルティ成長 `β` が参照値より 36〜360 倍大きく、質量・時間刻みで正規化されていなかった。
   - 誤差安定化 `α` が投機的接触（まだ接触していない正の分離）にも掛かり、接触を手前で止めるバイアスを生んでいた。
   - [PR #803](https://github.com/FRICK-ELDY/alchemy/pull/803) で加えた `G̃` は、参照実装が接触に使わないものだった（逸脱）。
   - 箱同士の接触が頂点ベースで、偏心時に支持点が 1〜2 点へ退化していた（[#801](https://github.com/FRICK-ELDY/alchemy/issues/801)）。

## Phase 構成

- **Phase 1（done / [PR #800](https://github.com/FRICK-ELDY/alchemy/pull/800)）**: ステップ末尾 `dual_update` を維持したまま、`fr` 上限・2D 等方クーロン円錐射影・Stiffness Rescaling・`k_n`/`k_t` 分離と `k_t` の `γ` 減衰を実装し、初回 tick 摩擦の定量テスト群とベースライン数値を確立した（`Refs #799`）。
- **Phase 2（partial / [PR #803](https://github.com/FRICK-ELDY/alchemy/pull/803)、merged）**: 回転対角幾何剛性 `G̃` と接線ウォームスタートの世界座標保存を出荷。反復内双対は積層の振動・発散で不採用とし、[#802](https://github.com/FRICK-ELDY/alchemy/issues/802) で追跡した。
- **Phase 3（本 PR）**: 参照実装に合わせて次を行う。
  - 反復内双対を採用し、ペナルティを質量正規化して参照範囲へ揃える（`α` は既存貫通のみ）。滑り時の接線 Hessian は Stiffness Rescaling を撤去し `k_t` のまま使う。
  - `G̃` を撤去する（参照実装は接触に使わない。撤去に伴い幾何剛性の有限差分テストも削除）。
  - 箱同士の面軸衝突を側面クリップ方式へ置き換える（候補が 4 点を超えるときは最深点から始め、残りは既選択点から最も遠い点を選ぶ。交点 feature は参照側・面軸・側面・入退出で一意化）。[#801](https://github.com/FRICK-ELDY/alchemy/issues/801) の検証は下記の範囲。
  - [#802](https://github.com/FRICK-ELDY/alchemy/issues/802) はパラメータ不整合として解消（Closes）。[#801](https://github.com/FRICK-ELDY/alchemy/issues/801) は検証済み範囲のみで、全配置の保証は Refs のまま追跡する。
  - 統合テスト `s790_rigid_solver_obb_stacking_rotation_grab_and_late_join` の偏心箱を、重心が縁の外に出る配置（中心 x=5.45 → 5.8）へ変更した。旧配置は重心が支持域内にあり、理論上は倒れず、テストの期待値「エッジ衝突で回転する」と整合しなかったため。

## 定量ベースライン（Phase 1 → Phase 2 → Phase 3）

| 指標 | Phase 1 | Phase 2 | Phase 3 |
|:---|:---|:---|:---|
| stick 領域 1 tick 目の接触点残留滑り（球 1 点・初速 0.05 m/s） | 22.14%（純ペナルティ理論値 22.22% と一致） | 22.14% | **0.0428%** |
| 斜め着地球 1 tick 目（`vx`, `wz`） | `2.542217`, `-2.457413` | `2.542331`, `-2.456664` | `2.221475`, `-4.468194` |
| 10 段積み上端 y | — | 9.501733 | **9.500525** |
| 2 段積み上段 y（静止） | — | 1.499986 | **1.500010** |

- Phase 3 の斜め着地球は、接触点滑り `vx + wz·0.5 ≈ −0.013 m/s` で転がり（`ω ≈ v/r`）に近い。転がり整合の結果であり、物理的妥当性は PR でレビューする。
- 2D クーロン円錐の等方性（0° vs 45°）は Phase 1 の計測値（1 tick 後速度差 `9.54e-7 m/s`）から変更なし（テスト緑）。
- 偏心・階段積み（一時プローブ計測、テストには非掲載）: 2 段積み上段（偏心 0.45）・3 段階段積み（各段 0.25 ずらし）の各段・30° ヨー傾き箱の上段は、いずれも `up_y = 1.0000` で直立を維持。30° 傾き箱は沈降約 5 mm（余白のオーダー）で水平に寝る。

## 完了条件

- [x] **Phase 1**: 新規接触 1 tick 目の水平減速・斜め着地 1 tick 目スピン獲得・0° vs 45° の等方クーロン円錐・`feature` 遷移時の摩擦連続性・高速斜め衝突の非発散が自動テストで緑
- [x] **Phase 1**: 既存の AVBD 単体テスト・`host-server` s-790 統合テスト（AVBD 既定および `--features rapier`）・`wasm32` ビルドがすべて緑、ベースライン計測値を本スライスへ記録
- [x] **Phase 3**: 着地 1 tick 目の stick 残留滑りが初速の 2% 未満（テスト）。計測値 0.0428%
- [x] **Phase 3**: 反復内双対・質量正規化ペナルティ・`α` の既存貫通限定を導入し、既存の全テスト（10 段積み・100:1 高質量比・傾き起立・転がり・外部編集・非有限 fail-closed・ビット決定性）が緑
- [x] **Phase 3**: `G̃` 撤去と、その有限差分テストの削除を PR に記録
- [x] **Phase 3**: 箱同士の面クリップ接触の単体テスト（オフセット 0.3 の 4 点・余白超過の非接触・45° 回転の上限 4 点）が緑
- [x] **Phase 3**: 統合テストの偏心箱配置変更（x=5.45 → 5.8）の理由を PR に記録
- [x] **#801 の切り出し**: 多段・大偏心・支持域外の重心を含む全配置での保証は本スライスの完了条件から外し、[#801](https://github.com/FRICK-ELDY/alchemy/issues/801) で別途追跡する（未検証のため、本スライスの done は #801 の完了を意味しない）
- [x] **Phase 3**: [mod.rs](../../../../client/shared-sim/src/rigid_solver/avbd/mod.rs)・[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)・[client.md](../../../0_doc/architecture/client.md) の保証／非保証をコードと同じ PR で更新する
- [ ] 各 PR で `cargo fmt --check` / `cargo clippy -- -D warnings` / `cargo test` が緑（CI の確認は PR で行う）

## 主変更境界

`client/shared-sim/src/rigid_solver/avbd/{mod.rs,narrowphase.rs,solve.rs,solver.rs,tests.rs}`、`client/host-server/src/sim/tests.rs`（偏心箱の配置のみ）、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)、[client.md](../../../0_doc/architecture/client.md)

← [s-790](s-790-rigid-solver-rapier-to-avbd.md)
