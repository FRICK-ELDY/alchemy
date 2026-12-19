---
id: x0133
slug: theme-accent-teal
status: done
---

# x0133 — Theme Accent ティール化

> **ID:** `x0133` · **slug:** `theme-accent-teal` · **status:** `done` · **area:** `[client, ui-core, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0130]`  
> **優先度:** モック寄せ見た目レーン（G0／密度の次）

体感 1 文: Connect／Login／Synced など Accent 面が一色のティールで揃い、青 CTA の開発者感が消える。

根拠: 添付モック CTA `#4FD1C5` · [x0132](x0132-step1-layout-density.md) 後続 · Theme SSoT [`theme.rs`](../../../client/ui-core/src/theme.rs)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `ColorRoles::accent` / `legacy::ACCENT` / Dash・Lens の `ACCENT` 利用がティールになる | CTA 専用の第二 Accent；アイコン atlas；ステッパー／ロゴ／i18n |
| `SELECT_RING`（選択縁シアン）と Accent 塗りは役割分離のまま | G1 blur；health／online；Federation 実接続 |
| Theme／glass 単体が Green | 全画面の目視ピクセル一致 |

---

## 設計（要点）

* Theme 全体の `accent` のみ変更（CTA 限定の二重色は作らない）
* 値: `Color::new(0.31, 0.82, 0.77, 1.0)` ≈ `#4FD1C5`
* `glass::ACCENT` は Theme re-export のため呼び出し側の差し替え不要
* `SELECT_RING`・`field_focus` は触らない

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Theme accent 更新 | **done** |
| 2 | 単体 Green | **done** |

## 完了条件

1. `ColorRoles::DEFAULT.accent` がティール。
2. Connect／Login／Synced が同色になる（Theme 経由）。
3. ui-core／glass 関連テスト Green。

## 触ったファイル

- `client/ui-core/src/theme.rs` — `accent` 値
- （任意）`client/app/src/spatial_lens/glass.rs` — 回帰テスト

← [目次](../README.md) · [x0132](x0132-step1-layout-density.md) · [x0130](x0130-step1-g0-glass-cards.md)
