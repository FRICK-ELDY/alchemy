---
id: x0137
slug: step1-stepper-logo
status: done
---

# x0137 — Step1 ステッパー＋Alchemy ロゴ帯

> **ID:** `x0137` · **slug:** `step1-stepper-logo` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0135, x0136]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: フローティング板の先頭に Alchemy マークと `1 Server / 2 Sign in / 3 Home` が並び、Step1 だと分かる。

根拠: モックヘッダ · 提供ロゴ PNG · [x0135](x0135-step1-floating-shell.md) · [`TRADEMARKS.md`](../../../TRADEMARKS.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Step1（＋ Federation stub）ヘッダに公式マーク（RGBA）とステッパー文言 | ステッパー各段のクリック遷移；i18n；JA 切替 |
| `UiPrimKind::ImageQuad` でマークをフルカラー表示（MSDF atlas 空き領域に焼付） | 一般 PNG icon atlas（mic 等）の全面配線 |
| 既存 Step1 ヒット／Connect フローが Green | OFFICIAL バッジ；health／online |

---

## 設計（要点）

* 資産: `client/app/assets/brand/alchemy-mark.png`（256²、提供マーク）
* GPU: MSDF atlas 右下四分円に mark を blit → `ImageQuad` が同 atlas から RGBA サンプル（bind 追加なし）
* ヘッダ: `[mark] Alchemy` 左、`1 Server`(accent) / `2 Sign in` / `3 Home` 右
* タイトル行はヘッダ下へずらす

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 資産 + 目次 | done |
| 1 | ImageQuad + atlas blit | done |
| 2 | Step1 ヘッダ配線 + テスト | done |

## 完了条件

1. Step1 overlay に ImageQuad（brand）とステッパーラベルがある。
2. clippy / Step1 関連テスト Green。
3. 商標 README が資産隣にあり、OSS 混同を避ける。

## 触ったファイル

- `client/app/assets/brand/*`
- `client/app/src/spatial_lens/{prim,gpu}.rs` + `shaders/instanced_prim.wgsl`
- `client/app/src/system_ui/{paint,dash/worlds,mod}.rs`

← [目次](../README.md) · [x0136](x0136-step1-icon-atlas.md) · [x0135](x0135-step1-floating-shell.md)
