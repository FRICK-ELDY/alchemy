# Alchemy メモ — Scene Store × Sim Arena 準拠インスペクター設計

* **種別**: `memo/` 設計提案（正本ではない。実装着手時に縦スライスへ切り出す）
* **日付**: 2026-12-10
* **関連**: [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md)（品質本線正本） · [`../alchemy_zero_base_spatial_ui_lens_uix_architecture.md`](../alchemy_zero_base_spatial_ui_lens_uix_architecture.md)（Spatial Lens 思想） · [`lighting-materials-dual-ast.md`](lighting-materials-dual-ast.md)（旧 C-0〜C-5 計画の統合元） · [`../feel_edit_experience.md`](../feel_edit_experience.md)
* **目的**: MVCC の世代分離から着想を得た **Scene Store（疎 SSoT / Ring 1）× Sim Arena（密 SSoT / Ring 2）× Spatial Lens（純粋な光学レンズ / Ring 3）** の強みを一切損なわずに、Resonite 相当の複数コンポーネント編集・リアルタイム共同編集・Undo・Late Join 収束を実現するインスペクター設計を定義する。
* **前提決定**:
  1. **旧 C-0 の延長は停止**し、クライアント側への `SceneStore` ミラー導入と Inspector の純粋 Lens 化を先行させる。
  2. **コンポーネント多重度**: 1 Entity（Slot）に同種コンポーネントを複数 Attach 可能とする（`SceneStore` に第一級 `ComponentId` を導入）。
  3. **競合解決モデル**: **ハイブリッド方式** — 通常のプロパティ編集は `SoftLease` ＋ Property-level LWW、構造操作（`Reparent` / `Detach`）および明示的 Undo のみ前提条件 CAS を適用する。

---

## 1. 背景：なぜ旧 I-1 / C-0 の延長を止めるのか

現行の空間インスペクターには、そのまま残すべき強い土台がある一方で、I-1〜C-0 でクライアント側に増えた状態管理が `scene_store_sim_arena.md` の基本契約と食い違い始めていた。

### 1.1 維持すべき強み（壊さない資産）

- **Spatial Lens（光学レンズ）＋ Zero-String `DirectNumber`**：UI を 3D Slot 化せず、1 パネル = 1 板として GPU にパックする構造（`client/app/src/spatial_lens/`）。
- **密 Transform の 2 系統分離**：ドラッグ中は揮発ストリーム（`…/scrub`）＋ローカル予測（`PendingLocalGate`）、手放し時だけ `…/edit` で 1 回 Commit する設計（`inspector_edit.rs` / `host-server/src/scrub.rs`）。
- **データ駆動ウィジェット器**：`property_schema.rs` のゼロアロケーション描画（`Float` / `Vec3` / `Color` / `Bool` / `Enum`）および I-1 の 2 ペインレイアウト。

### 1.2 解消すべき構造的ズレ（現状の 5 つの問題）

| # | 現行コードの箇所 | 起きていた問題 | Scene Store × Sim Arena との衝突 |
|:---|:---|:---|:---|
| 1 | `extract.rs` (`local_entities`, `live_mat_light`) / `scene.rs` (`entity_mat_light`) | `client/app` に `SceneStore` が存在せず、疎状態が UI 構造体と別 `HashMap` の **3 箇所に分裂** | 「疎 SSoT は `shared-sim::scene_store` に一本化・並存禁止」「UI はデータを所有しないレンズ」に違反 |
| 2 | `extract.rs:691-719`, `desktop/mod.rs:1588-1654`, `bus/edit.rs:108-129` | クリック／ドラッグ時に `live_mat_light` を直書きし、Reject 時のロールバックが無い。未編集 Entity へ切替時に前の値が残留して描画まで乗っ取る | MVCC 的な「確定（Published）非汚染・Draft オーバーレイ分離」が POS 以外で崩壊 |
| 3 | `extract.rs:101-103` | `Rotation` / `Scale` が `EpochSheet` ではなく UI ローカル `HashMap` に置かれ、`Active` / Components も `SimArena` ビットマスクと無関係 | 疎（Scene Store）× 密（Sim Arena）の二層分離と逆行 |
| 4 | `extract.rs:303` (`selected_row`), `build_lens_view`, `scene.rs:3421` | 選択キーが実行面の一時添字 `row_id`。1 フレーム中に `arc-swap` を複数回ロードし、ライト位置は旧 `shared.world.lock()`（Mutex）から取得 | フリーリスト再利用・3 層 ID 移行に脆弱。1 フレーム内の Snapshot Isolation とロックフリー読取が崩れる |
| 5 | `extract.rs:137-148`, `892-990` | `expected_value_hash` のためホスト `live_edit.rs` とクライアントの未設定デフォルト値を暗黙一致させる必要があり、`INSPECT_FIELD_*` ハードコード分岐で同種コンポーネント複数 Attach も不可 | フィールド追加のたびに 5〜6 箇所を同時修正する構造になり、C-1〜C-5 で破綻する |

---

## 2. 設計の第一原理（Non-Negotiables）

本設計では、Scene Store × Sim Arena の利点を最大化するため以下 6 点を非交渉ルールとする。

