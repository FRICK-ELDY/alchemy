---
id: s-1207
slug: wt-gateway-nonblocking-driver
status: planned
area: [wt-gateway]
surface: [web]
depends_on: [x0163]
---

# s-1207 — wt-gateway のブロッキング処理を分離する

> 対応 Issue: [#1207](https://github.com/FRICK-ELDY/alchemy/issues/1207)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md)

**届ける結果（体感 1 文）:** ある Web Guest の入室やリース更新が遅れても、ほかの Guest の通信は止まらない。

## 背景

- `wt-gateway/src/live/driver.rs` は共有の `tokio::sync::Mutex` を握ったまま同期の `g.handle` を呼ぶ。
- `wt-gateway/src/ticket.rs` の JWKS 取得は `ureq::get` をタイムアウトなしで使う。
- バスの open と put は非同期タスク上で同期実行される。
- フレーム転送は 5ms の sleep によるポーリングである。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 認証・allocate・バス open の I/O を共有ロックの外で実行し、非同期ワーカーを塞がない | 認証方式や ticket 形式の変更 |
| すべての外部 HTTP にタイムアウトを設ける | 複数プロセスへの水平分散 |
| フレーム転送を受信通知で起こす | 転送遅延の数値保証 |
| revoke とリース期限の判定は従来どおり fail-closed で、競合時も失効済み接続を復活させない | — |

## 完了条件

- [ ] 1 接続の認証 I/O が遅延しても、ほかの接続の処理が進むテストがある
- [ ] JWKS 取得にタイムアウトがある
- [ ] 認証中に revoke された接続が確立しないテストがある
- [ ] 5ms ポーリングを受信通知に置き換える
- [ ] wt-gateway の compose スモークが緑
- [ ] [08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[wt-gateway.md](../../../0_doc/architecture/wt-gateway.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `wt-gateway/src/auth/`
- `wt-gateway/src/live/driver.rs`
- `wt-gateway/src/ticket.rs`
- `wt-gateway/src/room_bus.rs`
- `wt-gateway/src/zenoh_open.rs`
- `wt-gateway/src/bin/alchemy-wt-gateway.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
