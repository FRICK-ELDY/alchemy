---
id: s-941
slug: frame-publish-hz-spec-sync
status: done
area: [protocol, host, docs]
---

# s-941 — Frame 配信周期（60Hz vs 30Hz）の正本とコードの一致（評価 W2）

> 対応 Issue: [#941](https://github.com/FRICK-ELDY/alchemy/issues/941) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P0-2 / W2）

**届ける結果（体感 1 文）:** `…/frame*` の配信周期について、`host-server` の実配信（`NET_HZ`）と `protocol.md` / `07_protocol.md` / `trust-boundary.md` / `client.md` の正本記述が 100% 一致し、クライアント側の tick gap 判定や設計レビューの前提が食い違わなくなる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 現行の配信周期（物理 `PHYSICS_HZ=60`・ネットワーク配信 `NET_HZ=30`）を正として正本を合わせるか、あるいは本当に 60Hz 配信へ引き上げるかを決定し、コード・冒頭コメント・`architecture/` 正本を 100% 一致させる | 20 / 30 / 60Hz の動的切替や帯域適応制御（目標・別スライス） |
| 60Hz 配信へ上げる場合は、tick gap 判定・Interest 収束・帯域上限（`MAX_FRAME_BYTES`）の回帰テストがすべて通ることを確認する | FlatBuffers ワイヤ形式自体の変更 |

## 対象ファイル

- `client/host-server/src/host_loop/mod.rs`
- `client/host-server/src/host_loop/tick/publish.rs`
- `client/host-server/src/main.rs`
- `.workspace/0_doc/architecture/protocol.md`
- `.workspace/0_doc/architecture/current/07_protocol.md`
- `.workspace/0_doc/architecture/trust-boundary.md`
- `.workspace/0_doc/architecture/client.md`

## 完了条件

- [x] 配信周期の方針（現行実配信 `NET_HZ=30`・物理 `PHYSICS_HZ=60` の **30Hz 正本化**）が決定され、`host_loop/mod.rs`・`main.rs`・`protocol/`・`client/` コメントおよび `architecture/` 正本群の周波数表記が完全に一致している
- [x] コード変更を伴う場合は `cargo fmt --check` / `cargo clippy` / 関連テストが緑
- [x] `.scripts/check-pr-hygiene.sh` が緑
- [x] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #941` を記載する
