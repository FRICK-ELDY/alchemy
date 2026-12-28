---
id: s-1227
slug: world-save-patch-indexed-apply
status: planned
area: [world]
depends_on: [s-1104]
---

# s-1227 — シーン保存のパッチ適用を索引化する

> 対応 Issue: [#1227](https://github.com/FRICK-ELDY/alchemy/issues/1227)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** 大きなワールドの保存が速くなり、過大な保存要求を早い段階で断れる。

## 背景

- `world-server/lib/world/rooms/scene/save_patches/apply.ex` はパッチごとにリストを線形探索する。
- `spawns` には事前の件数上限がなく、`SceneBudget` の確認は適用後に行われる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 各パッチの件数上限を適用前に確認する | 保存形式の変更 |
| `entity_id` をキーにした Map で適用し、出力の順序を保つ | — |
| 既存の拒否条件と認可を維持する | — |

## 完了条件

- [ ] 上限を超える `spawns` などを適用前に拒否するテストがある
- [ ] 索引化した適用が従来と同じ結果を返すテストがある
- [ ] 上限規模での適用時間を変更前後で記録する
- [ ] [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[world-server.md](../../../0_doc/architecture/world-server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `world-server/lib/world/rooms/scene/save.ex`
- `world-server/lib/world/rooms/scene/save_patches/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
