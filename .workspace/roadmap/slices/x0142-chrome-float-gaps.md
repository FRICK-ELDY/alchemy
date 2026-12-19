---
id: x0142
slug: chrome-float-gaps
status: done
---

# x0142 — 上下バー＋中央シェルの余白と角丸

> **ID:** `x0142` · **slug:** `chrome-float-gaps` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0141]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: Server / Sign in / MainHub / Dash で上バー・中央・下バーが画面端から離れ、角丸の三段ガラスになる。

根拠: ユーザーモック · [x0141](x0141-chrome-bar-density.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 全 dash シェルで上下 chrome が `CHROME_EDGE` インセット＋`card_payload` 角丸 | 余白・半径のモック完全一致 |
| 中央シェルが上下バー＋`CHROME_STACK_GAP` と重ならない | 上バー mic 列の MSDF 化 |
| 中央シェル横幅＝上下 chrome（`w - 2*CHROME_EDGE`） | |
| MainHub / Dash 中央も `push_shell` 角丸 | |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome / metrics / home / テスト | done |

## 完了条件

1. Step1 で上下バーが端に接せず、card 角丸 payload がある。
2. 中央シェルが上下バーとスタックギャップ分あく。
3. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/{mod,chrome,metrics,state,home,worlds,settings,inventory,room}.rs`
- `client/app/src/system_ui/mod.rs`
- `.workspace/roadmap/{README.md,slices/x0142-…}`

← [目次](../README.md) · [x0141](x0141-chrome-bar-density.md)
