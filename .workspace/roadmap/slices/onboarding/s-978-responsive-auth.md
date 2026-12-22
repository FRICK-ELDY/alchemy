---
id: s-978
slug: responsive-auth
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-977, s-974]
---

# s-978 — サインイン・新規登録画面の簡素化と可変対応（responsive-auth）

> 対応 Issue: [#978](https://github.com/FRICK-ELDY/alchemy/issues/978)

**届ける結果（体感 1 文）:** 未認証時の不要な Guest / Friends 欄がなくなり、どの画面サイズでもキーボードと IME を含めてサインイン・新規登録を迷わず完走できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3・§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（B. 画面に合わせる）· 関連 [#572](https://github.com/FRICK-ELDY/alchemy/issues/572)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 未認証画面から Guest / Friends の空欄を外し、運営名・接続先変更・フォーム（1 列）・利用規約・再試行・戻る導線に絞る | 認証プロトコル・トークン検証・Remember Me 保管契約の変更 |
| ログアウト後の Login タブ選択と戻り先を明示し、接続先をまたいで秘密欄（パスワード等）を持ち越さない | UIX Phase B への全面移植（`alchemy-uix-plan.md` 側で管理） |
| 低い窓でもフォーカス欄・確定操作・所属警告が隠れず、IME 変換中の Enter が送信にならない | |

## 完了条件

- [ ] 登録・ログイン・規約再同意・失敗・戻るをキーボード操作のみでも完走できることをテストで固定する
- [ ] IME 変換中の Enter で誤送信しないこと、接続先切替やログアウトで秘密欄が消去されることを確認する
- [ ] 480×800・960×540・1280×720・1920×1080 でフォーム・確定ボタン・所属警告が重ならないことを確認する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #978`

## 主変更境界

- `client/app/src/system_ui/dash/home/{account,affiliation}.rs`
- `client/app/src/system_ui/dash/tos.rs`
- `client/app/src/surface/desktop/ime_flow.rs` 周辺

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-977](s-977-responsive-picker.md) · 次: [s-980](s-980-retire-fixed-desktop-dash.md)