1. **SSoT の単一化（クライアントも `shared-sim::scene_store::SceneStore` をそのまま使う）**
   - `shared-sim::scene_store` は純粋 Rust・スレッド非依存・`#![forbid(unsafe_code)]` である。ホスト（`LiveEditLedger`）だけでなく、クライアント（`client/app`）も同じ `SceneStore` を Read-Only ミラー（`shared-sim` 側に設ける `SceneStoreSnapshot` ＝ `arc-swap` ラッパー、`EpochSnapshotPair` と対称）として保持する。これにより `client/app/Cargo.toml` への依存追加も不要になる。
   - `SpatialLensState` はシーンデータを一切所有しない。
2. **MVCC 世代一貫性（1 フレーム 1 回凍結ロード）**
   - クライアントの 1 描画フレーム先頭で、密実行面（`DisplayFrame`）と疎構造面（`Arc<SceneStore>`）を **各 1 回だけロックフリーにロードして凍結（`FrameViewPair`）** する。
   - Hierarchy、Inspector、GPU ライト収集（`FrameLightsPacker`）、Material 適用のすべてが、そのフレーム中は同一の凍結スナップショットを読む。
3. **Published 非汚染（Committed + Draft + PendingOps の 3 層合成）**
   - 確定済み `Arc<SceneStore>` および `EpochSnapshotPair` は UI から絶対に書き換えない。
   - ユーザーがドラッグ中・入力中の値は `InspectorDraft`、送信済みで `EditCommit` 待ちの操作は `PendingOps` に置き、描画直前に `Committed` 上へ重ねて読む。
   - ホストから Reject が返れば該当 `PendingOps` を捨てるだけで、UI も GPU 描画も 1 フレームで確定状態へ自動ロールバックされる。
4. **主キーは Ring 1 の `EntityId`（将来 `StableUuid`）**
   - 選択対象・SoftLease 表示・Draft・Undo の主キーはすべて `EntityId` とし、実行面の行添字（`row_id` / `LocalSlotId`）は描画・Pose 参照の直前に解決する。
5. **単一レジストリ駆動（定義 vs 実行の分離）**
   - 依存方向（`host-server` / `app` → `shared-sim` → `protocol`）に従い、ワイヤ ID・プリミティブエンコーダは `alchemy-protocol`、`ComponentKind` とフィールド定義（型・値域・デフォルト `PropValue`・`SimArena` サマリビット写像）は **`alchemy-shared-sim`** の単一レジストリへ集約し、ホスト検疫とクライアント UI の双方が同じ定義を参照する。
6. **非交渉の実装制約を破らない**
   - `#![forbid(unsafe_code)]`、新規外部クレート追加なし（人承認なし）、認証・署名・ManifestSeal・SoftLease の弱体化禁止、ホットパスでの毎フレーム文字列／ヒープ確保ゼロを維持する。

---

## 3. 全体アーキテクチャとデータフロー

```mermaid
flowchart TB
    classDef host fill:#5c4d7a,stroke:#c4b5fd,stroke-width:2px,color:#fff
    classDef store fill:#005f73,stroke:#94d2bd,stroke-width:2px,color:#fff
    classDef arena fill:#9b2226,stroke:#f4a261,stroke-width:2px,color:#fff
    classDef client fill:#1b4332,stroke:#74c69d,stroke-width:2px,color:#fff
    classDef draft fill:#b7410e,stroke:#ffd8a8,stroke-width:2px,color:#fff

    subgraph HostSide["Host Authority (client/host-server)"]
        direction TB
        EditGate["操作検疫ゲート (edit.rs)<br/>・Ed25519 / Room Token sub → actor_id<br/>・FieldSpec レジストリ値域検証<br/>・SoftLease + ハイブリッド LWW/CAS"]:::host
        HostLedger["LiveEditLedger facade<br/>→ shared-sim::SceneStore (疎 SSoT)<br/>・scene_rev 採番 / Save fold"]:::store
        SimTick["Ring 2: SimArena / EpochSheet (60Hz 密 SSoT)<br/>・SimPatch Drain (Transform / サマリ bitmask)<br/>・ScrubOverlay 揮発合成"]:::arena
        EditGate --> HostLedger
        HostLedger -->|"SimPatch (Allocate/SetParent/Bits/Transform)"| SimTick
    end

    subgraph Wire["Zenoh 2 系統トランスポート (Room 鍵 AEAD)"]
        direction LR
        RelEdit["確定レーン: …/edit<br/>EditProposal → EditCommit (scene_rev)<br/>欠落/LateJoin → RoomSnapshot"]:::store
        VolScrub["揮発レーン: …/scrub & RenderFrame (30Hz)<br/>ドラッグ中 Pose プレビュー (CRDT 非経由)"]:::arena
    end

    subgraph ClientReplica["Client Read-Only Replicas (Single-Writer Publish)"]
        direction LR
        ClientScene["ArcSwap&lt;SceneStore&gt;<br/>・EditCommit / RoomSnapshot 適用<br/>・読取側ロック待ちゼロ"]:::store
        ClientEpoch["EpochSnapshotPair (Prev/Published)<br/>→ DisplayFrame (1フレーム凍結)"]:::arena
    end

    subgraph ClientOverlay["Client Uncommitted Overlay (Published 非汚染)"]
        direction LR
        Draft["InspectorDraft<br/>・ドラッグ中 / テキスト入力中<br/>・POS/ROT/SCALE は PendingLocalGate 併用"]:::draft
        Pending["PendingEditOps (op_id → 未確定変更)<br/>・Accept / Reject 到着で即回収<br/>・Reject 時は破棄＝自動ロールバック"]:::draft
    end

    subgraph ClientConsumers["Client Ring 3 Consumers (1フレーム同一世代読取)"]
        direction LR
        Freeze["FrameViewPair (フレーム先頭1回凍結)<br/>Arc&lt;DisplayFrame&gt; + Arc&lt;SceneStore&gt;"]:::client
        Lens["SpatialLens (純粋ビュー)<br/>・Hierarchy: SceneStore 親子木<br/>・Inspector: 合成値 → 構造化 binding_id"]:::client
        GpuPack["GPU パッカ (ゼロアロケーション)<br/>・FrameLightsPacker (DisplayFrame TRS × Light)<br/>・Per-Entity Material Uniform"]:::client
        Freeze --> Lens
        Freeze --> GpuPack
        Draft --> Lens
        Pending --> Lens
        Draft --> GpuPack
        Pending --> GpuPack
    end

    HostLedger -->|"EditCommit / RoomSnapshot"| RelEdit --> ClientScene
    SimTick -->|"RenderFrame / …/snapshot"| VolScrub --> ClientEpoch
    ClientScene -->|"load_full() 1回/frame"| Freeze
    ClientEpoch -->|"display_frame_snapshot()"| Freeze
    Lens -->|"ドラッグ中 30Hz 揮発"| VolScrub --> SimTick
    Lens -->|"離し / クリック Commit"| RelEdit --> EditGate
```

