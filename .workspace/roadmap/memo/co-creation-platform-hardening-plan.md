# Alchemy メモ — 共同創作 VR プラットフォーム 土台ハードニング・完成度引き上げ計画（S17〜S22）

* **種別**: `memo/` 技術ギャップ棚卸し・次期実装計画（正本ではない。着手時に 1 スライス = 1 PR で進める）
* **日付**: 2026-12-11
* **前提**: [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md)（S1〜S5）・[`co-creation-foundation-gaps.md`](co-creation-foundation-gaps.md)（S6〜S11）・[`co-creation-platform-next-gaps.md`](co-creation-platform-next-gaps.md)（S12〜S16）により、Ring 1（疎 `SceneStore`）× Ring 2（密 `SimArena`）× Ring 3（純粋 `SpatialLens`）と Dual-AST / 複製 / 階層逆引きの骨格が揃った状態。
* **関連**: [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`../web_surface_plan.md`](../web_surface_plan.md) · [`host-handover-no-rejoin.md`](host-handover-no-rejoin.md)
* **目的**: S1〜S16 完了時点の実コードを再評価して判明した **6 つの構造的急所**（① Ring 1↔Ring 3 のコピー爆弾と HashMap チェイス、② Per-Entity Material の描画未接続、③ `ComponentId` 衝突余地と 3 層 ID の未切替、④ Dual-AST 連続出力の Ring 1 流入リスクと Handover 状態欠落、⑤ `client/app` のネイティブ直結による Web/WASM ブロッカー、⑥ CJK・部分権限の未整備）を計画的に潰し切り、**性能・共同編集・Web 展開の 3 拍子が揃った土台**へ引き上げる。

---

## 0. 背景：現状の強みと残存する急所

### 維持すべき強み（絶対に壊さない資産）

- **Unity / three.js 型「ツリー参照祭り」の回避**: Ring 2（`SimArena` / `FlatTopology`）は連続 SoA 配列とフラット深度バケット走査、Ring 3（`SpatialLens`）は 3D シーンツリーから独立した 1 パネル＝1 板の `GpuUiPrim` パック。
- **Host-Sequenced CRDT × 揮発 Scrub × 選択的 32B CAS**: ドラッグ中は `…/scrub`、確定は `…/edit`、Undo のみ 32B CAS、未確定値は `Draft → Pending → SceneStore → Default` の 4 層合成で Published 面を非汚染に保つ。
- **コア計算層の純粋 Rust 化**: `alchemy-ui-core` / `alchemy-ui-text` は既に `wasm32-unknown-unknown` CI 済み。`alchemy-shared-sim` も本番パスに `std::thread` / `std::fs` / `std::net` / `Instant` がゼロ。

### 潰すべき 6 つの急所

| # | 急所 | 実コードの根拠 | 放置した場合の破綻シナリオ |
|:---:|:---|:---|:---|
| 1 | **コピー爆弾 & HashMap チェイス** | `scene_store/snapshot.rs:50-86`（毎編集で `SceneStore` 丸ごと Deep Clone）、`epoch_view.rs:129-146`（毎フレーム `DisplayFrame.poses: HashMap` 新規確保）、`lighting.rs:236-297`（毎フレーム全エンティティ 4 段 HashMap 走査） | 3,000〜10,000 エンティティ規模で複数人編集や Dual-AST が動いた瞬間、ヒープ再確保とキャッシュミスで VR 90〜120fps のフレーム予算が崩壊する |
| 2 | **Per-Entity Material 未接続** | `client/app/src/scene.rs:3833-3870`（シーン内で最初に見つかった 1 Material をワールド全体へ適用） | 複数コンポーネント設計が描画へ貫通せず、金属球とマット箱を並べる基本創作すら成立しない |
| 3 | **`ComponentId` 衝突余地 & `u32` ID 固定** | `spatial_lens/extract.rs:419-426`（ローカル連番提案）、`scene_store/mod.rs:19-48`（3 層 ID は骨格止まり） | 2 ピア同時 `+ Light` で ID 衝突リスク。Prefab 持ち出し・Spatial VCS・World Fork 本格化時に全面移行コストが爆発する |
| 4 | **Dual-AST の Ring 1 氾濫 & Handover 状態分断** | `dual_ast/kernel.rs:29-52`（プロパティ駆動が Ring 1 直結）、`host-server/src/sim_state.rs`（`SimState` が姿勢中心で `DualAstRuntimeState` / `SceneStore` 等と未統合） | 60Hz 連続ギミック（発光パルス等）で CRDT・全クローンが溢れる。共同編集中のホスト移譲でロジック状態・編集履歴が欠落する |
| 5 | **`client/app` のネイティブ直結（Web 非対応）** | `client/app/Cargo.toml`（`zenoh`, `ureq`, `openxr`, `ash`, `keyring`, `libc`, `std::thread`, `Instant::now` が直依存） | ネイティブ依存がロジック層まで侵食し続け、将来の Web（WASM + WebGPU + WebXR）対応が「ほぼ作り直し」になる |
| 6 | **VR 創作実戦 UX の不足** | `spatial_lens/extract.rs:14`（Tier-1 ASCII MSDF のみ・CJK 非保証）、ルーム一律 RBAC のみ、ホスト物理の過渡期二重管理（`sim/mod.rs:14-35`） | 日本語命名・検索不能、共同建築での「区画ごとの権限管理」不能、ホスト物理保守コストの肥大 |

