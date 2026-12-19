---
id: x0135
slug: step1-floating-shell
status: done
---

# x0135 — Step1 フローティング・ガラスシェル

> **ID:** `x0135` · **slug:** `step1-floating-shell` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0130, x0134]`  
> **優先度:** モック寄せ見た目レーン（「全面ダーク板」→「浮いたガラス」）

体感 1 文: Step1 が中央の角丸シェルに載り、周囲のディム越しに背後が覗いてガラス板に読める（blur なし）。

根拠: 現状 vs モック比較 · [x0134](x0134-accent-cta-discipline.md) 後続 · Enter モーダルの中央 `push_card` 先例

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Step1（＋ Federation stub）が中央 inset の `shell_payload` 板になる | G1 backdrop blur；アイコン atlas；ステッパー／ロゴ／i18n |
| オンボーディング中の chrome 全面塗りが不透明 `SHELL_FILL` ではなく半透明ディム | クローム上下バーのモック完全再現；health／online；OFFICIAL |
| 既存 Step1 ヒット／Connect フロー単体が Green | Dash／MainHub 通常タブの floating 化 |

---

## 設計（要点）

* Step1 専用 `step1_float_shell_rect` / content inset（`page_body_rect` は他タブ据え置き）
* `PageViewDashExt::push_shell` → `shell_payload` + `SHELL_FILL` + `SHELL_BORDER`
* chrome: Step1／Federation stub 時のみ全面を低 α ディム（背後が覗く下地）
* 行カード（Direct／Connections）・CTA Accent 規律は x0130–x0134 のまま

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | metrics + push_shell + chrome ディム | **done** |
| 2 | Step1／Federation 配線 + テスト | **done** |

## 完了条件

1. Step1 overlay に outer `shell_payload` が 1 枚ある。
2. Step1 時 chrome の全画面塗りが不透明 `SHELL_FILL` ではない。
3. Step1 関連ユニット／clippy Green。

## 触ったファイル

- `client/app/src/system_ui/dash/metrics.rs` — shell／content rect
- `client/app/src/system_ui/dash/mod.rs` — `push_shell`
- `client/app/src/system_ui/dash/{chrome,worlds}.rs`
- `client/app/src/system_ui/mod.rs` — Step1 断言

← [目次](../README.md) · [x0134](x0134-accent-cta-discipline.md) · [x0130](x0130-step1-g0-glass-cards.md)