---

## 4. データ配置契約（Scene Store vs Sim Arena vs UI Local）

「どのデータがどの層の SSoT に属するか」を固定し、二重管理を禁止する。

| データ種別 | SSoT 層 | 格納先 | 同期経路 | 備考 |
|:---|:---|:---|:---|:---|
| 親子関係（`parent`） | **Scene Store (Ring 1)** | `SceneStore::nodes` | `…/edit` (`EditReparent`) | Hierarchy の正本。`SimPatch::SetParent` で実行面へ伝播 |
| エンティティ `Name` / `Active` | **Scene Store (Ring 1)** | `SceneStore::nodes` | `…/edit` (`SetNodeProp`) | `Active` は `SimPatch::SetEnabledBits` 経由で実行面へも反映 |
| コンポーネント実体・有効状態・各プロパティ（Material / Light / 将来 Dual-AST 等） | **Scene Store (Ring 1)** | `SceneStore::components` (`ComponentRecord`) | `…/edit` (`Attach` / `Detach` / `SetComponentProp`) | 同種複数可。有効有無の集約結果を `SimArena` ビットマスクへ投影 |
| 個人別 Undo / Redo スタック | **Scene Store 周辺 (Ring 1)** | `SlotUndoStack`（拡張） | 逆操作を新規 `EditProposal`（CAS 付）として送信 | 他人編集の無言上書き防止のため前提条件付き |
| `Position` / `Rotation` / `Scale` | **Sim Arena (Ring 2)** | `EpochSheet` → `SimArena` 3 面 SoA | ドラッグ中 `…/scrub`、確定時 `…/edit` → `SimPatch::SetLocalTransform` | **UI ローカルに `rotation_deg` / `scale` を持たない** |
| `attached_masks` / `enabled_masks` | **Sim Arena (Ring 2 投影)** | `SimArena` durable カラム | `SceneStore` 変更時に `SimPatch::SetAttachedBits` / `SetEnabledBits` | 「種別ごとに 1 つ以上有効か」の **O(1) サマリビット** |
| 物理掴み権威 | **Sim Arena (Ring 2)** | `holder_slot` / `STATE_IS_GRABBED` | Intent / `RenderFrame` | `SoftLease` とは別 SSoT。掴み中は `…/scrub` を破棄 |
| パネル表示・姿勢・スクロール・選択 ID・折りたたみ・入力中 Draft | **UI Local (Ring 3)** | `SpatialLensState` | ローカルのみ（将来 WorldRoot 共有 Lens 時のみメタ 32B を同期） | `selected_entity_id: Option<EntityId>`, `collapsed: HashSet<ComponentId>`, `draft: Option<InspectorDraft>` のみ |

### 現行コードの棚卸し（残すもの / 撤去するもの）

