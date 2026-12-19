---
id: x00f7
slug: ui-core-f1
status: done
---

# x00f7 — Dash UI 土台 F1（ui-core 新設）

> **ID:** `x00f7` · **slug:** `ui-core-f1` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr, web]` · **depends_on:** `[x00ec, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F1**  
> **体感 1 文:** （本スライスは描画切替なし）同じ Theme・同じ入力なら同じ PaintList が出る汎用 UI コアが立ち、以降の Dash 差し替えの土台になる。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §13 F1 · [dash_single_board_plan.md](../dash_single_board_plan.md) P1〜P6 · [feel_edit_experience.md](../feel_edit_experience.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `client/ui-core`（`alchemy-ui-core`）が MPL-2.0・`#![forbid(unsafe_code)]`・Dash / GPU / 時計 / ファイル / スレッド非依存 | 既存 Dash の見た目切替・旧 CPU Canvas 削除（→ F2） |
| Theme が `glass.rs` の色・半径・LOD2 の値の SSoT。`glass.rs` はトークンを持たず Theme を参照する | ユーザーフォント・CJK 本線（→ F2.5 / UF） |
| `UiBuilder`・Interaction・トゥイーン表・`Resp<T>`・`TextShaper` トレイト・PaintList / HitList | ページの `view` 全面移植（→ F4）・インスタンス描画パイプライン（→ F2） |
| 同じ **view** 入力（状態・Theme・パネルサイズ・`now`）→ 同じ構造の PaintList（スナップショット）。hover/press 色は view 後の `resolve_interactive_colors(InteractionState)` の純関数 | 完全 flex（taffy 等の新規依存は未承認のため簡易 stack のみ） |
| `wasm32-unknown-unknown` でビルドでき、CI がサイズを記録する | Web Surface 全体・ブラウザでの Dash 表示（→ W0 以降） |
| 新規依存クレートを追加しない | `rustybuzz` / MSDF 生成クレートの導入（T1/T2・人承認帯） |
| | foundation §4 の **`Scroll` イベント**（F1 未実装・スクロール容器は F4 以降） |

## 完了条件

1. workspace に `alchemy-ui-core` が入り、`cargo test -p alchemy-ui-core` が Green。
2. PaintList スナップショットテストが少なくとも 1 本ある。
3. `glass.rs` に色・半径・LOD2 定数の定義が残っていない（Theme 参照または再エクスポートのみ）。
4. Rust CI に ui-core の wasm ビルド＋サイズ記録ジョブがある。
5. roadmap / feel / foundation の「次の着手」が F2（または本スライス done）を指す。

## 触ったファイル

- `client/ui-core/`（新設: Theme / UiBuilder / Interaction / Tween / Resp / TextShaper / PaintList）
- `client/Cargo.toml` / `client/app/Cargo.toml`
- `client/app/src/spatial_lens/glass.rs`（トークンは Theme 再エクスポートのみ）
- `.github/workflows/rust-ci.yml`（wasm32 ジョブ・forbid 一覧）
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md)