---

## 1. 優先度サマリ（S17〜S22）

| 優先度 | スライス | テーマ | 解消する急所 |
|:---:|:---|:---|:---|
| **P0-1** | **S17** | Ring 1↔Ring 3 性能ハードニング（脱・全クローン / `DisplayFrame` ゼロアロケーション / 種別インデックス） | 毎編集の `SceneStore` 丸ごと Deep Clone、毎フレームの `DisplayFrame.poses` HashMap 生成、ライト・マテリアルの全エンティティ走査 |
| **P0-2** | **S18** | Per-Entity Material 描画直結（PBS / Toon / BaseColor / Emissive） | シーン全体 1 マテリアル制限を撤去し、エンティティ単位の Material コンポーネントを描画パイプラインへ貫通 |
| **P0-3** | **S19** | `ComponentId` ピア非衝突採番 ＋ 3 層 ID（`StableUuid` / `WireSlotId` / `LocalSlotId`）移行契約の確定 | 同時 Attach 衝突の根絶と、Prefab / VCS / World Fork を見据えた永続 ID 境界の固定 |
| **P1-1** | **S20** | Dual-AST 出力の Ring 1 / Ring 2 分離（防波堤）＋ Host Handover 完全統合 | 連続駆動ギミックによる CRDT 氾濫の防止、および 0 秒ホスト移譲での `SceneStore` / `DualAstRuntimeState` / `op_chain_hash` 継承 |
| **P1-2** | **S21** | `client-core` クレート分離 ＋ `shared-sim` / `client-core` の `wasm32` CI ゲート | ブラウザ（WASM + WebGPU）展開に向けた純粋ロジック層・Clock/Transport 抽象境界の確立 |
| **P2-1** | **S22** | Spatial Lens CJK 対応 ＋ サブツリー部分権限（区画 ACL）＋ ホスト物理二重管理の整理計画 | 日本語創作 UX、大規模共同建築の区画権限、ホスト `EpochSheet`/`SimArena`/`mvcc_xpbd` 統合の道筋 |

> **新規外部クレート追加の扱い**: 本計画の S17〜S22 は原則として**既存ワークスペース依存の範囲**（`std` / `arc-swap` / `bytemuck` / `glam` / `wgpu` / `prost` 等）で実装する。将来的に `im`・`wasm-bindgen`・`web-sys` 等の新規依存が必要になる場合は、実装着手前に人承認を取る（guardrails 準拠）。

---

## 2. 各スライスの詳細（根拠・設計方針・やること・DoD）

### S17（P0-1）: Ring 1↔Ring 3 性能ハードニング（コピー爆弾 & HashMap チェイスの根絶）

- **現状の根拠**:
  - `client/shared-sim/src/scene_store/snapshot.rs:50-86`: `SceneStoreSnapshot::{update, update_if_changed, apply_sparse, apply_sparse_batch}` が毎回 `(**self.published.load()).clone()` を実行しており、1 プロパティ変更ごとに全ノードの `HashMap<u32, LwwValue>` と全コンポーネントの `HashMap`、および `children_by_parent` が丸ごとディープコピーされる。
  - `client/app/src/epoch_view.rs:129-146`: `build_display_frame_with_alpha` が毎描画フレーム（90〜120fps）`prev_rows` / `curr_rows` と全エンティティ分の `poses: HashMap<u32, GpuEpochRow>` を新規確保している。
  - `client/app/src/lighting.rs:236-297` & `client/app/src/scene.rs:3840-3858`: `FrameLightsPacker::pack_from_frame` と `apply_frame_material_light` が毎フレーム全エンティティを線形走査し、1 エンティティあたり 4 段の `HashMap` ルックアップを行っている。
