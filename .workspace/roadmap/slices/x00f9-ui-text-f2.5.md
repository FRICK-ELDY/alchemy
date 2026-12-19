---
id: x00f9
slug: ui-text-f2.5
status: done
---

# x00f9 — Dash UI 土台 F2.5（ui-text T1）

> **ID:** `x00f9` · **slug:** `ui-text-f2.5` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr, web]` · **depends_on:** `[x00f8, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F2.5**  
> **体感 1 文:** Dash の ASCII ラベルが同梱フォント由来の MSDF（小サイズはラスタ）で読め、5×7 ドット感が消える。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §9・§13 F2.5 · [dash_single_board_plan.md](../dash_single_board_plan.md) · [feel_edit_experience.md](../feel_edit_experience.md) · [user_font_plan.md](../user_font_plan.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `client/ui-text`（`alchemy-ui-text`）が MPL-2.0・`TextShaper` 実装・フォントチェーン口（指定 → 同梱既定 → CJK 予約） | CJK 本線グリフ・LRU 動的アトラス（→ T2 / UF） |
| ビルド時に ASCII printable + Icon 枠を MSDF 512² とラスタ（サイズ別）へ焼き同梱 | ユーザーフォント（→ UF2）・`rustybuzz`（人承認帯） |
| `ui-text` が画面上 px / 文字種から `AtlasKind`（MSDF \| Raster）を決める | Bidi・リガチャ・完全シェーピング（→ T2） |
| paint_adapter / Lens が ui-text の UV・advance を使い、`glyph_bits` 5×7 bake を削除 | F3 画素一致・IME・F4 `view` 移植 |
| 承認済み依存: `ttf-parser` / `fdsm` / `fdsm-ttf-parser`（build 専用）。`image` / `nalgebra` は **build-only・`default-features = false`** で fdsm bake API 駆動に限る。wasm 実行時は焼き込みバイトのみ | `cosmic-text` / `etagere`・runtime の `image` / 未承認クレート |

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | `alchemy-ui-text` 骨格（FontChain / DefaultShaper / AtlasKind / 禁則・LRU） |
| **S2** | build.rs: Source Sans 3 + fdsm で MSDF/ラスタ焼き込み |
| **S3** | paint_adapter / Lens GPU 配線・5×7 削除 |
| **S4** | テスト・CI wasm・roadmap を F3 へ |

## 完了条件

1. `cargo test -p alchemy-ui-text` Green。wasm32 で `alchemy-ui-text` がビルドできる（fdsm なし）。
2. `glyph_bits` / 5×7 bake がリポジトリに残っていない。
3. Dash / Lens が ui-text アトラス経由で ASCII を描く。
4. 関連 `cargo test -p client`（触った経路）Green。
5. roadmap / feel / foundation の「次の着手」が **F3** を指す。

## 触ったファイル

- `client/ui-text/`（新設: FontChain / DefaultShaper / build.rs bake / Source Sans 3）
- `client/Cargo.toml` / `client/app/Cargo.toml`
- `client/app/src/system_ui/paint_adapter.rs`
- `client/app/src/spatial_lens/{msdf,gpu,extract,mod}.rs` · `shaders/instanced_prim.wgsl`
- `.github/workflows/rust-ci.yml`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md)
