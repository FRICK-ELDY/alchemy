---
id: x0102
slug: ui-xr-ime-candidate-bridge
status: done
---

# x0102 — XR IME OS 候補ブリッジ（Active Focus）

> **ID:** `x0102` · **slug:** `ui-xr-ime-candidate-bridge` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[vr]` · **depends_on:** `[x00fa, x0101, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / E2-1 XR IME**  
> **体感 1 文:** VR で公式 KB を打つと OS IME の変換中文字と候補が HMD 内に見え、選ぶと Desktop と同じ Active Focus 欄に確定する。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §9.3 · [feel_edit_experience.md](../feel_edit_experience.md) · [memo/alchemy-expansion.md](../memo/alchemy-expansion.md) E2-1 · 会話決定（1-B 候補 strip + 2-B VR KB→OS IME · `windows` 人承認）

> **公式仮想 KB（x0101）はキー供給源。** 本スライスは **OS IME の Preedit / 候補を XR へブリッジ**する。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| XR テキストフォーカス中、Companion が `set_ime_allowed(true)` し OS IME をホスト | Desktop 画面上の仮想 KB |
| 公式 KB の Char/Space/Backspace/Enter/ImeToggle/ImeLang が OS IME へ注入され、Preedit/Commit が Active Focus に届く。Hide は IMM `CPS_CANCEL` のみ（`VK_ESCAPE` / Dash toggle しない） | かな配列・フリック・親指タイプ |
| Preedit が XR フォーカス欄に見える（下線スタイルの完成は非保証） | キャレット矩形・選択範囲の完全 UI |
| 候補 strip: IMM → TSF UI element → preedit フォールバックの順で非空を保証（変換中）。ヒット＝描画、クリックで `NI_SELECTCANDIDATESTR` + `CPS_COMPLETE`→Commit | 全 IME の候補ページング／読み仮名併記の完全パリティ |
| ImeToggle = 現プロファイルの open/close（**OFF は Latin**: KeyEvent 受理、inject 前に強制オープンしない）；ImeLang = インストール済み入力言語（HKL）巡回；ラベルは `ImeFace` スナップショット駆動 | OS に無い言語パックの自動インストール；配列固有 UI（2벌식など） |
| Companion フォーカス点滅中は候補ミラーを消さない | Solo Desktop のフォーカス喪失時クリア（従来どおり） |
| hit = paint（候補セルごと）; 既存 `on_ime_*` / `on_text_input` をシンクに再利用 | F5 LOD1・文言カタログ・ユーザー自作 KB |
| Windows `windows` クレート（IMM + SendInput + TextServices/COM feature 拡張）のみ新規依存 | macOS/Linux XR IME |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・`windows` 依存・roadmap「次の着手」を x0102 へ |
| **S2** | SharedState `ImeBridge`（snapshot / key inject / candidate select） |
| **S3** | Desktop Companion: IMM 候補読取 + SendInput 注入 + IME フォーカス連動 |
| **S4** | SystemUi Preedit 表示・候補 strip view・KB→inject 分岐と契約テスト |
| **S5** | XR pack/hit・テスト Green・done・次を **F5**（**done**） |

## 完了条件

1. VR フォーカス中に公式 KB でローマ字相当を打つと、XR 欄に Preedit が見える（Companion OS IME 経由）。
2. 候補 strip が非空（IME が候補を返したとき）で、セル hit = paint。クリックで Commit が Active Focus に入る。
3. KB モジュールは HomeField/auth を知らないまま（inject イベントのみ）。
4. Desktop Solo の既存 IME Commit テストが落ちない。
5. `cargo test -p client` Green。feel / foundation / README の次が **F5**。

## 触ったファイル

- `client/app/src/surface/ime_bridge.rs`（新設）
- `client/app/src/surface/desktop/ime_bridge_win.rs`（新設・cfg windows）
- `client/app/src/ime_candidates.rs`（新設）
- `client/app/{Cargo.toml,src/{main,scene,system_ui,surface}/**}`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x0101](x0101-ui-official-virtual-keyboard.md)
