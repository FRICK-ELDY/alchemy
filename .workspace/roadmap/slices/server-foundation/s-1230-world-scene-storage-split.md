---
id: s-1230
slug: world-scene-storage-split
status: planned
area: [world]
depends_on: [s-1200]
---

# s-1230 — シーンを rooms 行から分離する

> 対応 Issue: [#1230](https://github.com/FRICK-ELDY/alchemy/issues/1230)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** ルームの状態確認が軽くなり、大きなシーンを持つルームでも入室や鍵の確認が重くならない。

## 背景

- `world-server/lib/world/rooms/room.ex` は `scene` と `session_overlay` を rooms 行に持つ。
- `show_room_key_epoch` のような確認でも行全体を読む。
- `world-server/lib/world/rooms/scene/storage.ex` は `json_extract` / `json_set` で revision を扱う。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| シーンと overlay を別テーブルに分け、revision を整数列にする | シーン形式の変更 |
| revision の CAS と原子性を維持する | — |
| リースや拒否リストの更新と overlay の消去を、同じトランザクションで原子的に行う | — |
| 既存データを移行する | — |
| ルームのメタ情報だけを読む経路を用意する | — |

## 完了条件

- [ ] 移行マイグレーションと既存データの保持を確かめるテストがある
- [ ] epoch 確認がシーンを読まない
- [ ] 既存のシーン保存・overlay テストが緑
- [ ] リース更新や拒否リスト更新が失敗したとき、overlay が消えないテストがある
- [ ] [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[world-server.md](../../../0_doc/architecture/world-server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `world-server/lib/world/rooms/room.ex`
- `world-server/lib/world/rooms/scene.ex`
- `world-server/lib/world/rooms/scene/`
- `world-server/lib/world/rooms/lease/`
- `world-server/lib/world/rooms/room_key/deny_list.ex`
- `world-server/lib/world/rooms/create.ex`
- `world-server/lib/world/rooms/internal.ex`
- `world-server/lib/world_web/controllers/room_controller.ex`
- `world-server/lib/world_web/controllers/room_scene_controller.ex`
- `world-server/priv/repo/migrations/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