| 現行シンボル | 場所 | 扱い | 理由 |
|:---|:---|:---|:---|
| `LocalEntityInspectorState` / `local_entities` | `spatial_lens/extract.rs` | **廃止** | Name/Active/Components は `SceneStore`、Rot/Scale は `EpochSheet`/`SimArena` へ移管 |
| `LiveMaterialLightState` / `live_mat_light` | `spatial_lens/extract.rs` | **廃止** | 単一グローバル共有のため複数 Entity / 複数コンポーネントと両立不可 |
| `SharedState::entity_mat_light` | `client/app/src/scene.rs`, `bus/edit.rs` | **廃止** | `SharedState::scene_store: ArcSwap<SceneStore>` に統合 |
| `SpatialLensState::selected_row` | `spatial_lens/extract.rs` | **`selected_entity_id` へ置換** | 実行面一時添字ではなく Ring 1 の安定 ID を主キーにする |
| `property_schema.rs` (`PropertyKind`, `emit_schema_rows`) | `spatial_lens/property_schema.rs` | **維持・拡張** | ゼロアロケーション描画の器として再利用し、`FieldSpec` と接続 |
| `inspector_edit.rs`（`…/scrub` + POS 離し Commit） | `spatial_lens/inspector_edit.rs` | **維持・拡張** | Pos/Rot/Scale の揮発＋Commit 基盤としてそのまま活かす |

---

## 5. 第一級コンポーネントモデル（複数同種 Attach × Sim Arena サマリビット）

### 5.1 なぜ `prop_key: u32` ビットパックを採用しないか

1 Entity に同種コンポーネントを複数 Attach する場合、`NodeRecord.props: HashMap<u32, LwwValue>` に `(instance_id, field_id)` を無理やりビットパックすると以下で破綻する。

1. **同時 Attach 衝突**：2 人が同時に `+ Light` を押したとき、狭いビット幅ではインスタンス ID が衝突する。
2. **Detach 後の LWW 残骸**：同じスロット番号へ再 Attach すると、過去コンポーネントの古いフィールド LWW タイムスタンプが残り、初期値設定が `RejectedStale` で弾かれるか、削除前の値がゾンビ復活する。
3. **将来の拡張限界**：Dual-AST カスタムシェーダーのパラメータや多様なコンポーネント種別が増えたとき `u32` が枯渇する。

したがって、`SceneStore` 内に **第一級の `ComponentId` と `ComponentRecord`** を設ける。

### 5.2 コア Rust 型契約（`client/shared-sim/src/scene_store/`）

```rust
#![forbid(unsafe_code)]

/// コンポーネント種別（固定レジストリ；未検証スクリプトの動的実行は扱わない）
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Material = 1,
    Light = 2,
    // 将来: Collider, Grabbable, AudioSource, DualAstMaterial 等
}

/// 全ピア間で一意なコンポーネントインスタンス ID。
/// 0 は予約（無効）。
/// - クライアント提案時: 0（ホスト採番）または `(actor_id_lo32 << 32) | client_op_seq` による衝突回避。
/// - 新規 Attach ごとに必ず単調増加の新 ID を発行し、過去 ID を再利用しない。
pub type ComponentId = u64;

/// 1 つのコンポーネントインスタンス（Scene Store 疎 SSoT）
#[derive(Clone, Debug)]
pub struct ComponentRecord {
    pub id: ComponentId,
    pub owner: EntityId,
    pub kind: ComponentKind,
    /// Attach / Detach の LWW 状態（false = 論理削除 tombstone）
    pub attached: bool,
    pub attach_ts: OpTimestamp,
    /// コンポーネント単体の Enabled トグル（Resonite 流）
    pub enabled: bool,
    pub enabled_ts: OpTimestamp,
    /// フィールド ID (FieldSpec::field_id) → Property-level LWW 値
    pub props: HashMap<u32, LwwValue>,
}
```

#### `SceneStore` 側の保持構造と保証

- `components: SparseSet<ComponentRecord>`（キーを `ComponentId` へ対応させた疎セット、または `HashMap<ComponentId, u32>` + dense `Vec<ComponentRecord>` — 現行 `SparseSet` と同じく実体数比例のメモリ）。
- `NodeRecord` 側に `component_ids: Vec<ComponentId>`（当該 Entity に紐づくコンポーネント ID の決定論的表示順リスト；Attach 順を保持）。
- **Detach のセマンティクス**：
  - `DetachComponent { ts, component_id }` は `record.attached = false`（`ts > record.attach_ts` で適用）とする論理削除（tombstone）を基本とし、GC（`TrashStore` と同型の TTL / Save クリア）で物理回収する。
  - 新規 `AttachComponent` は **常に新しい `ComponentId`** を割り当てるため、過去に Detach したコンポーネントの `props` LWW 履歴と原理的に一切干渉しない。
- **Node 削除（`move_to_trash_sparse` / `remove_node_sparse`）との連動**：
  - 親 Entity が Trash へ移動してもコンポーネントレコードは保持し、Entity の Undo 復元時にコンポーネントごと復元できる。Trash GC によるハード削除時に、その Entity の全 `ComponentRecord` を一括回収する。

### 5.3 `SimArena` 2 層ビットマスクとの境界契約（重要）

`scene_store_sim_arena.md` §4.2 の `SimArena` は 60Hz ホットパス高速化のために `attached_masks: Vec<u64>` / `enabled_masks: Vec<u64>` を持つ。複数同種コンポーネントと両立させるため、以下の **集約サマリ契約** を明文化する。

