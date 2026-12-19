---
id: x0141
slug: chrome-bar-density
status: done
---

# x0141 — 上下バー高さ揃え・タブ横並び・時計中央

> **ID:** `x0141` · **slug:** `chrome-bar-density` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0140]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: 下タブがアイコン＋名前の一行になり、下バーの厚さが上バーと同じ。時計は上バー中央。

根拠: ユーザーモック · [x0140](x0140-chrome-omit-synced-close.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `BOTTOM_H == TOP_H`（44） | モック専用タブの実機能・権限ゲート |
| 各タブがアイコン左＋名前右の横並び；Tier-1 MSDF（Home/Inventory/Public/…） | mic / 音量スライダー等のトップ左列の MSDF 化 |
| 時計は canvas 中央を優先し、左 chrome／FPS と重ならないよう clamp | 極狭幅での完全非交差；mic 列のモック化 |
| Step1/Sign in でモック7タブ（Worlds〜Market は MUTED・非ヒット）を描画 | ログイン後 MainHub にもモック7タブを載せる |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome / BOTTOM_H / テスト | done |

## 完了条件

1. 下バー高さ = 上バー高さ。
2. タブはアイコン＋名前横並び。
3. 時計は中央；FPS は右端のまま。
4. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/{mod,chrome,state}.rs`
- `client/app/src/system_ui/{mod,paint}.rs`
- `client/ui-text/{build.rs,src/icon.rs,src/atlas.rs}`
- `.workspace/roadmap/{README.md,slices/x0141-…}`

← [目次](../README.md) · [x0140](x0140-chrome-omit-synced-close.md)
