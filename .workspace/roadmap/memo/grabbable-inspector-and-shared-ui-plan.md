# Alchemy メモ — Canvas 連動 BoxCollider 固定・Grabbable 共有インスペクター＆共有 Context Radial 設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-20
* **親本線**: [`alchemy-uix-plan.md`](alchemy-uix-plan.md) · [`../alchemy_zero_base_spatial_ui_lens_uix_architecture.md`](../alchemy_zero_base_spatial_ui_lens_uix_architecture.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)

---

## 1. 背景と目的

現行の `SpatialLens`（インスペクター）は `SpatialLensState.world_matrix: Mat4` をローカルに保持するパネルであり、ユーザーが空間内で自由に掴んで配置・移動できず、ヒエラルキー上にも存在せず、他ユーザーと共有もできない。また、`Context Radial` は [s-870](../slices/world-editing/s-870-context-radial-local-uix-rebuild.md) でローカル専用 `SceneStore` 上の UIX として構築されているため他ユーザーからは見えない。

本計画では **Resonite と同様のコンポーネント合成モデル** に則り、以下を段階的に実現する。

1. **`BoxCollider` にローカル `Offset` を導入**し、中心オフセット付き OBB のヒット・掴み・物理投影を成立させる。
2. **`Canvas` に `BoxCollider` 参照（`Collider`）を追加**し、参照先 `BoxCollider` の `Offset` と `Size` を `Canvas` 寸法から自動固定（Drive）する。
3. **`Canvas` + `BoxCollider`（Canvas 駆動）+ `Grabbable`** 構成のパネルを、UI 操作と競合せずに Desktop / OpenXR 双方で掴んで自由に動かせるようにする。
4. **インスペクター（`SceneInspector`）をルーム共有 `SceneStore` 上の Slot 化**し、ヒエラルキー表示・他ユーザーからの視認／掴み・複数枚展開を可能にする。インスペクターの操作可否は将来のルーム権限システムから一貫して制御できる権限ゲート境界へ集約する。
5. **Context Radial をルーム接続時は共有 `SceneStore` 上の Slot 化**し、他ユーザーからも開閉・位置・選択状態が見えるようにする一方、操作は `EDIT_SCOPE_OWNER_SUB` とローカル所有者チェックにより **開いた個人のみ許可（fail-closed）** する。

---

## 2. 設計原則（Alchemy の土台との整合）

### 2.1 `Canvas` による `BoxCollider` の固定（Projection-level Drive）

- `Canvas` が毎フレーム `SceneStore` の CRDT 値を書き換えるのではなく、**Projection 側で `Canvas` の寸法（`width_m`, `height_m`）から参照先 `BoxCollider` の実効 `Offset = [0, 0, 0]`・`Size = [width_m / 2, height_m / 2, thin_z]` を優先適用**する（帯域・SoftLease・CAS 競合ゼロ）。
- Inspector 上では、いずれかの有効な `Canvas.Collider` から参照されている `BoxCollider` の `Offset` / `Size` を **Driven（読み取り専用・編集ロック）** として表示し、UI 側・`host-server` 側双方で不整合な上書きを防ぐ方針を明確化する。
- `Canvas.Collider` は `FieldValueKind::ComponentRef { accepts: Some(ComponentRole::Collider) }` とし、参照先が `BoxCollider` でない・無効化・別エンティティ（スコープ外）等の異常系は fail-closed で未駆動扱いとする。

### 2.2 権限・所有権境界（セキュリティを弱めない）

| 対象 | 共有範囲 | 操作許可ルール | 強制箇所（二段構え） |
|:---|:---|:---|:---|
| **共有インスペクター（`SceneInspector`）** | ルーム共有 `SceneStore`（ヒエラルキー表示・他者視認／掴み可） | **ルーム権限**（将来のロール／パーミッション）により操作可否を決定 | クライアント UI の権限ゲート（`can_operate_inspector`）＋ `host-server` 編集 ACL の fail-closed 拒否 |
| **共有 Context Radial** | ルーム共有 `SceneStore`（他者からも開閉・位置・選択が見える） | **開いた個人（所有者 `sub`）のみ操作可**（他者は視認のみ。`Despawn` のみ Host / world owner 例外あり） | クライアントの所有者チェック（ポインタ無効化）＋ `host-server/src/edit/acl.rs` の承認済みルール（§6）による fail-closed 拒否 |
| **未接続時 Context Radial** | ローカル専用 `SceneStore`（0-Byte 同期なし） | ローカルユーザーのみ | ログイン前／オフライン時のフォールバックとして現行経路を維持 |

