---
id: x00fa
slug: ui-desktop-hit-f3
status: done
---

# x00fa — Dash UI 土台 F3（Desktop 画素一致・hit 共有・IME 受け口）

> **ID:** `x00fa` · **slug:** `ui-desktop-hit-f3` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00f9, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F3**  
> **体感 1 文:** Desktop の Dash が画面空間でくっきり指せ、XR レーザーと Desktop マウスが同じ panel UV 契約になり、IME の変換確定が欄に入る口が立つ。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §3.1 Desktop · §4.2 · §8 F3 · §9.3 · §13 F3 · [dash_single_board_plan.md](../dash_single_board_plan.md) · [feel_edit_experience.md](../feel_edit_experience.md)

> **feel の Wave「F3」とは別物。** 本スライスは **foundation F3**（UI 入力／Desktop 描画）のみ。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Desktop Dash が **画面空間の正射影**（`world_matrix = I` + screen `view_proj`）で描かれ、**ヒット／枠などの layout 辺**が画素グリッドにスナップされる | LOD1 ベイク（→ F5）・ページ `view` 移植（→ F4）。**MSDF グリフのサブピクセル位置**（文字エッジの整数化は非保証） |
| XR Dash（および空間板ヒット）が `spatial_lens/hit.rs` の OBB→UV を共有し、canvas は **top-left / y-down** に揃える | Context 板の hit.rs 完全移行（同契約への寄せは可・必須ではない） |
| Desktop マウス → panel UV は **画面矩形への割り算**（§4.2）。Desktop↔XR で `SystemUi::on_pointer` 契約が同じ | HitList 化（→ F4）。旧 `LayoutTree::hit_test` は当面維持 |
| Desktop が winit `WindowEvent::Ime`（Preedit / Commit / Disabled）を受け、Commit は既存テキスト欄へ入る。**フォーカスが変わりうる全経路**（ポインタ・Tab・Enter／Step 遷移・Esc・FocusLost・**Redraw/`about_to_wait` の auth settle・Redraw 末尾**）で `set_ime_allowed` を同期。`accepts_text_input` が IME 許可と入力受理の SSoT。**Commit→KeyEvent エコー抑止は Commit 側のみ note**（KeyEvent 受理では note しない＝連打欠落防止） | 変換中下線の本描画・キャレット矩形・CJK アトラス・`rustybuzz`（→ T2）・XR 仮想 KB。KeyEvent→Commit の ASCII 二重は稀なら許容 |
| 描画経路は **1 本**（`SpatialLensGpu`）。第二レンダラ／CPU Canvas／Dual を復活させない | Web Surface（→ W0） |
| 新規依存クレートを追加しない | |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | `hit.rs`: board UV（y-up）→ canvas UV（y-down）＋ header から Dash ヒット。XR `ray_hit_dash_quad*` を共有経路へ |
| **S2** | Desktop: `pack_dash_screen`・screen `view_proj`・画素スナップ・マウス割り算ヒット |
| **S3** | Desktop IME 受け口（`SystemUi` + `set_ime_allowed` + `WindowEvent::Ime`） |
| **S4** | 契約テスト・roadmap を F4 へ |

## 完了条件

1. XR Dash ポインタが `ray_panel_uv`（または同等の header 経路）経由。手書き平面と `hit.rs` の中心 UV が Y 変換後一致するテストがある。
2. Desktop 開 Dash が透視頭前板ではなく画面空間正射影。`DESKTOP_QUAD_*` メートル板ヒットに依存しない。
3. dirty でないフレームでも Dual 描画が無い（既存 F2 契約を壊さない）。
4. `WindowEvent::Ime::Commit` がフォーカス欄へ入り、Preedit 文字列を保持できる。CJK 字形の表示品質は非保証。
5. 関連 `cargo test -p client`（触った経路）Green。roadmap / feel / foundation の「次の着手」が **F4** を指す。

## 触ったファイル

- `client/app/src/spatial_lens/{hit,gpu,mod}.rs`
- `client/app/src/system_ui/{dash_panel,mod}.rs`
- `client/app/src/surface/{desktop/mod.rs,xr/input.rs}`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md)
