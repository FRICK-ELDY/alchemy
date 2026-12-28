---
id: s-1232
slug: persistence-layer-consolidation
status: planned
area: [world, auth]
depends_on: [s-1230]
retires: [world-server/ash]
---

# s-1232 — 永続化層と認可の置き場所を整理する

> 対応 Issue: [#1232](https://github.com/FRICK-ELDY/alchemy/issues/1232)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** サーバーの永続化と認可の書き方がそろい、将来のデータベース移行の見通しが立つ。

## 背景

- world-server の Ash リソースは `Room` の 1 つだけで、`Repo.query` が 48 箇所ある。
- `World.Repo` は後から Postgres に差し替えられると説明しているが、SQLite 固有の SQL に依存している。
- auth-server は Ash リソースを持つが `Ash.Policy` を使っていない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| world-server の永続化を Ecto に統一し、生 SQL を減らす | Postgres への実移行 |
| 残る SQLite 固有の箇所を文書化する | — |
| auth-server の主要な認可を Ash ポリシーで表す | 認可規則そのものの変更 |

## Phase

1. world-server の `Room` を Ecto に移し、生 SQL を整理する
2. auth-server の認可を Ash ポリシーへ寄せる

## 引退条件と目標レビュー期日

- **引退対象**: `world-server/ash`
- **引退条件**: `Room` を Ecto スキーマへ移し、world-server の既存テストが通ること。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] world-server から Ash 依存がなくなり、既存テストが緑
- [ ] auth-server の主要リソースにポリシーと拒否のテストがある
- [ ] Postgres 移行時に必要な作業を文書化する
- [ ] [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[auth-server.md](../../../0_doc/architecture/auth-server.md)・[world-server.md](../../../0_doc/architecture/world-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `world-server/lib/world/repo.ex`
- `world-server/lib/world/rooms/`
- `world-server/lib/world/domain.ex`
- `world-server/mix.exs`
- `world-server/docker-compose.yml`
- `auth-server/lib/auth/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
