# Alchemy メモ — 共同創作 VR プラットフォーム 締め直し（Consolidation）＆ 本丸接続計画（S23〜S28）

* **種別**: `memo/` 技術ギャップ棚卸し・次期実装計画（正本ではない。着手時に 1 スライス = 1 PR で進める）
* **日付**: 2026-12-11
* **前提**: [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md)（S1〜S5）・[`co-creation-foundation-gaps.md`](co-creation-foundation-gaps.md)（S6〜S11）・[`co-creation-platform-next-gaps.md`](co-creation-platform-next-gaps.md)（S12〜S16）・[`co-creation-platform-hardening-plan.md`](co-creation-platform-hardening-plan.md)（S17〜S22、PR [#621](https://github.com/FRICK-ELDY/alchemy/pull/621)〜[#626](https://github.com/FRICK-ELDY/alchemy/pull/626)）が `main` へマージ済み。
* **目的**: S1〜S22 の高速実装で生じた **「設計図・単体テスト上は完了しているが、実ランタイムの最後の 1 メートルが未結線・旧天井が残存している断層」** を一度立ち止まって塞ぎ（Step 1〜2）、その上で VR 共同創作プラットフォームの本丸（描画表現・汎用 Dual-AST・Co-presence UX：Step 3）へ進むための道筋を定義する。

---

## 0. 背景：いま立ち止まって「締め直し」を行う理由

S1〜S22 によって、Published 非汚染の 4 層合成（`Draft → Pending → SceneStore → Default`）、Host-Sequenced CRDT × 揮発 `…/scrub` × 選択的 32B CAS Undo、`op_chain_hash` 増分キャッチアップ、1 パネル＝1 板の `SpatialLens` という骨格は完成した。

一方で、実コード（`b5fb77e` 時点）を突き合わせた結果、新機能をさらに積む前に解消すべき **3 系統の課題** が明確になった。

1. **実ランタイムの未結線と低い天井（Done の錯覚）**
   - `SceneStore` は 5,000 ノード対応になったが、3D 描画側が `BOX_DRAW_SLOTS = 16` / `MESH_DRAW_SLOTS = 16` 固定上限のまま（`client/app/src/scene.rs:57-60`）。
   - Spatial Lens の CJK 対応は入力バッファを通しただけで、`pack_paint_to_gpu(..., None)` に `tier2` が渡っておらず描画されない（`client/app/src/spatial_lens/extract.rs:3228-3236`）。
   - `PlannedHandoverBundle` は `#[allow(dead_code)]` でワイヤ未接続（`client/host-server/src/sim_state.rs:329-495`）。
   - `VolatileRing2Effect::{SetLightIntensityOverride, SetMaterialEmissiveOverride}` がホスト側で無音破棄されている（`client/host-server/src/host_loop.rs:469-475`）。
   - `undo_stack.rs` の `allocate_undo_component_id()` が S19 の `make_peer_component_id` ではなく `SystemTime::now()` 独自採番のまま（`client/app/src/spatial_lens/undo_stack.rs:40-53`）。
2. **アーキテクチャ図と実配管の二重化・ファイル肥大**
   - `SceneStore::drain_patches()` はテストからしか呼ばれておらず、ホスト物理は `EpochSheet` / `SimArena` / `mvcc_xpbd` の三重管理＋独自ペンディングキュー並存。
   - `alchemy-client-core` は `clock.rs` と `transport.rs` の 2 モジュールのみで、純粋ロジック本体が未移設。
   - `scene.rs`（約 5,500 行）・`extract.rs`（約 4,170 行）・`sim/mod.rs`（約 3,800 行）が肥大化し、配線漏れや保守コスト増の原因になっている。
3. **Host-Sequenced CRDT × VR 共同創作プラットフォームとしての本丸課題**
   - ホスト突然死（`CrashPromote`）時に、生き残りクライアントが持つ最新 `SceneStore` + `op_chain_hash` を新ホストへ昇格させる経路が無い。
   - Untrusted Host 原則と S9/S22 の RBAC・Subtree ACL について、`world-server` 側 Save 検疫との責務境界が未明文化。
   - 描画表現（CSM 影・IBL/Skybox・PBR テクスチャ）、Dual-AST の `FieldSpec` 汎用化、Co-presence（相手の手・レーザー・Gizmo 共有）が未着手。

---

## 1. 優先度サマリ（S23〜S28）

| 段階 | 優先度 | スライス | テーマ | 解消する急所・狙い |
|:---:|:---:|:---|:---|:---|
| **Step 1**<br>未結線と天井の撤去 | **P0-1** | **S23** | 描画スロット `16` 上限撤去 ＋ `draw_world` からの `shared.world.lock()` 撤去 | 17 個目で描画が消える天井を撤去し、S17 の 5,000 ノード耐性を 3D 描画まで貫通させる |
| | **P0-2** | **S24** | S19/S20/S22 実ランタイム未結線の一括回収 | Spatial Lens Tier-2 CJK 描画、`PlannedHandoverBundle` ワイヤ接続、`VolatileRing2Effect` 配信貫通、`undo_stack` の ID 採番統一 |
| | **P0-3** | **S25** | `CrashPromote` への `SceneStore` 昇格統合 ＋ Untrusted Host × ACL 境界確定 | ホスト突然死からの疎状態復旧（Host-Sequenced CRDT の SPOF 克服）と、`world-server` Save 検疫の境界明文化 |
| **Step 2**<br>配管一本化と解体 | **P1-1** | **S26** | ホスト物理三重管理の収束（`SceneStore --SimPatch--> SimArena` 一本化） | `drain_patches()` を実ランタイムへ接続し、独自ペンディングキューと三重管理の保守負債を解消 |
| | **P1-2** | **S27** | モノリス解体（`extract.rs` / `scene.rs` 分割）＋ `alchemy-client-core` 実質移設 | 4,000〜5,500 行ファイルを責務分割し、純粋ロジック群を `client-core` へ移して `wasm32` CI でロック |
| **Step 3**<br>VR 共同創作の本丸 | **P2-1** | **S28** | 描画表現（CSM/IBL/PBR）・汎用 Dual-AST・Co-presence UX 基盤 | クリエイターが本格的な空間を共同制作できる表現力・汎用ロジック・共同作業の臨場感を確立 |

> **依存関係**: S23 → S24 は独立に進められるが、S25 は S24 の `PlannedHandoverBundle` 結線を前提とする。S26 は S23 の描画バッファ設計と並行可能。S27 は S23〜S26 のロジック移動先が固まってから着手する（移動途中での二重実装を避けるため）。S28 は Step 1〜2 完了後に着手する。

---

## 2. 各スライスの詳細（根拠・方針・DoD）

### S23（P0-1）: 描画スロット `16` 上限撤去 ＋ `draw_world` ロックフリー化

- **現状の根拠**:
  - `client/app/src/scene.rs:57-60`, `3966`, `4120`: `BOX_DRAW_SLOTS = 16` / `MESH_DRAW_SLOTS = 16` の固定配列で描画が打ち切られている。リモートアバター枠とも取り合いになっている（`4120-4121`）。
  - `client/app/src/scene.rs:3941`: `draw_world` 内で `self.shared.world.lock()` を取得し、毎フレーム `Vec` を生成している。
- **やること**:
  1. Box / Mesh の描画用 Uniform を固定 16 スロットから **動的リサイズ可能な Storage Buffer（または動的オフセット配列＋インスタンシング）** へ置き換える。
  2. `draw_world` の姿勢参照を `FrameViewPair.display`（1 フレーム凍結スナップショット）へ統一し、描画ホットパスから `self.shared.world.lock()` と毎フレーム `Vec` 確保を撤去する。
- **DoD**:
  - 200 個以上の Box / Mesh が同時配置されたシーンで、全エンティティが欠落なく描画されるテスト Green。
  - `draw_world` 内に `shared.world.lock()` が 0 件であること。

---

### S24（P0-2）: S19/S20/S22 実ランタイム未結線の一括回収

- **現状の根拠**:
  - `client/app/src/spatial_lens/extract.rs:3228-3236`: `pack_paint_to_gpu` へ `tier2 = None` が渡されており、日本語ラベルが描画されない。
  - `client/host-server/src/sim_state.rs:329-495`: `PlannedHandoverBundle` 系 API が `#[allow(dead_code)]` でワイヤ未接続。
  - `client/host-server/src/host_loop.rs:469-475`: `VolatileRing2Effect::{SetLightIntensityOverride, SetMaterialEmissiveOverride}` が空アームで破棄されている。
  - `client/app/src/spatial_lens/undo_stack.rs:40-53`: `allocate_undo_component_id()` が `SystemTime::now()` 依存のまま。
- **やること**:
  1. **Spatial Lens Tier-2 CJK 結線**: `pack_personal_lens_with_frame` 系へ `tier2_boards` を通し、Hierarchy / Inspector の日本語エンティティ名・入力中テキストが実際に描画されるようにする。
  2. **`PlannedHandoverBundle` ワイヤ結線**: `…/sim_state` 応答・受信経路で `export_planned_handover_bundle` / `apply_planned_handover_bundle` を呼び出し、`#[allow(dead_code)]` を撤去する。
  3. **Dual-AST Ring 2 揮発ビジュアル貫通**: `SetLightIntensityOverride` / `SetMaterialEmissiveOverride` を `RenderFrame`（または専用揮発ペイロード）へ載せ、`FrameLightsPacker` / `MaterialTableGpu` でオーバーライド描画する。
  4. **Undo ID 採番統一**: `allocate_undo_component_id()` を `make_peer_component_id(actor_id, seq)` へ統一し、`SystemTime::now()` 依存を除去する。
- **DoD**:
  - 日本語名（例: `照明_メイン`）のパック結果が Tier-2 グリフを出力するテスト Green。
  - `PlannedHandoverBundle` が実ワイヤ経由で送受信・検疫・復元され、`#[allow(dead_code)]` が 0 件であること。
  - Timer 駆動のライト点滅・発光が Ring 1 `scene_rev` を増やさずにクライアント描画へ反映される結合テスト Green。

---

### S25（P0-3）: `CrashPromote` への `SceneStore` 昇格統合 ＋ Untrusted Host × ACL 境界確定

- **現状の根拠**:
  - ホスト突然死時の `CrashPromote`（`client/host-server/src/sim_state.rs`）は物理 Pose のみ扱い、クライアントが保持している最新 `SceneStore` + `op_chain_hash` を活かせていない。
  - S9/S22 の RBAC・Subtree ACL はホスト側検疫のみで、悪意あるホストが ACL を無視して Save した場合の `world-server` 側防御境界が未整理。
- **やること**:
  1. **生き残りクライアント `SceneStore` 昇格**: `CrashPromote` 時に、有効な `op_chain_hash` を持つ最新 `scene_rev` の `RoomSnapshot` を新ホストの `LiveEditLedger` へ検疫インポートする経路を実装する。
  2. **Save 側 ACL / 署名境界の明文化と最小検疫**: 「ライブ編集の即時拒否はホスト責務、永続 Save の最終承認（オーナー・Co-Editor 権限・破壊的改ざん制限）は `world-server` 責務」の契約を固定し、fail-closed 検証を揃える。
- **DoD**:
  - 旧ホスト突然死後にクライアント保持の最新 `RoomSnapshot` から新ホストが `SceneStore`・コンポーネント・`op_chain_hash` を引き継いで共同編集を再開できるテスト Green。
  - 権限外の Save 要求が `world-server` で fail-closed 拒否されるテスト Green。

---

### S26（P1-1）: ホスト物理三重管理の収束（`SceneStore --SimPatch--> SimArena` 一本化）

- **現状の根拠**:
  - `SceneStore::drain_patches()`（`client/shared-sim/src/scene_store/store.rs:799`）がテスト専用に留まり、`host-server` は `EpochSheet`・`SimArena`・`mvcc_xpbd` の三重管理＋`PhysicsWorld` 独自ペンディングキューで運用している。
  - `client/shared-sim/src/ids.rs` の `WireToLocal` は dense `Vec` であり、`user_root = 0x1000_0000` 帯をライブ経路に載せると約 1 GiB 確保となるリスクが残ったまま。
- **やること**:
  1. ホストの `LiveEditLedger` → `PhysicsWorld` 反映を `SceneStore::drain_patches()` 経由の `SimPatch` 1 本へ順次収束させる。
  2. `EpochSheet` / `SimArena` / `mvcc_xpbd` の重複コピーを整理し、親子階層 × 非均一スケール × 掴み時の物理整合性をテストで固定する。
  3. `WireToLocal` の `user_root` 帯（`0x1000_0000`）OOM 問題を解消する帯域設計（またはオフセット／リマップ）を確定する。
- **DoD**:
  - `host-server` 本番コードから `SceneStore::drain_patches()` が呼ばれ、旧独自ペンディングキューが縮退・廃止されること。
  - 親ノードを回転・スケール・移動・掴みした際に子ノードの物理と描画が破綻しない結合テスト Green。

---

### S27（P1-2）: モノリス解体 ＋ `alchemy-client-core` 実質移設

- **現状の根拠**:
  - `client/app/src/scene.rs`（約 5,500 行）・`client/app/src/spatial_lens/extract.rs`（約 4,170 行）が巨大化している。
  - `client/client-core/src/lib.rs` は `clock` と `transport` のみで、純粋ロジックが未移設。
- **やること**:
  1. `extract.rs` と `scene.rs` を責務単位のサブモジュールへ分割する（例: ビュー構築／クリック・ドラッグ入力／パッキング／描画パス／キャッシュ管理）。
  2. `FrameViewPair` / `PendingEditOverlay` / `UndoStack` / `SoftLeaseHint` / `SpatialLensState` / `Gizmo` / `FrameLightsPacker` / `MaterialUniform`（CPU パック部）を実際に `alchemy-client-core` へ移設する。
  3. `.github/workflows/rust-ci.yml` の `wasm32-unknown-unknown --release` ビルドで、実質ロジック入り `alchemy-client-core` が常時通過することをロックする。
- **DoD**:
  - `extract.rs` / `scene.rs` の単一ファイル 4,000 行超状態が解消されていること。
  - 上記純粋ロジック群が `alchemy-client-core` に移り、`wasm32-unknown-unknown --release` CI が Green であること。

---

### S28（P2-1）: VR 共同創作「本丸」への接続（表現力・汎用 Dual-AST・Co-presence UX）

- **やること（サブスライスへ分割して実施）**:
  1. **描画表現の底上げ**: R2（主 Directional CSM 影）＋ IBL / Skybox ＋ PBR テクスチャ群（Normal / MetallicRoughness / Emissive Map）＋ 半透明パス。
  2. **Dual-AST の汎用化**: ハードコード 7 種の `LogicTargetOp`（`client/shared-sim/src/dual_ast/kernel.rs` 周辺）から、単一レジストリの `FieldSpec` に対する汎用 Read / Write ノード・算術/補間・イベントトリガー（接触・掴み・視線）へ拡張し、VR 空間内でのノード間ワイヤー可視化・エラー表示を追加。
  3. **共同創作 Co-presence & テンポ改善**:
     - 他ピアの両手・レーザー先端・操作中 3D Gizmo のリアルタイム可視化。
     - `CreateNode` のピア非衝突 ID 採番（高 RTT 環境でのパイプライン作成・即編集）。
     - Hierarchy 検索・フィルタ・Tear-Off（複数パネルの WorldRoot 同期）。

---

## 3. 検証可能な定量ターゲット（Consolidation 完了基準）

| 指標 | S22 時点の現状 | S23〜S27 完了後の目標 |
|:---|:---|:---|
| 同時描画可能な Box / Mesh 数 | 各 `16` 固定上限 | **上限撤去（200 個以上の実測・動的バッファ拡張）** |
| `draw_world` 内の `shared.world.lock()` | 残存 | **0 件（`FrameViewPair` 読取に統一）** |
| Spatial Lens CJK 描画 | 入力のみ（描画 `tier2 = None`） | **Tier-2 アトラス結線・実描画** |
| `PlannedHandoverBundle` の `#[allow(dead_code)]` | 残存（未配線） | **0 件（`…/sim_state` ワイヤ接続）** |
| Dual-AST Ring 2 揮発ライト/発光 | ホスト内で無音破棄 | **クライアント描画まで貫通（`scene_rev` 非増加）** |
| `alchemy-client-core` の移設済み純粋モジュール数 | `2`（clock / transport のみ） | **8 以上（Lens / Undo / Gizmo / Overlay / Packer 等を移設し `wasm32` CI Green）** |
| `extract.rs` / `scene.rs` の単一ファイル行数 | 4,170 行 / 5,500 行 | **各 1,500 行以下へ責務分割** |

> 上記の数値は計画時点の目安であり、着手時に実コードで再計測してから DoD に固定する。

---

## 4. 保証すること / 保証しないこと

| 保証すること（S23〜S27 完了後） | 保証しないこと（S28 以降／別トラック） |
|:---|:---|
| 設計図上の Ring 1 / Ring 2 / Ring 3 契約と実ランタイムの配管が 1 対 1 で一致し、「単体テストのみ通過の未結線」が無いこと | 10 万エンティティ超の空間ストリーミング（Spatial Interest / AOI 再開は [`spatial-interest-pause-after-x00c7.md`](spatial-interest-pause-after-x00c7.md)） |
| 数百〜数千エンティティのシーンで 3D 描画上限・日本語表示・ホスト移譲・突然死昇格が破綻しないこと | ブラウザ単体での完全動作（WebTransport ブリッジ・WebXR セッション実装自体は別トラック） |
| 純粋クライアントロジックが `alchemy-client-core` に分離され、`wasm32-unknown-unknown` ビルドが CI で常時保証されること | オフライン長期分岐の 3-way マージ UI（Spatial VCS の別スライス） |
| 突然死時にクライアント保持の `SceneStore` と `op_chain_hash` から共同編集を再開できること（S25 の範囲） | ホスト端末のクラッシュ直前の未配信ローカル状態の 0 ロス復元 |