- **設計方針**:
  1. **`SceneStore` の構造共有 COW（Copy-on-Write）化（新規依存なし）**:
     - `NodeRecord` / `ComponentRecord`（またはそのプロパティ表）を `Arc<NodeRecord>` / `Arc<ComponentRecord>` で保持するか、`SceneStore` 内部の `nodes` / `components` をチャンク化（例: 64〜256 要素バケットの `Arc` 配列）し、変更が触れたノード・コンポーネント・バケットだけを `Arc::make_mut` で複製する。
     - 読取側（`ArcSwap::load`）のロックフリー契約は 100% 維持したまま、1 編集のコピーコストを **O(全ノード＋全コンポーネント) → O(変更対象のみ)** へ落とす。
  2. **`SceneStore` の `ComponentKind` 種別インデックス**:
     - `SceneStore` 内に増分維持される種別インデックス（例: `components_by_kind: [Vec<ComponentId>; ComponentKind::COUNT]` または `Arc<Vec<ComponentId>>`）を追加し、`Light` / `Material` / `Logic` の走査を **O(全エンティティ) → O(該当種別コンポーネント数)** へ削減する。
     - `FrameLightsPacker::pack_from_frame` は `frame.scene.components_of_kind(ComponentKind::Light)` のみを走査する。
  3. **`DisplayFrame` の再利用バッファ化・密配列ルックアップ化**:
     - `EpochViewState` にダブルバッファ（または `Arc::get_mut` リサイクルプール、`PhysicsWorld` の `publish_arena_then_rotate_recycle` と同型）を導入し、安定フレーム時の `prev_rows` / `curr_rows` / ポーズ索引の毎フレーム新規アロケーションをゼロにする。
     - `poses` のルックアップを `row_id` 配列直接参照（またはソート済み `(entity_id, row_index)` 密スライス＋再利用テーブル）へ寄せ、毎フレームの `HashMap` 再構築を廃止する。
- **DoD**:
  - 5,000 エンティティ・10,000 コンポーネントのベンチマークテストで、1 プロパティ編集の `SceneStoreSnapshot::apply_sparse` が **100 µs 以下**（既存全クローン比で桁違いに高速化）であること。
  - ライト 8 灯・5,000 エンティティのシーンで `FrameLightsPacker::pack_from_frame` の走査件数が 8 件（O(ライト数)）であること。
  - 安定時の `begin_display_frame`（連続 300 フレーム）で `prev_rows` / `curr_rows` / ポーズ表の再確保カウンタが **0** であること。
  - 既存の `shared-sim` / `host-server` / `client` 全テスト Green。

---

### S18（P0-2）: Per-Entity Material 描画直結（データモデルと GPU 描画の貫通）

- **現状の根拠**:
  - `client/app/src/scene.rs:3833-3870`: `apply_frame_material_light` が `'mat: for &eid in frame.scene.entity_ids()` で最初に見つかった 1 つの `Material` コンポーネントだけを拾い、`self.active_shader_kind` と単一 `self.material_pbs_gpu` バッファを上書きしてワールド全オブジェクトに適用している。
  - `client/app/src/material.rs`: `MaterialPbsUniform`（48B）と `MaterialToonUniform`（112B）の契約自体は完成している。
