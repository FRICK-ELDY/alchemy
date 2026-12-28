---
id: s-1231
slug: assets-sqlite-immediate-transactions
status: planned
area: [assets]
---

# s-1231 — assets-server の書き込みトランザクションを immediate にする

> 対応 Issue: [#1231](https://github.com/FRICK-ELDY/alchemy/issues/1231)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)

**届ける結果（体感 1 文）:** 同時にアップロードや push をしても、データベースの競合で失敗しにくくなる。

## 背景

- assets-server のトランザクションは既定の deferred で始まり、読んでから書く（例: `assets-server/lib/assets/blobs/upload.ex`）。
- world-server は一部で `mode: :immediate` を使っている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 書き込みを伴うトランザクションを immediate で始める | 書き込みの並列化 |
| トランザクション内で長い I/O を行わない | — |

## 完了条件

- [ ] 書き込みトランザクションが immediate になる
- [ ] Sandbox とは別に用意したファイル上の SQLite に複数の接続から並行して書き込み、競合エラーが出ないことを確かめるテストがある
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `assets-server/config/config.exs`
- `assets-server/lib/assets/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
