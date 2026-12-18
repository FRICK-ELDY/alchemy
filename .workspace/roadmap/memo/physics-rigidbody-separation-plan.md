# Alchemy メモ — 物理ボディ分離（`RigidBody`）と段階的剛体移行計画書

* **種別**: `memo/` 実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-18
* **先行波**: [`resonite-component-foundation-plan.md`](resonite-component-foundation-plan.md)（第3波 · s-769–s-773）
* **関連スライス**: [`../slices/x00e8-avatar-rig-buffer-xpbd.md`](../slices/x00e8-avatar-rig-buffer-xpbd.md)（揺れ物 XPBD） · [`../slices/x00e9-rigid-solver-boundary.md`](../slices/x00e9-rigid-solver-boundary.md)（`RigidSolver` 境界） · [`../slices/x00ef-depth-bucket-hierarchy.md`](../slices/x00ef-depth-bucket-hierarchy.md)（階層伝播） · [`../slices/world-editing/s-729-physics-component-ssot.md`](../slices/world-editing/s-729-physics-component-ssot.md)
* **親本線**: [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md)

---

## 1. 背景と課題

現行の `host-server` 物理投影（`client/host-server/src/sim/{projection,epoch,lifecycle,resume}.rs`）では、物理ダイナミクスが `Collider` と `Grabbable` に癒着している。

1. **三者の癒着**: `BoxCollider` / `SphereCollider` による昇格経路と `can_grab`（`Grabbable`）が直接 `ReadinessMask::DYNAMIC` と `inv_mass`（`1.0` / `0.0`）を決めている。
2. **表現できない基本体験**:
   - 「掴んで空中へ配置し、離しても落ちない箱」（建築・配置用途）が作れない。
   - 「掴めないが、重力や衝突で転がる物体」が作れない。
   - Create Box 直後に物理で落下してしまうのを防げない。
   - 質量・重力倍率・減衰などの物理パラメータを独立して設定する場所がない。
3. **ソルバー進化への備え不足**: 現行 Box 物理は `xpbd.rs` の並進ベース Native XPBD（外接球近似）であり、将来的な剛体ソルバー（Rapier 橋渡し → 最終 AVBD）へ差し替える際に、コンポーネント名や保存データを壊さない役割ベースの抽象が必要。

---

## 2. 設計方針（固定する規約）

| 項目 | 方針 |
|:---|:---|
| **主担当領域** | `world-editing`（実装は `protocol` + `shared-sim` + `host-server` + `client/app`） |
| **役割ベース命名** | コンポーネント名は実装名（`XpbdBody` / `RapierBody`）ではなく役割ベースの **`RigidBody`**（`ComponentKind::RigidBody = 17`、`category_path: &["Physics", "Dynamics"]`、`ComponentRole::PhysicsBody`）とする。裏のソルバーを **Native XPBD → Rapier → AVBD** へ差し替えてもコンポーネント契約・保存データを維持する |
| **3 責務の完全分離** | ・**Collider**（`BoxCollider` / `SphereCollider`）：形状・当たり判定のみ（単体では静的）<br>・**Grabbable**：ユーザーが掴めるかのみ（`DYNAMIC` / `inv_mass` には一切触れない）<br>・**RigidBody**：物理ダイナミクス（`ReadinessMask::DYNAMIC`・`inv_mass = 1.0 / mass`）の唯一の正本 |
| **ボディ範囲（Unity / Resonite 方式）** | **アタッチ先 Slot 自身をボディルート**とする（`EntityRef` 外部指定は競合・複製時の空参照落下事故を避けるため採用しない）。各 Collider は自分から親方向へ辿って**最も近い有効な `RigidBody`** へ帰属し、親方向に `RigidBody` が無い場合のみ従来の `ObjectRoot` 昇格（静的）へフォールバックする。これにより `CuboidBoxes` の二重登録と Grab 対象の分裂を防ぐ |
| **Create Box 既定動作** | 既存の Create Box マクロ（`client/app/src/spatial_lens/inspector_edit.rs`・`s-736`）には **`RigidBody` をアタッチしない状態を維持**する。`Grabbable` → `DYNAMIC` 直結の撤去により、作成直後に落下せず掴んで空間配置できる状態を既定とする |
| **formula（`Logic`）との役割分担** | 物理ソルバーへの参加・物性・拘束の定義は `RigidBody` コンポーネント（Ring 2 ホットパス）が担う。条件に応じた重力倍率・減衰の切替や独自数式軌道などの制御は `DualAst`（`Logic` / formula ノード）から `F32Range` フィールドを駆動する（P3 で `dual_ast` の高番地 `field_id` 帯域へ対応；`U32Enum` 向け汎用 op 追加は別スライス） |
| **剛体と揺れ物の棲み分け** | 固い剛体（`RigidBody`）は `RigidSolver` 系統（現行 Native XPBD → Rapier 橋渡し → 最終 AVBD）。アバターの髪・布など柔らかい二次ボーンは引き続き `AvatarRigBuffer`（`x00e8`）上のローカル XPBD 系統として分離維持する |
| **`COMP_RIGID_BODY` の単一定義化** | 現行コードで `sim_arena::COMP_RIGID_BODY`（`1 << 3`）と `rigid_solver::COMP_RIGID_BODY`（`1 << 9`）が二重定義されているため、P1 で `sim_arena::COMP_RIGID_BODY` へ一本化し `rigid_solver` から再エクスポートする |
| **`edit_field_id` 番号帯規約** | `s-769` 規約に従い、`RigidBody`（`k = 17`）の全フィールドは `1700..=1799` に割り当てる。既存 `FieldValueKind`（`U32Enum`, `F32Positive`, `F32Range`）を用い、Inspector UI コード変更なしで編集可能とする |
| **非交渉ルール** | Ring 1 (`SceneStore`) 単一 SSoT・非有限値 fail-closed・SoftLease / ACL（`SCENE_FLAG_LOCKED`）を弱めない・新規外部クレート追加（`rapier3d` 等）は guardrails に従い人承認後に着工 |

