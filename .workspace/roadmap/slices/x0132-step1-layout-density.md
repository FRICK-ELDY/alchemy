---
id: x0132
slug: step1-layout-density
status: done
---

# x0132 — Step1 レイアウト密度（モック寄せ）

> **ID:** `x0132` · **slug:** `step1-layout-density` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0130, x0126]`  
> **優先度:** G0 配線後の見た目差（余白・階層・プレビュー冗長さ）

体感 1 文: Step1 が「開発者パネル」ではなく、見出し＋薄い Direct 行＋Connections リストとして一息で読める。

根拠: 現状スクショ vs 添付モック差分 · [memo/step1-connection-profile.md](../memo/step1-connection-profile.md) · [x0130](x0130-step1-g0-glass-cards.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Direct カードの縦余白を詰め、閉じた Advanced プレビューを小さくする | Accent ティール化；アイコン atlas；ステッパー／ロゴ／i18n |
| 「Create a new connection」見出しを外し、Direct をリストと同階層に見せる | WidgetId・Connect／Advanced 挙動の意味変更 |
| Connections 行高・内側パディング・Connect ボタン高をコンパクトに揃える | G1 blur；health／online；Federation 実接続 |
| 既存 Step1 ヒット／フロー単体が Green | Settings Connection 面の同密度必須 |

---

## 設計（要点）

* 触るのは主に [`worlds.rs`](../../../client/app/src/system_ui/dash/worlds.rs) の `build_step1_operator_view_inner`
* glass payload／挙動は x0130 のまま（layout のみ）
* 閉じたプレビューは scheme を落とした host 一行（`step1_preview_host`）
* Recent 行の副題は **auth_url 全文のまま**（識別キー。host-only 揃えは任意の後続）
* Advanced 展開時の 4 欄は残す（トグルで出す契約は x0127）
* `direct_h` は配置と同じ `STEP1_*` オフセットから組み立てる

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Direct／Connections 密度 | **done** |
| 2 | 単体 Green | **done** |

## 完了条件

1. 閉じた Direct の縦が以前より短い（プレビュー＋余白削減が目視／定数で分かる）。
2. 「Create a new connection」が強調見出しとして残らない（削除または MUTED 弱表示）。
3. Step1 関連ユニットテスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/worlds.rs` — 密度定数・見出し削除・preview 短縮
- `client/app/src/system_ui/mod.rs` — Step1 断言（見出し非表示・host preview）

← [目次](../README.md) · [x0130](x0130-step1-g0-glass-cards.md) · [x0126](x0126-step1-frick-public-list.md)
