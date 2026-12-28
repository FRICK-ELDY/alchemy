---
id: s-1236
slug: auth-argon2-concurrency-limit
status: planned
area: [auth]
---

# s-1236 — Argon2 の同時実行を制限する

> 対応 Issue: [#1236](https://github.com/FRICK-ELDY/alchemy/issues/1236)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md)

**届ける結果（体感 1 文）:** ログインやパスワード変更が集中しても、auth-server のメモリと DB 接続が枯渇しにくい。

## 背景

- Argon2 は既定で 1 回 64MiB を使い、同時実行数の上限がない。
- `auth-server/lib/auth/accounts/recovery.ex` は DB トランザクション内でパスワードをハッシュする。
- `change-password` にレート制限がない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Argon2 の同時実行数を制限し、超過時は再試行可能なエラーを返す | ハッシュ強度の引き下げ |
| 超過時の応答はアカウントの有無にかかわらず同じになる | 応答時間の完全な均一化 |
| ハッシュ計算をトランザクションの外で行い、更新の原子性は保つ | — |
| `change-password` にレート制限を設ける | — |

## 完了条件

- [ ] 同時実行数の上限が効くテストがある
- [ ] 超過時に、存在するアカウントと存在しないアカウントで同じ応答を返すテストがある
- [ ] パスワード再設定と変更でハッシュ計算がトランザクション外になる
- [ ] `change-password` のレート制限テストがある
- [ ] [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md)・[auth-server.md](../../../0_doc/architecture/auth-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `auth-server/lib/auth/password.ex`
- `auth-server/lib/auth/accounts/recovery.ex`
- `auth-server/lib/auth/accounts/changes/`
- `auth-server/lib/auth/accounts/user.ex`
- `auth-server/lib/auth_web/router.ex`
- `auth-server/lib/auth_web/plugs/rate_limit.ex`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
