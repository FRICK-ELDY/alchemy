---
id: s-987
slug: gateway-preferences
status: done
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-976]
---

# s-987 — 認証前の表示・軽量設定パネル（gateway-preferences）

> 対応 Issue: [#987](https://github.com/FRICK-ELDY/alchemy/issues/987)

**届ける結果（体感 1 文）:** サインイン前でも動きを減らす・軽量表示などの表示設定を開いて調整でき、閉じると元の画面とフォーカスへ自然に戻れる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（D. 読みやすさと設定）· 関連 [#572](https://github.com/FRICK-ELDY/alchemy/issues/572)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Welcome / サインイン画面から認証不要の表示設定（動きを減らす・軽量表示・閉じる）だけを開閉できる | 認証後の全 Settings カテゴリの開放 |
| FPS などの診断表示を既定で隠し、必要な場合のみ表示できるようにする | 言語切替の実翻訳（[s-988](s-988-gateway-language.md)） |
| 設定変更を端末に永続化し、再起動後も効くこと。変更時にネットワーク送信や接続先変更を起こさない | 追加景観（遠景・粒子等）の軽量表示による描画切替本体（[s-985](s-985-garden-scenery.md) で参照） |

## 完了条件

- [x] Welcome / サインインから表示設定を開閉でき、閉じた際に元の画面とフォーカスへ戻ることをテストで固定する
- [x] 動きを減らす・軽量表示の設定が端末へ保存され再起動後も維持されること、変更時に通信・接続先変更が発生しないことを確認する
- [x] FPS 等の診断表示が既定で非表示であることを確認する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #987`

## 主変更境界

- `client/app/src/system_ui/dash/settings/`
- `client/app/src/system_ui/click/`・端末表示設定永続化

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-976](s-976-responsive-welcome.md) · 次: [s-988](s-988-gateway-language.md)
