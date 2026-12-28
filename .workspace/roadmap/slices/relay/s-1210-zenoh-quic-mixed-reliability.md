---
id: s-1210
slug: zenoh-quic-mixed-reliability
status: planned
area: [relay, host, client, protocol]
surface: [desktop, vr]
depends_on: [s-1209]
---

# s-1210 — Zenoh QUIC の混合信頼性を検証する

> 対応 Issue: [#1210](https://github.com/FRICK-ELDY/alchemy/issues/1210)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** パケット損失のある回線でも、音声や操作がほかの通信の再送待ちに巻き込まれにくくなる。

## 背景

- `relay-server/config.wan.json5` の待受は `tls/` のみで、音声 ACL のコメントが TCP の head-of-line blocking を認めている。
- Zenoh 1.9 以降の QUIC は `multistream=1` と `mixed_rel=1` に対応し、BestEffort を datagram で運べる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| QUIC でも mTLS と証明書 CN に基づく ACL が同じように効く | UDP が通らない環境での QUIC 接続 |
| 音声と定常の入力 Intent だけを BestEffort にし、bind・Leave・編集・snapshot は Reliable のままにする | 全通信の datagram 化 |
| QUIC で接続できない場合は既存の TLS 経路へ戻せる | 本番の既定切替（計測結果を見て判断する） |

## 設計方針

- `reliability()` は Zenoh の `unstable` 機能なので、利用範囲を限定し、採用可否を記録する。
- `should_request_world_mtls` は QUIC の接続先も mTLS の対象として扱う。
- Room Token を載せる bind と Leave は、定常の入力とは別の Reliable な送信経路を使う。

## 完了条件

- [ ] QUIC 経路で ACL の許可と拒否が TLS 経路と同じになるテストがある
- [ ] 損失を加えた環境で TLS と QUIC の遅延を比較して記録する
- [ ] TLS へのフォールバックが動く
- [ ] bind と Leave が Reliable で送られる
- [ ] 本番採用の可否を本スライスに記録する
- [ ] [08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・`protocol/peer-delivery.md`・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `relay-server/config.wan.json5`
- `client/zenoh-connect/src/lib.rs`
- `client/zenoh-connect/src/allocate/mod.rs`
- `client/app/src/bus/input.rs`
- `client/app/src/room/join.rs`
- `client/voice-bus/src/audio/bus.rs`
- `client/Cargo.toml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
