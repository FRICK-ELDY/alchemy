# Alchemy メモ — Desktop / VR 操作感スライス分割

* **種別**: `memo/` 実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-14
* **親本線**: [`../feel_edit_experience.md`](../feel_edit_experience.md)（Feel / Edit）
* **状態**: スライス発行済み（[#694](https://github.com/FRICK-ELDY/alchemy/issues/694)–[#701](https://github.com/FRICK-ELDY/alchemy/issues/701)）· s-694–s-699 done · 次は s-700
* **参考**: [Resonite Dev Tool](https://wiki.resonite.com/Dev_Tool)

---

## 背景（ユーザー要望）

操作系で気になる点を、1 体感 ≈ 1 スライスに落とす。

| # | 要望 | 割当 |
|:---|:---|:---|
| 1 | WASD の W/S を視線方向（ピッチ込み）の前進／後退に | [s-694](../slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) |
| 2 | 視線先 Grab を RMB 長押しのみに（LMB 撤去） | [s-695](../slices/world-editing/s-695-desktop-rmb-only-grab.md) |
| 3 | Shift 押しながら移動で加速 | [s-694](../slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) |
| 4 | Z で移動速度 ½ トグル | [s-694](../slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) |
| 5 | Shift + スクロールで掴み／照準アイテムの大きさ変更 | [s-696](../slices/world-editing/s-696-desktop-shift-scroll-item-scale.md) |
| 6 | VR 両手 Grab で広げると大きく・縮めると小さく | [s-697](../slices/world-editing/s-697-xr-bimanual-grab-scale.md) |
| 7 | Ctrl + スクロールで自身の大きさ変更 | [s-699](../slices/world-editing/s-699-desktop-ctrl-scroll-self-scale.md) |
| 8 | Context に Scale トグル。ON かつ空両手で自身拡縮（Resonite 風） | [s-698](../slices/world-editing/s-698-context-scale-mode-toggle.md) |
| 9 | F5 で POV 切替 | [s-700](../slices/world-editing/s-700-desktop-pov-f5-toggle.md) |
| 10 | Resonite 風ツールチップ。Dev から Inspector | [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) |

---

## 固定した配送方針

| 項目 | 内容 |
|:---|:---|
| **主担当領域** | `world-editing`（届ける体験は操作・編集。実装境界は主に `client`） |
| **表面** | Desktop 先行可のものは `desktop`、両手・ツールは `vr` も。Web Guest 操作は本鎖の非保証 |
| **権威** | アイテム Scale は既存 Grab／Edit／`SoftLease` 契約を壊さない。自身 Scale は UserRoot 系の既存契約に寄せ、新規ワイヤは最小 |
| **Dev Tool** | Resonite クローンではない。MVP は「装備可能な先端ツール + 選択 + Open Inspector」に狭める |
| **1 PR = 1 スライス** | 依存順に出荷。A→B は独立並行可 |

### 現状ギャップ（実装メモ）

| 現状 | ギャップ |
|:---|:---|
| Desktop WASD は **yaw のみ**水平投影（`desktop/mod.rs`） | W/S の視線（pitch）成分が無い |
| Grab 開始は **LMB/RMB**（`#562` 文書・HUD） | RMB のみへ縮小 |
| 移動速度修飾（Sprint / ½）無し | Shift / Z |
| Grab 中ホイールは **距離**調整（`#562`） | Shift+スクロールの **Scale** は別ジェスチャ |
| XR `tick_two_hand` は **Gizmo** 経路 | ワールド両手 Grab アイテム拡縮は未配線／未保証 |
| Context 項目に Scale トグル無し | Undo/Redo/Inspector/Duplicate/Save のみ |
| F5 POV は s-700；装備 Dev Tool 無し | ツールチップ（s-701）未着手 |

---

## 依存関係

```mermaid
flowchart TB
  feel["feel_edit_experience<br/>操作感"]
  feel --> A["s-694 Desktop locomotion<br/>視線 WASD + Sprint + ½"]
  feel --> B["s-695 Desktop Grab<br/>RMB のみ"]
  feel --> C["s-696 Desktop item Scale<br/>Shift+scroll"]
  feel --> D["s-697 VR bimanual<br/>object Grab Scale"]
  feel --> E["s-698 Context Scale<br/>user mode Resonite"]
  feel --> F["s-699 Self Scale<br/>Ctrl+scroll"]
  feel --> G["s-700 POV F5"]
  feel --> H["s-701 Dev Tool tip<br/>+ Open Inspector"]
  B -.->|"Grab 保持契約を共有"| C
  E -.->|"Desktop 実ジェスチャ"| F
  D -.->|"Grab 中は user scale 抑止"| E
```

| 波 | スライス | 目的 | 依存 |
|:---|:---|:---|:---|
| **A 移動** | [s-694](../slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) | デスクトップ移動の体感 | — |
| **B 掴み** | [s-695](../slices/world-editing/s-695-desktop-rmb-only-grab.md) | 誤掴み・LMB 競合の解消 | —（A と並行可） |
| **C 物の大きさ** | [s-696](../slices/world-editing/s-696-desktop-shift-scroll-item-scale.md) | 掴み中のアイテム拡縮 | s-695 推奨 |
| **D VR 拡縮** | [s-697](../slices/world-editing/s-697-xr-bimanual-grab-scale.md) | VR で物を伸ばして大きく | 既存 `two_hand` / Grab 権威 |
| **E モード** | [s-698](../slices/world-editing/s-698-context-scale-mode-toggle.md) | Context Scale＝自身（空両手） | —（s-697 と並存・Grab 中排他） |
| **F 自身** | [s-699](../slices/world-editing/s-699-desktop-ctrl-scroll-self-scale.md) | Desktop Ctrl+ホイール | —（C と並行可） |
| **G 視点** | [s-700](../slices/world-editing/s-700-desktop-pov-f5-toggle.md) | 一人称 ↔ 三人称相当 | — |
| **H ツール** | [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) | 先端選択 → Inspector | 既存 Spatial Lens Inspector |

---

## 1 PR = 1 スライスの目安

| ID | slug | 主変更境界 |
|:---|:---|:---|
| [s-694](../slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) | `desktop-gaze-locomotion-modifiers` | `client/app/.../desktop` MoveIntent・キー状態 |
| [s-695](../slices/world-editing/s-695-desktop-rmb-only-grab.md) | `desktop-rmb-only-grab` | `desktop` Grab 武装・HUD／README |
| [s-696](../slices/world-editing/s-696-desktop-shift-scroll-item-scale.md) | `desktop-shift-scroll-item-scale` | Desktop ホイール分岐・Scale scrub/Commit |
| [s-697](../slices/world-editing/s-697-xr-bimanual-grab-scale.md) | `xr-bimanual-grab-scale` | XR Grab 両手距離 → Scale・host 権威 |
| [s-698](../slices/world-editing/s-698-context-scale-mode-toggle.md) | `context-scale-mode-toggle` | `context_radial` Scale トグル + XR 空両手 UserRoot Scale |
| [s-699](../slices/world-editing/s-699-desktop-ctrl-scroll-self-scale.md) | `desktop-ctrl-scroll-self-scale` | UserRoot／自身 Scale 入力 |
| [s-700](../slices/world-editing/s-700-desktop-pov-f5-toggle.md) | `desktop-pov-f5-toggle` | カメラ POV 切替 |
| [s-701](../slices/world-editing/s-701-dev-tool-tip-open-inspector.md) | `dev-tool-tip-open-inspector` | ツール装備・先端ヒット・Inspector 起動 |

---

## 非保証（本鎖全体）

- Web Guest / wasm への同操作の完全移植
- Resonite 全ツール（ProtoFlux・フル Gizmo Options・Destroy Selected 一式）の再現
- 音声・ネットワーク権限の変更、検証スキップ
- 新規依存クレート（人承認が必要なら別決）

---

← [`feel_edit_experience.md`](../feel_edit_experience.md) · [`README.md`](../README.md)
