---
id: s-1185
slug: world-ttl-prune-first-run
status: done
area: [world]
---

# s-1185 — 期限付き ETS 台帳の自動掃除を動かす

> 対応 Issue: [#1185](https://github.com/FRICK-ELDY/alchemy/issues/1185)  
> 参照: [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** world-server を長く動かし続けても、期限切れの SpawnTicket 消費記録・Room Token 発行記録・PoP nonce が自動で消え、メモリが増え続けない。

## 背景

`World.SpawnTicket`・`World.RoomParticipants`・`World.HttpPop.Nonce` は、前回の掃除時刻の初期値を `0` とし、`System.monotonic_time(:millisecond)` との差が間隔以上のときだけ掃除する。この時計は VM 起動直後に約 -576,460,751,000 を返すため（Windows と Linux コンテナで実測）、条件は約 18 年間成り立たない。[#1183](https://github.com/FRICK-ELDY/alchemy/pull/1183) で直した `World.Federation.Fetcher` と同じ原因。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 3 つの台帳とも、VM 起動後の最初の呼び出しで掃除が走り、以後は既定の間隔（SpawnTicket・nonce は 5 秒、Room Token 台帳は 30 秒）を守る | 呼び出しがない間の掃除（従来どおり、呼び出し時にだけ掃除する） |
| 期限内の `(jti, blake3)` と `{jti, nonce}` は掃除で消えず、再利用を拒否し続ける | world-server の再起動をまたいだ消費記録の永続化 |
| 期限の判定・認可・ETS の行の形式を変えない | 台帳の件数上限や、期限内の大量発行への対策 |
| SpawnTicket と nonce の行は `exp` の 60 秒後まで残す。検証から消費までの間に `exp` を過ぎても、再利用を拒否する | 検証から消費までが 60 秒を超えた場合の一回限り |

## 完了条件

1. 3 ファイルで「まだ掃除していない」状態を `0` ではなく未設定として扱い、未設定なら掃除する。
2. `force_prune_*` を使わず、公開経路（`SpawnTicket.authorize/3`・`RoomParticipants.note/3` または `participant?/2`・`Nonce.claim/3`）の呼び出しで期限切れ行が消えるテストを、台帳ごとに追加する。修正前のコードで失敗することを確認する。
3. 掃除が走ったあとも、期限内の SpawnTicket と nonce の再利用が拒否されるテストを追加する。
4. 間隔内の 2 回目の呼び出しでは掃除が走らないことをテストする。
5. テストは前回の掃除時刻（`:persistent_term`）を元に戻し、他のテストへ影響しない。
6. `world-server` の `mix format` / `mix credo --strict` / `mix test` が緑である。

## 対象外の確認結果

`world-server` と `assets-server` の `jwks.ex` も `last_fetch_ms: 0` を初期値に持つが、鍵を保持しているときだけ待ち時間を判定し、鍵の取得時に時刻も更新するため、同じ不具合は起きない。

## 主変更境界

- `world-server/lib/world/spawn_ticket.ex`
- `world-server/lib/world/room_participants.ex`
- `world-server/lib/world/http_pop/nonce.ex`
- `world-server/test/world/`

← [目次](../../README.md)
