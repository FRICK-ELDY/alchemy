---
id: s-976
slug: responsive-welcome
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-975]
retires: [step1-primary-picker]
---

# s-976 — 初回 Welcome 画面と可変レイアウト（responsive-welcome）

> 対応 Issue: [#976](https://github.com/FRICK-ELDY/alchemy/issues/976)

**届ける結果（体感 1 文）:** 初回起動時の主操作が「はじめる」一つに整理され、庭を隠さずにどの画面サイズでも迷わず先へ進める。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§3・§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 初回 Step1 本文を Welcome 画面へ置き換え、接続先（`FRICK public · frick-eldy.com`）を明示したうえで「はじめる」から既存の接続先適用経路へ進む | `OFFICIAL` バッジ・自動入室・Coming soon タブの追加 |
| 「別のサーバーに接続」から接続先一覧へ遷移でき、戻るだけでは接続先設定を変更しない | 接続先一覧の段階表示・スクロール改善（[s-977](s-977-responsive-picker.md)） |
| 狭幅（640dp 未満）は上下、広幅は左右に庭の操作領域を確保し、認証前に使えないタブ・FPS・ステッパーを主画面から外す | 庭の 3D 描画とインタラクション（[s-981](s-981-local-garden.md)・[s-982](s-982-crystal-touch.md)） |

## 引退条件と目標レビュー期日（`step1-primary-picker`）

- 初回起動の主画面を従来の接続先リスト直表示から Welcome 画面へ切り替える（接続先一覧自体は副画面として維持）。
- **引退条件**: Welcome から既存の接続全経路（プリセット・履歴・直接入力・詳細 4 欄・終了・警告表示）へ到達できることをテストで固定する。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [ ] 初回は「はじめる」1 回で認証画面へ進み、クリックと Enter の対象接続先が一致する（意図せず localhost へ進まない）
- [ ] 履歴あり・認証復元済みのユーザーに余分な Welcome を挟まない
- [ ] 480×800・960×540・1280×720・1920×1080・3440×1440 で警告・終了・「別のサーバーに接続」に到達でき、非表示部品に hit が残らないことをテストで固定する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #976`

## 主変更境界

- `client/app/src/system_ui/dash/{worlds/step1,chrome/bars,state/navigation,metrics}.rs`
- `client/app/src/system_ui/{click/step1,text_input}.rs`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-975](s-975-desktop-viewport.md) · 次: [s-977](s-977-responsive-picker.md)