- **設計方針**:
  1. **Per-Entity Material テーブル（SSBO / Dynamic Uniform Offset）導入**:
     - `SceneGpu` 内に再利用可能な `MaterialTableGpu`（デフォルトスロット 0 ＋エンティティ別マテリアルスロット、PBS / Toon 双方対応）を設け、**`frame.scene` の世代（`mutation_rev` / `Arc::as_ptr`）が変わったフレームだけ** `components_of_kind(ComponentKind::Material)` から差分／一括再パックして `queue.write_buffer` する（毎フレーム全走査しない）。
     - 同一 Entity に複数 `Material` が Attach されている場合の決定論的優先順位（例: 有効な最後の Material、将来は Submesh スロット対応）を明文化する。
  2. **描画パス（`draw_world`）のバケット分離**:
     - PBS 用エンティティと Toon 用エンティティを `pipeline` 切替が最小（最大 2 回）になるよう分けて描画し、各ドローコールで該当エンティティのマテリアルスロット（または動的オフセット／インスタンス ID 経由の Storage Buffer 参照）をバインドする。
     - `MATERIAL_BASE_COLOR`・`MATERIAL_EMISSIVE`・`MATERIAL_METALLIC`・`MATERIAL_ROUGHNESS`・Toon パラメータ（`MATERIAL_SHADER == 1` 時）をすべて描画へ反映する。
     - 未確定の編集中プレビュー（`InspectorDraft` / `PendingEditOverlay`）も `resolve_component_field` 経由で 1 フレーム遅延なく反映し、Reject 時は次フレームで確定色へ自動復元する。
- **DoD**:
  - 同一ワールド内に「PBS 金属球（高 Metallic / 低 Roughness）」と「Toon 発光箱（`shader=1` / 高 Emissive）」を同時配置したとき、互いに干渉せず独立したシェーダー・Uniform で描画される結合テスト Green。
  - `SceneStore` 非更新フレームでは `MaterialTableGpu` の再構築・GPU アップロードがスキップされる単体テスト Green。
  - `self.active_shader_kind` のようなワールド単一マテリアル状態が `scene.rs` から完全撤去されていること。

---

### S19（P0-3）: `ComponentId` ピア非衝突採番 ＋ 3 層 ID 移行契約の確定

- **現状の根拠**:
  - `client/app/src/spatial_lens/extract.rs:419-426`: `alloc_component_id` がクライアントローカル連番 `next_local_component_id` を提案しており、2 ピアが同時刻に `+ Light` を送ると同一 `ComponentId` で衝突する構造余地がある。
  - `client/shared-sim/src/scene_store/mod.rs:19-48`: `StableUuid` / `WireSlotId` / `LocalSlotId` は骨格のみ実装され、実ワイヤ・`SceneStore`・`EntityRef` はすべて `EntityId (u32)` のまま。
- **設計方針**:
  1. **`ComponentId` の決定論的・非衝突採番（即時修正）**:
     - クライアント提案時は `(actor_id_lo32 << 32) | client_op_seq`（上位 32bit に Room Token `sub` 由来 `actor_id` 下位、下位 32bit に単調連番、0 回避）を生成する規約を `alchemy-shared-sim` の単一ヘルパへ集約する。
     - さらにホスト側検疫ゲート（`host-server/src/edit.rs`）で、万一衝突する既存（または tombstone）`ComponentId` が来た場合は fail-closed 拒否（またはホスト側単調再採番＋Commit 通知）を徹底し、2 ピア同時 Attach での上書き事故を構造的に不可能にする。
  2. **3 層 ID の段階的移行契約（`StableUuid` ↔ `WireSlotId` ↔ `LocalSlotId`）**:
     - `EntityId` / `WireSlotId` / `LocalSlotId` の plain `u32` 型エイリアス混同を潰すための newtype（または境界変換ヘルパ）と、**永続層（Prefab / Save / World Fork / Spatial VCS）では `StableUuid (128bit)` を正本とし、ライブ実行面（Wire / `SimArena`）では軽量な `WireSlotId` / `LocalSlotId (u32)` へ写像する**設計を明文化・テーブル実装する。
     - まずは `SubtreePrefabDocument`（Drive 保存フォーマット）と `RoomSnapshot` に `stable_uuid: [u8; 16]` を additive に持たせ、既存 `u32` ライブ経路を壊さずに共存移行を開始する。
- **DoD**:
  - 異なる 2 ピア（別 `actor_id`）が同時に 100 回 `AttachComponent` を提案しても `ComponentId` 衝突が 0 件であることを検証するテスト Green。
  - 悪意ある／バグったクライアントが既存または Detach 済み `ComponentId` を再利用して `AttachComponent` を送った場合、ホストが fail-closed で拒否するテスト Green。
  - Prefab の保存 → 別ワールド展開 → Save → Reload において、各ノードの `StableUuid` 由来情報と `WireToLocal` マッピングが一貫維持されるテスト Green。

---

### S20（P1-1）: Dual-AST の出力 2 系統分離（防波堤）＋ Host Handover 完全統合

