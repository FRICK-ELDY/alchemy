---
id: s-1209
slug: zenoh-delivery-class-qos
status: planned
area: [protocol, host, client]
surface: [desktop, vr]
depends_on: [s-1205, s-1238, s-1248]
---

# s-1209 — 配信クラスに合わせた Zenoh QoS

> 対応 Issue: [#1209](https://github.com/FRICK-ELDY/alchemy/issues/1209)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md)

**届ける結果（体感 1 文）:** 回線が混んでいても音声と操作が優先して届き、編集の確定が取りこぼされにくくなる。

## 背景

- 本番コードで Zenoh の `priority` や `express` を設定している箇所がない。
- `client/voice-bus/src/audio/bus.rs` の `CongestionControl::Drop` は既定値と同じである。
- `EditCommit` も既定の Drop で送られている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/peer-delivery.md` の配信クラスごとに priority・express・congestion control を定める | アプリケーション層の再送 |
| 音声と入力を高優先度にし、snapshot などの大きな転送を低優先度にする | TCP の head-of-line blocking の解消 |
| `Block` を使う経路が tick スレッドや UI スレッドを塞がない。host の `EditCommit` は s-1238 の送信ワーカーから送る | リレー設定の変更 |

## 比較の境界

[s-1248 の基準試験](../relay/s-1248-wan-transport-baseline.md)を使い、[セル ACK 対応](s-1205-cell-frame-overrides-and-acks.md)と s-1238 適用後の同じ Host で対照を取り直す。TLS/TCP のまま QoS 設定だけを変える。アプリの `latest` は古い値を捨ててよいという意味で、差分を任意に落として復元できる意味ではない。

## 完了条件

- [ ] 配信クラスと QoS の対応表を `protocol/peer-delivery.md` に記載する
- [ ] host・client・voice-bus の publisher が対応表どおりの QoS を使う
- [ ] [実測計画 §3.4](../../memo/performance-measurement-plan.md#34-wan-転送経路の比較) に沿って混雑時の音声再生率・入力確認率と遅延を変更前後で記録する。編集確定と snapshot 復旧が完了し、優先度を下げた通信が進まなくならないことも確認する
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[protocol.md](../../../0_doc/architecture/protocol.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `protocol/peer-delivery.md`
- `client/host-server/src/network_worker/publish/`
- `client/voice-bus/src/audio/bus.rs`
- `client/host-server/src/live_edit/transport.rs`
- `client/host-server/src/edit/commit.rs`
- `client/host-server/src/main.rs`
- `client/app/src/bus/`
- `client/app/src/inventory/drive.rs`
- `client/app/src/room/join.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
