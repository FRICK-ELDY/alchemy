---
id: s-1205
slug: cell-frame-overrides-and-acks
status: planned
area: [protocol, host, client, relay]
surface: [desktop, vr]
depends_on: [x00c5]
---

# s-1205 — セル配信でも見た目の上書きと入力 ack を届ける

> 対応 Issue: [#1205](https://github.com/FRICK-ELDY/alchemy/issues/1205)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)

**届ける結果（体感 1 文）:** 既定の接続のまま、Dual-AST によるライトや発光の変化が見え、掴んだ物体の予測補正に最新の入力 ack が使われる。

## 背景

- `client/host-server/src/network_worker/publish/mod.rs` の `SoftPutCtx::seal_frame_into` は `acked_intent_seq` と `visual_overrides` を常に空にしている。
- 既定のクライアントはセルフレームだけを購読する（`client/app/src/room/bus.rs`）。
- `refresh_snapshot_cache` は `visual_overrides` を保持しない。
- `volatile_visual_overrides` への入力はフレーム適用経路だけである。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| セル配信の購読者に `visual_overrides` と `acked_intent_seq` が届く | Room フレームとセルフレームの併読 |
| Late Join と再同期でも最新の上書き状態を復元できる | 上書きの永続化 |
| 物体が静止していてセルフレームが送られない間も、上書きと ack の変化が届く | lod 経路への上書きと ack の配信 |
| 複数のセルを購読していても、上書き状態が互いに消し合わない | 上書きの送信頻度の保証 |
| 掴み補正は、同じ tick の ack・対象物体のポーズ・`holder` を 1 つのメッセージから受け取り、セルの到着順に左右されない | 掴んでいない参加者への毎 tick の ack 配信 |
| 署名と AEAD の検証を維持し、新しいキーの ACL を明示的に追加する | — |

## 設計方針

- `VolatileVisualOverrides::apply_wire` は受信のたびに全件を置き換える。この意味を保つため、上書きは Room 単位の専用キーで、変化したときに送る。
- 上書きの送信頻度には上限を設ける。上限内で省いた変化は、次の送信で最新の状態として届ける。
- セルフレームを適用しても、上書き状態と ack を空の値で上書きしない。
- 掴み補正用の専用キーを設ける。host は、掴みの Intent を送っている参加者ごとに、tick、ack、対象物体の ID・ポーズ・`holder` を 1 つのメッセージにまとめて送る。
- 対象物体は、その参加者の Intent が掴もうとしている物体とする。host が掴みを拒否した場合も、その物体の状態を含める。物体が存在しない場合は、存在しないことを伝える。
- クライアントは、セル配信中の掴み補正をこのメッセージだけで行う。セルフレームの適用では掴み補正を行わない。
- Room フレームと snapshot の扱いは従来どおりとする。
- lod 経路は従来どおり上書きと ack を載せない。
- 配信契約を `protocol/peer-delivery.md` に記録し、`PROTOCOL_PIN` を更新する。

## 完了条件

- [ ] セル配信だけで上書きと ack がクライアントに反映される統合テストがある
- [ ] snapshot からの復元で上書き状態が戻るテストがある
- [ ] 上書きの解除がクライアントに伝わる
- [ ] 物体が静止している間の上書きと ack の変化が届き、複数セルの購読中も上書きが消えないテストがある
- [ ] 複数セルのフレームがどの順で届いても、掴み補正が同じ tick の ack・ポーズ・`holder` で行われるテストがある
- [ ] host が掴みを拒否した場合と、対象物体が消えた場合に、掴み補正が正しく働くテストがある
- [ ] 専用キーへの発行を host だけに許可する ACL がある
- [ ] `PROTOCOL_PIN` を更新する
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[protocol.md](../../../0_doc/architecture/protocol.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/host-server/src/network_worker/publish/`
- `client/host-server/src/host_loop/`
- `client/host-server/src/sim/grab.rs`
- `client/app/src/bus/frame/`
- `client/app/src/scene/shared_state/grab_prediction.rs`
- `client/app/src/scene/shared_state/override_table.rs`
- `client/app/src/room/bus.rs`
- `protocol/src/room_keys/topics.rs`
- `protocol/src/wire_aead/`
- `protocol/proto/render_frame.proto`
- `protocol/peer-delivery.md`
- `relay-server/config.wan.json5`
- `relay-server/config.wan.e2e.json5`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