- `ComponentKind` のうち 60Hz 実行面（物理・描画カリング・Observer）が知る必要がある種別は、既存の `COMP_*` ビット（`COMP_MESH_RENDER`, `COMP_COLLIDER`, `COMP_GRABBABLE`, `COMP_RIGID_BODY` 等）へ写像する。
- `SimArena` 側のビットは **「その Entity に、該当 `ComponentKind` のコンポーネントが 1 つ以上 Attach（/ かつノード Active ＆ コンポーネント Enabled）されているか」の論理和（サマリビット）** とする。
- `SceneStore` 上で `AttachComponent` / `DetachComponent` / `SetComponentEnabled` / ノード `Active` が適用された瞬間、`SceneStore` 自身がその Entity の当該 `ComponentKind` の件数を再集計し、**ビットが反転したときだけ** `SimPatch::SetAttachedBits` / `SimPatch::SetEnabledBits` を生成して Ring 2 へ流す。
- これにより、**Resonite 流の複数コンポーネント柔軟性（Ring 1）** と **60Hz ホットパスの O(1) ビットマスク走査・`bitmask edge Observer`（Ring 2）** を矛盾なく両立できる。

---

## 6. ハイブリッド競合解決モデル（SoftLease + LWW + 選択的 CAS）

### 6.1 操作種別ごとの競合解決マトリクス

| 操作種別 | SoftLease 検証 | LWW (`OpTimestamp`) | 前提条件 CAS (`expected_*`) | 理由 |
|:---|:---|:---|:---|:---|
| 通常プロパティ編集 (`SetNodeProp` / `SetComponentProp` / `SetComponentEnabled`) | **必須** | **必須**（ホスト採番単調 clock） | **なし**（`expected_value_hash` 空） | 連続スライダー・Enum 連打・Attach 直後の初期設定で不要な `STALE_PRECONDITION` を出さない。未設定デフォルト値の暗黙ハッシュ一致を完全廃止 |
| 密 Transform 確定 (`POS` / `ROT` / `SCALE` 離し Commit) | **必須** | 実行面へ即時適用 | **なし**（物理掴み `holder_slot` 優先） | 物理ドリフト中に離しても失敗させない。掴み中エンティティは物理権威が優先 |
| コンポーネント追加 (`AttachComponent`) | **必須** | **必須** | **なし** | 新規 `ComponentId` 発行のため他操作と衝突しない |
| 構造変更 (`Reparent` / `DetachComponent` / `Despawn`) | **必須** | **必須** | **必須**（`expected_parent` / 対象存在・`expected_attach_ts`） | 階層の意図しない破壊や二重削除を防止 |
| **明示的 Undo / Redo 適用** | **必須** | **必須**（新規最新 `ts` で逆操作を送出） | **必須**（`expected_value_hash` 32byte 指定） | **「自分が変えたあとに他人が編集した値」を Undo で無言破壊する事故を確実に防ぐ** |

### 6.2 `EditSetField.expected_value_hash` の解釈規約

既存の `protocol/proto/edit.proto` の `EditSetField.expected_value_hash` を活かしたまま後方互換を最小差分で整理できる。

- `expected_value_hash.is_empty()`（0 バイト）：**LWW モード** — ホストは `SoftLease` と値域検証だけを行い、`SceneStore` へ Property-level LWW 適用する。
- `expected_value_hash.len() == 32`：**CAS モード**（Undo 等） — ホストは現在値（未設定時は専用の定数センチネル `UNSET_FIELD_HASH`、デフォルト値のバイト列は使わない）と厳密比較し、不一致なら `edit_reject::STALE_PRECONDITION` を返す。
- 上記以外の長さ：`edit_reject::PAYLOAD` で fail-closed 拒否する。

この規約により、**「未設定デフォルト値のバイト列をホストとクライアントで暗黙一致させる」脆弱な結合が完全に消滅**する。

---

## 7. 単一レジストリ（`ComponentKind` / `FieldSpec`）と構造化 `binding_id`

### 7.1 単一レジストリの配置（6 箇所同時編集の廃止）

現在、1 フィールド追加するたびに `protocol/src/lib.rs`, `protocol/src/edit_field.rs`, `host-server/src/edit.rs`, `host-server/src/live_edit.rs`, `app/src/spatial_lens/extract.rs`, `app/src/bus/edit.rs` の 6 箇所を手動同期している。

クレート依存方向（`host-server` / `client/app` → `alchemy-shared-sim` → `alchemy-protocol`）に合わせ、ワイヤ定数・バイトエンコーダは `alchemy-protocol` に残し、`PropValue` や `SimArena` の `COMP_*` ビットまで束ねる **単一静的レジストリは `alchemy-shared-sim`**（例：`client/shared-sim/src/scene_store/registry.rs`）へ集約する。

```rust
/// フィールドの型・値域・デフォルト値・UI表現を 1 箇所で定義する単一仕様
pub struct FieldSpec {
    pub field_id: u32,
    pub label: &'static str,
    pub kind: FieldValueKind,   // Bool / U32Enum / F32Range / F32x3 / ColorRgba / Utf8Name / Blake3
    pub default_value: fn() -> PropValue,
    pub validate: fn(&PropValue) -> bool,
    pub wire_encode: fn(&PropValue) -> Vec<u8>,
    pub wire_decode: fn(&[u8]) -> Option<PropValue>,
}

pub struct ComponentSpec {
    pub kind: ComponentKind,
    pub title: &'static str,
    pub arena_summary_bit: Option<u64>, // 例: Some(COMP_COLLIDER) / None
    pub fields: &'static [FieldSpec],
}
```

