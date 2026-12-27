---
id: s-1186
slug: ledger-stop-survives-upsert
status: planned
area: [world, ci]
depends_on: [s-1115, s-1116]
---

# s-1186 — 連合相手の停止を、再登録や再起動で外さない

> 対応 Issue: [#1186](https://github.com/FRICK-ELDY/alchemy/issues/1186)  
> 前提: [s-1115](s-1115-exhibit-federation-b-to-a-catalog.md) · [s-1116](s-1116-federated-alch-uri-allowlist-fetch.md) · 参照: [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 運営者が一度止めた連合相手は、トークンの更新や world-server の再起動をしても止まったままで、運営者が明示的に再開したときだけ戻る。

## 背景

- `mix world.federation.peer upsert` は、省略されたフラグを `false` として渡す。停止中の相手に再実行すると `suspended` が外れ、`receive` / `publish` も `false` に戻る。
- `WORLD_FEDERATION_PEERS_JSON` の相手は起動のたびに upsert される。JSON に `"suspended": false` や `"receive_exhibits": true` があると、運用中の停止が再起動で上書きされる。
- CLI には `allow_external_assets` を変更する手段がなく、登録済みの相手では設定の再投入だけが頼りになっている。

## 用語

- **止める方向**: `suspended` を `true` に、`receive_exhibits` / `publish_exhibits` / `allow_external_assets` を `false` にする変更
- **緩める方向**: その逆の変更

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既存の相手への CLI `upsert` は、明示されていないフラグを変えない | 新規登録時の既定値の変更（従来どおりすべて OFF） |
| `suspended` の解除は `resume` または `flags --suspended false` だけで行える。`Ledger.upsert_peer/1` は、停止中の相手の `suspended` を `false` にする要求を拒否する | 停止した運営者の記録や、解除の承認フロー |
| 起動時の設定投入は、既存の相手のフラグについて止める方向だけを反映する。緩める方向は反映せず、`operator_id` とフラグ名を `warning` で出す | 設定ファイルの変更だけで、登録済みの相手のフラグを緩めること（CLI の `flags` を使う）。設定に止める方向の指定が残っている場合に、CLI での再開を次の再起動後も維持すること（設定も直す必要がある） |
| 4 つのフラグすべてを CLI の `flags` で個別に変更できる | `delete` した相手が設定に残っている場合の再登録の防止（新規の相手として登録される） |

## 完了条件

1. CLI `upsert` は、明示されたフラグだけを渡す。
2. `Ledger.upsert_peer/1` は、停止中の相手に `suspended: false` が渡されたらエラーを返し、台帳を変更しない。CLI はこのエラーで `resume` を案内する。
3. 起動時の設定投入は、既存の相手には止める方向のフラグだけを反映し、緩める方向は `warning` を出して台帳の値を残す。設定によって実際にフラグを止めたときも、`operator_id` とフラグ名をログに出す。表示名・URL・トークンは従来どおり更新する。新規の相手には設定の値を使う。
4. CLI の `flags` に `--allow-external-assets true|false` を追加し、`list` の表示にも含める。
5. 次をテストする:
   - 停止中の相手にトークン更新の `upsert` を行っても、`suspended` が `true` のままで、ほかのフラグも変わらない。
   - 停止中の相手への `Ledger.upsert_peer/1` と CLI `upsert --no-suspended` が拒否される。
   - `"suspended": false` と `"receive_exhibits": true` を含む設定を再投入しても停止が維持され、`warning` が出る。
   - `"suspended": true` や `"receive_exhibits": false` を含む設定を再投入すると、相手が止まり、ログが出る。
   - `flags --allow-external-assets false` で、外部アセットの許可だけを取り消せる。
   - 新規登録では、省略したフラグがすべて `false` になる。
   - `resume` で再開できる。
6. `.scripts/federation-lab.ps1` の `ExhibitEnable` は、`upsert` のあとに `resume` を明示的に呼ぶ。2 拠点ラボで有効化 → A 側停止 → 再有効化を行い、停止と復帰を確認する。
7. CLI の moduledoc に、`delete` するときは `WORLD_FEDERATION_PEERS_JSON` からも消す必要があることと、設定に止める方向の指定が残っていると再起動で再び止まることを書く。あわせて [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) と [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) を更新する。
8. `world-server` の `mix format` / `mix credo --strict` / `mix test` が緑である。

## 主変更境界

- `world-server/lib/mix/tasks/world.federation.peer.ex`
- `world-server/lib/world/federation/ledger.ex`
- `world-server/test/world/federation_test.exs`・`world-server/test/mix/tasks/world_federation_peer_test.exs`
- `.scripts/federation-lab.ps1`
- `.workspace/0_doc/architecture/current/06_world_server.md`・`.workspace/0_doc/architecture/trust-boundary.md`

← [目次](../../README.md)
