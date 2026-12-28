---
id: s-1210
slug: zenoh-quic-mixed-reliability
status: planned
area: [relay, host, client, protocol]
surface: [desktop, vr]
depends_on: [s-1209]
retires: [experimental-zenoh-quic-profile]
---

# s-1210 — Zenoh QUIC の混合信頼性を検証する

> 対応 Issue: [#1210](https://github.com/FRICK-ELDY/alchemy/issues/1210)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** パケット損失のある回線で、音声や操作の再送待ちを減らせる経路があるか判断できる。

## 背景

- `relay-server/config.wan.json5` の待受は `tls/` のみで、音声 ACL のコメントが TCP の head-of-line blocking を認めている。
- 検証候補は Zenoh の `multistream=1` と `mixed_rel=1`。利用中の SDK と zenohd の版・ビルド機能・交渉結果を確認する。QUIC 接続の成立だけでは Datagram の使用を証明できない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| QUIC でも mTLS と証明書 CN に基づく ACL が同じように効く | UDP が通らない環境での QUIC 接続 |
| 混合時は音声フレームと上書き可能な定常入力だけを BestEffort 候補にし、bind・refresh・Leave・編集・snapshot は Reliable のままにする | 全通信の Datagram 化、Reliable による操作の確定保証 |
| UDP 不通など到達性の問題に限り、同じ承認済みリレーの TLS/TCP 経路へ戻せる | 認証失敗時の別経路再試行、本番の既定切替 |

## 設計方針

- `reliability()` は Zenoh の `unstable` 機能なので、利用範囲を限定し、採用可否を記録する。
- `should_request_world_mtls` は QUIC の接続先も mTLS の対象として扱う。
- Room Token を載せる bind、Leave、Grab 開始・解放など一度限りの操作は定常入力と分ける。混在する Intent は Reliable 側に残す。経路間の順序逆転で古い通番が拒否されても操作が消えないことを検証できるまでは入力を分離しない。
- FrameDelta は欠落時の再同期コストがあるため今回は Reliable 側で固定する。Web の [既存 Gateway](../../../0_doc/architecture/wt-gateway.md) は独立した経路。共通の入力・Frame・snapshot で欠落、サイズ超過、再同期の意味を照合し、同じ転送設定や音声対応は要求しない。

## 比較と試験経路の引退

[s-1248](s-1248-wan-transport-baseline.md) の試験網で [s-1209](../wire-protocol/s-1209-zenoh-delivery-class-qos.md) の QoS と負荷を固定し、① TLS/TCP、② QUIC Stream のみ、③ ② と同じストリーム構成＋混合配送を比べる。Host ⇄ Relay と Guest ⇄ Relay の両区間について、送信側の指定だけでなく中継後の実経路・使用レーン・サイズ超過時の挙動を非機密の計器で記録する。観測不能な場合は効果を断定しない。

試験用プロファイルは明示選択時だけ使う。**目標レビュー期日：2027-03-31**。非採用時は試験用分岐を撤去し、採用時も別途承認した正式設定に移行して試験用分岐を撤去する。継続検証なら理由と次の期限を記録する。既存 TLS/TCP は引退対象ではない。

## 完了条件

① は必ず測る。②・③ は方式ごとに対応可否を判定し、非対応なら版・再現手順・根拠を記録して候補から除外する。未調査を非対応扱いにはしない。

### 対応する QUIC 方式ごとの必須試験

- [ ] QUIC 経路で ACL の許可と拒否が TLS 経路と同じになるテストがある
- [ ] UDP 不通時の待ち時間を上限付きにし、同一の認証・ACL で TLS/TCP に戻れる。証明書不一致・認可拒否では切替せず拒否を維持する
- [ ] bind・Leave 等の Reliable 指定、順序逆転・損失時の Grab 解放と編集確定、Web との共通契約をテストする。Room AEAD・署名・世代検証を全経路で維持する

### 全体の判定

- [ ] [実測計画 §3.4](../../memo/performance-measurement-plan.md#34-wan-転送経路の比較) に従い、① と必須試験を通過した各方式で遅延・再生率・入力確認率・再同期・転送量を比較する。MTU 超過で Stream に移った通信や TCP に戻った試行を Datagram 配送の成功に含めない
- [ ] 非対応・不採用も含めて結果と根拠を記録し、[実 WAN での判断](s-1247-wan-transport-decision.md)に渡す候補を明記する。試験経路を残す場合は上記の機能試験合格を必須とする
- [ ] 経路を追加する場合は [08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・`protocol/peer-delivery.md`・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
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