- **ホスト検疫ゲート（`host-server/src/edit.rs`）**：`ComponentSpec::lookup(kind)` → `FieldSpec::lookup(field_id)` で `wire_decode` ＋ `validate` を 1 本の汎用関数で実行（フィールド別 `match` の羅列を全廃）。
- **クライアント UI（`spatial_lens/extract.rs`）**：`ComponentSpec.fields` をそのまま `property_schema::emit_schema_rows` へ流す（定義した `Emissive` / `Color` が UI から漏れ落ちる事故が構造的に起きなくなる）。
- **将来の Dual-AST（R5）**：ユーザー自作シェーダーの公開 Uniform も同じ `FieldSpec` の動的スライス表現へ写像すれば、そのまま同じ Inspector UI で編集可能になる。

### 7.2 構造化 `binding_id: u32`（同種複数コンポーネントの衝突解消）

静的定数 `INSPECT_FIELD_MAT_SHADER = 0x8000_0100` 等を廃止し、GPU ヒットテスト用の `binding_id: u32` を **ビット構造化** する。

| ビット範囲 | フィールド | 意味 |
|:---|:---|:---|
| bit 31 | `is_inspector` | `0` = Hierarchy 行（`1 + visible_row_index` → フレームの可視行表から `EntityId` を引く）、`1` = Inspector 要素 |
| bit 30..28 (3bit) | `section` | `0` = Chrome/Action（Close, Home, Attach Menu 等）、`1` = Slot 基本属性（Name, Active, Pos, Rot, Scale）、`2` = Component ヘッダ（Collapse / Enable / Remove）、`3` = Component フィールド |
| bit 27..16 (12bit) | `comp_slot` | 選択 Entity 内のコンポーネント表示順インデックス（最大 4096 個） |
| bit 15..4 (12bit) | `field_idx` | `ComponentSpec.fields` 内のインデックス（または Action ID） |
| bit 3..0 (4bit) | `sub_slot` | `Vec3` の軸（`0=X, 1=Y, 2=Z`）、`Color` のチャンネル（`0..3=R/G/B/A`）、Component ヘッダボタン種別（`0=Collapse, 1=Enabled, 2=Remove`） |

#### 効果
- 同じ Entity に `Light` を 3 つ、`Material` を 2 つ Attach しても `comp_slot` が異なるため `binding_id` が絶対に衝突しない。
- `handle_click` / ドラッグ開始 / ドラッグ更新 / 離し Commit は、`binding_id` を `(section, comp_slot, field_idx, sub_slot)` へデコードし、`FrameViewPair` の `ComponentRecord` と `FieldSpec` を参照する **1 本の汎用ロジック** に集約される。

---

## 8. クライアント `ArcSwap<SceneStore>` ミラー・Draft 分離・Late Join 契約

### 8.1 MVCC 的な「確定（Published）＋ Draft ＋ Pending」3 層合成

クライアントの `SharedState` は以下を保持する。

- **`scene_store: SceneStoreSnapshot`**（`alchemy-shared-sim::scene_store` に定義する `ArcSwap<SceneStore>` ラッパー。`EpochSnapshotPair` と対称なロックフリー出版境界。単一ライター：edit-commit / snapshot 適用スレッドのみ、読取側はロック待ちゼロ、`client/app` への新規クレート追加なし）
- **`pending_edits: Mutex<PendingEditOverlay>`**（クライアント自身が送信し、まだ `EditCommit` が戻っていない `op_id` 単位の未確定変更。数件しか入らない軽量テーブル）
- **`SpatialLensState::draft: Option<InspectorDraft>`**（現在ドラッグ中・キーボード入力中の 1 項目のみ）

UI や描画が `(entity_id, component_id, field_id)` の値を解決する優先順位は常に固定：

1. **`InspectorDraft`**（現在ユーザーが手で動かしている最中の値）
2. **`PendingEditOverlay`**（送信済み・ホスト応答待ちの最新値）
3. **`Arc<SceneStore>`**（ホスト確定済みの凍結スナップショット）
4. **`FieldSpec::default_value`**（未設定時の単一デフォルト）

#### Reject 時の自動ロールバック
- `bus/edit.rs` が `EditCommit { accepted: false, op_id, .. }` を受け取ったとき、`pending_edits.remove(op_id)` を呼ぶだけで、次のフレームから自動的に層 3（ホスト確定値）がそのまま見える。ロールバック専用コードや差分復元ロジックが一切不要になる。
- `accepted: true` のときは、`SceneStore` へ確定適用して `ArcSwap::store` で新世代を出版した直後に `pending_edits.remove(op_id)` を行う（世代の隙間・チラつきゼロ）。

### 8.2 1 フレーム凍結ペア（`FrameViewPair`）

1 描画フレームの冒頭で以下を 1 回だけ生成し、そのフレームの Hierarchy・Inspector・`FrameLightsPacker`・Material 適用すべてへ `&FrameViewPair` として渡す。

```rust
pub struct FrameViewPair {
    pub display: Arc<DisplayFrame>, // SimArena / EpochSheet 密スナップショット + alpha
    pub scene: Arc<SceneStore>,     // SceneStore 疎スナップショット
}
```

