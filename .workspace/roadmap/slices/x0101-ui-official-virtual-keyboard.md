---
id: x0101
slug: ui-official-virtual-keyboard
status: done
---

# x0101 — 公式仮想キーボード（Active Focus 文字供給）

> **ID:** `x0101` · **slug:** `ui-official-virtual-keyboard` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[vr]` · **depends_on:** `[x00fa, x0100, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / XR 文字供給（E2-1 入口）**  
> **体感 1 文:** VR で欄を指したとき、公式キーボードから文字が同じ Active Focus 口に入り、Desktop IME と同じ欄に載る。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §9.3 · [feel_edit_experience.md](../feel_edit_experience.md) · [memo/alchemy-expansion.md](../memo/alchemy-expansion.md) E2-1 · 会話決定（公式 KB = producer / ユーザー自作は後続 Fc・U2）

> **XR IME 候補ブリッジとは別物。** 本スライスは **キー入力の供給源**（公式アイテム）。OS IME 候補の 3D 表示は後続。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| **VR のみ**: テキスト欄フォーカス中に公式 KB が **Dash とは別の head-locked ボード**として出る | Desktop 画面上の仮想 KB（Desktop は OS/IME） |
| キー押下が既存 `on_text_input` / `on_home_backspace` / `on_home_enter` へ流れる（欄固有知識を KB が持たない） | 日本語かな配列・フリック・親指タイプ完成形 |
| `VirtualKeyboard` モジュールが KeyEvent producer（HomeField / auth を知らない） | ユーザー自作 KB の装着・Spawn（→ Fc / U2・信頼境界） |
| QWERTY + 数字 + Space / Backspace / Enter / Shift / Hide | CJK 変換・候補ウィンドウ（→ XR IME 後続） |
| ヒット矩形＝描画矩形（キーごと）; 専用 canvas 960×280 | hover 色の prim 部分更新・LOD1 |
| 新規依存クレートを追加しない | WidgetId 登録（KeyId 経路） |

## 付随（companion auth）

| 保証する | 保証しない |
|:---|:---|
| XR Step1 → Step2（`home_session_actions_enabled`）と Login/Register を PresentationGate + `XrAuthHandoff` で Desktop に依頼 | XR スレッド上の auth HTTP / Zenoh |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・roadmap「次の着手」を x0101 へ |
| **S2** | `virtual_keyboard` モジュール（layout / hit / KeyEvent / AdaptedLayout view） |
| **S3** | `SystemUi` 配線（表示ゲート・クリック→シンク・pack 追記） |
| **S4** | 契約テスト・roadmap を **XR IME** または **F5** へ（**done**） |
| **S5** | KB を Dash 外独立ボード（VR only）+ companion Step1/Login 配線 |

## 完了条件

1. VR: テキスト欄フォーカス中、公式 KB の paint が非空（独立ボード）。フォーカス無し / Desktop では空。
2. キー `a` クリックでフォーカス欄に `"a"` が入る（Shift 時は `"A"`）。Backspace / Enter が既存経路と一致。
3. KB の各ヒット矩形が、同 layout 内のどれかの paint prim 矩形と等しい。
4. KB モジュールが `HomeField` / auth HTTP を参照しない。
5. 関連 `cargo test -p client` Green。feel / foundation / README の次が **XR IME** または **F5**。

## 触ったファイル

- `client/app/src/virtual_keyboard/mod.rs`（新設）
- `client/app/src/system_ui/{mod,dash_panel}.rs`
- `client/app/src/{main,surface/desktop,surface/xr,surface/hotswitch}/…`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x0100](x0100-ui-context-radial-view.md)
