# Alchemy メモ — 複数人 VR 共同創作プラットフォーム 完成度引き上げ計画（S12〜S16 ＋ World Clone）

* **種別**: `memo/` 技術ギャップ棚卸し・次期実装計画（正本ではない。着手時に 1 スライス = 1 PR で進める）
* **日付**: 2026-12-11
* **前提**: [`co-creation-foundation-gaps.md`](co-creation-foundation-gaps.md) の **S6〜S11**（PR [#606](https://github.com/FRICK-ELDY/alchemy/pull/606)〜[#614](https://github.com/FRICK-ELDY/alchemy/pull/614)）が完了。Ring 1（疎 `SceneStore`）× Ring 2（密 `SimArena`）× Ring 3（純粋 `SpatialLens`）の骨格と、共同編集の基本ループが揃った状態。
* **目的**: S1〜S11 完了時点の実コードを再評価して見つかった**構造的な急所（Manifest 二重管理、Duplicate の永続化・途中入室断絶、物理 Grab と SoftLease の二重権威）**と**VR 創作体験の抜け漏れ**を整理し、用語の混同を防ぎながら次のスライス群を定義する。

---

## 0. 用語・責務の整理：「複製（Duplicate / Clone）」と「保存（Save）」の 3 概念

ここが最も混同しやすいため、責務・データ境界・対象レイヤーを最初に明確に分離する。

| 概念 | 対象単位 | 何が起きるか | 責務レイヤー | 現状（S11 時点） |
|:---|:---|:---|:---|:---|
| **① アイテム／サブツリー複製**<br>（In-World Duplicate） | ワールド内にある 1 つのオブジェクト（＋子孫＋コンポーネント） | 同じルーム内にもう 1 個コピーを増やす。内部の `EntityRef`/`ComponentRef` は新 ID へリマップされる | `shared-sim` + `host-server` + `client`（ライブ編集レーン `EditDuplicate`） | **実装済み（S11）**。ただし現在はセッションメモリ限定のため、**ワールド Save で消え、複製後の Late Joiner から見えない**（→ **S12 で解消**） |
| **② Prefab 保存／取り出し**<br>（Save to Drive / Inventory） | ワールド内にあるオブジェクト（＋子孫＋コンポーネント） | 「1 つの再利用可能なアセット（Prefab）」として個人の Drive / CAS へ保存し、**別ワールドへ持ち出せる** | `assets-server`（CAS / Drive）+ `client` + `host-server`（Spawn） | 単一 Mesh（`blake3`）の `Save` のみ実装済み。Box やライト付きサブツリーの Prefab 保存・展開は未実装（→ **S13**） |
| **③ ワールド丸ごと複製**<br>（World Clone / Template Fork） | ワールド全体（Canonical Scene＋全コンポーネント＋ルーム設定一式） | 既存ワールド（またはテンプレート）から**独立した別ワールド（新 `room_id`）**を丸ごと複製する | `world-server`（Room / Canonical Scene 複製 API）＋将来 Spatial VCS | **未実装**。インワールドの `EditDuplicate` とは別トラック（→ **W1**）として切り分けて設計する |

> **ポイント**:
> - S11 の `Duplicate` は **① アイテム／サブツリー複製** である。
> - S11 の急所として挙げた「Save で消える／Late Join で見えない」とは、ワールド複製のことではなく **「ワールド内で ① 複製して配置したアイテムが、ワールド保存（Room Save）や途中入室（Late Join）で消えてしまう」** という永続化・同期の穴を指す。

---

## 1. 優先度サマリ（S12〜S16 ＋ W1 ＋ DX-1）

| 優先度 | スライス | テーマ | 解消する急所・抜け漏れ |
|:---:|:---|:---|:---|
| **P0-1** | **S12** | Manifest 二重管理の解消 ＋ Duplicate の Save 永続化・Late Join・Handover 完全対応 | 複製アイテムが Room Save で消える／複製後の途中入室者に見えない・掴めない／形状が Manifest と SceneStore に二重管理 |
| **P0-2** | **DX-1** | Windows ローカル `client` クレートテスト環境整備（解決済み・手順化） | VS BuildTools 同梱 `cmake.exe` を PATH へ通し、短い `CARGO_TARGET_DIR` を使うことでローカル `cargo test -p client` が通ることを確認済み |
| **P1-1** | **S13** | ノード CRUD UI ＋ 構造 Undo/Redo ＋ サブツリー Prefab Drive 保存 ＋ バッチ Op | 空ノード・プリミティブ生成/削除/リネーム/Reparent UI が無い／Despawn・Reparent・Duplicate が Undo できない／サブツリーを Drive 保存できない |
| **P1-2** | **S14** | 物理 Grab × `SoftLease` 統合調停 ＋ VR 直接操作（3D Gizmo・両手スケール・スナップ・マルチ選択） | 誰かが掴んでいる最中に別ピアが Inspector 編集・削除できる／VR 内で 2D スライダーしか精密操作手段が無い |
| **P1-3** | **W1** | ワールド丸ごと複製（World Clone / Template Fork） | 既存ワールドや配布テンプレートを複製して自分のワールドとして編集・保存する導線が無い |
| **P2-1** | **S15** | `EntityRef`/`ComponentRef` レーザー参照バインド UI ＋ Dual-AST Kernel | 参照型を VR 内で繋ぐ UI が無い／スイッチ→ライト等のリアクティブ・ロジックを作れない |
| **P2-2** | **S16** | スケール・同期信頼性・安全予算（親子逆引き・増分 Op 再送・`op_chain_hash`・アセット LOD/VRAM 上限） | O(N) 走査のスパイク／Op 欠損時のフル Snapshot 取り直し／重い GLB でルーム全員が落ちるリスク |

---

## 2. 各スライスの詳細（現状の根拠・やること・DoD）

### S12（P0-1）: Manifest 二重管理の解消 ＋ In-World Duplicate の永続化・Late Join・Handover 完全対応

- **現状の急所（コード根拠）**:
  - `client/host-server/src/edit.rs`（`save_patches_from_ledger`）が `session_duplicate_ids` を除外しているため、**ワールド内で複製したアイテムが Room `Save` しても保存されず、再生成で消える**。
  - `client/host-server/src/main.rs:524`（`spawn_snapshot_queryable`）は `RenderFrame`（姿勢＋`RoomSnapshot`）を返すが、クライアントの描画形状・グラブ可否（`box_defs` / `scene_meshes`）は Manifest 由来のため、**アイテム複製後に途中入室（Late Join）したピアには複製アイテムが描画されず掴めない**（Host Handover の `sim_state` 復帰も同様）。
  - 原因は、形状・アセット参照（Box `half_extent` / `grabbable`、Mesh `blake3`）が Manifest と `SceneStore` の二重管理になっていること。
- **やること**:
  1. `ComponentKind` に形状・描画・操作の基礎コンポーネント（`MeshRenderer` / `BoxCollider` / `Grabbable` 等、もしくは `SceneStore` 上の統一ノード形状プロパティ）を導入し、クライアント描画と物理ボディ生成の SSoT を `SceneStore`（`RoomSnapshot` に含まれる）へ寄せる。
  2. `world-server` の canonical scene 保存（Room `Save`）で、ライブ複製によって増えたノード（新規 `entity_id`＋親＋形状＋全コンポーネント）を正式な canonical エントリとして永続化できるようにする（`session_duplicate_ids` の暫定除外を撤去）。
  3. Late Join（`…/snapshot`）および Host Handover（`…/sim_state`）において、複製済みアイテムが既存ピアと 100% 同じ形状・グラブ可否・コンポーネント状態で復元されるようにする。
- **DoD**:
  - アイテムを複製 → 別のピアが Late Join → 複製アイテムが即座に描画・グラブ可能である結合テスト Green。
  - アイテムを複製 → Room `Save` → ホスト再起動（再シード）→ 複製アイテム（親子＋コンポーネント＋内部参照含む）が復元されるテスト Green。

---

### DX-1（解決済み）: Windows ローカル `client` クレートテスト環境整備

- **原因判明**:
  - `cmake.exe` 自体は Visual Studio 18 BuildTools (`C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`) に同梱されていた。
  - ローカル失敗の主因は長い `CARGO_TARGET_DIR` による Windows 260 文字パス上限と PATH 未設定。短い `CARGO_TARGET_DIR`（例: `D:\github\frick\alchemy\client\target`）＋上記 `cmake` PATH 指定で `cargo test --manifest-path client/Cargo.toml -p client` がそのままローカル実行可能であることを確認済み。

---

### S13（P1-1）: ノード CRUD UI ＋ 構造 Undo/Redo ＋ サブツリー Prefab 保存 ＋ バッチ Op

- **現状の急所（コード根拠）**:
  - `client/app/src/spatial_lens/extract.rs:90`（`InspectorAction`）にノード生成・削除・リネーム・Reparent が無く、既存オブジェクトの編集しかできない。
  - `client/app/src/spatial_lens/undo_stack.rs:15` の通り、Undo/Redo の対象が `SetField` と Grab 解放 `POS` のみに限定されており、**Despawn・Reparent・Attach/Detach Component・Duplicate・Rot/Scale** を戻せない。
  - ラジアルメニューの `Save`（`surface/desktop/mod.rs:716`）は単一 Mesh の `blake3` 専用であり、ライト付きオブジェクトや親子サブツリーを **② Prefab として Drive へ保存** できない。
  - `EditProposal` が `POS` 3 軸バッチ以外は 1 op 単位のため、複数オブジェクトの一括操作を原子トランザクションにできない。
- **やること**:
  1. **ノード CRUD UI**: Spatial Lens / ラジアルから「Create Empty」「Create Primitive（Box / Sphere / Light）」「Rename」「Active トグル」「Delete（Trash 送り）」「Hierarchy 上での Reparent」を実行できるようにする。
  2. **構造 Undo/Redo 拡張**: `UndoRecord` に `Rot` / `Scale` / `Reparent` / `AttachComponent` / `DetachComponent` / `Despawn（Trash 復帰）` / `Duplicate（複製取消）` を追加し、ホスト側でも安全に検証・適用する。
  3. **サブツリー Prefab の Drive 保存 & Take Out**: `export_subtree_prefab` の出力を正規化シリアライズして `assets-server`（CAS / Drive）へ保存し、別ワールドで Take Out 時に `remap_subtree_prefab(..., ExternalRefPolicy::Clear)` で丸ごと展開できるようにする。
  4. **マルチ Op トランザクション枠**: `EditProposal` で複数ノードへの一括編集・一括削除を 1 `scene_rev` で原子適用できるバッチ検証枠を導入する。
- **DoD**:
  - 空ノード作成 → プリミティブ子ノード追加 → ライト付与 → Reparent → Prefab として Drive 保存 → 別ルームへ Take Out の一連がテスト Green。
  - Despawn / Reparent / Duplicate / Rot / Scale の Undo/Redo が他ピア編集と衝突時に安全拒否（または正常復元）されるテスト Green。

---

### S14（P1-2）: 物理 Grab × `SoftLease` 統合調停 ＋ VR 直接操作 UX

- **現状の急所（コード根拠）**:
  - `client/host-server/src/live_edit.rs:32` の非保証にある通り、物理 Grab（`holder_slot`）と構造編集ロック（`SoftLease`）が別 SSoT のまま。A さんが掴んで動かしている最中に B さんが Inspector から Reparent・Scale・Despawn を割り込ませられる。
  - 精密編集が浮遊パネルの 2D スライダーのみで、VR 空間での直接操作（Gizmo・両手スケール・スナップ・マルチ選択）が無い。
- **やること**:
  1. **Grab × `SoftLease` 統合**: 物理 Grab 開始時に当該エンティティ（およびサブツリー）へ `SoftLease` を連動取得／維持し、他ピアの Inspector 編集・Despawn・Reparent を `SOFT_LEASE` で一貫拒否する。親子同時 Grab の調停ルールも明文化・実装する。
  2. **3D Gizmo（移動・回転・スケール）**: 選択エンティティ上に 3 軸ハンドル／回転リング／スケールキューブを描画し、Desktop マウス・OpenXR レーザー双方から直接ドラッグ編集（ドラッグ中 `…/scrub` → 離し確定 Commit）。
  3. **VR 直接操作補助**: 両手掴みスケール＆回転、グリッド／角度スナップ、Local / World 座標系切替、複数選択（Multi-Select）による一括移動・複製・削除。
- **DoD**:
  - ピア A が Grab 中のエンティティ（およびその子孫）に対するピア B の `EditProposal` が `SOFT_LEASE` で拒否されるテスト Green。
  - 3D Gizmo ドラッグ → 離し Commit が Desktop / OpenXR 両経路で `…/scrub` と `…/edit` に正しく結線され、座標が収束するテスト Green。

---

### W1（P1-3・独立トラック）: ワールド丸ごと複製（World Clone / Template Fork）

- **位置づけ**: ① アイテム複製（`EditDuplicate`）や ② Prefab 保存（Drive）とは明確に別レイヤーの **「ワールド単位の複製」**。**ワールド内共同創作（S12〜）を詰めてから着手する**方針。
- **プロダクト方針（Alchemy の独自強み）**:
  - 自分のワールドの複製だけでなく、**「公開テンプレート（他人のワールドを Fork 可にするフラグ）」** まで最初から見据えて `world-server` のスキーマに載せる（GitHub の Fork 文化のように、公開ワールドをベースに VR 内で共同改造・派生できるエコシステムを成立させる）。
- **やること**:
  1. `world-server` の Room スキーマに Fork / テンプレート関連フィールド（例: `allow_fork` / `is_template`、`cloned_from_room_id`、`cloned_from_revision`）を追加し、`POST /api/rooms/:id/clone`（または Fork）API を実装。
     - 認可: Owner / Co-Editor による複製、および `allow_fork == true`（公開テンプレート許可）のワールドに対する他ユーザーからの Fork を許可。不許可ワールドへの要求は fail-closed（403）で拒否。
     - 複製内容: Canonical Scene の全エントリ・全コンポーネント・ワールド設定（locomotion / move_speed 等）を新 `room_id`（`revision = 1`、複製実行者を `owner_sub`）として独立生成。
     - 由来メタデータ（`cloned_from_room_id` / `cloned_from_revision`）を記録し、将来の Spatial VCS Commit / Fork 履歴・クレジット表示にそのまま接続できる形にする。
  2. Dash Menu（Worlds タブ）に「Duplicate World / Fork as New World」操作およびオーナー向け「Allow Fork / Publish as Template」トグルを追加。
- **DoD**:
  - 既存ワールド（コンポーネント付き）を Clone → 独立した新 `room_id` が発行され、新ワールド側を編集・Save しても元ワールドが一切影響を受けない統合テスト Green。
  - 複製不許可ワールドに対する Clone 要求が `world-server` で 403 fail-closed 拒否されるテスト Green。

---

### S15（P2-1）: `EntityRef` / `ComponentRef` 参照バインド UI ＋ Dual-AST Kernel

- **現状の急所**:
  - S11 で `PropValue::EntityRef` / `ComponentRef` とリマッパは整ったが、VR 空間でレーザーを使って参照を接続する UI が無く、参照を消費する動的ロジック実行器（Dual-AST Kernel）が未実装。
- **やること**:
  1. **レーザー参照バインド UI**: Inspector 上の `EntityRef` / `ComponentRef` フィールドを選択し、3D 空間のオブジェクトや Hierarchy 行・コンポーネント行を指して参照を接続・解除（`0`）できる操作を実装。
  2. **Dual-AST Kernel（決定論的リアクティブ・ロジック）**: サンドボックス化された Pure Rust ノードグラフ（トリガー／タイマー／変数／条件分岐／コンポーネントプロパティ駆動）を Ring 1/2 の境界を壊さず組み込み、「スイッチ → ライト点灯」「ドア開閉」等のインタラクティブ創作を可能にする。
- **DoD**:
  - 「スイッチ Entity → `EntityRef`/`ComponentRef` → ライト Component」を持つサブツリーを UI から構築し、S11 の `Duplicate` で丸ごと複製しても元スイッチは元ライト・複製スイッチは複製ライトを独立駆動する結合テスト Green。

---

### S16（P2-2）: 大規模ワールド耐性・同期信頼性・安全予算

- **現状の急所**:
  - `SceneStore` に `parent → children` の逆引きインデックスが無く、`flatten_scene_hierarchy`・`export_subtree_prefab`・`subtree_entity_ids`・`remove_node` が毎回 O(N) 全走査を行う。
  - `EditCommit` 欠損時はフル `RoomSnapshot` 再取得になり、増分 Op ログ再送が無い。`op_chain_hash` の `host_loop` 自動 fold も未結線。
  - 複数人が任意の外部 GLB / テクスチャを持ち込んだ際の非同期ストリーミング・LOD・VRAM / ポリゴン上限が無い。
- **やること**:
  1. `SceneStore` 内に増分維持される `children_by_parent` インデックスを導入し、階層走査・サブツリー抽出・削除を O(サブツリーサイズ) 化。
  2. ホスト側に有界リングバッファの増分 `SequencedOp` ログ＋`op_chain_hash` 自動 fold を配線し、軽微な欠損はフル Snapshot ではなく増分キャッチアップで復旧。
  3. クライアントのアセットローダに非同期ロード・LOD 切替・1 エンティティ／ルーム全体の頂点数・VRAM 上限（超過時はフォールバック箱表示）を実装。
- **DoD**:
  - 5,000 ノードのシーンでサブツリー複製・階層表示・部分更新がフレーム予算内で動作するベンチマーク通過。
  - `EditCommit` 数件ドロップ時に増分キャッチアップで `op_chain_hash` が一致するテスト Green。