- **現状の根拠**:
  - `client/shared-sim/src/dual_ast/kernel.rs:29-52`: `LogicEffect` に `SetComponentEnabled` / `SetComponentProp` / `SetNodeActive`（Ring 1 作用）と `SetEntityTransformDelta`（Ring 2 作用）が混在しており、将来 Timer や連続信号でライト輝度・色・発光を毎フレーム駆動したときに Ring 1 CRDT・`EditCommit`・`SceneStoreSnapshot` 更新が 60Hz で溢れるリスクがある。
  - `client/host-server/src/sim_state.rs`: `PlannedHandover` が `SimState`（物理姿勢中心）のみで、`SceneStore`（疎状態＋コンポーネント）・`DualAstRuntimeState`・`SoftLease`・`op_chain_hash` が 1 つの引き継ぎ契約に統合されていない。
- **設計方針**:
  1. **Dual-AST の「離散イベント（Ring 1）」vs「連続オーバーライド（Ring 2 揮発）」分離**:
     - Ring 1 へ書き戻してよい `LogicEffect` は「離散状態遷移（スイッチ切替・トグル・構成変更）」かつホスト側レート上限（例: 1 コンポーネントあたり最大 N 回/秒）で制限する。
     - 連続値（アニメーション補間・ドア開閉・点滅パルス・動的ライト強度／発光オーバーライド）は **Ring 2 の揮発チャネル（`RenderFrame` デルタ／軽量 `VolatileVisualOverrides`）** として配信し、CRDT ログ・`scene_rev`・`SceneStore` を一切汚さない契約を `DualAstKernel` の型レベルで強制する。
  2. **Host Handover の完全状態バンドル（0 秒移譲の基盤）**:
     - `PlannedHandover`（`…/sim_state` 応答または統合バンドル）に、`SimState`（物理姿勢・速度・Grab）に加えて **`RoomSnapshot`（`SceneStore` 全量＋`scene_rev`＋`op_chain_hash`）** と **`DualAstRuntimeState`（タイマー・スイッチ状態）** を署名＋AEAD 保護で同梱する。
     - 新ホストはインポート時に全非有限値・範囲外・`op_chain_hash` 不整合を fail-closed 検疫し、既存の全クライアントが再入室（Rejoin）せずに共同編集・Dual-AST を継続できるようにする。
- **DoD**:
  - Dual-AST の 60Hz 連続駆動ギミック（ドア回転＋点滅ライト）を 600 tick 走らせたとき、`SceneStore::mutation_rev` と `EditCommit` 送信件数が 0（または初回遷移のみ）に抑えられ、かつ描画／物理へ滑らかに反映されるテスト Green。
  - 共同編集＋Duplicate＋Dual-AST 稼働中のホストから新ホストへ `PlannedHandover` した際、`SceneStore`・コンポーネント・Dual-AST タイマー/スイッチ状態・`op_chain_hash` が 100% 欠落なく引き継がれる結合テスト Green。

---

### S21（P1-2）: `client-core` クレート分離 ＋ `wasm32-unknown-unknown` CI ゲート（Web 展開の防波堤）

- **現状の根拠**:
  - `.github/workflows/rust-ci.yml:172-205` で `wasm32-unknown-unknown` ビルドが検証されているのは `alchemy-ui-core` と `alchemy-ui-text` のみ。
  - `alchemy-shared-sim` は依存が純粋（`alchemy-protocol`, `arc-swap`, `bytemuck`, `glam`, `wide`）であるにもかかわらず `wasm32` CI に入っていない。
  - `client/app` は `SpatialLensState` / `FrameViewPair` / `PendingEditOverlay` / `UndoStack` / `FrameLightsPacker` 等のプラットフォーム非依存ロジックが、`zenoh` / `ureq` / `openxr` / `ash` / `keyring` / `libc` / `std::thread` / `Instant::now()` と同一クレートに同居している。
