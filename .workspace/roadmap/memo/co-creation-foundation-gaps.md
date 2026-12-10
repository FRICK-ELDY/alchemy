# Alchemy メモ — 共同創作空間の土台 抜け漏れ解消ロードマップ（S6〜S11）

* **種別**: `memo/` 実装計画・ギャップ棚卸し（正本ではない。各スライス着手時に 1 スライス = 1 PR で進める）
* **日付**: 2026-12-10
* **前提**: [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md) の **S1〜S5**（PR [#601](https://github.com/FRICK-ELDY/alchemy/pull/601)〜[#605](https://github.com/FRICK-ELDY/alchemy/pull/605)）が `main` へマージ済み。
* **目的**: S1〜S5 で構築した「Ring 1（疎 `SceneStore`）× Ring 2（密 `SimArena`）× Ring 3（純粋 `SpatialLens`）」の土台について、**まだ実ランタイムに繋がっていない抜け漏れ（P0）** と **共同創作 VR プラットフォームとして不可欠な構造的抜け漏れ（P1 / P2）** を優先度順に整理し、漏れなく潰し切る。

---

## 優先度サマリ（P0 → P1 → P2）

| 優先度 | スライス | テーマ | 解決する抜け漏れ |
|:---:|:---|:---|:---|
| **P0-1** | **S6** | コンポーネント `SetField` ワイヤ（`component_id`）＋クライアント送信配線 | 同種 2 コンポーネントのプロパティをネットワーク同期できない／UI から Attach・Detach・Enabled・SetField を送る経路が未接続 |
| **P0-2** | **S7** | Inspector 純粋 Lens 実結線 ＋ 旧二重 SSoT 撤去 ＋ `FrameLightsPacker` 描画直結 | `extract.rs` に旧 `local_entities` / `live_mat_light` が残存し `FrameViewPair` が素通り／`scene.rs` が旧 `shared.world.lock()` のまま |
| **P0-3** | **S8** | Late Join `RoomSnapshot` ワイヤ ＋ Save コンポーネント永続化 ＋ Rot/Scale 確定 Commit | 途中入室でライト・マテリアル・階層が復元されない／Save→Reload でコンポーネントが消える／Rot・Scale を離すと元に戻る |
| **P1-1** | **S9** | 共同編集 Undo/Redo（32B CAS 結線）＋ 編集権限（RBAC / Lock）ゲート | 誤操作を安全に戻せない（他人の編集を上書きするリスク）／公開ワールドでゲストに荒らされる |
| **P1-2** | **S10** | OpenXR 両手レーザー結線 ＋ 共同編集プレゼンス（Co-editing Awareness） | HMD 内で Inspector 共同創作ができない／他ピアがどれを編集中か 3D 空間で見えない |
| **P2-1** | **S11** | `EntityRef` / `ComponentRef` ＋ サブツリー複製（Duplicate / Prefab）と ID リマップ | コンポーネント間参照やライト付きオブジェクトの丸ごと複製・インベントリ保存ができない |
| **DX** | **DX-1** | Windows ローカル `client` クレートテスト環境整備 | `opusic-sys` (`cmake` 依存) によりローカルで `cargo test -p client` が回せず CI 待ちが発生 |

---

## P0（最優先）— S1〜S5 の未結線・旧二重 SSoT を完全に塞ぐ

> **ゴール**: 2 台のクライアントが同じルームに入り、Inspector から同種複数コンポーネント（Material / Light 等）・Transform（Pos / Rot / Scale）・Hierarchy をリアルタイム共同編集し、途中入室でも Save→Reload でも完全に一致する状態にする。

### S6: コンポーネント単位 `SetField` ワイヤ（`component_id`）＋クライアント UI 送信配線

- **現状の抜け漏れ**:
  - `protocol/proto/edit.proto:70-77` の `EditSetField` に `component_id` が無く、1 Entity に Attach した同種 2 コンポーネント（例: Light A / Light B）のプロパティをネットワーク越しに独立編集できない。
  - `client/app/src/bus/edit.rs:307` は `Op::SetField` を常に `CrdtOp::SetProperty`（ノード宛）として適用している。
  - `client/app/src/{intent_session.rs, spatial_lens/inspector_edit.rs}` に `EditAttachComponent` / `EditDetachComponent` / `EditSetComponentEnabled` / `EditSetField(component_id)` を署名送信し、`PendingEditOverlay::push` する経路が未配線。
- **やること**:
  1. `protocol/proto/edit.proto`: `EditSetField` に `uint64 component_id = 5;` を additive 追加（`0` = ノード、`>0` = コンポーネント）。
  2. `client/host-server/src/{live_edit.rs, edit.rs}`: `component_id > 0` のとき `SceneStore::component(component_id)` の所有者に対して `SoftLease` 検証 → `FieldSpec` 検証 → `CrdtOp::SetComponentProperty` を適用（LWW / 32B CAS 規約を適用）。
  3. `client/app/src/bus/edit.rs`: `f.component_id > 0` の `EditCommit` を `CrdtOp::SetComponentProperty` としてクライアント `SceneStoreSnapshot` へ適用。
  4. `client/app/src/{intent_session.rs, spatial_lens/inspector_edit.rs}`: Attach / Detach / SetEnabled / SetComponentField / SetNodeField の署名送信＋`pending_edits.push(op_id, ..)` を実装。
- **DoD**:
  - 同種 2 Light の片方だけ `LIGHT_RANGE` を変更する `EditProposal` → `EditCommit` → クライアントミラー反映が独立して収束するテスト Green。
  - Reject 時に `pending_edits.remove(op_id)` で自動ロールバックされるテスト Green。

---

### S7: Inspector 純粋 Lens 実結線 ＋ 旧二重 SSoT 撤去 ＋ `FrameLightsPacker` 描画直結

- **現状の抜け漏れ**:
  - `client/app/src/spatial_lens/extract.rs:269,275` に旧 `local_entities` と `live_mat_light` が残存し、`pack_personal_lens_with_frame` が `_frame` を無視して旧 `pack_personal_lens` を呼んでいる。
  - `frame_view.rs` の `flatten_scene_hierarchy` / `resolve_component_field` / `resolve_node_name` / `resolve_node_active` が単体テストからしか呼ばれていない。
  - `client/app/src/surface/desktop/mod.rs:423` が旧 `self.scene.apply_live_material_light(&lens.live_mat_light)` を呼んでおり、`client/app/src/scene.rs:3493` に `shared.world.lock()` が残っている。
- **やること**:
  1. `client/app/src/spatial_lens/extract.rs`:
     - `local_entities` / `LocalEntityInspectorState` / `live_mat_light` / `LiveMaterialLightState` / `selected_row` を完全撤去し、`selected_entity_id` に一本化。
     - Hierarchy ペインを `flatten_scene_hierarchy(&frame.scene)`（`scene_rev` 変化時のみキャッシュ更新）へ接続。
     - Inspector ペインを `frame.scene.entity_components(eid)` × `ComponentSpec::fields` × `resolve_component_field`（`Draft → Pending → Published → Default`）へ接続。
     - クリック・ドラッグ・離し Commit を構造化 `binding_id`（`binding.rs`）の汎用デコード 1 本へ集約し、S6 の送信経路へ繋ぐ。
  2. `client/app/src/{surface/desktop/mod.rs, scene.rs}`:
     - 1 描画フレーム冒頭で `FrameViewPair` を 1 回だけ生成し、Lens と 3D 描画の両方へ渡す。
     - `apply_live_material_light`（および `shared.world.lock()` によるライト座標取得）を撤去し、`FrameLightsPacker::pack_from_frame(&frame)`＋`SceneStore` 由来マテリアル適用へ置換。
- **DoD**:
  - `client/app` 全体から `local_entities` / `live_mat_light` / `apply_live_material_light` / ライト収集での `shared.world.lock()` が 0 件になること。
  - 同一フレーム内で Hierarchy・Inspector・ライト描画が同一 `Arc<SceneStore>` を読むこと。
  - 全 `spatial_lens::` テストおよび E2E Green。

---

### S8: Late Join `RoomSnapshot` ワイヤ ＋ Save コンポーネント永続化 ＋ Rot/Scale 確定 Commit

- **現状の抜け漏れ**:
  - `RoomSnapshot::from_scene_store` / `to_scene_store`（`client/shared-sim/src/scene_store/room_snapshot.rs`）がホストの `…/snapshot` 応答およびクライアントの `fetch_snapshot` 受信に繋がっていない。
  - `client/host-server/src/edit.rs:699` の `save_patches_from_ledger` と `world-server` の canonical scene 保存がノード単位の既存フィールドのみで、コンポーネント（Material / Light 等）を永続化していない。
  - `edit_field_id::ROT_QUAT` / `SCALE_{X,Y,Z}` の確定 Commit を `host-server/src/{edit.rs, sim/}` で受理・適用する経路が未実装（現状は `…/scrub` の 200ms 揮発プレビューのみで、手を離すと元に戻る）。
- **やること**:
  1. **Late Join / ギャップ復旧**: ホストの `…/snapshot`（または専用 `…/scene_snapshot`）へ `RoomSnapshot` 相当の疎シーンペイロードを載せ、クライアント `fetch_snapshot` 受信時に `SceneStoreSnapshot::replace_from_room_snapshot` で差し替える（必要に応じ `PROTOCOL_PIN` 更新）。
  2. **Save 永続化（x00b8 拡張）**: `save_patches_from_ledger` と `world-server` の保存スキーマにコンポーネント一覧＋プロパティを含め、ルーム再生成時の Manifest/初期シードで復元する。
  3. **Rot / Scale 確定 Commit**: `host-server/src/{edit.rs, live_edit.rs, sim/}` で `ROT_QUAT` / `SCALE_{X,Y,Z}` の `EditSetField` を受理し、`SoftLease` 検証後に物理/Epoch へ `teleport: true` 相当で確定適用。クライアント UI ドラッグ中 `…/scrub` → 手放し `…/edit` を接続。
- **DoD**:
  - Late Join ピアと既存ピアの `SceneStore`（ノード＋複数コンポーネント＋プロパティ）が完全一致する結合テスト Green。
  - コンポーネント付きシーンを Save → 再ロードしても全プロパティが復元されるテスト Green。
  - Rot / Scale ドラッグ → 離し Commit → TTL 経過後も姿勢が維持されるテスト Green。

---

## P1（高優先）— 複数人で安心して共同創作できる必須体験

### S9: 共同編集 Undo / Redo（選択的 32B CAS 結線）＋ 編集権限（RBAC / Lock）ゲート

- **現状の抜け漏れ**:
  - ハイブリッド規約（§6.1）の 32B CAS モードはホストに実装済みだが、クライアント側の Undo/Redo スタックから `expected_value_hash` (32B) 付き逆操作を送る配線が無い。
  - `SoftLease`（2 秒の衝突回避）とは別に、「誰が編集できるか（Host / Co-Editor / Guest View-only）」「オブジェクトの保護ロック（Freeze / Protect）」を強制する門番が `host-server/src/edit.rs` に無い。
- **やること**:
  1. クライアントに軽量ローカル Undo/Redo スタックを実装し、通常編集の確定時に逆操作＋適用後ハッシュを記録。Undo 実行時は `expected_value_hash = 32B` で送出し、他人が後から編集していた場合は `STALE_PRECONDITION` で安全に拒否・通知する。
  2. `host-server/src/edit.rs` のゲート段に Room Token `role` / Co-Editor 許可リストによる編集認可チェックを追加（認証・認可の fail-closed 維持）。
  3. ノード／コンポーネント単位の保護フラグ（ロック中は所有権者／ホスト以外編集不可）をレジストリ＋ホスト検疫へ追加。
- **DoD**:
  - 自分の編集の Undo は成功し、他人が後から上書きした値への Undo は `STALE_PRECONDITION` で拒否されるテスト Green。
  - View-only ゲストの `EditProposal` がホストで fail-closed 拒否されるテスト Green。

---

### S10: OpenXR 両手レーザー結線 ＋ 共同編集プレゼンス（Co-editing Awareness）

- **現状の抜け漏れ**:
  - Inspector 操作（ホバー・クリック・ドラッグ・テキスト入力）が `client/app/src/surface/desktop/mod.rs` に閉じており、OpenXR（HMD 内）の両手レーザーから同じ純粋 Lens を操作できない。
  - 他ピアがどの Entity を選択・編集中かが 3D 空間で視認できず、共同創作時の状況認識が弱い。
- **やること**:
  1. `surface/desktop/mod.rs` の Spatial Lens 入力処理をデバイス非依存のコントローラへ抽出し、`surface/xr/` の左右ハンドレーザー＋トリガー＋仮想キーボードから同一経路で操作できるようにする。
  2. `SoftLease` 保持・選択中 Entity 情報を軽量プレゼンスとして表示し、3D 空間のアウトライン色／レーザー終端で「誰が今どこを触っているか」を可視化する。
- **DoD**:
  - Desktop / OpenXR の双方が同一の `SpatialLensState` 操作 API を経由すること。
  - 他ピアの `SoftLease` 取得中に 3D アウトライン・Inspector の `LK` 表示が連動すること。

---

## P2（中優先）— 本格的な VR 創作ワークフローへの拡張 & DX 改善

### S11: 参照型（`EntityRef` / `ComponentRef`）＋ サブツリー複製（Duplicate / Prefab）と ID リマップ

- **現状の抜け漏れ**:
  - `PropValue` に他 Entity / Component を指す参照型がなく、「スイッチ → ライト」等の連動や、ライト付きオブジェクトの親子丸ごと複製・インベントリ保存（Prefab 化）ができない。
- **やること**:
  1. `PropValue` に `EntityRef(EntityId)` / `ComponentRef(ComponentId)` を追加（`FieldSpec` とワイヤエンコード含む）。
  2. サブツリー複製（Duplicate）およびインベントリ保存／スポーン時に、サブツリー内の全 `EntityId` / `ComponentId` を新 ID へ決定論的にリマップしつつ、サブツリー内部の参照は新 ID へ書き換え・外部参照は維持（またはクリア）するリマッパを `shared-sim` に実装。
- **DoD**:
  - 親子＋複数コンポーネント＋相互参照を持つサブツリーを複製したとき、複製元の参照を壊さず複製先の内部参照が自己完結する単体テスト Green。

---

### DX-1（並行改善）: Windows ローカルでの `client` クレートビルド・テスト環境整備

- **現状の抜け漏れ**:
  - Windows 開発機で `opusic-sys` が `cmake` を要求するため `cargo test -p client` がローカル実行できず、UI 修正のたびに Linux CI 待ちが発生している。
- **やること**:
  - `client/app/Cargo.toml` の音声依存をデフォルト有効の Cargo feature（例: `voice`）として切り出し、`--no-default-features` で `spatial_lens` / `lighting` / `bus` の単体テストを `cmake` なしでローカル実行可能にする（あるいは開発セットアップ手順へ `cmake` 導入を明記）。
- **DoD**:
  - Windows ローカルで `cargo test -p client --no-default-features`（または `cmake` 同梱環境）が数秒で全緑通過すること。
