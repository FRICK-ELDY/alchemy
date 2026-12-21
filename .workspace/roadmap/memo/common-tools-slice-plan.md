# Alchemy メモ — Common Tools 基盤と Dev Tool 装備（Desktop 2/1 キー・Resonite 流 Context）設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-21
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md)（Feel / Edit）· [`desktop-vr-controls-slice-plan.md`](desktop-vr-controls-slice-plan.md)
* **参考**: [Resonite Wiki: Tools](https://wiki.resonite.com/Tools) · [Resonite Dev Tool](https://wiki.resonite.com/Dev_Tool)

---

## 1. 背景と目的

[s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) / [s-720](../slices/world-editing/s-720-dev-tool-create-entity.md) で Dev Tool の MVP（黄色 `ConeMesh` + `ConeCollider` プレハブ・先端選択・Open Inspector・New Entity）が着地したが、現状は以下の課題がある。

1. **Dev Tool が専用実装として直書きされている**:
   `client/app/src/dev_tool/` の `DevToolState` は `equipped: bool` と `toggle_equip` のみを持つ Dev Tool 単体前提の状態機械であり、Resonite の **Common Tools**（Dev Tool / Shape Tool / Material Tool / Color Tool / ProtoFlux Tool 等）のように複数ツールを統一的に扱う基盤がない。
2. **Desktop の装備／装備解除キーが直感的でなく、既存ショートカットと競合する**:
   現状の Desktop では `U` キーが Dev Tool トグルになっている一方、Resonite 流のホットバー操作として **`2` キーで Dev Tool を装備（equip）、`1` キーで装備解除（unequip / 素手）** に揃えたい。ただし `client/app/src/surface/desktop/winit_handler/keyboard.rs` の `1`/`2`/`3` は Inspector（Spatial Lens）表示中の 3D Gizmo モード切替（`1=Translate / 2=Rotate / 3=Scale`）に使われている。
3. **Context Radial が Dev Tool ハードコードのまま、かつ XR 側が未配線**:
   `context_radial/state.rs` が `dev_tool: Option<bool>` と `ContextItemId::DevTool` を固定保持しており、装備中ツールに応じたメニュー切替（Equip / Unequip・ツール固有アクション・3D Gizmo モード切替）や XR 左右手装備の土台になっていない。

本計画では、**Dev Tool を Common Tools の第 1 種**として再設計し、以下を 4 つの縦スライス（1 PR = 1 スライス）で段階的に実現する。

1. **Common Tools コア基盤と Dev Tool の Common Tool 化**（`s-933`）
2. **Desktop モード `2` キー装備 / `1` キー装備解除**（`s-934`）
3. **ツール装備連動 Context Radial（Equip / Unequip・ツール固有項目・Dev Tool 3D Gizmo モード切替）**（`s-935`）
4. **Common Tools の XR 左右手装備パリティと共通ツール識別整理**（`s-936`）

---

## 2. 設計原則（確定方針）

### 2.1 Common Tools 抽象化と責務境界

- **フォルダ＝保証の単位**: `client/app/src/tools/` を Common Tools の保証境界とし、共通型・装備状態機械（`state.rs` / `spec.rs`）と個別ツール実装（`dev_tool/` 等）を分離する。各ファイルは 500 行以下を維持する。
- **明示的 Equip / Unequip**:
  - `CommonToolKind`（初期バリアント `DevTool`、将来 `Shape` / `Material` / `Color` / `ProtoFlux` 等を拡張可能）
  - `ToolEquipState::equip(kind)`（同一ツール装備中は冪等に維持、別ツール装備中なら前ツールの固有状態をクリアして切替）
  - `ToolEquipState::unequip()`（未装備なら no-op、装備中ならツール固有状態（例: Dev Tool の `selected_entity_id`）を確実にクリアして素手へ戻す）
- **既存契約の非破壊**:
  - 新規ワイヤ型や権威プロトコル変更は入れず、既存の `EditSpawnPrefab`・`can_edit_scene_in_room`・`SoftLease`・Spatial Lens 契約をそのまま維持する。

### 2.2 Desktop 入力と 3D Gizmo モード切替の競合ゼロ設計（Resonite 方式）

| 操作 | 割り当て | 条件・競合方針 |
|:---|:---|:---|
| **装備解除（Unequip / 素手）** | **`1` キー**（`KeyCode::Digit1`） | Desktop 入力所有時・Dash 閉・テキスト非編集中・修飾キーなし・非 synthetic・XR Emulator 非転送中。**Inspector（Lens）表示中でも常にツール操作を優先** |
| **Dev Tool 装備（Equip）** | **`2` キー**（`KeyCode::Digit2`） | 同上。既に Dev Tool 装備中なら冪等に維持（トグル解除しない） |
| **旧 `U` キー（Dev Tool トグル）** | **撤去** | `2` 装備 / `1` 装備解除に一本化（HUD トースト・ヘルプも同期） |
| **3D Gizmo モード切替（Move / Rotate / Scale）** | **Dev Tool 装備時の Context Radial ボタン**（Resonite 方式） | 旧 `keyboard.rs` の Lens 表示中 `1`/`2`/`3` Gizmo ショートカットを撤去し、Dev Tool 装備中 Context メニューの Gizmo 切替項目から `SpatialLensState.gizmo_mode` を変更する（`X=World/Local`・`G=Snap` は既存維持） |
| **XR Emulator 転送中の `1`/`2`** | 既存維持 | `forward_emu_input()` が先行するため XR Emulator 起動中の挙動は変更しない |

### 2.3 Context Radial の Equip / Effects モデル

Resonite の [Tools § Equipping / Effects](https://wiki.resonite.com/Tools) に沿い、Context Radial を以下の状態遷移へ整理する。

| 状態 | Context Radial に出るツール関連項目 |
|:---|:---|
| **未装備・通常** | 通常の基本項目（`Undo` / `Redo` / `Inspector` / `Scale` 等）。ツール固定トグルは置かない |
| **未装備・ツール Entity を Grab 中** | 通常の Grab 項目（`Save` / `Duplicate`）に加え **`Equip`** を表示し、押下で当該 `CommonToolKind` を装備 |
| **ツール装備中（例: Dev Tool）** | **`Unequip`**（Dequip）＋ 当該ツールの固有アクション（Dev Tool: **`Open Inspector`** / **`New Entity`** / **3D Gizmo モード切替（Move / Rotate / Scale）**） |

---

## 3. 依存関係とスライス一覧（1 PR = 1 スライス）

```mermaid
flowchart TB
  P["前提: s-701 / s-720（完了済）"]
  S1["s-933 #933<br/>Slice 1: Common Tools コア基盤<br/>+ Dev Tool の Common Tool 化"]
  S2["s-934 #934<br/>Slice 2: Desktop 2 キー装備 / 1 キー装備解除<br/>+ 旧 U・Gizmo 数字キー撤去"]
  S3["s-935 #935<br/>Slice 3: ツール装備連動 Context Radial<br/>Equip / Unequip + Dev Tool 3D Gizmo 切替"]
  S4["s-936 #936<br/>Slice 4: Common Tools XR 左右手装備パリティ<br/>+ 共通ツール識別整理"]

  P --> S1
  S1 --> S2
  S1 --> S3
  S3 --> S4
```

| 順 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | [s-933](../slices/world-editing/s-933-common-tools-core-and-dev-tool-migration.md) | [#933](https://github.com/FRICK-ELDY/alchemy/issues/933) | Common Tools 共通基盤（`CommonToolKind` / `CommonToolSpec` / `ToolEquipState`）を導入し、Dev Tool を第 1 種へ移行 | `client/app/src/tools/` · `architecture/current/10_client_app.md` | s-701, s-720 |
| 2 | [s-934](../slices/world-editing/s-934-desktop-tool-hotkeys-1-unequip-2-dev-tool.md) | [#934](https://github.com/FRICK-ELDY/alchemy/issues/934) | Desktop で `2`=Dev Tool 装備 / `1`=装備解除を常時優先で実装し、旧 `U` キーと旧 `1/2/3` Gizmo ショートカットを撤去・HUD 同期 | `client/app/src/surface/desktop/` · `architecture/current/10_client_app.md` | s-933 |
| 3 | [s-935](../slices/world-editing/s-935-common-tools-context-radial-equip-and-actions.md) | [#935](https://github.com/FRICK-ELDY/alchemy/issues/935) | Context Radial を `Equip` / `Unequip` + ツール固有項目へ刷新し、Dev Tool 装備時に 3D Gizmo モード切替（Move / Rotate / Scale）を提供 | `client/app/src/context_radial/` · `client/app/src/tools/` · `client/app/src/surface/desktop/app_frame/context_radial.rs` | s-933（s-934 と並行可） |
| 4 | [s-936](../slices/world-editing/s-936-common-tools-xr-hand-equip-and-marker.md) | [#936](https://github.com/FRICK-ELDY/alchemy/issues/936) | XR 左右手ごとの `ToolEquipState` 配線・Grab→Context `Equip`/`Unequip`・先端選択→Open Inspector・共通ツール識別整理 | `client/app/src/surface/xr/core/frame/` · `client/app/src/tools/` · `client/shared-sim/src/scene_store/components/`（必要時） | s-933, s-935 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 4. 非保証（本計画全体）

- 2 種目以降の Common Tools（Material / Shape / Color / ProtoFlux / Light / Brush 等）の本実装（別スライスで追加）
- Resonite の Tool Shelf（手首プレート）・MultiTool（`ToolMultiplexer`）・`ToolSimulator`・Custom Tools（ProtoFlux 製ツール）
- レーザー引き寄せによる自動 Equip ジェスチャ
- キーバインドのユーザー任意リマップ UI
- Web Guest / wasm での同等ツール装備操作
- 新規依存クレートの追加、および認証・認可・SoftLease・CAS・権限ゲートの緩和

---

← [`README.md`](../README.md) · [`feel_edit_experience.md`](../feel_edit_experience.md) · [`desktop-vr-controls-slice-plan.md`](desktop-vr-controls-slice-plan.md)
