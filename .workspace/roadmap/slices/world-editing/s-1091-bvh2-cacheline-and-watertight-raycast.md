---
id: s-1091
slug: bvh2-cacheline-and-watertight-raycast
status: done
area: [shared-sim, client, docs]
surface: [desktop, vr, web]
---

# s-1091 — 64B アライン兄弟対 BVH2（32B×2）と Watertight AABB／三角形レイ交差の導入

> 対応 Issue: [#1091](https://github.com/FRICK-ELDY/alchemy/issues/1091)

**届ける結果（体感 1 文）:** 3D レーザーピッキング・コライダー／メッシュのレイキャストにおいて、三角形の辺や頂点ちょうどをかすめる境界でのすり抜けが起きなくなり、大規模シーンでもキャッシュ効率の高い高速な空間検索ができる。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/spatial/` の既存 `FlatLbvh` 内部ノード（現行 40B `LbvhNode`）を、**新旧並走を残さず** 32B `Bvh2Node` 2 個を 64B 境界へ固定した兄弟ペア型 **`#[repr(C, align(64))] struct Bvh2NodePair { left: Bvh2Node, right: Bvh2Node }`**（`size_of::<Bvh2Node>() == 32`・`size_of::<Bvh2NodePair>() == 64`・`align_of::<Bvh2NodePair>() == 64` を `const assert` で固定し、単体 `align(32)` 配列の 64B 跨ぎを構造的に防止）へ直接刷新する。構築・リフィット・クエリの公開 API（`build_from_sheet` / `rebuild_from_sheet` / `refit_from_sheet` / `collect_overlap_pairs_into` / `overlap_pairs` / `raycast` 等）と定常フレーム再確保ゼロ（スクラッチ再利用）は維持し、旧 40B `pub struct LbvhNode`・`FlatLbvh::nodes` 公開フィールドは新構造へ刷新（外部クレート参照なし）する | GPU コンピュートシェーダ上のレイトレーシングや `VK_KHR_ray_query` の実装 |
| Ize 2013 の `tmax` ULP ガードと `±0.0` 軸平行レイの厳密包含を備えた **Watertight AABB レイ交差**、および Woop–Benthin–Wald 方式の **Watertight 三角形レイ交差**（非有限値・ゼロ方向レイ・負 `t_max` は fail-closed で非交差）をゼロ外部依存・`#![forbid(unsafe_code)]`・Wasm 互換で提供する | AVBD 剛体ソルバー内蔵 SAP の全面置換（広域判定の BVH2 統合は別スライスで扱う） |
| 共有辺・共有頂点をかすめるレイ（edge/vertex grazing）、軸平行レイ、極端な距離・非有限入力に対する Watertight 回帰テスト、および刷新前後の比較ベンチマークで精度と速度を検証する | 動的凹メッシュのリアルタイム変形リフィット、CCD（連続衝突検出）、およびクロスアーキテクチャの bit-identical 浮動小数点一致保証 |

## 完了条件

- [x] `client/shared-sim/src/spatial/` の `FlatLbvh` 内部表現が 64B アライン兄弟ペア `Bvh2NodePair`（`Bvh2Node` 32B × 2、サイズ・アラインをコンパイル時 `const assert` で固定、旧 40B `LbvhNode` は残さない）と固定スタック反復トラバーサル（再帰なし）へ刷新されている
- [x] Ize 2013 Watertight AABB 交差と Woop–Benthin–Wald Watertight 三角形交差が実装され、共有辺・共有頂点・`±0.0` 軸平行・非有限値（`NaN`/`Inf`）・ゼロ長方向ベクトルに対する単体テスト（すり抜けゼロ・fail-closed）が緑
- [x] 既存の `spatial/` 構築・リフィット・クエリ全テスト（`aabb` / `lbvh` / `query` / `cone_tests`）および Wasm ターゲット（`web-guest` ビルド経路）が破壊なく通る
- [x] リリースビルドでのレイキャスト比較ベンチテスト（1,024 / 4,096 要素）を追加し、改善または非劣化の数値を記録する
- [x] `architecture/current/12_shared_sim.md` および保証表 `architecture/client.md`（LBVH 記載箇所）を確認し、構成・保証が変わる箇所をコードと同じ PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 計測結果（release ビルド、ローカル実測）

- `lbvh_build_timing_1024_4096`（前後比較）:
  - `n=1024`: rebuild `0.153 ms → 0.109 ms`（約 29% 改善）、refit `0.014 ms → 0.009 ms`（約 36% 改善）
  - `n=4096`: rebuild `0.411 ms → 0.338 ms`（約 18% 改善）、refit `0.036 ms → 0.036 ms`（非劣化）
- `bvh2_raycast_bench_1024_4096`（2,048 レイ、3D グリッド球群）:
  - `n=1024`: BVH2 `781.7 µs`（`382 ns/ray`, hits=574/2048）vs brute-force `12,895.0 µs`（**16.5×**）
  - `n=4096`: BVH2 `1,394.9 µs`（`681 ns/ray`, hits=1002/2048）vs brute-force `63,113.1 µs`（**45.2×**）

## 主変更境界

- `client/shared-sim/src/spatial/`（`lbvh.rs` 64B 兄弟ペア刷新・`watertight.rs` 新設・`mod.rs` / `aabb.rs` / `query.rs` 更新）
- `client/shared-sim/src/spatial/tests.rs`（Watertight 境界回帰テスト・ベンチテスト）
- [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md) · [`client.md`](../../../0_doc/architecture/client.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md)
