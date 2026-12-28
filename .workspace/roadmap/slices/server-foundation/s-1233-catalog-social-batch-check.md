---
id: s-1233
slug: catalog-social-batch-check
status: planned
area: [world, auth]
depends_on: [s-1124]
---

# s-1233 — ルーム一覧の社交関係チェックを一括化する

> 対応 Issue: [#1233](https://github.com/FRICK-ELDY/alchemy/issues/1233)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** フレンド限定のルームが多くても、ルーム一覧がすぐに表示される。

## 背景

- `world-server/lib/world/rooms/catalog.ex` は候補ごとに `World.RoomAccess.authorize/4` を呼び、社交関係の確認を直列の HTTP で行う。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| auth-server に一括照会 API を設け、一覧 1 回あたりの照会をまとめる | 照会結果の長期キャッシュ |
| 照会に失敗した行は従来どおり表示しない | — |
| 一括照会の件数に上限を設け、S2S 認証を維持する | — |

## 完了条件

- [ ] 一覧取得時の auth-server への照会が 1 回または少数回になる
- [ ] 失敗時に該当行を除外するテストがある
- [ ] 既存の可視性テストが緑
- [ ] [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[auth-server.md](../../../0_doc/architecture/auth-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `world-server/lib/world/rooms/catalog.ex`
- `world-server/lib/world/auth_access.ex`
- `world-server/lib/world/room_access.ex`
- `auth-server/lib/auth_web/router.ex`
- `auth-server/lib/auth_web/controllers/access_controller.ex`
- `auth-server/lib/auth/access.ex`
- `auth-server/lib/auth/social.ex`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
