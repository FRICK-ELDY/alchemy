---
id: s-1211
slug: split-edit-propose-commit-keys
status: planned
area: [protocol, host, client, relay]
surface: [desktop, vr]
depends_on: [s-942]
---

# s-1211 — 編集の提案と確定のキーを分ける

> 対応 Issue: [#1211](https://github.com/FRICK-ELDY/alchemy/issues/1211)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** ほかの参加者が編集していても、自分の接続で余計な復号失敗や Room Token の更新が起きない。

## 背景

- `EditProposal` と `EditCommit` が同じ `…/edit` キーを共有している。
- クライアントは提案を AEAD の失敗として読み捨てる（`client/app/src/bus/edit/subscriber.rs`）。
- AEAD の失敗は `nudge_room_token_refresh_after_aead_fail` を呼び、最大 2 秒に 1 回 Room Token の更新を促す。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 提案用と確定用のキーを分け、Guest は確定用キーに put できない | 編集の認可ロジックの変更 |
| クライアントは確定用キーだけを購読する | 旧キーとの互換 |
| 本物の AEAD 失敗に対する更新促進は維持する | — |

## 設計方針

- `PROTOCOL_PIN` を更新する。

## 完了条件

- [ ] 提案と確定が別キーで流れ、Guest から確定用キーへの put を ACL が拒否する
- [ ] 他者の提案で Room Token 更新が起きないテストがある
- [ ] 既存の編集・catch-up テストが緑
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[protocol.md](../../../0_doc/architecture/protocol.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・`protocol/peer-delivery.md`・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `protocol/src/room_keys/topics.rs`
- `protocol/src/wire_aead/mod.rs`
- `client/host-server/src/live_edit/transport.rs`
- `client/host-server/src/edit/listener.rs`
- `client/host-server/src/edit/commit.rs`
- `client/host-server/src/main.rs`
- `client/app/src/bus/edit/`
- `client/app/src/inventory/drive.rs`
- `client/app/src/room/bus.rs`
- `relay-server/config.wan.json5`
- `relay-server/config.wan.e2e.json5`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