- **設計方針**:
  1. **`alchemy-protocol` ＋ `alchemy-shared-sim` の `wasm32-unknown-unknown` ビルド確立**:
     - `alchemy-protocol` の `rand` / `getrandom` 等を `wasm32` ターゲットで通る形へ整理し（新規外部クレート追加が必要な場合は人承認を取る）、`.github/workflows/rust-ci.yml` に `cargo build -p alchemy-shared-sim --target wasm32-unknown-unknown --release` を追加する。
     - `shared-sim` 本番パスへ `Instant::now()` や OS 依存が将来混入しないよう CI で物理ロックする。
  2. **`client/client-core`（純粋ロジッククレート）の段階的切り出し**:
     - `client/app` から OS / ネットワーク / ウィンドウ / OpenXR に依存しない状態機械とデータパッカを順次 `client/client-core` へ移設する：
       - `FrameViewPair` / `PendingEditOverlay` / `UndoStack` / `SoftLeaseHint`
       - `SpatialLensState` / `InspectorAction` / `binding` / `property_schema` / `extract`
       - `FrameLightsPacker` / `MaterialPbsUniform` / `MaterialToonUniform`（CPU パック部分のみ、`wgpu` は任意 feature または別層）
     - 時計（`Clock` Trait：`now_ms()` / `monotonic_secs()`）と空間トランスポート（`SpaceTransport` Trait：Publish / Subscribe / Query の抽象）を定義し、`client/app`（ネイティブ：`zenoh` + `ureq` + `std::thread`）はアダプタ実装に徹する。
  3. **Web 空間トランスポート方式の設計確定（ADR）**:
     - ブラウザから `relay-server`（zenohd）へ接続するためのゲートウェイ方式（WebTransport / WebSocket ブリッジ＋認証・Room 鍵 AEAD の終端位置）と、`assets-server` の CORS / R2 302 設計を 1 本の決定記録として確定する（実装自体は後続 W1〜W4 スライス）。
- **DoD**:
  - `.github/workflows/rust-ci.yml` で `alchemy-ui-core` / `alchemy-ui-text` / `alchemy-shared-sim` / `alchemy-client-core` の 4 クレートが `wasm32-unknown-unknown --release` で常時ビルド通過すること。
  - `alchemy-client-core` の `Cargo.toml` に `zenoh` / `ureq` / `openxr` / `ash` / `keyring` / `libc` が 0 件であり、本番コードに `std::thread` / `std::time::Instant` が 0 件であること。
  - `client/app` が `alchemy-client-core` を利用して既存全テスト・E2E を無劣化で通過すること。

---

### S22（P2-1）: Spatial Lens CJK 対応 ＋ サブツリー部分権限（区画 ACL）＋ ホスト物理二重管理の整理

- **現状の根拠**:
  - `client/app/src/spatial_lens/extract.rs:14`: Spatial Lens は Tier-1 ASCII MSDF のみで、日本語などの CJK エンティティ名・コンポーネントラベル・検索入力が非保証。
  - S9 で導入した RBAC はルーム全体（Host / Co-Editor / Guest）＋個別保護ロックであり、「広い共同ワールド内で、A さんは区画 A のサブツリーだけ、B さんは区画 B のサブツリーだけ自由編集できる」区画権限が無い。
  - `client/host-server/src/sim/mod.rs:14-35`: ホスト物理に `EpochSheet`・`SimArena`・`mvcc_xpbd` の過渡期二重管理が残っており、今後の物理機能拡張の足かせになっている。
- **設計方針**:
  1. **Spatial Lens × Tier-2 CJK アトラス & IME 結線**:
     - `alchemy-ui-text`（既に `tier2` 実装済み・wasm 対応済み）と既存の XR/Desktop IME ブリッジを `SpatialLens` の名前表示・リネーム入力・Hierarchy 検索へ接続し、ASCII 専用制約を撤去する（数値フィールドの Zero-String `DirectNumber` は維持）。
  2. **サブツリー単位の区画権限（Owner / Editor Subtree ACL）**:
     - ノードに任意の `EDIT_SCOPE_OWNER_SUB`（または許可グループ）を持たせ、ホスト検疫ゲートが対象ノードから祖先方向へ辿って最初の権限ノードを評価する（O(階層深さ)、`MAX_PARENT_HOPS` 有界・fail-closed）。
     - ホスト／ワールドオーナーは全区画のオーバーライド権限を保持する。
  3. **ホスト物理の一本化設計（`EpochSheet` ↔ `SimArena` ↔ `mvcc_xpbd` の収束）**:
     - 毎 tick の Sheet↔Arena / Sheet↔Page コピーを無くし、`SimArena` / ページ表現を単一の Ring 2 権威へ収束させる移行スライスを独立設計する。
