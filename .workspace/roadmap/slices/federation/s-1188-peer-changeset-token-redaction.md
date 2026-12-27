---
id: s-1188
slug: peer-changeset-token-redaction
status: planned
area: [world]
depends_on: [s-1115]
---

# s-1188 — 連合台帳の changeset 表示で S2S トークンを伏せる

> 対応 Issue: [#1188](https://github.com/FRICK-ELDY/alchemy/issues/1188)  
> 前提: [s-1115](s-1115-exhibit-federation-b-to-a-catalog.md) · 参照: [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 連合台帳の登録・更新の途中でエラーが起き、changeset がログや例外に出ても、S2S トークンは読み取れない。

## 背景

`World.Federation.Peer` は構造体の `inspect` では `outbound_token` と `inbound_token_hash` を隠すが、changeset の `inspect` では両方が `changes` に表示される（ダミー値で確認）。現在のコードは `changeset.errors` だけを出力しており、漏えいする経路は見つかっていない。将来のログ追加や例外に備える予防的な修正。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `Peer` の構造体と changeset の `inspect` に、`outbound_token` の平文と `inbound_token_hash` を出さない | `upsert_peer/1` に渡す前の生の map を `inspect` した場合の秘匿 |
| トークンの検証・保存・照合の動作を変えない | DB に保存された `outbound_token` の暗号化、Ecto の telemetry に含まれる値の秘匿 |

## 完了条件

1. `outbound_token` と `inbound_token_hash` に Ecto の `redact: true` を付ける。構造体の表示を伏せる既存の動作を維持する。
2. 次の `inspect` に、ダミーの平文トークンとハッシュが含まれないことをテストする。追加した changeset のテストは修正前のコードで失敗することを確認する。
   - 有効な changeset
   - 検証エラーのある changeset（長すぎるトークンを含む）
   - 構造体
3. `Peer` の moduledoc に、changeset も対象であることと保証しない範囲を書く。
4. `world-server` の `mix format` / `mix credo --strict` / `mix test` が緑である。

## 主変更境界

- `world-server/lib/world/federation/peer.ex`
- `world-server/test/world/federation_test.exs`

← [目次](../../README.md)
