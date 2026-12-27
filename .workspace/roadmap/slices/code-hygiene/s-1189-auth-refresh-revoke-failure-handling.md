---
id: s-1189
slug: auth-refresh-revoke-failure-handling
status: planned
area: [auth]
---

# s-1189 — Refresh Token の失効失敗を成功として扱わない

> 対応 Issue: [#1189](https://github.com/FRICK-ELDY/alchemy/issues/1189)  
> 参照: [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** ログアウトや不正利用の検知でセッションを失効できなかったとき、auth-server は成功として扱わず、運営者がログで気づける。

## 背景

- 失効済み Refresh Token の再利用を検知すると、`Auth.Accounts.Sessions` はファミリー全体を失効させる。その `Ash.bulk_update` の戻り値を確認していないため、失敗すると、盗まれた可能性のあるセッションが有効なまま残り、記録も残らない。
- `logout/4` も Refresh Token の失効結果を捨てており、失敗しても `204` を返す。失効前の検索が DB エラーになった場合も「該当なし」と同じ扱いになる。
- どちらもコードを読んで見つけたもので、実際の失敗は観測していない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ファミリー失効とログアウト時の失効が失敗または一部だけ成功したとき、`error` ログを出す | 失敗した失効の自動再試行や、永続キューでの後追い |
| 再利用を検知した要求には、失効の成否にかかわらず従来どおり `invalid_refresh_token` を返す | 失効の失敗をクライアントへ詳しく伝えること |
| ログアウト API は、Refresh Token の失効に失敗しても Access Token の失効を必ず試み、どちらかが失敗したら成功を返さない | クライアントの表示の変更（現在は応答を待たずにサインアウト済みと表示する） |
| ログにトークンの平文・ハッシュ・JWT を含めない | Access Token だけが失効したあとの、同じ要求の再送による Refresh Token の失効（`401` になる。残った Refresh Token は無操作期限か、別経路の失効まで有効） |

## 完了条件

1. `revoke_refresh_token_family/2` は、エラーの詳細を取得する設定（`return_errors?: true`）で実行し、`Ash.BulkResult` の状態が `:success` 以外なら、`family_id` と秘密を含まない理由の分類を `error` で出す。対象が 0 件の場合は成功とする。
2. ログアウト API は Refresh Token と Access Token の両方の失効を試みてから結果を決める。失敗時は、どちらの失効に失敗したかと理由の分類を `error` で出し、既存のエラー応答（`422`・`could not revoke token`）を返す。
3. 次の場合は、従来どおりログアウトを成功とする: Refresh Token の指定なし、該当なし（NotFound）、別ユーザーのもの、すでに失効済み（同時失効を含む）。別ユーザーのトークンは失効させない。NotFound 以外の検索エラーは失敗とする。
4. 退会処理（`Auth.Accounts.Recovery` から `logout/4` を呼ぶ経路）では、失効に失敗したら退会全体を巻き戻してエラーを返す。完了条件 2 の「Access Token の失効を必ず試みる」は、ログアウト API だけを対象とする。
5. 次をテストする:
   - ファミリー失効に失敗したとき、`error` ログが出て、応答は `invalid_refresh_token` のまま。
   - Refresh Token の失効だけに失敗したとき、`error` ログが出て、Access Token は失効し、ログアウトは成功を返さない。
   - Refresh Token の検索が NotFound 以外のエラーになったとき、ログアウトは成功を返さない。
   - 完了条件 3 の成功とする各ケースが成功する。
   - 退会処理中の失効失敗で、退会が確定しない。
   - 失敗時のログに、ダミーのトークンとハッシュが含まれない。
6. 失敗の注入方法は、本番の設定から検証や失効を無効にできないものにする。
7. `Sessions` の moduledoc を更新し、保証が変わる場合は [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md) と [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) も更新する。
8. `auth-server` の `mix format` / `mix credo --strict` / `mix test` が緑である。

## 出荷時の扱い

`auth-server/` を変更するため High Risk。自動マージせず、人の承認を待つ。

## 主変更境界

- `auth-server/lib/auth/accounts/sessions.ex`・`auth-server/lib/auth/accounts/recovery.ex`
- `auth-server/test/auth/accounts_test.exs`・`auth-server/test/auth_web/controllers/`

← [目次](../../README.md)
