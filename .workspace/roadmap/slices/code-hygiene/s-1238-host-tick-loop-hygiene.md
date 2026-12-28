---
id: s-1238
slug: host-tick-loop-hygiene
status: planned
area: [host, shared-sim]
depends_on: [s-1122]
---

# s-1238 — host の tick ループを整理する

> 対応 Issue: [#1238](https://github.com/FRICK-ELDY/alchemy/issues/1238)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)

**届ける結果（体感 1 文）:** host の処理が一時的に遅れても引きずらず、編集の送信でシミュレーションが止まらない。

## 背景

- `client/host-server/src/sim/epoch/step.rs` は動きのある tick ごとに 2 種類のスナップショットを全体コピーして公開するが、`snapshots()` と `arena_snapshots()` に本番の読み手がいない。
- `client/host-server/src/main.rs` のループは遅れた分を上限なく連続実行する。
- `EditCommit` の暗号化と送信が tick スレッド上で行われる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 読み手のいないスナップショットの公開をやめる | tick 周期の変更 |
| 追いつき回数に上限を設け、超過分は予定時刻を進めて捨てる | — |
| `live_edit/transport.rs` と `edit/commit.rs` の両方の `EditCommit` 送信を 1 つの送信ワーカーへ移し、順序を保つ | 送信失敗時の再送 |
| Arena の回転と dirty の受け渡しを維持する | — |

## 完了条件

- [ ] 読まれないスナップショットの全体コピーがなくなる
- [ ] 大きな遅延の後に連続実行が上限で止まるテストがある
- [ ] `EditCommit` が tick スレッド外から順序どおり送られる
- [ ] [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/host-server/src/sim/epoch/step.rs`
- `client/host-server/src/main.rs`
- `client/host-server/src/live_edit/transport.rs`
- `client/host-server/src/edit/commit.rs`
- `client/shared-sim/src/bridge/mod.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
