# Alchemy メモ — インスペクター Resonite 形式参照グラブ・ヒエラルキー折りたたみ＆ドロップ Reparent 設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-21
* **親本線**: [`grabbable-inspector-and-shared-ui-plan.md`](grabbable-inspector-and-shared-ui-plan.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)

---

## 1. 背景と目的

現行の `SpatialLens`（共有 `SceneInspector` を含む）では、参照付け・ヒエラルキー操作について以下の課題がある。

1. **参照付けが「受け側 → 参照先（`[Pick]`）」の 2 ステップ方式**:
   参照フィールドを押して `RefBindPending` 待機状態に入り、コンポーネントヘッダに出現する `[Pick]` ボタン等を押す仕組みになっている。状態がパネル 1 枚ごとの `SpatialLensState` に閉じており、s-887 で実現した複数枚共有インスペクタを跨いだ参照付けや Resonite 形式の直感的な参照操作と噛み合わない。
2. **ヒエラルキーのオブジェクト（ノード）を折りたためない**:
   コンポーネントカードには折りたたみ（`collapsed_components`）がある一方、ヒエラルキー側は常に全階層が展開されており、深い階層や多数オブジェクト時に見通しが悪い。
3. **ヒエラルキー上での直接 Reparent ができない**:
   現状は右ペインの `Reparent` ボタン → 親クリックのモード切替が必要で、ヒエラルキー行を掴んで別のオブジェクトへ落とす直感的な階層編集ができない。

本計画では **Resonite 形式の直接操作モデル** に則り、以下を 3 つの縦スライスで段階的に実現する。

1. **ヒエラルキーのオブジェクト折りたたみ**（コンポーネント同様にシェブロンで展開／折りたたみ）。
2. **Resonite 形式の参照グラブ**（コンポーネントヘッダ＆ヒエラルキー行をグラブして ID をローカルに掴み、参照先フィールドへ **インタラクト（Primary）のみ** で参照を付ける。旧クリック `[Pick]` 方式は完全に置換）。
3. **ヒエラルキー行のグラブ＆ドロップ Reparent**（掴んだヒエラルキー行を他のヒエラルキー行または `* Root` 上で離すことで、その階層の子へ移動）。

---

## 2. 設計原則（Alchemy の土台との整合）

### 2.1 入力ジェスチャと操作分離（競合ゼロのルール）

| 状態 / レーザー対象 | Primary（Desktop: LMB / XR: Trigger） | Grab 押下（Desktop: RMB / XR: Grip） | Grab 解放（リリース） |
|:---|:---|:---|:---|
| **通常時：コンポーネントヘッダ** | コンポーネント折りたたみ（既存） | **コンポーネント ID（`ComponentRef`）を掴む**（パネル Grab は開始しない） | — |
| **通常時：ヒエラルキー行（シェブロン）** | **配下ツリーの折りたたみ／展開**（選択変更なし） | （シェブロン以外の行領域と同様、または対象外） | — |
| **通常時：ヒエラルキー行（本体）** | Entity 選択（既存） | **Entity ID（`EntityRef`）を掴む**（パネル Grab は開始しない） | — |
| **通常時：パネル余白・枠・他コントロール** | 通常の UI 操作（既存） | **共有インスペクタパネル本体を掴んで移動**（s-886 既存） | パネル移動の確定（既存） |
| **参照グラブ保持中：適合する参照フィールド** | **参照を適用**（`SetComponentField` 発行、掴み状態は維持し連続適用可） | — | **何もしない（保持解除のみ）** — 参照適用はインタラクトのみ |
| **参照グラブ保持中（`Entity`）：他のヒエラルキー行 / `* Root`** | 通常の Entity 選択（別 Entity のフィールドを開く用途に使える） | — | **そのオブジェクト（または Root）の子へ `ReparentNode` 発行** |
| **参照グラブ保持中：上記以外の場所・空間** | 通常のパネル操作（ヒエラルキー切替・スクロール等） | — | **保持解除のみ（キャンセル）** |

- **パネル本体 Grab（s-886）とのアービトレーション**:
  レーザーが「参照グラブ可能なバインディング（コンポーネントヘッダ／ヒエラルキー行）」にヒットしているときだけ `HeldRefGrab` が優先され、ワールド Grab（`held_grab`）を開始しない。それ以外のパネル領域では従来どおり `Grabbable` パネル本体の移動が開始する。
- **`held_grab` との分離**:
  `HeldRefGrab` は物理ワールドの `held_grab` とは別系統で管理するため、**参照を掴んだままパネルへの Primary インタラクト（参照適用・ヒエラルキー選択切替・スクロール）が遮断されない**。

### 2.2 状態の配置と保証境界（ローカル揮発 vs ネットワーク確定）