- 左ペイン（Hierarchy）と右ペイン（Inspector）と 3D 描画（ライト・マテリアル）が **100% 同一世代** を見る。
- `FrameLightsPacker` は `frame.scene` の全 `Light` コンポーネントを走査し、各 `owner: EntityId` のワールド座標・回転を `frame.display.poses.get(&owner)` からゼロアロケーション（ロックなし）で引く。旧 `shared.world.lock()` は撤去する。
- Hierarchy は `frame.scene` の親子木（`parent`）から直接構成し、トポロジ変更時（`scene_rev` 変化時）だけフラット表示キャッシュを更新する。

### 8.3 Late Join・`scene_rev` ギャップ復旧（`RoomSnapshot` 接続）

現状 `bus/edit.rs` は `scene_rev` ギャップ検知時に `fetch_snapshot`（`RenderFrame` スナップショット）を呼ぶが、疎プロパティやコンポーネントが載っていないため途中入室ピアは Material / Light / Name / Hierarchy を復元できない。

- 既存の `shared-sim::scene_store::RoomSnapshot` 枠（`room_snapshot.rs`）に `components: Vec<RoomSnapshotComponent>`（`component_id` 昇順ソートで決定論的）を追加する。
- ホストの `…/snapshot`（または `…/scene_snapshot`）応答へ `RoomSnapshot` 相当の疎シーンペイロードを含め、Late Join および `scene_rev` ギャップ時にクライアントの `ArcSwap<SceneStore>` を丸ごと差し替える。
- これにより、途中入室でもリシンクでも **ホストと全クライアントの `SceneStore` が完全に同型へ収束** する。

---

## 9. 密 Transform（Pos / Rot / Scale）の編集契約

`Position` / `Rotation` / `Scale` はすべて **Sim Arena（密実行面）の SSoT** であり、インスペクター上で同じ一貫した挙動にする。

- **読取**: `FrameViewPair.display.poses.get(&entity_id)`（または凍結 `EpochSheet` の `WorldTransformf64`）から直接読む。`Rotation` は表示時だけクォータニオン → オイラー角（deg）へ変換する（UI 側に独自保持しない。ドラッグ中のみ `InspectorDraft` に基準クォータニオン＋累積デルタを持ちジンバルロック暴れを防ぐ）。
- **ドラッグ中（揮発）**: `PendingLocalGate` へプレビュー姿勢を押し込み、30Hz 上限で `…/scrub` へ送信する（現行 `InspectorPosScrub` を additive フィールドで `rot` / `scale` へ拡張、または同系統の `InspectorTransformScrub` とする）。CRDT / `SoftLease` には一切触れない。
- **手放し時（確定）**: 変更された軸／成分だけを 1 つの `EditProposal`（`POS_*` / `ROT_*` / `SCALE_*` バッチ）で `…/edit` へ 1 回だけ Commit する。ホストは `SoftLease` を取得し、`SimPatch::SetLocalTransform { teleport: true, .. }` で実行面へ適用する。

---

## 10. 段階的実装ロードマップ（縦スライス分割）

旧 `lighting-materials-dual-ast.md` の C-0〜C-5 を本設計に沿って **S1〜S5** へ再編する。各スライスは **1 スライス ＝ 1 PR** で独立してテスト・マージできる粒度に切る。

