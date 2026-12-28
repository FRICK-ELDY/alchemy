---
id: s-1235
slug: world-zenohex-opt-in
status: planned
area: [world]
depends_on: [x006a]
---

# s-1235 — 使われていない zenohex アダプターを止める

> 対応 Issue: [#1235](https://github.com/FRICK-ELDY/alchemy/issues/1235)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** world-server が不要な Zenoh 接続の再試行を繰り返さない。

## 背景

- `ZenohexAdapter` は既定で起動するが、`World.Network.Zenoh.Client` を呼ぶ業務コードがない。
- 本番 compose には `ZENOH_CONNECT` がなく、接続失敗を繰り返す。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既定では Zenoh アダプターを起動しない | 将来の制御面用途の設計 |
| 残す場合は明示的な設定でだけ有効にする | zenohex 依存を残す場合の NIF 読み込みの回避 |

## 設計方針

- 削除するか明示的な有効化にするかを着手時に決める。削除する場合は `retires` を追記する。

## 完了条件

- [ ] 既定の起動で Zenoh 接続を試みない
- [ ] 採用した方針を本スライスに記録する
- [ ] [02_runtime_flows.md](../../../0_doc/architecture/current/02_runtime_flows.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[world-server.md](../../../0_doc/architecture/world-server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `world-server/lib/world/application.ex`
- `world-server/lib/world/network/zenoh/`
- `world-server/config/config.exs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