- ホバー・スクラブ中ドラフト・テキスト入力中バッファ等の揮発状態はローカル保持に留め、確定値（`SelectedEntity` やエンティティ編集）のみ既存の署名付き `EditSetField`・SoftLease・CAS 境界を通す。
- 未接続時のインスペクターは共有 Slot を生成せず、従来のローカル SpatialLens 表示を維持する（[s-886](../slices/world-editing/s-886-scene-inspector-shared-slot.md) で決定済み。変更する場合のみ再承認）。

---

## 3. コンポーネント Discriminant・`edit_field_id` 割り当て

`protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従う。

| `ComponentKind` | Discriminant | 追加フィールド / 帯域 | 型・仕様 | 導入スライス |
|:---|---:|:---|:---|:---|
| `BoxCollider`（既存） | `8` | `BOX_COLLIDER_OFFSET = 800` | `F32x3`（finite、default `[0.0, 0.0, 0.0]`、既存 `BOX_COLLIDER_SIZE = 65` は維持） | [s-883](../slices/world-editing/s-883-box-collider-offset-projection.md) |
| `Canvas`（既存） | `11` | `UI_CANVAS_COLLIDER = 1106` | `ComponentRef { accepts: Some(ComponentRole::Collider) }`（`0` = unset） | [s-884](../slices/world-editing/s-884-canvas-box-collider-ref-and-drive.md) |
| `SceneInspector`（新規） | `29` | `SCENE_INSPECTOR_ROOT_ENTITY = 2900` / `SCENE_INSPECTOR_SELECTED_ENTITY = 2901`（帯域 `2900..=2999`） | `EntityRef`（`0` = unset） | [s-886](../slices/world-editing/s-886-scene-inspector-shared-slot.md) |
| `ContextRadialRoot`（新規） | `30` | フィールドなし（マーカーコンポーネント、帯域 `3000..=3099` 予約） | `SpawnPrefab` による共有 Context Radial ルート識別・Host 操作制限スコープ判定用 | [s-888](../slices/world-editing/s-888-context-radial-shared-scene-owner-only.md) |

---

## 4. 依存関係とスライス一覧（1 PR ≈ 1 スライス）

```mermaid
flowchart TB
  S1["s-883 #883<br/>BoxCollider Offset 追加＆投影対応"]
  S2["s-884 #884<br/>Canvas → BoxCollider 参照＆Offset/Size 固定(Drive)"]
  S3["s-885 #885<br/>共有 Canvas + BoxCollider + Grabbable の掴みと UI 操作両立"]
  S4["s-886 #886<br/>SceneInspector 定義＆共有 Slot 化（ヒエラルキー表示・自由移動）"]
  S5["s-887 #887<br/>共有インスペクター複数枚・他者操作＆ルーム権限ゲート接続点"]
  S6["s-888 #888<br/>Context Radial の共有 SceneStore 化（他者可視化・個人のみ操作可）"]

  S1 --> S2
  S2 --> S3
  S3 --> S4
  S4 --> S5
  P["前提: s-870（完了済）"] --> S6