| 順 | スライス | 主な対象ファイル | やること | DoD（完了条件・テスト） |
|:---|:---|:---|:---|:---|
| **S1** | **SceneStore 第一級 Component 基盤 ＋ 単一レジストリ ＋ ハイブリッド競合規約** | `protocol/src/{lib.rs, edit_field.rs}`, `client/shared-sim/src/scene_store/`, `client/host-server/src/{edit.rs, live_edit.rs}` | ・`ComponentKind` / `FieldSpec` 単一レジストリを導入<br>・`SceneStore` に `ComponentId` / `ComponentRecord`（複数同種 Attach・Detach tombstone・ノード削除連動）を追加<br>・`EditSetField` の `expected_value_hash` 空＝LWW / 32B＝CAS 規約へ統一<br>・ホスト `edit.rs` / `live_edit.rs` のハードコード値域検証をレジストリ参照へ置換 | ・複数同種コンポーネントの独立 LWW、Detach 後新規 Attach で旧値非復活、ハイブリッド LWW/CAS の単体テスト Green<br>・既存 `shared-sim` / `host-server` 全テスト Green |
| **S2** | **クライアント `SceneStoreSnapshot` ミラー ＋ Snapshot 収束** | `client/shared-sim/src/scene_store/`, `client/app/src/{scene.rs, bus/edit.rs, bus/frame/, main.rs}`, `protocol/proto/` | ・`shared-sim` に `SceneStoreSnapshot`（`ArcSwap<SceneStore>` ラッパー）を追加し、`SharedState` に `scene_store` と `pending_edits` を配線<br>・`EditCommit` 受信で `SceneStore` へ適用・出版、Reject で `pending_edits` 回収<br>・`RoomSnapshot` 経由で Late Join / ギャップ時の疎シーン復元を配線<br>・`SharedState::entity_mat_light` を廃止 | ・Accept でミラー更新、Reject で `pending_edits` 自動ロールバック、Late Join / ギャップ復旧でホストとクライアントの `SceneStore` が一致するテスト Green |
| **S3** | **Inspector 純粋 Lens 化 ＋ 構造化 `binding_id` ＋ Draft 層** | `client/app/src/spatial_lens/{extract.rs, property_schema.rs, inspector_edit.rs}`, `client/app/src/surface/desktop/mod.rs` | ・`FrameViewPair`（1 フレーム凍結）を導入し Hierarchy を `SceneStore` 親子木へ接続<br>・`selected_row` → `selected_entity_id` へ置換<br>・構造化 `binding_id` と汎用クリック／ドラッグ／Commit ハンドラへ刷新（`local_entities`, `live_mat_light` を廃止）<br>・`InspectorDraft` による Published 非汚染を実現 | ・未編集 Entity 切替時の値非残留、Reject 時の UI 即時ロールバック、同種 2 コンポーネントの独立操作、1 フレーム内世代一致、既存 `spatial_lens::` 全テスト Green |
| **S4** | **Transform（Pos/Rot/Scale）密実行面統一 ＋ `SimArena` サマリビットマスク接続** | `protocol/proto/scrub.proto`, `client/shared-sim/src/{scene_store/, sim_arena/}`, `client/host-server/src/scrub.rs`, `client/app/src/spatial_lens/` | ・Inspector の Rotation / Scale を `EpochSheet` 読取＋`PendingLocalGate`＋`…/scrub` 揮発＋離し Commit へ統一<br>・`SceneStore` コンポーネント増減・Enabled 変更時に `SimArena` の `attached_masks` / `enabled_masks` サマリビットを `SimPatch` 経由で同期 | ・Rot/Scale の揮発→Commit 往復、複数コンポーネント片方 Detach 時にサマリビット維持・全 Detach で 0 に落ちる単体テスト Green |
| **S5** | **Attach/Detach ワイヤ・Save 永続化・`FrameLightsPacker` 直結** | `protocol/proto/{edit.proto, scene_manifest.proto}`, `client/host-server/src/{edit.rs, room_token/}`, `client/app/src/{scene.rs, lighting.rs}` | ・`EditAttachComponent` / `EditDetachComponent` / `EditSetComponentEnabled` を `edit.proto` へ追加（`PROTOCOL_PIN` 更新含む）<br>・Save fold（x00b8 経路）へコンポーネント・プロパティを永続化<br>・`FrameLightsPacker` を `FrameViewPair`（`DisplayFrame` × `Arc<SceneStore>`）直結のゼロアロケーション多灯収集へ置換（`shared.world.lock()` 除去） | ・Attach/Detach LWW 収束、Save → Reload ラウンドトリップ、多灯収集（上限 32 灯・決定論・ゼロアロケーション）テスト Green |

**R2（主 Directional CSM 影）への接続**: S5 完了時点で `Light` コンポーネントの `cast_shadow` / `shadow_bias` 等は単一レジストリへフィールドを足すだけでホスト検疫・クライアント UI・Save・描画まで自動貫通する。

**S1〜S5 実装状況と後続ギャップ（2026-12-10）**:
- S1（PR [#601](https://github.com/FRICK-ELDY/alchemy/pull/601)）〜 S5（PR [#605](https://github.com/FRICK-ELDY/alchemy/pull/605)）のコア基盤・契約・単体テストは `main` へマージ済み。
- 実ランタイムへの最終結線・旧二重 SSoT 撤去・共同創作 VR プラットフォームとしての構造的抜け漏れ（**S6〜S11 + DX-1**）は、優先度順に [`co-creation-foundation-gaps.md`](co-creation-foundation-gaps.md) へ切り出して管理する。

---

## 11. 保証すること / 保証しないこと

| 保証すること | 保証しないこと（当面のスコープ外） |
|:---|:---|
| クライアント・ホスト双方で `shared-sim::scene_store::SceneStore` を唯一の疎 SSoT とし、UI 側に第二コピーを持たないこと | 未検証ユーザー定義スクリプトや任意カスタムコンポーネント型の動的ロード（固定 `ComponentKind` レジストリに限定） |
| 1 描画フレーム内の Hierarchy・Inspector・ライト/マテリアル描画が、ロック待ちゼロで同一の凍結世代（`FrameViewPair`）を読むこと | 過去 128 フレームのフル空間タイムトラベルや、Loro 等の汎用 CRDT ライブラリ導入 |
| 未確定の編集中プレビューが Published 面を汚染せず、ホスト Reject 時に自動的に確定状態へ戻ること | オフライン長期編集のマージや Git 級ブランチマージ UI |
| 1 Entity へ同種コンポーネントを複数 Attach しても ID・`binding_id`・LWW・`SimArena` サマリビットが破綻しないこと | XR Personal Lens の直接配線・Tear-Off（複数パネルの WorldRoot 同期） — 本基盤の上へ後続スライスで載せる |
| 通常編集の軽快さ（`SoftLease` + LWW）と、構造変更・Undo の安全性（選択的 CAS）を両立すること | 物理掴み（`holder_slot`）と `SoftLease` の統合（両者は引き続き独立 SSoT とする） |
