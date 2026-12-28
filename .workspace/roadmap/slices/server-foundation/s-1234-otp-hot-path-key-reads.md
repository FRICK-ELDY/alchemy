---
id: s-1234
slug: otp-hot-path-key-reads
status: planned
area: [world, assets, shared]
---

# s-1234 — 鍵と JWKS の読み出しを直列処理から外す

> 対応 Issue: [#1234](https://github.com/FRICK-ELDY/alchemy/issues/1234)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [03_shared.md](../../../0_doc/architecture/current/03_shared.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** 認証要求が集中したり JWKS の取得先が不調だったりしても、ほかの要求が待たされない。

## 背景

- `world-server/lib/world/assets/jwks.ex` と `assets-server/lib/assets/world/jwks.ex` は `handle_call` の中で同期取得し、失敗時にクールダウンを記録しない。
- `world-server/lib/world/token/keys.ex` と `assets-server/lib/assets/spawn_ticket/keys.ex` は毎回 `GenServer.call` で鍵を返す。
- 掃除時刻の記録に `:persistent_term` を定期更新している箇所がある。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| JWKS の読み出しは ETS、更新はバックグラウンドで行い、失敗時もクールダウンする | JWKS 取得先の可用性 |
| 署名鍵の読み出しを auth-server と同じく `:persistent_term` にする | — |
| 頻繁に更新する値は `:atomics` などに置く | — |
| 鍵がない場合は fail-closed のままにする | — |
| 未知の `kid` を受けたときは、クールダウンの範囲で JWKS の更新を 1 回だけ起動する。更新中に届いた未知の `kid` の要求はすべて同じ更新の結果を待ち、既知の鍵の要求は待たせない | クールダウン中の未知 `kid` の受理 |

## 完了条件

- [ ] JWKS 取得が遅延しても既知の鍵の読み出しが待たされないテストがある
- [ ] 取得失敗後にクールダウンするテストがある
- [ ] 鍵ローテーション直後の新しい `kid` で並行して届いた要求を、1 回の更新ですべて受け入れられるテストがある
- [ ] 署名鍵の読み出しが `GenServer.call` を通らない
- [ ] 掃除時刻の記録が `:persistent_term` を使わない
- [ ] [03_shared.md](../../../0_doc/architecture/current/03_shared.md)・[05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix test` が緑。world-server と assets-server は `mix credo --strict` も緑

## 主変更境界

- `world-server/lib/world/assets/jwks.ex`
- `assets-server/lib/assets/world/jwks.ex`
- `shared/alchemy_auth_client/lib/alchemy_auth_client/jwks.ex`
- `world-server/lib/world/token/keys.ex`
- `assets-server/lib/assets/spawn_ticket/keys.ex`
- `world-server/lib/world/http_pop/nonce.ex`
- `world-server/lib/world/room_participants.ex`
- `world-server/lib/world/spawn_ticket.ex`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