```

| 順 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | [s-883](../slices/world-editing/s-883-box-collider-offset-projection.md) | [#883](https://github.com/FRICK-ELDY/alchemy/issues/883) | `BoxCollider` の `Offset` 追加と OBB 投影・掴み判定対応 | `protocol` / `shared-sim` / `host-server` | — |
| 2 | [s-884](../slices/world-editing/s-884-canvas-box-collider-ref-and-drive.md) | [#884](https://github.com/FRICK-ELDY/alchemy/issues/884) | `Canvas` → `BoxCollider` 参照と `Offset` / `Size` 固定（Drive） | `protocol` / `shared-sim` / `host-server` / `spatial_lens` | s-883 |
| 3 | [s-885](../slices/world-editing/s-885-grabbable-canvas-interaction.md) | [#885](https://github.com/FRICK-ELDY/alchemy/issues/885) | 共有 `Canvas` + `BoxCollider` + `Grabbable` の掴みと UI 操作両立 | `world_ui` / `surface/{desktop,xr}` | s-884 |
| 4 | [s-886](../slices/world-editing/s-886-scene-inspector-shared-slot.md) | [#886](https://github.com/FRICK-ELDY/alchemy/issues/886) | `SceneInspector` コンポーネント＆共有 Slot 化（ヒエラルキー表示・自由移動） | `protocol` / `shared-sim` / `spatial_lens` / `surface` | s-885 |
| 5 | [s-887](../slices/world-editing/s-887-shared-inspector-multi-user-and-permission-gate.md) | [#887](https://github.com/FRICK-ELDY/alchemy/issues/887) | 共有インスペクター複数枚・他者操作とルーム権限ゲート接続点 | `spatial_lens` / `host-server` / `protocol` / `architecture` | s-886 |
| 6 | [s-888](../slices/world-editing/s-888-context-radial-shared-scene-owner-only.md) | [#888](https://github.com/FRICK-ELDY/alchemy/issues/888) | Context Radial の共有 `SceneStore` 化（他者可視化・個人のみ操作可） | `shared-sim` / `context_radial` / `surface` / `host-server` / `architecture` | s-870（完了済） |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 5. 非保証（本計画全体）

- ルーム権限システム本体（ロール管理 UI・Room Token への細粒度権限クレーム発行・ロール動的変更プロトコル）は別ロードマップへ分離する（s-887 では接続点となる権限ゲート境界のみ整備）
- 汎用 Field Drive / ProtoFlux 相当の任意コンポーネント間リンク
- 認証・認可・署名検証・SoftLease・検疫・ライセンス境界の緩和
- §6 で承認された範囲を超える `EDIT_SCOPE_OWNER_SUB` の付与許可（既存オブジェクトへの後付け、他人の `sub` 指定、Context Radial 以外の用途への緩和は引き続き fail-closed 拒否）

## 6. 承認済みの権限ルール（s-888）

[s-888](../slices/world-editing/s-888-context-radial-shared-scene-owner-only.md) の Context Radial 共有化に伴う `client/host-server/src/edit/{acl.rs,listener.rs}` の拡張は、以下の内容で承認済み（2026-12-20）。将来の Resonite 風 Install 方式（装備中ツール・アイテムが本人の権限スコープ内へメニュー項目を注入）とも整合する設計とする。

| # | 論点 | 承認内容 | fail-closed 境界 |
|:---|:---|:---|:---|
| 1 | 非特権ユーザー（`EditAuthLevel::CoEditor`）による `EDIT_SCOPE_OWNER_SUB` 付与 | **`SpawnPrefab` で新規生成する自分の `ContextRadialRoot` 付きルート Slot に限り、`EDIT_SCOPE_OWNER_SUB = 自分の sub（editor_sub）` を許可**する（`view-only` な `guest` は現行 `…/edit` 拒否を維持しローカルフォールバック） | 既存エンティティへの `SetField` 後付け、他人の `sub` 指定、`ContextRadialRoot` を持たない新規 Slot への付与はすべて従来どおり拒否 |
| 2 | Host / world owner（`EditAuthLevel::Privileged`）の例外扱い | **案 A: `ContextRadialRoot` 配下の操作（ボタン押下・開閉・編集）は `Privileged` を含め本人のみに限定し、`Despawn`（モデレーション／ゴースト掃除）のみ `Privileged` 例外を残す**（通常の S22 ゾーンに対する `Privileged` 上書きは従来どおり維持） | `listener.rs` の `process_proposal` 経路でも `Privileged` による他人 `ContextRadialRoot` 配下への `SetField` / `AttachComponent` / `Reparent` 等の操作 Op を拒否 |

承認完了により [s-888](../slices/world-editing/s-888-context-radial-shared-scene-owner-only.md) の着手ゲートは解除済み。

---

← [`README.md`](../README.md) · [Alchemy UIX 計画](alchemy-uix-plan.md)
