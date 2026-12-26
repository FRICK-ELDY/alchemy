---
id: s-1094
slug: shared-state-lockfree-read-slab
status: done
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-1092]
---

# s-1094 — `client/app` `shared_state` 読み取りホットパスのロックフリー化（`arc-swap` × `ConcurrentSlab`）

> 対応 Issue: [#1094](https://github.com/FRICK-ELDY/alchemy/issues/1094)

**届ける結果（体感 1 文）:** 描画スレッド（90〜120Hz）が Zenoh 受信や非同期メッシュ読み込みスレッドの `Mutex` 解放を待たずにシーン共有状態を読めるようになり、複数人編集・大量オブジェクト環境でのフレーム落ちが抑えられる。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/scene/shared_state/`（現行 `Mutex` と `HashMap` が集中する共有境界、すでに `scene_store` は `ArcSwap` 済み）の読み取りホットパスを性質別に仕分け、**新旧並走を残さず全面置換**する: ① **低頻度・一括差し替えスナップショット**（`box_defs: Mutex<Arc<BoxDefs>>`・`pending_world_mesh` スナップショット等）は既存ワークスペース承認済み依存 **`arc-swap`** へ統一移行、② **高頻度にエンティティ単位で部分更新され、毎 tick の全体クローンを避けたいテーブル**（`world: Mutex<WorldView>` のエンティティ別ポーズ／ホルダーおよび `volatile_visual_overrides` の個別エントリ）は `s-1092` の **`alchemy-pool::ConcurrentSlab`**＋安全なエポック解放ファサード（`EntityId` → `(slot, gen)` 索引＋ロックフリー O(1) 読み取り）へ移行する | `shared_state` 内の低頻度制御系状態（認証・入室／退出遷移・ライフサイクル切替・`pending_*_ops` 待機マップなど）の無差別なロックフリー化 |
| 描画・レーザーヒット・ポーズ参照の読み取りホットパスから `Mutex` ロック待ちを排除し、破棄済み／旧世代スロット参照を 24-bit 世代検証で fail-closed 拒否する（`client/app` 側へ生 `unsafe` を持ち込まない） | Zenoh 受信プロトコル・AEAD 検証・`owned_prediction` の意味論や信頼境界の変更 |
| ロック順序階層（VROOOM 設計原則同様の厳格な lock ordering）と、`Leave` / `remount_generation` 切替時のエポック回収不変条件をモジュールコメントで明文化し、デッドロックおよび解放中の UAF を構造上防ぐ | `host-server` 側物理ループのマルチスレッド化（別スライス領域） |
| 描画スレッド×Zenoh 受信スレッド×非同期ロードスレッドを模擬した多スレッド並列テストと、移行前後の読み取りレイテンシ計測で効果を検証する | OS スケジューラ由来のジッタの完全排除 |

## 完了条件

- [x] `client/app/Cargo.toml` にワークスペース依存 `arc-swap` および `alchemy-pool`（未接続時）を接続し、`SharedState` の低頻度一括差し替えスナップショット（`box_defs` 等）を `arc-swap` へ移行、高頻度部分更新テーブル（`WorldView` ポーズ／ホルダー・`volatile_visual_overrides` 等）を `alchemy-pool::ConcurrentSlab` 安全ファサードへ置換する（`client/app` 側に生 `unsafe` を持ち込まない）
- [x] `EntityId` から `(slot, gen)` への解決境界・ロック順序階層・エポック回収（退出・ルームリマウント・`remount_generation` 切替時の遅延解放）の不変条件がモジュール doc と単体テストで固定されている
- [x] 多スレッド同時読み取り＋高頻度個別更新＋リマウント切替のストレステストで、データ破損・パニック・stale 世代誤読がゼロであることを検証する
- [x] 移行前後の読み取りホットパスのマイクロベンチ（競合あり／なし）を実行し、改善結果を記録する
- [x] 既存の `scene/shared_state/`・Grab 予測・リマウント・Desktop/XR 同期の全テストが緑
- [x] `architecture/current/{09_client_workspace.md,10_client_app.md}` および保証表 `architecture/client.md` を確認し、構成・保証が変わる箇所をコードと同じ PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 計測（2026-12-26, Windows, debug `cargo test -p client lockfree`）

`client/app/src/scene/shared_state/lockfree_tests.rs` の読み取りホットパス。反復 20_000。Mutex 側は移行前と同じ `Mutex<WorldView>` + `Mutex<Arc<BoxDefs>>` を試験内で再現。競合時の書き手は 64 エンティティを連続更新。

| 経路 | 競合なし (ns) | 競合あり (ns) |
|:---|---:|---:|
| Mutex（移行前相当） | 4_855_000 | 7_746_072_400 |
| `arc-swap` + `ConcurrentSlab` | 7_999_600 | 9_839_200 |

競合なしでは非競合 Mutex の方が速い。競合ありでは Mutex 読み手が書き手解放待ちで約 7.75 s、ロックフリー読み取りは約 9.8 ms に留まった。

## 主変更境界

- `client/app/Cargo.toml`（`arc-swap = { workspace = true }`・`alchemy-pool = { workspace = true }` 接続）
- `client/app/src/scene/shared_state/`（`state.rs`, `scene_defs.rs`, `display_frame.rs`, `remount.rs` 等）
- `client/app/src/scene/pose_uniforms/world_state.rs`
- [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`client.md`](../../../0_doc/architecture/client.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md) · 前: [s-1092](s-1092-generational-pool-and-lockfree-primitives.md)