---

## 3. 依存関係（スライス分割）

```mermaid
flowchart TB
  s773["s-773 第3波完了（旧互換隔離）"]
  x00e9["x00e9 RigidSolver 境界"]

  s773 --> P1["s-787 RigidBody 登録・ロール・ビット統一"]
  P1 --> P2["s-788 物理ダイナミクス分離（癒着解消＋Create Box 非アタッチ）"]
  P2 --> P3["s-789 RigidBody 動的パラメータ拡張＋Logic 連動"]
  P2 --> P4["s-790 RigidSolver 段階移行（Rapier 橋渡し → 最終 AVBD）"]
  x00e9 --> P4
```

| 段階 | スライス | 目的 | 依存 |
|:---|:---|:---|:---|
| **P1** | [s-787](../slices/world-editing/s-787-rigidbody-component-registry.md) | `RigidBody` コンポーネント定義・`ComponentRole::PhysicsBody`・`edit_field_id`（`1700..=1799`）・`COMP_RIGID_BODY` ビット統一 | s-773 |
| **P2** | [s-788](../slices/world-editing/s-788-rigidbody-projection-decouple.md) | `host-server` の物理ダイナミクス正本を `RigidBody` へ切替（Collider / Grabbable 癒着解消・アタッチ先ルート 1 ボディ・Create Box 非アタッチ） | s-787 |
| **P3** | [s-789](../slices/world-editing/s-789-rigidbody-dynamics-params.md) | `GravityScale` / `LinearDamping` の追加・`EpochSheet` / XPBD への per-row 反映・`Logic`（formula）からの駆動テスト | s-788 |
| **P4** | [s-790](../slices/world-editing/s-790-rigid-solver-rapier-to-avbd.md) | `RigidSolver` の host Step 2 配線（Phase A: Rapier 橋渡し［要人承認］ → Phase B: 最終 AVBD 差し替え） | s-788, x00e9 |

---

## 4. 段階的バックエンド移行の位置づけ（P2 → P4）

1. **Step 1（P1–P3・新規依存なし）**: `RigidBody` の裏を現行 Native XPBD（並進のみ・外接球接触）で駆動し、まずはコンポーネント分離・編集体験・formula 連動を完成させる。
2. **Step 2（P4 Phase A・要人承認）**: `RigidSolver` 境界の内側へ Rapier を閉じ込めて配線し、OBB 衝突・回転・積み重ね・摩擦／反発を早期に実現する。Rapier 固有の型やハンドルは境界外へ漏らさない。
3. **Step 3（P4 Phase B）**: 同一の `RigidBody` 契約と `RigidSolver` 境界を維持したまま、裏の実装を自前 SoA/SIMD の **AVBD** ソルバーへ置き換える。Rapier（PGS/TGS）と AVBD の数値完全一致は追わず、データ構造・ワールド互換の維持を優先する。

---

## 5. 完了定義

- `Collider`・`Grabbable`・`RigidBody` の 3 責務が完全に独立し、4 通りの組み合わせ（静的障害物／空中配置可／掴めない落下物／掴める落下物）が意図どおり動作すること
- 既存の Create Box で作成した箱が落下せず空中配置でき、Inspector から `RigidBody` を追加した瞬間だけ物理落下・衝突に参加すること
- 進捗は各スライスの `status` のみを正本とし、本書には転記しない
