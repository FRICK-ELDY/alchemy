---
id: s-1217
slug: async-room-session-flow
status: planned
area: [client]
surface: [desktop, vr]
---

# s-1217 — ルーム接続まわりの待ちを UI スレッドから外す

> 対応 Issue: [#1217](https://github.com/FRICK-ELDY/alchemy/issues/1217)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** 入室、再接続、Kick、退室のあいだも画面が固まらず、操作を続けられる。

## 背景

- `complete_pending_room_bind` は Zenoh の open と JWKS 取得を UI スレッドで同期実行する。
- `worlds_rejoin` は入室の HTTP を、`room_kick` は最大 5 秒の応答待ちを UI スレッドで行う。
- 退室時の `shutdown_graceful` は最大 10 秒待つ。
- `poll_mtls_reopen` は失敗してもバックオフなしで再試行する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 接続の状態遷移を専用ワーカーで実行し、UI は結果だけを受け取る | 接続手順そのものの短縮 |
| 古い世代の結果を破棄し、取り消し後に接続が復活しない | — |
| 再接続の再試行に指数バックオフを入れる | — |
| 退室と Kick の後始末の順序を維持する | — |

## 完了条件

- [ ] `complete_pending_room_bind`・`worlds_rejoin`・`room_kick`・`shutdown_graceful` の待ちが UI スレッドで起きない
- [ ] 接続中の取り消しで古い結果が適用されないテストがある
- [ ] 再接続失敗時にバックオフするテストがある
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/surface/desktop/session_flow/`
- `client/app/src/surface/desktop/support.rs`
- `client/app/src/room/bus.rs`
- `client/app/src/host_supervisor/supervisor.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
