---
id: s-1228
slug: vcs-push-incremental-graph
status: planned
area: [assets]
depends_on: [x00cc]
---

# s-1228 — VCS push の履歴探索を差分だけにする

> 対応 Issue: [#1228](https://github.com/FRICK-ELDY/alchemy/issues/1228)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)

**届ける結果（体感 1 文）:** 履歴が長くなったリポジトリでも push が遅くならず、世代数の上限で失敗しない。

## 背景

- `assets-server/lib/assets/vcs/push/graph.ex` は push のたびにルートまで祖先を展開し、世代ごとに既知の全コミットを走査し直す。
- 1 万世代を超えると `:commit_graph_too_deep` で失敗する。
- `assets-server/lib/assets/vcs/push.ex` の negotiate はハッシュごとに 1 クエリを発行する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 追加対象の探索は、リポジトリに登録済みのコミットに達したら止める | 強制 push の許可 |
| 到達不能なコミットの拒否、fast-forward 判定、追加数の上限を維持する | 世代数の上限を超えて離れた fast-forward |
| negotiate の存在確認をまとめて行う | — |

## 設計方針

- リポジトリに登録済みのコミットは、その祖先もすべて同じリポジトリに登録済みであることを前提とし、この不変条件をテストで確かめる。
- fast-forward 判定は追加対象の探索とは別に、新 tip から旧 tip の世代まで first-parent をたどる。途中に登録済みのコミットがあっても止めない。
- 到達判定は、送られたコミットのうち最も古い世代までをたどる。登録済みの祖先が再送された場合も、その世代までは探索する。

## 完了条件

- [ ] 長い履歴への通常の push で探索量が差分に比例するテストがある
- [ ] 別ブランチ由来の登録済みコミットを経由する fast-forward と、登録済みの祖先の再送が現行と同じ結果になるテストがある
- [ ] 既存の push 検証テストが緑
- [ ] negotiate のクエリ数がハッシュ数に比例しない
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[assets-server.md](../../../0_doc/architecture/assets-server.md) をコードと同じ PR で更新する
- [ ] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `assets-server/lib/assets/vcs/push.ex`
- `assets-server/lib/assets/vcs/push/graph.ex`
- `assets-server/lib/assets/vcs/push/validation.ex`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
