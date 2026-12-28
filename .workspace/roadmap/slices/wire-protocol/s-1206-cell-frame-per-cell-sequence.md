---
id: s-1206
slug: cell-frame-per-cell-sequence
status: planned
area: [protocol, host, client]
surface: [desktop, vr, web]
depends_on: [x0107, s-1205]
---

# s-1206 — セルごとの連番と購読者のいないフレーム生成の省略

> 対応 Issue: [#1206](https://github.com/FRICK-ELDY/alchemy/issues/1206)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)

**届ける結果（体感 1 文）:** 離れた場所で何かが動いても自分の画面の同期が途切れず、host は誰も見ていない範囲のフレームを作らない。

## 背景

- セルフレームは Room 全体の `net_tick` を共有し、変化したセルにしか送られない。
- クライアントは `decide_cell_frame_tick` で連番を要求するため、関心範囲外だけの更新の後に snapshot を取り直す。
- 取り直しは受信スレッド上で同期実行され、クールダウン中のデルタは捨てられる（`client/app/src/bus/frame/sample_gate.rs`）。
- Room フレームとセルフレームは購読者の有無にかかわらず毎回署名・暗号化される。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| セルごとに独立した連番を持ち、欠落判定をセル単位で行う | 欠落したデルタの再送 |
| 共有の `tick` を残し、セル間移動時の削除抑止、snapshot との整合、`epoch_mirror` の時刻、掴み補正は従来どおり `tick` で行う | lod 経路の連番管理 |
| 本当に欠落した場合は従来どおり再同期し、消えた物体が残らない | セル単位の snapshot API |
| 購読者のいないキーの生成を `matching_status` で省き、購読開始後は snapshot かキーフレームで状態が揃う | Room フレーム経路の廃止（Web Guest が利用している） |
| 再同期の待ちで受信処理を止めない | — |

## 設計方針

- セルフレームに、共有の `tick` とは別にセル単位の連番を追加する。連番は欠落判定だけに使う。
- 受信側は購読したキーからセルの識別子を `handle_frame_sample` に渡し、セルごとに最後の連番を保持する。
- Room snapshot には、その `tick` 時点の各セルの連番を含める。snapshot を適用したら各セルの連番をその値に合わせ、それ以前のデルタは捨てる。
- 購読者がいない間に生成を省いたセルは、次の購読開始時に snapshot かキーフレームで連番を合わせ直す。
- lod 経路は連番の対象外とし、従来どおり `tick` の権威に関与させない。
- `matching_status` が WAN ACL 下で正しく更新されることを先に確認する。
- ワイヤ変更に合わせて `PROTOCOL_PIN` を更新し、`web-guest` も追従させる。

## 完了条件

- [ ] 関心範囲外だけが更新された後も再同期が起きないテストがある
- [ ] セル内の欠落で再同期が起きるテストがある
- [ ] 購読者のいないキーで署名・暗号化を省くことを確かめるテストがある
- [ ] 購読を始めたクライアントの状態が欠落なく揃う
- [ ] snapshot 適用後に各セルの連番が揃い、不要な再同期が起きないテストがある
- [ ] セルをまたいで移動した物体が消えないテストがある
- [ ] 再同期の待ち中も受信処理が進むテストがある
- [ ] `PROTOCOL_PIN` を更新する
- [ ] `protocol/peer-delivery.md` の配信契約を更新する
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[protocol.md](../../../0_doc/architecture/protocol.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `protocol/src/frame_tick.rs`
- `protocol/fbs/frame_delta.fbs`
- `protocol/src/frame_delta/`
- `protocol/proto/render_frame.proto`
- `client/host-server/src/network_worker/publish/`
- `client/app/src/bus/frame/`
- `client/web-guest/src/guest_session.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
