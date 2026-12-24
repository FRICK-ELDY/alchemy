---
id: s-1092
slug: generational-pool-and-lockfree-primitives
status: planned
area: [client, docs]
surface: [desktop, vr]
---

# s-1092 — 世代付きリサイクルプールとロックフリー読み取りスラブ基盤（`alchemy-pool`）の導入

> 対応 Issue: [#1092](https://github.com/FRICK-ELDY/alchemy/issues/1092)

**届ける結果（体感 1 文）:** `client-core` の `#![forbid(unsafe_code)]`・Wasm 契約を汚さずに、CPU 側マテリアル／描画スロット管理や `client/app` 共有状態の高速化で共通利用できる定常ゼロアロケーション・世代検証付き・ロックフリー読み取り対応の内部クレート基盤が整う。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/` Cargo workspace 直下にゼロ外部依存の専用内部クレート **`client/pool/`（`alchemy-pool`、`license.workspace = true` = `MPL-2.0`、`[lints] workspace = true`）** を新設し、後続スライスで実際に消費される 3 種のプリミティブを提供する: ① `CachePadded<T>`（128B アラインで x86-64 L2 プリフェッチャ対および ARM64/Apple Silicon 128B キャッシュライン偽共有を回避）、② `SlotPool<T>`（24-bit 非ゼロ世代・FIFO フリーキューで ABA 遅延・`alloc_reused` / `remove_recycle` による in-place 再利用・`get_two_mut`・`try_insert` fail-closed OOM 返却、`s-1093` が消費）、③ `ConcurrentSlab<T>`＋安全なエポック解放ファサード（不変チャンクによるロックフリー O(1) 読み取り＋24-bit 世代検証、`s-1094` が消費） | 消費者未定のプリミティブ（`BoundedRing`・`MagazineIndexPool`）の先行実装（将来の並列物理・ワーカープール消費者スライス起票時に追加し、`allow(dead_code)` と不要な `unsafe` 監査面積を抑止する） |
| `client/client-core/`（`#![forbid(unsafe_code)]`・Wasm 互換・`Zero std::thread`）および `client/web-guest/` からは独立させ、`unsafe` を `client/pool/` 内部のみへ完全に閉じ込める。`[lints] workspace = true` により `clippy::undocumented_unsafe_blocks = "deny"` を機械強制し、公開 API は安全なファサード型のみとする | `client/app`・`shared-sim` 本番経路への直接適用（適用は [s-1093](s-1093-material-cpu-slot-pool-recycle.md)・[s-1094](s-1094-shared-state-lockfree-read-slab.md) で段階実施） |
| 多スレッド並列ストレステスト（データ欠損ゼロ・stale 世代拒否・エポック回収後の UAF 防止・Debug/Release 両通過）と、`client/pool/` 内の保証単位 2 層ファイル分割（各 500 行以下）を保証する | 汎用 GC、無制限自動拡張、クロスプロセス共有メモリ、既存 `SimArena` / `SceneStore` の SparseSet 置換 |

## 完了条件

- [ ] `client/pool/`（`alchemy-pool`、`license.workspace = true` = `MPL-2.0`、`[lints] workspace = true`、外部依存ゼロ）が `client/Cargo.toml` ワークスペースへ追加され、`client/client-core/` および `client/web-guest/` に一切依存・混入しない
- [ ] `CachePadded<T>`（128B アラインを `const assert` で固定）・`SlotPool<T>`・`ConcurrentSlab<T>`＋安全なエポック解放ファサードが保証単位ファイル（各 500 行以下）で実装されている
- [ ] `SlotPool` の FIFO 再利用・24-bit 世代ラップアラウンド（`0` スキップ）・`alloc_reused`/`remove_recycle` の容量保持・`get_two_mut` の同一スロット拒否を単体テストで検証する
- [ ] `ConcurrentSlab` の安全ファサードに対し、複数リーダースレッド＋1 ライタースレッド＋エポック回収の並列ストレステストで stale 世代アクセスが必ず `None`（fail-closed）になることを Debug / Release 双方で検証する
- [ ] `[lints] workspace = true` 配下の `clippy::undocumented_unsafe_blocks = "deny"` を満たし、公開 API に生 `unsafe` を漏らさない
- [ ] `architecture/current/09_client_workspace.md`（クレート一覧・依存グラフ）をコードと同じ PR で更新する
- [ ] `check-pr-hygiene.sh`・`cargo fmt`・`clippy -D warnings`・全関連テストが通る

## 主変更境界

- `client/Cargo.toml`（workspace メンバー・path 定義追加）
- `client/pool/`（`Cargo.toml`, `src/{lib.rs,cache_padded.rs,slot_pool.rs,concurrent_slab.rs,epoch.rs,tests.rs}`）
- [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md) · 次: [s-1093](s-1093-material-cpu-slot-pool-recycle.md) · [s-1094](s-1094-shared-state-lockfree-read-slab.md)
