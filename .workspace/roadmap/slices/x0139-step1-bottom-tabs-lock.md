---
id: x0139
slug: step1-bottom-tabs-lock
status: done
---

# x0139 — Step1/Sign in 下バー復活＋タブ無効化

> **ID:** `x0139` · **slug:** `step1-bottom-tabs-lock` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0138]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: Server 選択と Sign in でも下タブバーが見え、Home〜Settings は灰色で押せない（Exit だけ使える）。

根拠: モック下バー · [x0135](x0135-step1-floating-shell.md) · [x0138](x0138-step1-locale-shell-widen.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `Step1Operator` / `Step1FederationStub` / `Step2Auth` で下バー描画 | Streaming / My Shop / Market などモック専用タブ |
| 上記シェルで Home〜Settings は MUTED・非ヒット | 本物の権限モデル；ログイン後ゲート変更 |
| Exit は従来どおり選択可能 | ステッパー各段クリック遷移；本物の i18n |

---

## 設計（要点）

* `OnboardingShell::shows_bottom_tabs` / `locks_nav_tabs`
* chrome: ロック時は Home〜Settings を灰色描画のみ（`register_hit` なし）；Exit は hit あり
* クリック防御: ロック中の TabHome〜TabSettings は no-op
* Step1 float shell の `bot_gap` に `BOTTOM_H` を加算；`STEP1_SHELL_PAD` を詰めて Recent 1 行を維持
* `worlds.rs` の Recent `browse_top` / 余白を下バー分に合わせて調整

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome / metrics / クリック / テスト | done |

## 完了条件

1. Step1 / Step2 で下バーが見える。
2. Home〜Settings はヒットなし；Exit はヒットあり。
3. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/{chrome,metrics,state,worlds}.rs`
- `client/app/src/system_ui/mod.rs`
- `.workspace/roadmap/{README.md,slices/x0139-…}`

← [目次](../README.md) · [x0138](x0138-step1-locale-shell-widen.md)