| 状態 | 配置場所 | 共有範囲 | 備考 |
|:---|:---|:---|:---|
| `collapsed_entities: HashSet<u32>` | `SpatialLensState`（パネル単位） | クライアントローカル（0-Byte 同期なし） | 複数枚インスペクタ（s-887）間で独立。非 live Entity は自動 prune |
| `held_ref: Option<HeldRefGrab>` | `SpatialLensController`（コントローラ／手単位） | クライアントローカル（0-Byte 同期なし） | パネル跨ぎ（パネル A → パネル B）の参照付け・ドロップ Reparent に対応 |
| 参照適用（`SetComponentField`） | 既存 `InspectorAction` → `…/edit` | ルーム共有（署名付き 32B CAS + SoftLease + ACL） | 型・`ComponentRole`・`read_only`・Driven ロックを fail-closed 検証 |
| 階層移動（`ReparentNode`） | 既存 `InspectorAction` → `…/edit` | ルーム共有（署名付き `expected_parent` CAS + Undo + ACL） | 自己・子孫（循環）・現親・非 live・`read_only` を fail-closed 拒否 |

### 2.3 型・ロール・循環検証（fail-closed の厳守）

- **参照適用（Slice 2）**:
  - `FieldValueKind::EntityRef` には `GrabbedRefPayload::Entity { entity_id }`（live）のみ受理（`Component` からの暗黙親 Entity 変換は行わず型厳密一致）。
  - `FieldValueKind::ComponentRef { accepts }` には `GrabbedRefPayload::Component { component_id, .. }` のみ受理し、`SceneStore` 上で `attached` かつ `accepts`（`Some(role)` なら `enabled && kind.role() == role`、`None` なら `attached`）を再検証して fail-closed 判定。
  - `read_only`（s-887 権限ゲート）および `is_box_collider_field_driven`（s-884 Driven ロック）は従来どおり拒否。
- **ドロップ Reparent（Slice 3）**:
  - `HeldRefGrab::Entity { entity_id: child }` のみドロップ Reparent 対象（`Component` をヒエラルキー行で離しても Reparent しない）。
  - 自分自身・自分の子孫（visited ガード付き循環判定）・現在の親と同一・非 live・`read_only` パネルへのドロップはすべて fail-closed 拒否。

---

## 3. 依存関係とスライス一覧（1 PR = 1 スライス）

```mermaid
flowchart TB
  P["前提: s-886 / s-887（完了済）"]
  S1["s-904 #904<br/>Slice 1: ヒエラルキーのオブジェクト折りたたみ"]
  S2["s-905 #905<br/>Slice 2: Resonite 形式参照グラブ（ID 掴み・インタラクト適用・ローカル表示・旧 [Pick] 置換）"]
  S3["s-906 #906<br/>Slice 3: ヒエラルキー行のグラブ＆ドロップによる Reparent"]

  P --> S1
  S1 --> S2
  S2 --> S3
```

| 順 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | [s-904](../slices/world-editing/s-904-hierarchy-node-collapse.md) | [#904](https://github.com/FRICK-ELDY/alchemy/issues/904) | ヒエラルキーで子を持つオブジェクトをコンポーネント同様に折りたたみ・展開可能にする | `client/app/src/spatial_lens/` · `architecture/current/10_client_app.md` | — |
| 2 | [s-905](../slices/world-editing/s-905-inspector-grab-reference-bind.md) | [#905](https://github.com/FRICK-ELDY/alchemy/issues/905) | コンポーネント＆ヒエラルキー行を Grab して ID をローカル保持し、参照フィールドへの Primary インタラクトのみで参照適用（旧 `[Pick]` 完全置換、Desktop / XR 統合） | `client/app/src/spatial_lens/` · `client/app/src/surface/{desktop,xr}/` · `client/app/src/world_ui/arbitration.rs` · `architecture/current/10_client_app.md` | s-904 |
| 3 | [s-906](../slices/world-editing/s-906-hierarchy-grab-drop-reparent.md) | [#906](https://github.com/FRICK-ELDY/alchemy/issues/906) | 掴んだヒエラルキー行を他のヒエラルキー行 / `* Root` 上で離して Reparent（循環・不正ドロップの fail-closed 拒否＋ハイライト） | `client/app/src/spatial_lens/` · `client/app/src/surface/{desktop,xr}/` · `architecture/current/10_client_app.md` | s-905 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 4. 非保証（本計画全体）

- 掴んだ参照プロキシ（ID トークン）のルーム共有 3D Slot 化（他ユーザーからの視認・手渡し）
- 参照フィールド上での Grab リリース（ドロップ）による参照適用（適用トリガーはインタラクトのみ）
- 同一親配下における兄弟順序（Sibling order）の並べ替え
- コンポーネント行のドラッグ＆ドロップによる別エンティティへのコンポーネント移設
- 折りたたみ状態のルーム共有同期（`SceneStore` 永続化）
- `protocol/`・`host-server/` ワイヤ形式の変更、および認証・認可・SoftLease・CAS・権限ゲートの緩和

---

← [`README.md`](../README.md) · [Grabbable 共有インスペクター計画](grabbable-inspector-and-shared-ui-plan.md)
