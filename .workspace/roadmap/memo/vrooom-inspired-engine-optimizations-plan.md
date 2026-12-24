# Alchemy メモ — `google/vrooom` 解析に基づくエンジン高速化・品質ゲート強化計画

* **種別**: `memo/` 設計＆実装分割・検討記録（各スライスの正本は [`../slices/`](../slices/)）
* **日付**: 2026-12-24
* **参照元**: [`google/vrooom`](https://github.com/google/vrooom)（Apache-2.0、Pure Rust ソフトウェア Vulkan 1.4 ICD）
* **関連文書**: [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md) · [`../../0_doc/architecture/client.md`](../../0_doc/architecture/client.md) · [`../../0_doc/architecture/current/09_client_workspace.md`](../../0_doc/architecture/current/09_client_workspace.md) · [`../../0_doc/architecture/current/10_client_app.md`](../../0_doc/architecture/current/10_client_app.md) · [`../../0_doc/architecture/current/12_shared_sim.md`](../../0_doc/architecture/current/12_shared_sim.md) · [`performance-measurement-plan.md`](performance-measurement-plan.md)

---

## 1. 背景と採否判断

`google/vrooom`（Apache-2.0）の全 9 クレートをコード解析し、Alchemy の技術方針（データ指向設計・SoA・定常ゼロアロケーション・Desktop / OpenXR / Web Guest Wasm 共存・fail-closed 境界）に照らして採否を整理した。

| 技術要素（VROOOM 参照元） | 採否 | 扱い・理由 |
|:---|:---|:---|
| **32B×2（64B アライン）キャッシュライン対 BVH2 ＋ Watertight レイ交差**（`vrooom-jit/src/rt.rs`） | **採択** | ゼロ依存・Wasm 互換。現行 40B `LbvhNode` を 64B アライン兄弟ペア `Bvh2NodePair`（32B×2）へ直接刷新し、辺・頂点すり抜けを根絶する（[`s-1091`](../slices/world-editing/s-1091-bvh2-cacheline-and-watertight-raycast.md)） |
| **世代付きリサイクルプール＆ロックフリー読み取りスラブ**（`vrooom-sched/src/lib.rs`） | **採択** | ゼロ依存の独立内部クレート `client/pool/`（`alchemy-pool`）に `unsafe` 境界を閉じ、`MaterialTableCpu` の可変ヒープバッファ付き Dual-AST スロット管理（`SlotPool`）および `scene/shared_state/` の個別高頻度更新テーブル（`ConcurrentSlab`；一括スナップショット系は既存承認済み `arc-swap` と役割分担）へ段階適用する（[`s-1092`](../slices/world-editing/s-1092-generational-pool-and-lockfree-primitives.md)〜[`s-1094`](../slices/world-editing/s-1094-shared-state-lockfree-read-slab.md)）。`BoundedRing` / `MagazineIndexPool` は将来の並列ワーカー消費者が確定した時点で追加する |
| **Linux CI でのヘッドレス `wgpu`（Vulkan 1.4）描画回帰テスト基盤**（`vrooom-icd` / Lavapipe） | **採択** | GPU なし Linux ランナー上で、`client/app/src/headless_gpu_tests/` から実シェーダ実行・ピクセル読み戻し回帰テストを自動化する（[`s-1095`](../slices/code-hygiene/s-1095-ci-headless-wgpu-vulkan-render-tests.md)） |
| **ポータブル SIMD（`fearless_simd` / 既存 `wide` 比較 ＋ NEON/AVX2 パリティ規約）**（`vrooom-rast` / `vrooom-rop` / `vrooom-tex`） | **採択（評価・承認ゲート付き）** | 音声ミキサーおよび物理ホットパス高速化に有効。既存 `shared-sim` の `wide` クレートとの比較および `audio-core` の外部依存ゼロ契約の扱いを Phase 0 で監査・人間承認したうえで導入する（[`s-1096`](../slices/world-editing/s-1096-portable-simd-audio-and-physics.md)） |
| **Direct-Threaded コマンドストリーム**（`vrooom-cmd/src/lib.rs`） | **検討メモ（保留）** | `match` 分岐予測ミスがプロファイル上の実測ボトルネックになった時点で再評価（下記 §3 に記録） |
| **Cranelift JIT ＋ `JitArenaPool` ＋ `loop_fuel`**（`vrooom-jit`） | **見送り** | Web Guest の Wasm ターゲットで動作せず、ネイティブ専用 JIT と Wasm インタプリタの二重保守・ビルド時間／バイナリサイズ増のコストが過大なため見送り（下記 §4 に記録） |

---

## 2. 依存関係とスライス一覧（1 PR = 1 スライス、計 6 スライス）

```mermaid
flowchart TB
  S1["s-1091 #1091<br/>64B アライン兄弟対 BVH2 (32B×2)<br/>＋ Watertight レイ交差"]
  S2["s-1092 #1092<br/>世代付きリサイクルプール＆<br/>ロックフリー読み取りスラブ基盤 (alchemy-pool)"]
  S3["s-1093 #1093<br/>MaterialTableCpu Dual-AST スロットへの<br/>SlotPool リサイクル適用"]
  S4["s-1094 #1094<br/>client/app shared_state ホットパス<br/>ロックフリー化 (arc-swap × ConcurrentSlab)"]
  S5["s-1095 #1095<br/>Linux CI ヘッドレス wgpu<br/>（Vulkan 1.4）描画回帰テスト基盤"]
  S6["s-1096 #1096<br/>ポータブル SIMD（fearless_simd / wide 比較）<br/>音声ミキサー・物理ホットパス導入"]

  S2 --> S3
  S2 --> S4
```

| 順 | 領域 | スライス | Issue | 目的 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | `world-editing` | [s-1091](../slices/world-editing/s-1091-bvh2-cacheline-and-watertight-raycast.md) | [#1091](https://github.com/FRICK-ELDY/alchemy/issues/1091) | 64B アライン兄弟対 BVH2（32B×2）と Watertight AABB／三角形レイ交差の導入 | — |
| 2 | `world-editing` | [s-1092](../slices/world-editing/s-1092-generational-pool-and-lockfree-primitives.md) | [#1092](https://github.com/FRICK-ELDY/alchemy/issues/1092) | 世代付きリサイクルプールとロックフリー読み取りスラブ基盤（`alchemy-pool`）の導入 | — |
| 3 | `world-editing` | [s-1093](../slices/world-editing/s-1093-material-cpu-slot-pool-recycle.md) | [#1093](https://github.com/FRICK-ELDY/alchemy/issues/1093) | `MaterialTableCpu` の CPU 側マテリアル／Dual-AST スロットへの世代付きリサイクルプール適用 | s-1092 |
| 4 | `world-editing` | [s-1094](../slices/world-editing/s-1094-shared-state-lockfree-read-slab.md) | [#1094](https://github.com/FRICK-ELDY/alchemy/issues/1094) | `client/app` `shared_state` 読み取りホットパスのロックフリー化（`arc-swap` × `ConcurrentSlab`） | s-1092 |
| 5 | `code-hygiene` | [s-1095](../slices/code-hygiene/s-1095-ci-headless-wgpu-vulkan-render-tests.md) | [#1095](https://github.com/FRICK-ELDY/alchemy/issues/1095) | Linux CI におけるヘッドレス `wgpu`（Vulkan 1.4）描画回帰テスト基盤の構築 | — |
| 6 | `world-editing` | [s-1096](../slices/world-editing/s-1096-portable-simd-audio-and-physics.md) | [#1096](https://github.com/FRICK-ELDY/alchemy/issues/1096) | ポータブル SIMD（`fearless_simd`・NEON/AVX2 パリティ規約）の音声ミキサー・物理ホットパス導入 | —（※Phase 0 に既存 `wide` 比較・依存監査・人間承認が必要） |

### 適用境界の原則（ライセンス・安全性・適材適所）

- `google/vrooom` は **Apache-2.0** のため、Alchemy の必須コア層（`MPL-2.0`）および CI 層へクリーンに設計・アルゴリズムを取り込める（既存マニフェストのライセンスは変更せず、新設クレート `client/pool/` も `MPL-2.0` および `[lints] workspace = true` を継承する）。
- `client/client-core/` は `#![forbid(unsafe_code)]`・Wasm 互換・`Zero std::thread` の厳格な契約を持つため、`unsafe` を伴うロックフリー並行プリミティブ（`s-1092`）は `client-core` へ置かず、専用内部クレート **`client/pool/`（`alchemy-pool`）** へ分離して `client/app`（および将来のネイティブ消費者）のみがリンクする構成とする。
- **不変 GPU ハンドルキャッシュ vs CPU 可変バッファ付きスロット（`s-1093`）**: `ToonBindGroupCacheIndex`・`TextureCacheIndex`（`GpuTextureCache`）・`DualAstGpuBinding`（`dual_ast_pipeline.rs`）・`AsyncPsoCacheCore` のような不変 `wgpu` ハンドルキャッシュへ無理に `SlotPool` を挟まない。内部に `String` / `Vec<u8>` を保持し再利用でヒープ再確保を削れる `MaterialTableCpu` の `DualAstShaderEntry` / `DualAstMaterialInstance` スロット管理を対象とする。
- **`arc-swap` vs `ConcurrentSlab` の役割分担（`s-1094`）**: 既存ワークスペース承認済み依存 `arc-swap`（`scene_store` で稼働中）を低頻度・一括差し替えスナップショット（`box_defs`, `pending_world_mesh` 等）に適用し、全体クローンを避けたい個別高頻度更新テーブル（`WorldView` のエンティティ別ポーズ・ホルダー等）に `alchemy-pool::ConcurrentSlab` を適用する。
- 消費者スライスが確定していないプリミティブ（`BoundedRing` / `MagazineIndexPool`）は `s-1092` で先行実装せず、将来の並列ワーカー／並列物理スライス起票時に `alchemy-pool` へ追加する。
- 既存の `SimArena` / `SceneStore`（単一スレッド SparseSet＋SoA）は既に最適化されているため、`SlotPool` / `ConcurrentSlab` へ置き換えない。

---

## 3. 検討メモ（保留）— Direct-Threaded コマンドストリーム

**参照元**: `vrooom-cmd/src/lib.rs`（`TokenChunk` / `TokenHeader` / `CmdFnPtr` / `end_sentinel` / 予算付き limited-tail-call トランポリン）

### 概要

- 記録（コンパイル）時に、各トークンのヘッダ（16B アライン）へ `opcode` に対応するハンドラ関数ポインタ（`CmdFnPtr`）を直接焼き込み、スラブ末尾に必ず `end_sentinel` を配置する。
- 再生（実行）時は `match opcode` の巨大ジャンプテーブルや毎命令の境界チェックを通さず、関数ポインタを直接呼び出し、固定予算（例：`BUDGET = 16`）の tail-call チェーン＋トランポリンループでスタック成長ゼロのまま連続実行する。

### Alchemy での適用候補

1. **`client/shared-sim/src/dual_ast/kernel/formula_eval.rs`**:
   - 現行 `eval_dataflow_lane` は 55 種の `FormulaOp` を 1 ノードずつ `match op` でディスパッチしている。
   - グラフ規模が数千ノード級になった場合、あるいはノード種別がさらに増えた場合、CPU の間接分岐予測ミス（1 回あたり約 15〜20 サイクル損失）が tick 時間の支配的要因になり得る。
   - **利点**: 外部依存ゼロ・Pure Rust・**Wasm ターゲットでも動作**（Cranelift JIT を見送った代替の高速化手段として有力）。
2. **`client/app/src/world_ui/`・`spatial_lens/` のコマンド再生パス**:
   - 大量のパネル／プリミティブ生成・再生ループで `match` 分岐がボトルネック化した場合。

### 導入判断基準（まだスライス化しない理由）

- 現行の Formula 規模（`MAX_LOGIC_NODES_PER_TICK` 範囲）では、SoA メモリアクセスやフィールド検証コストに対して `match` ディスパッチ単体が支配的か未計測。
- 関数ポインタ経由の間接呼び出しは Wasm の `call_indirect`（テーブル経由＋型チェック）でネイティブほど速くならない場合があり、またインライン展開を阻害して逆に遅くなるリスクもある。
- **再評価トリガー**:
  - `formula_eval` または UI パック経路のベンチマーク／CPU プロファイル（`perf` / VTune / flamegraph）で、**`match` ディスパッチおよび分岐予測ミスが tick 時間の 15% 以上を占める**ことが確認できた時点でスライス化する。
  - その際は、安全な関数ポインタ配列（`fn(&mut EvalState, usize)`、生ポインタ `transmute` なし版）と `TokenChunk` 方式を比較ベンチし、Desktop（x86-64）・ARM64・Web Guest（Wasm）の 3 環境で純増益を確認してから採用する。

---

## 4. 見送り記録 — Cranelift JIT ＋ `JitArenaPool` ＋ `loop_fuel`

**参照元**: `vrooom-jit/src/{jit_arena.rs,compiler/wave_cf.rs,runtime.rs}`

### 見送り理由

- **Wasm 非互換**: Alchemy の `client/shared-sim` は `client/web-guest`（WebAssembly）とも共有される設計であり、Cranelift JIT のネイティブ機械語生成（`mmap` + `mprotect` W^X 実行）はブラウザ Wasm 環境で動作しない。
- **保守・ビルド負荷**: ネイティブ版のみ JIT・Wasm 版はインタプリタという二系統実行エンジンを維持すると、決定論・fail-closed 境界・`NaN`/オーバーフロー挙動の差分検証コストと、`cranelift-*` 依存によるコンパイル時間・バイナリサイズ増が大きい。
- **代替方針**: 実行高速化は Wasm でもそのまま恩恵を受けられる **SoA レイアウト最適化・データ構造改善（`s-1091`〜`s-1094`）・（計測結果に応じた）Direct-Threaded 化（§3）** を優先する。

---

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。
