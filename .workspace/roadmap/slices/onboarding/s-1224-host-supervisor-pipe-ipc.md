---
id: s-1224
slug: host-supervisor-pipe-ipc
status: done
area: [client, host, protocol]
surface: [desktop, vr]
---

# s-1224 — HostSupervisor の IPC をパイプ経由にする

> 対応 Issue: [#1224](https://github.com/FRICK-ELDY/alchemy/issues/1224)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** ローカルホストの起動と停止が確実になり、資格情報が環境変数や一時ファイルに残らない。

## 背景

- `client/app/src/host_supervisor/auth_ipc.rs` の `make_token` は PID や時刻などから IPC の秘密を作る。
- `client/app/src/host_supervisor/spawn.rs` は IPC の秘密と UI の JWT を環境変数で渡す。
- 起動完了は一時ファイルで通知している。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| IPC の秘密を暗号論的乱数で作る | リモートホストの管理 |
| 資格情報、起動完了の通知、実行中の `SHUTDOWN`・`AUTH_PUSH`・`KICK_EVICT` を親子間のパイプで渡す | 単独起動の host が使う `ALCHEMY_AUTH_TOKEN` の廃止 |
| 親の終了時に子が残らない性質を維持する | — |
| Windows と Linux の両方で動く | — |

## 設計方針

- HostSupervisor が起動する host では、現行の TCP による IPC をパイプに置き換える。
- 単独起動の host 向けの `ALCHEMY_AUTH_TOKEN` と、スモークが使う `ALCHEMY_HOST_READY_FILE` は残す。HostSupervisor 経由の起動ではどちらも使わない。

## 完了条件

- [x] 乱数用の直接依存を追加する場合は、着手前に人承認を記録する（protocol 既存の `rand`/`OsRng` を使用。新規直接依存なし）
- [x] IPC の秘密が `OsRng` などの暗号論的乱数から作られる
- [x] HostSupervisor 経由の起動で JWT と IPC の秘密を環境変数で渡さない
- [x] HostSupervisor 経由の起動で起動完了の通知に一時ファイルを使わない
- [x] `SHUTDOWN`・`AUTH_PUSH`・`KICK_EVICT` がパイプ経由で動く
- [x] 既存の HostSupervisor テストと compose スモークが緑
- [x] [02_runtime_flows.md](../../../0_doc/architecture/current/02_runtime_flows.md)・[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [x] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/host_supervisor/`
- `protocol/src/host_ipc/`
- `client/host-server/src/host_ipc/`
- `client/host-server/src/main.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
