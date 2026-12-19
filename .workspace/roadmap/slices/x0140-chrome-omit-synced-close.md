---
id: x0140
slug: chrome-omit-synced-close
status: done
---

# x0140 — 上バー Synced/Close/× 削除 + x0139 を main へ

> **ID:** `x0140` · **slug:** `chrome-omit-synced-close` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0139]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: 上バー右端の Synced / Close session / × が消え、時計と FPS だけが右に残る。Server / Sign in の下バーは main で見える。

根拠: ユーザー要望 · [x0139](x0139-step1-bottom-tabs-lock.md)（#460 が x0138 ブランチにのみマージされていたため main へ載せる）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| top chrome から SyncBadge / CloseSession / × を描画・ヒットしない | WidgetId 自体の削除；Exit タブの廃止 |
| 時計・FPS は上バー右端に残る | モック完全一致のトップバー（mic 列など） |
| x0139（下バー＋タブロック）が main に含まれる | Streaming 等の追加タブ |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome 削除 + テスト + x0139 同梱 PR | done |

## 完了条件

1. Step1 chrome に Synced / Close session ラベルと CloseSession / SyncBadge ヒットがない。
2. Step1 / Step2 で下バーがあり Home〜Settings は非ヒット。
3. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/chrome.rs`
- `client/app/src/system_ui/mod.rs`
- `.workspace/roadmap/{README.md,slices/x0140-…}`

← [目次](../README.md) · [x0139](x0139-step1-bottom-tabs-lock.md)
