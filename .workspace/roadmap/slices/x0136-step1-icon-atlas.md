---
id: x0136
slug: step1-icon-atlas
status: done
---

# x0136 — Step1 アイコン atlas（link / server）

> **ID:** `x0136` · **slug:** `step1-icon-atlas` · **status:** `done` · **area:** `[client, ui-text, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x00ed, x0135]`  
> **優先度:** モック寄せ見た目レーン（行の製品感）

体感 1 文: Direct 入力左に link、Connections 行左に server の MSDF アイコンが付き、プレースホルダ四角ではなく本物の Glyph に見える。

根拠: モック Step1 · [x0135](x0135-step1-floating-shell.md) 後続 · Tier-1 atlas [x00ed](x00ed-static-msdf-t1.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Tier-1 `IconId::{Link,Server}` を bake＋`map_dash_icon` で MSDF 描画 | PNG atlas 経路；新規 Hex/Cargo 依存 |
| Step1 Direct ホスト欄左に `"link"`、FRICK／Recent 行左に `"server"` | OFFICIAL バッジ；health／online；ステッパー／ロゴ |
| 既存 Step1 ヒット／Connect フロー単体が Green | chrome mic/sync 等の PNG 名を MSDF 化 |

---

## 設計（要点）

* `ICON_COUNT` 4→6、手続き SDF で Link（二重リング）／Server（ラック外形＋横線）
* `map_dash_icon("link"|"server")` → MsdfGlyph（未知名は従来どおりプレースホルダ）
* Step1 アイコンは **22px**（raster 閾値 20 超え）＋太め stroke で擦れを避ける
* 行ラベルはアイコン幅＋ギャップ分だけ右へずらす
* 商標ロゴ・OFFICIAL は置かない

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | IconId + bake + map | **done** |
| 2 | Step1 配線 + テスト | **done** |

## 完了条件

1. `push_icon(..., "link"|"server")` が `MsdfGlyph` になる。
2. 既定 Step1 overlay に `"link"` と `"server"` meta がある。
3. ui-text／client clippy・関連テスト Green。

## 触ったファイル

- `client/ui-text/src/{icon,atlas}.rs` / `build.rs`
- `client/app/src/system_ui/paint.rs` — map
- `client/app/src/system_ui/dash/worlds.rs` — Step1
- `client/app/src/system_ui/mod.rs` — 断言

← [目次](../README.md) · [x0135](x0135-step1-floating-shell.md) · [x00ed](x00ed-static-msdf-t1.md)
