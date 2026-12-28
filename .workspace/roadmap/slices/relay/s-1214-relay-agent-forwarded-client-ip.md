---
id: s-1214
slug: relay-agent-forwarded-client-ip
status: planned
area: [relay, wt-gateway]
---

# s-1214 — relay-agent のレート制限で実際の接続元 IP を使う

> 対応 Issue: [#1214](https://github.com/FRICK-ELDY/alchemy/issues/1214)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 多くの人が同時に入室しても、ほかの人の接続のせいで自分の接続が制限されない。

## 背景

- `relay-agent/src/http_server.rs` は loopback でしか待ち受けず、`peer_addr` を IP 軸に使う。
- 既定の IP 上限は 10 秒で 8 回、60 秒で 30 回なので、プロキシ配下では全体の上限になる。
- `relay-agent/README.md` は SSH トンネルなどで loopback に届ける配備を想定している。`relay-agent/src/wt_allocate/mod.rs` も同じく `peer_addr` で数える。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 認証されたプロキシから届いた転送元 IP だけを使う | 分散レート制限 |
| 認証されていない送信元のヘッダーは無視する | loopback 限定の待受方針の変更 |
| wt-gateway 経由の allocate が 1 つの IP 枠を使い切らない | SSH トンネル越しの接続元 IP の推定 |
| `sub` 単位の制限は維持する | — |

## 設計方針

- 想定する構成は、同じホスト上の TLS 終端プロキシが relay-agent の loopback へ転送する形とする。プロキシは利用者が送った転送元ヘッダーを捨て、自分が観測した接続元 IP を付け直す。
- 接続元アドレスではプロキシを区別できないため、プロキシと relay-agent が共有する秘密で転送元を認証する。秘密が未設定なら、従来どおり `peer_addr` を使う。
- wt-gateway は Web Guest の接続元 IP を、別の共有秘密を付けて `POST /v1/wt/allocate` へ渡す。
- プロセス全体の上限は別の軸として残す。

## 完了条件

- [ ] 信頼するプロキシ経由で異なる接続元が別々に数えられるテストがある
- [ ] 偽装されたヘッダーを無視するテストがある
- [ ] wt-gateway 経由の allocate の数え方を定めてテストする
- [ ] `relay-agent/README.md` にプロキシ構成と設定方法を記載する
- [ ] [08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・[wt-gateway.md](../../../0_doc/architecture/wt-gateway.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `relay-agent/src/http_server.rs`
- `relay-agent/src/throughput.rs`
- `relay-agent/src/http_wire.rs`
- `relay-agent/src/wt_allocate/mod.rs`
- `wt-gateway/src/http_allocate.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
