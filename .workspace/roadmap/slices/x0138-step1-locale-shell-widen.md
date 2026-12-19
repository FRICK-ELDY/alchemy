---
id: x0138
slug: step1-locale-shell-widen
status: done
---

# x0138 — Step1 シェル拡幅・ロゴ拡大・翻訳切替モック

> **ID:** `x0138` · **slug:** `step1-locale-shell-widen` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0137]`  
> **優先度:** モック寄せ見た目レーン（オンボーディング骨格）

体感 1 文: Step1 板が横に広がり、ロゴが読みやすく、灰色の EN/JA ボタンが並ぶ（文言はまだ切替しない）。

根拠: 実機スクショ · [x0137](x0137-step1-stepper-logo.md) · [x0135](x0135-step1-floating-shell.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `step1_float_shell_rect` の横幅を広げ、マークを大きくする | 本物の i18n / 文字列カタログ；Settings への言語永続化 |
| Step1（＋ Federation stub）ヘッダに灰色 `EN`/`JA` トグルモック | クリックで UI 文言が切り替わること |
| 既存 Step1 ヒット／Connect フローが Green | モックピクセル一致；ステッパー遷移 |

---

## 設計（要点）

* シェル: 幅比率・clamp 上限を上げ、side_gap を少し詰める
* マーク: ヘッダ内 ~40dp、ワードマークは左
* ステッパー: パネル中央寄せ；ロケール灰色ボタンはヘッダ右端（モックどおり）
* ロケール: `DashState::step1_locale_ja` のみ（SharedDashLogic 非ミラー）。ラベル表示切替のみ

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | 幅・ロゴ・トグル配線 + テスト | done |

## 完了条件

1. Step1 overlay に灰色ロケールボタンがあり、クリックで EN/JA ラベルが切り替わる。
2. シェル幅・マークサイズが x0137 より大きい（定数／アサーション）。
3. clippy / Step1 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/{metrics,worlds,state}.rs`
- `client/app/src/system_ui/{layout,facet,mod}.rs`
- `.workspace/roadmap/{README.md,slices/x0138-…}`

← [目次](../README.md) · [x0137](x0137-step1-stepper-logo.md)
