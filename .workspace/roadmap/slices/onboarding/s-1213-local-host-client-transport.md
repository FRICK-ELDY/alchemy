---
id: s-1213
slug: local-host-client-transport
status: planned
area: [host, client, relay]
surface: [desktop, vr]
---

# s-1213 — 同じ PC 上の client と host をローカル経路でつなぐ

> 対応 Issue: [#1213](https://github.com/FRICK-ELDY/alchemy/issues/1213)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [02_runtime_flows.md](../../../0_doc/architecture/current/02_runtime_flows.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 自分の PC でホストしているとき、操作への反応が外部リレーまでの往復時間に左右されない。

## 背景

- host と client はどちらも Zenoh の client モードで外部リレーに接続する（`client/host-server/src/main.rs`、`client/zenoh-connect/src/lib.rs`）。
- そのため同じ PC 上の通信もリレーを往復する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ローカル経路でも署名・AEAD・セッション認可を維持する | リモート参加者の経路の変更 |
| ローカル経路でも、リレーの ACL と同じキー単位の発行・購読権限を適用する | リレー ACL の緩和 |
| ローカル経路の接続相手を、HostSupervisor が起動した host と起動元の client の組に限定し、相互に認証する | 同じ PC 上の別プロセスからの接続 |
| ローカル経路を外部インターフェースに公開しない | P2P の NAT 越え |
| リモート参加者には従来どおりリレー経由で同じ状態が届く | — |

## 設計方針

- キー単位の権限はリレー設定と同じ定義から導く。ローカル経路を通った通信をリレー側へ中継する場合も、発行元の権限を超えないようにする。
- 接続相手の認証には、HostSupervisor が起動時に受け渡す資格情報か mTLS を使う。認証できない接続は拒否する。

## Phase

1. 方式の比較（host をローカル中継点にする案と専用ループバック案）と採否の決定
2. 採用した方式の実装

## 完了条件

- [ ] 方式比較と採用理由を本スライスに記録する
- [ ] ローカル経路の往復遅延がリレー経由より小さいことを計測する
- [ ] ローカルとリモートの参加者が同じ状態を受け取る統合テストがある
- [ ] ローカル経路で、リレー ACL が拒否するキーへの発行と購読が拒否されるテストがある
- [ ] 認証されていないローカルプロセスからの接続を拒否するテストがある
- [ ] [02_runtime_flows.md](../../../0_doc/architecture/current/02_runtime_flows.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/zenoh-connect/src/lib.rs`
- `client/host-server/src/main.rs`
- `client/app/src/room/bus.rs`
- `client/app/src/host_supervisor/`
- `relay-server/config.wan.json5`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