- **DoD**:
  - Spatial Lens 上で日本語エンティティ名（例: `照明_メイン`）の入力・表示・Commit・Late Join 復元が文字化けなく通ること。
  - 区画 A の権限のみを持つ Co-Editor が区画 A 配下は編集でき、区画 B 配下への `EditProposal` はホストで fail-closed 拒否されるテスト Green。
  - ホスト物理一本化のベンチマーク基準と段階移行スライスが確定していること。

---

## 3. 検証可能な定量ターゲット（性能・Web バジェット）

「重くなっていないか」「Web で動くか」を感覚ではなく CI / ベンチマークで継続保証するための基準。

| 指標 | 現状のボトルネック | S17〜S21 完了後の目標値 | 計測箇所 |
|:---|:---|:---|:---|
| 5,000 ノード時の 1 編集出版（`SceneStoreSnapshot::apply_sparse`） | O(全ノード＋全コンポーネント) Deep Clone | **O(変更対象のみ) / < 100 µs** | `shared-sim` ユニットベンチ |
| 安定フレームの `begin_display_frame` ヒープ再確保回数 | 毎フレーム `Vec` 3 本＋`HashMap` 1 個 | **0 回 / frame** | `client` `epoch_view` テスト |
| `FrameLightsPacker::pack_from_frame` 走査量 | O(全エンティティ × 4 段 HashMap) | **O(ライト数)**（5,000 ノード・8 灯で 8 件） | `client` `lighting` テスト |
| 静止フレームの Material GPU 再パック頻度 | 毎フレーム全ノード先頭探索＋無条件 upload | **0 回（`SceneStore` 世代不変時スキップ）** | `client` `scene` / `material` テスト |
| Dual-AST 60Hz 連続駆動時の Ring 1 `EditCommit` 発生数 | Ring 1 直結リスクあり | **0 件 / sec（連続値は Ring 2 揮発のみ）** | `shared-sim` / `host-server` テスト |
| `wasm32-unknown-unknown` CI 通過クレート | `ui-core`, `ui-text` のみ | **`ui-core`, `ui-text`, `shared-sim`, `client-core` の 4 クレート** | `.github/workflows/rust-ci.yml` |

---

## 4. 保証すること / 保証しないこと

| 保証すること（S17〜S22 完了後） | 保証しないこと（本計画のスコープ外） |
|:---|:---|
| 5,000 エンティティ規模の共同編集で、1 編集の出版と毎フレームの描画準備（ポーズ補間・ライト収集・マテリアル適用）がシーン全体サイズに引きずられてスパイクしないこと | 10 万エンティティ超の空間ストリーミング（Spatial Interest / AOI 再開は別トラック [`spatial-interest-pause-after-x00c7.md`](spatial-interest-pause-after-x00c7.md)） |
| エンティティごとに異なる PBS / Toon マテリアルが描画へ貫通し、Draft / Pending / Reject ロールバックと一貫すること | 任意のユーザー定義 WGSL 文字列の未検証実行（Dual-AST の静的検証済みグラフのみ許可） |
| 複数ピアの同時コンポーネント追加で `ComponentId` が衝突せず、永続フォーマットが `StableUuid` 共存へ移行できること | オフライン長期分岐の自動 3-way マージ UI（Spatial VCS の別スライス） |
| Dual-AST の 60Hz 連続駆動が Ring 1 CRDT を溢れさせず、計画的 Host Handover で疎状態・Dual-AST 状態が欠落なく継承されること | ホスト端末の完全突然死（クラッシュ直前の未配信ローカル状態）の 0 ロス復元 |
| シミュレーション・SceneStore・Spatial Lens・Undo・パッカ層がネイティブ依存ゼロで `wasm32-unknown-unknown` ビルドを常時通過すること | ブラウザ単体での完全動作（WebTransport ブリッジ・WebXR セッション実装自体は S21 の後に W1〜W4 として着手） |

---

**S17〜S22 実装状況と後続の締め直し計画（2026-12-11）**:
- S17（PR [#621](https://github.com/FRICK-ELDY/alchemy/pull/621)）〜 S22（PR [#626](https://github.com/FRICK-ELDY/alchemy/pull/626)）のコア実装は `main` へマージ済み。
- ただし実コード再評価で、描画スロット `16` 上限・Spatial Lens CJK 描画の未結線・`PlannedHandoverBundle` のワイヤ未接続・ホスト物理三重管理・`client-core` の実質未移設が判明した。これらは [`co-creation-platform-consolidation-plan.md`](co-creation-platform-consolidation-plan.md)（S23〜S28）へ切り出して管理する。
